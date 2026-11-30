use super::*;

/// Owns a reservation through request exit. Only a definitively unused slot may
/// be deleted; an interrupted submit remains durable and is never auto-replayed.
pub(crate) struct Submission<'a> {
    database: &'a Database,
    id: Option<&'a str>,
    kind: &'static str,
}

impl<'a> Submission<'a> {
    pub(crate) fn new(database: &'a Database, id: Option<&'a str>, shape: ClientShape) -> Self {
        Self {
            database,
            id,
            kind: if shape == ClientShape::VideoGeneration {
                "video"
            } else {
                "media"
            },
        }
    }

    pub(crate) fn begin(&self, provider_id: &str) -> Result<(), HttpResponse> {
        let Some(id) = self.id else {
            return Ok(());
        };
        self.transition(id, "reserved", "submitting", Some(provider_id))
            .map_err(|_| {
                HttpResponse::error(
                    503,
                    "task persistence unavailable; no new task was submitted",
                )
            })
    }

    pub(crate) fn observe(
        &self,
        response: &Result<CurlResponse, upstream_http::Error>,
    ) -> Result<(), HttpResponse> {
        let Some(id) = self.id else {
            return Ok(());
        };
        if response
            .as_ref()
            .is_ok_and(|response| (200..300).contains(&response.status))
        {
            return Ok(()); // Registration must commit the provider reference next.
        }
        if definitely_rejected(response) {
            return self
                .transition(id, "submitting", "reserved", Some(""))
                .map_err(|_| {
                    HttpResponse::error(
                        503,
                        "task persistence unavailable; provider did not accept this task",
                    )
                });
        }
        // Even if this write fails, the committed submitting row survives and
        // denotes uncertainty. Never erase it or send a retryable submit error.
        let _ = self.transition(id, "submitting", "unknown", None);
        Err(reference_unavailable(id, self.kind))
    }

    fn transition(
        &self,
        id: &str,
        from: &str,
        to: &str,
        provider: Option<&str>,
    ) -> Result<(), String> {
        let connection = self.database.connect()?;
        connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE;")?;
        let result = (|| {
            let mut update = connection.prepare("UPDATE async_task_journal SET phase=?,provider_id=COALESCE(?,provider_id) WHERE id=? AND kind=? AND phase=?")?;
            update.bind_text(1, to)?;
            if let Some(provider) = provider {
                update.bind_text(2, provider)?;
            }
            update.bind_text(3, id)?;
            update.bind_text(4, self.kind)?;
            update.bind_text(5, from)?;
            update.done()?;
            drop(update);
            let mut changes = connection.prepare("SELECT changes()")?;
            if changes.step()? != SQLITE_ROW || changes.integer(0) != 1 {
                return Err("task submission phase unavailable".to_string());
            }
            drop(changes);
            connection.exec("COMMIT;")
        })();
        if result.is_err() {
            let _ = connection.exec("ROLLBACK;");
        }
        result
    }
}

fn definitely_rejected(response: &Result<CurlResponse, upstream_http::Error>) -> bool {
    match response {
        Ok(response) => matches!(
            response.status,
            400 | 401 | 402 | 403 | 404 | 405 | 413 | 415 | 422 | 429
        ),
        Err(upstream_http::Error::InvalidRequest(_)) => true,
        Err(upstream_http::Error::Transport {
            code: 5..=7,
            phase: upstream_http::TransportPhase::Connect,
            ..
        }) => true,
        _ => false,
    }
}

impl Drop for Submission<'_> {
    fn drop(&mut self) {
        let Some(id) = self.id else {
            return;
        };
        let Ok(connection) = self.database.connect() else {
            return;
        };
        let result = (|| -> Result<(), String> {
            connection.exec("PRAGMA synchronous=FULL; BEGIN IMMEDIATE;")?;
            let mut delete = connection.prepare(
                "DELETE FROM async_task_journal WHERE id=? AND kind=? AND phase='reserved'",
            )?;
            delete.bind_text(1, id)?;
            delete.bind_text(2, self.kind)?;
            delete.done()?;
            drop(delete);
            let mut update = connection.prepare("UPDATE async_task_journal SET phase='unknown' WHERE id=? AND kind=? AND phase='submitting'")?;
            update.bind_text(1, id)?;
            update.bind_text(2, self.kind)?;
            update.done()?;
            drop(update);
            connection.exec("COMMIT;")
        })();
        if result.is_err() {
            let _ = connection.exec("ROLLBACK;");
        }
    }
}
