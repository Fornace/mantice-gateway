use super::*;

pub(super) enum ReservationError {
    Storage,
    Quota(TokenAdmissionError),
}

impl From<String> for ReservationError {
    fn from(_: String) -> Self {
        Self::Storage
    }
}

impl From<&str> for ReservationError {
    fn from(_: &str) -> Self {
        Self::Storage
    }
}

impl From<ReservationError> for PreparationError {
    fn from(error: ReservationError) -> Self {
        match error {
            ReservationError::Storage => Self::Storage,
            ReservationError::Quota(TokenAdmissionError::Database(_)) => Self::Storage,
            ReservationError::Quota(error) => Self::Quota(error),
        }
    }
}

/// Shared only by clones of one authenticated HTTP request, never by session.
/// Hold across the reservation transaction so even concurrent clones admit once.
pub(super) struct Request<'a> {
    admitted: Option<std::sync::MutexGuard<'a, bool>>,
    hash: &'a str,
    quota: Option<TokenQuota>,
}

impl<'a> Request<'a> {
    pub(super) fn new(principal: &'a ApiPrincipal) -> Result<Self, PreparationError> {
        let admitted = match principal {
            ApiPrincipal::DeferredToken(_, admitted) => {
                Some(admitted.lock().map_err(|_| PreparationError::Storage)?)
            }
            _ => None,
        };
        Ok(Self {
            admitted,
            hash: principal.token_hash().unwrap_or(""),
            quota: None,
        })
    }

    pub(super) fn admit(
        &mut self,
        connection: &DbConnection,
        model: &str,
    ) -> Result<(), ReservationError> {
        if self.admitted.as_deref() == Some(&false) {
            self.quota = Some(
                crate::token_admission::admit_in_transaction(
                    connection,
                    self.hash,
                    unix_seconds(),
                    model,
                )
                .map_err(ReservationError::Quota)?,
            );
        }
        Ok(())
    }

    /// Called only after the ownership AND quota transaction committed.
    pub(super) fn committed(mut self, state: &AppState) {
        if let Some(quota) = self.quota {
            state
                .tokens
                .write()
                .expect("tokens lock")
                .insert(self.hash.into(), quota);
            if let Some(admitted) = self.admitted.as_mut() {
                **admitted = true;
            }
        }
    }
}
