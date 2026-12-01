use super::*;

#[derive(Default)]
pub(super) struct Observed {
    fingerprint: String,
    pub status: &'static str,
    pub error: String,
    failures: u32,
    retry_at: Option<Instant>,
    healthy_since: Option<Instant>,
}

fn fingerprint(row: &store::Installed) -> String {
    // Status and timestamps are not desired configuration.
    sha256_hex(
        object([
            ("mode", Json::string(&row.mode)),
            ("url", Json::string(&row.endpoint_url)),
            ("token", Json::string(&row.auth_token)),
            ("path", Json::string(&row.binary_path)),
            ("digest", Json::string(&row.binary_sha256)),
            ("manifest", row.manifest.clone()),
            ("enabled", Json::Bool(row.enabled)),
        ])
        .encode()
        .as_bytes(),
    )
}

impl Observed {
    fn healthy(&mut self, now: Instant) {
        self.status = "healthy";
        self.error.clear();
        self.retry_at = None;
        let since = self.healthy_since.get_or_insert(now);
        if now.duration_since(*since) >= Duration::from_secs(60) {
            self.failures = 0;
        }
    }

    fn failed(&mut self, now: Instant, error: String) {
        self.status = "error";
        self.error = error;
        self.healthy_since = None;
        let delay = 1 << self.failures.min(6);
        self.retry_at = Some(now + Duration::from_secs(delay.min(60)));
        self.failures = self.failures.saturating_add(1);
    }
}

impl ExternalPluginRuntime {
    pub(super) fn ready(
        &self,
        row: &store::Installed,
        endpoint: client::Endpoint,
        child: Option<supervisor::RunningChild>,
    ) -> Arc<client::Endpoint> {
        if let Some(child) = child {
            self.children
                .lock()
                .expect("plugin children lock")
                .insert(row.id.clone(), child);
        }
        let endpoint = Arc::new(endpoint);
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .insert(row.id.clone(), endpoint.clone());
        endpoint
    }

    fn start_installed(
        &self,
        state: &AppState,
        row: &store::Installed,
    ) -> Result<Arc<client::Endpoint>, String> {
        let (endpoint, manifest, child) =
            supervisor::start(&state.db, row, state.upstream_http_limits)?;
        if items(&manifest, "providerTypes") != items(&row.manifest, "providerTypes") {
            return Err(
                "plugin provider types changed; reinstall to accept the new manifest".into(),
            );
        }
        Ok(self.ready(row, endpoint, child))
    }

    // Called with the lifecycle lock held for a new sign-in to an existing owner.
    pub(super) fn reconnect_remote(&self, state: &AppState, id: &str) -> Result<bool, String> {
        let Some(row) = store::installed(&state.db)?
            .into_iter()
            .find(|row| row.id == id && row.enabled && row.mode == "remote")
        else {
            return Ok(false);
        };
        let mut observed = self.observed.lock().expect("plugin health lock");
        let Some(current) = observed
            .get_mut(id)
            .filter(|health| health.fingerprint == fingerprint(&row))
        else {
            return Ok(false);
        };
        // Bypass the wait once, without rescheduling background retries on failure.
        let endpoint = self.start_installed(state, &row)?;
        current.healthy(Instant::now());
        for owner in self.kinds.write().expect("plugin kinds lock").values_mut() {
            if owner.id == id {
                owner.endpoint = Some(endpoint.clone());
            }
        }
        Ok(true)
    }

    pub(super) fn stop(&self, id: &str) {
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .remove(id);
        for owner in self.kinds.write().expect("plugin kinds lock").values_mut() {
            if owner.id == id {
                owner.endpoint = None;
            }
        }
        self.flows
            .lock()
            .expect("plugin flows lock")
            .retain(|_, flow| flow.plugin_id != id);
        drop(
            self.children
                .lock()
                .expect("plugin children lock")
                .remove(id),
        );
    }

