use crate::*;

pub(crate) fn run() -> Result<(), String> {
    SHUTDOWN_REQUESTED.store(false, Ordering::Relaxed);
    install_signal_handlers();
    thread::spawn(|| {
        loop {
            if deployment_retirement::expired(deployment_retirement::MAX_RETIREMENT) {
                eprintln!("mantice retirement deadline reached before teardown completed; exit=75");
                std::process::exit(75);
            }
            thread::sleep(Duration::from_millis(10));
        }
    });
    let allow_fresh_install = env_flag("MANTICE_ALLOW_FRESH_INSTALL", false);
    let db = Database::new(verified_database_path(allow_fresh_install)?)?;
    let routing = load_required_routing(&db, allow_fresh_install)?;
    let bind = env::var("BIND_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let control_bind = env::var("CONTROL_BIND_ADDR")
        .ok()
        .filter(|value| !value.trim().is_empty());
    let inherited = inherited_listeners()?;
    let (listener, control_listener, socket_activated) = if let Some(mut listeners) = inherited {
        let control_listener = if listeners.len() == 2 {
            Some(listeners.remove(1))
        } else {
            None
        };
        if control_bind.is_some() && control_listener.is_none() {
            return Err("CONTROL_BIND_ADDR requires a second inherited listener".to_string());
        }
        (listeners.remove(0), control_listener, true)
    } else {
        let listener = TcpListener::bind(&bind).map_err(|error| format!("bind {bind}: {error}"))?;
        let control_listener = control_bind
            .as_ref()
            .map(|address| {
                TcpListener::bind(address).map_err(|error| format!("bind {address}: {error}"))
            })
            .transpose()?;
        (listener, control_listener, false)
    };
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("set listener nonblocking: {error}"))?;
    if let Some(listener) = &control_listener {
        listener
            .set_nonblocking(true)
            .map_err(|error| format!("set control listener nonblocking: {error}"))?;
    }
    upstream_http::global_init()?;
    let providers = routing
        .providers
        .iter()
        .cloned()
        .map(|config| {
            let compiled_adapters = provider_adapters::compile_models(&config.adapters)?;
            Ok(Arc::new(Provider {
                config: RwLock::new(config),
                compiled_adapters,
                health: Arc::new(Mutex::new(ProviderHealth::default())),
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let deployments = routing
        .deployments
        .iter()
        .cloned()
        .map(|config| {
            Arc::new(Deployment {
                config,
                health: Arc::new(Mutex::new(ProviderHealth::default())),
            })
        })
        .collect();
    let env_token = env::var("ADMIN_TOKEN")
        .ok()
        .filter(|v| !v.trim().is_empty());
    let env_password_hash = env::var("ADMIN_PASSWORD_SHA256")
        .ok()
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());
    let env_username = env::var("ADMIN_USERNAME")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let db_username = db
        .get_app_setting("admin_username")?
        .filter(|v| !v.trim().is_empty());
    let db_password_hash = db
        .get_app_setting("admin_password_hash")?
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());
    let db_token_hash = db
        .get_app_setting("admin_token_hash")?
        .map(|v| v.trim().to_ascii_lowercase())
        .filter(|v| !v.is_empty());

    let admin_creds = if env_token.is_some() || env_password_hash.is_some() {
        let token = match env_token {
            Some(token) => token,
            None => {
                eprintln!("warning: ADMIN_TOKEN unset; using generated ephemeral token");
                secure_random::secret()?
            }
        };
        let password_hash = env_password_hash.unwrap_or_else(|| sha256_hex(token.as_bytes()));
        AdminCredentials {
            username: env_username
                .or(db_username)
                .unwrap_or_else(|| "admin".to_string()),
            password_hash,
            token_hash: sha256_hex(token.as_bytes()),
            setup_required: false,
        }
    } else if let (Some(password_hash), Some(token_hash)) = (db_password_hash, db_token_hash) {
        AdminCredentials {
            username: env_username
                .or(db_username)
                .unwrap_or_else(|| "admin".to_string()),
            password_hash,
            token_hash,
            setup_required: false,
        }
    } else if allow_fresh_install {
        let ephemeral = secure_random::secret()?;
        eprintln!("mantice: first-run setup required; open http://{bind}/setup");
        AdminCredentials {
            username: env_username.unwrap_or_else(|| "admin".to_string()),
            password_hash: String::new(),
            token_hash: sha256_hex(ephemeral.as_bytes()),
            setup_required: true,
        }
    } else {
        eprintln!("warning: ADMIN_TOKEN uses the development default");
        eprintln!("warning: ADMIN_PASSWORD_SHA256 uses the development password change-me");
        AdminCredentials {
            username: env_username.unwrap_or_else(|| "admin".to_string()),
            password_hash: sha256_hex(b"change-me"),
            token_hash: sha256_hex(b"change-me"),
            setup_required: false,
        }
    };
    let circuit_sync_cursor = route_circuit_sync::latest_id(&db)?;
    let circuit_writer = route_failure_events::CircuitWriter::new(db.clone())?;
    let live_events = live_events::LiveEventHub::new(db.clone())?;
    let route_failure_ttl = env_u64("ROUTE_FAILURE_CACHE_SECONDS", MIN_ROUTE_FAILURE_TTL_SECONDS)
        .max(MIN_ROUTE_FAILURE_TTL_SECONDS);
    // Short cooldown for transient throttle/timeout statuses; never longer than the
    // hard-failure TTL, so tuning the latter down also tightens this.
    let route_throttle_ttl = env_u64(
        "ROUTE_THROTTLE_CACHE_SECONDS",
        DEFAULT_ROUTE_THROTTLE_TTL_SECONDS,
    )
    .clamp(1, route_failure_ttl);
    let route_wait_budget = env_u64("ROUTE_WAIT_BUDGET_SECONDS", 30).min(300);
    let mut route_circuits = db.load_route_circuits()?;
    let now = unix_seconds();
    for circuit in route_circuits.values_mut() {
        reconcile_loaded_circuit(circuit, now, route_throttle_ttl);
    }
    let inference_admission = Arc::new(InferenceAdmission::new());
    let state = Arc::new(AppState {
        db: db.clone(),
        live_events,
        providers: RwLock::new(providers),
        deployments: RwLock::new(deployments),
        routing: RwLock::new(routing),
        routing_update: Mutex::new(()),
        tokens: RwLock::new(db.load_tokens()?),
        admin_auth: RwLock::new(admin_creds),
        allow_fresh_install,
        setup_token_hash: allow_fresh_install
            .then(|| env::var("MANTICE_SETUP_TOKEN").ok())
            .flatten()
            .filter(|token| !token.is_empty())
            .map(|token| sha256_hex(token.as_bytes())),
        session_ttl: env_u64("SESSION_TTL_SECONDS", 43_200).max(60),
        allow_anonymous: env_flag("ALLOW_ANONYMOUS", false),
        discovery_ttl: env_u64("MODEL_DISCOVERY_TTL_SECONDS", 300),
        request_read_timeouts: HttpReadTimeouts::from_env(),
        upstream_connect_timeout_ms: env_u64("UPSTREAM_CONNECT_TIMEOUT_MS", 3_000)
            .clamp(250, 60_000),
        upstream_http_limits: UpstreamHttpLimits::new(env_usize(
            "UPSTREAM_MAX_HEADER_BYTES",
            upstream_http::DEFAULT_HEADER_BYTES,
        )),
        route_failure_ttl,
        route_throttle_ttl,
        route_wait_budget,
        route_circuits: Mutex::new(route_circuits),
        video_tasks: video_tasks::VideoTaskMap::new(),
        media_tasks: media_tasks::MediaTaskMap::new(),
        circuit_writer,
        stats: Stats::new(),
        request_sequence: AtomicU64::new(1),
        inference_admission,
        generation: GenerationState::from_env(),
        shutting_down: AtomicBool::new(false),
        build_id: env::var("MANTICE_BUILD_ID")
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string()),
    });
    route_circuit_sync::spawn(state.clone(), circuit_sync_cursor);
    response_jobs::spawn(state.clone())?;
    let batch_worker = batches::spawn(state.clone())?;
    usage_retention::spawn(state.clone());
    load_card_inventory(&db);
    load_provider_model_capabilities(&db)?;
    plugin::active_plugin().on_routing_reload(&state, &state.routing.read().expect("routing lock"));
    if let Err(error) = plugin::active_plugin().on_server_start(&state) {
        plugin::active_plugin().on_server_stop();
        return Err(error);
    }
    spawn_discovery_loop(state.clone());
    spawn_model_intelligence_loop(state.clone());
    oauth_refresh::spawn_oauth_refresh(state.clone());
    let supervision_state = state.clone();
    thread::spawn(move || {
        while !deployment_retirement::begun() {
            if supervision_state.background_enabled() {
                plugin::active_plugin().on_background_tick(&supervision_state);
            }
            thread::sleep(Duration::from_secs(2));
        }
    });
    if !state.generation.serving() {
        state.inference_admission.quiesce();
    }
    let default_workers = thread::available_parallelism()
        .map_or(64, |value| (value.get() as u64).saturating_mul(8).max(64));
    let workers = env_u64("WORKERS", default_workers).clamp(2, 4096) as usize;
    let queue_capacity = env_u64("WORKER_QUEUE_CAPACITY", 256).min(16_384) as usize;
    let pool = ThreadPool::new(workers, queue_capacity, state.clone(), false);
    let control_pool = control_listener.as_ref().map(|_| {
        let control_workers = env_u64("CONTROL_WORKERS", 2).clamp(1, 16) as usize;
        let control_queue = env_u64("CONTROL_QUEUE_CAPACITY", 16).min(256) as usize;
        ThreadPool::new(control_workers, control_queue, state.clone(), true)
    });
    eprintln!(
        "mantice listening on {bind} with {workers} workers, queue {queue_capacity}, socket_activation={socket_activated}"
    );
    let accept_error = loop {
        if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) || deployment_retirement::begun() {
            break None;
        }
        let mut accepted = false;
        if let (Some(listener), Some(pool)) = (&control_listener, &control_pool) {
            match accept_available(listener, pool, 32) {
                Ok(value) => accepted |= value,
                Err(error) => break Some(error),
            }
        }
        if SHUTDOWN_REQUESTED.load(Ordering::Relaxed) {
            break None;
        }
        match accept_available(&listener, &pool, 32) {
            Ok(value) => accepted |= value,
            Err(error) => break Some(error),
        }
        if !accepted {
            thread::sleep(Duration::from_millis(2));
        }
    };
    crate::deployment_retirement::begin();
    state.inference_admission.quiesce();
    state.shutting_down.store(true, Ordering::Release);
    eprintln!("mantice draining active requests");
    let drain = thread::spawn(move || drop(pool));
    while !drain.is_finished() || !batch_worker.is_finished() {
        let _ = reject_available(&listener, 32, ConnectionRejection::Draining);
        if let (Some(listener), Some(pool)) = (&control_listener, &control_pool) {
            let _ = accept_available(listener, pool, 32);
        }
        thread::sleep(Duration::from_millis(25));
    }
    let _ = drain.join();
    let batch_result = batch_worker.join();
    drop(control_pool);
    plugin::active_plugin().on_server_stop();
    batch_result.map_err(|_| "batch worker panicked during drain")?;
    eprintln!("mantice drain complete");
    accept_error.map_or(Ok(()), Err)
}