    fn clear(&self) {
        self.kinds.write().expect("plugin kinds lock").clear();
        self.endpoints
            .write()
            .expect("plugin endpoints lock")
            .clear();
        self.flows.lock().expect("plugin flows lock").clear();
        self.observed.lock().expect("plugin health lock").clear();
        self.children.lock().expect("plugin children lock").clear();
    }

    pub(super) fn shutdown(&self) {
        let _guard = self.lifecycle.lock().expect("plugin lifecycle lock");
        self.clear();
    }

    pub(super) fn start_inventory(&self, state: &AppState) -> Result<(), String> {
        let _guard = self.lifecycle.lock().expect("plugin lifecycle lock");
        let result = (|| {
            let rows = store::installed(&state.db)?;
            for row in &rows {
                self.check_kinds(&rows, &row.id, &row.manifest)?;
            }
            self.reconcile(state, &rows, false);
            Ok(())
        })();
        if result.is_err() {
            self.clear();
        }
        result
    }

    pub(super) fn tick(&self, state: &AppState) -> Result<(), String> {
        let Ok(_guard) = self.lifecycle.try_lock() else {
            return Ok(());
        };
        if !state.generation.background_enabled() || state.shutting_down.load(Ordering::Acquire) {
            return Ok(());
        }
        self.reconcile(state, &store::installed(&state.db)?, true);
        Ok(())
    }

    pub(super) fn reconcile(&self, state: &AppState, rows: &[store::Installed], probe: bool) {
        let mut observed = self.observed.lock().expect("plugin health lock");
        observed.retain(|id, _| {
            let installed = rows.iter().any(|row| row.id == *id);
            if !installed {
                self.stop(id);
            }
            installed
        });
        for row in rows {
            let current = observed.entry(row.id.clone()).or_default();
            let desired = fingerprint(row);
            if current.fingerprint != desired {
                self.stop(&row.id);
                *current = Observed {
                    fingerprint: desired,
                    ..Observed::default()
                };
            }
            if !row.enabled {
                current.status = "stopped";
                continue;
            }
            let now = Instant::now();
            if let Some(endpoint) = self.endpoint(&row.id) {
                let dead = self
                    .children
                    .lock()
                    .expect("plugin children lock")
                    .get_mut(&row.id)
                    .is_some_and(supervisor::RunningChild::exited);
                if dead
                    || (probe
                        && endpoint.remote
                        && !endpoint.healthy(state.upstream_http_limits, 1_000))
                {
                    self.stop(&row.id);
                    current.failed(
                        now,
                        if dead {
                            "plugin child exited"
                        } else {
                            "remote plugin health check failed"
                        }
                        .into(),
                    );
                } else {
                    current.healthy(now);
                }
                continue;
            }
            if current.retry_at.is_some_and(|retry| now < retry) {
                continue;
            }
            match self.start_installed(state, row) {
                Ok(_) => current.healthy(Instant::now()),
                Err(error) => current.failed(Instant::now(), error),
            }
        }
        self.publish(rows);
    }

    pub(super) fn record_install(&self, row: &store::Installed) {
        let mut health = Observed {
            fingerprint: fingerprint(row),
            ..Observed::default()
        };
        health.healthy(Instant::now());
        self.observed
            .lock()
            .expect("plugin health lock")
            .insert(row.id.clone(), health);
    }

    pub(super) fn forget(&self, id: &str) {
        self.stop(id);
        self.observed.lock().expect("plugin health lock").remove(id);
    }

    pub(super) fn status(&self, row: &mut store::Installed) {
        let observed = self.observed.lock().expect("plugin health lock");
        if let Some(current) = observed
            .get(&row.id)
            .filter(|health| health.fingerprint == fingerprint(row))
        {
            row.status = current.status.into();
            row.last_error.clone_from(&current.error);
        } else {
            row.status = "stopped".into();
            row.last_error.clear();
        }
    }
}
