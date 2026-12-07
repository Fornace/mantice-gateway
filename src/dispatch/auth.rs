use crate::*;

/// Identity after authentication/admission, never inferred from an absent token.
/// Browser sessions have administrator privileges under the existing policy.
#[derive(Clone)]
pub(crate) enum ApiPrincipal {
    ApiToken(String),
    /// Authenticated background creation; quota is admitted with ownership storage.
    DeferredToken(String, Arc<Mutex<bool>>),
    Administrator,
    Anonymous,
    Internal,
}

impl ApiPrincipal {
    pub(crate) fn token_hash(&self) -> Option<&str> {
        match self {
            Self::ApiToken(hash) | Self::DeferredToken(hash, _) => Some(hash),
            _ => None,
        }
    }

    pub(crate) fn can_poll_task_owned_by(&self, owner: &Self) -> bool {
        if let (Some(caller), Some(owner)) = (self.token_hash(), owner.token_hash()) {
            return constant_time_eq(caller, owner);
        }
        matches!(
            (self, owner),
            (Self::Administrator, _)
                | (Self::Anonymous, Self::Anonymous)
                | (Self::Internal, Self::Internal)
        )
    }
}

pub(crate) fn is_admin(state: &AppState, request: &HttpRequest) -> bool {
    let auth = state.admin_auth.read().expect("admin auth lock");
    if auth.setup_required {
        return false;
    }
    let token_ok = api_token(request)
        .map(|token| constant_time_eq(&sha256_hex(token.as_bytes()), &auth.token_hash))
        .unwrap_or(false);
    drop(auth);
    token_ok || session_username(state, request).is_some()
}

pub(crate) fn authenticate_api_principal(
    state: &AppState,
    request: &HttpRequest,
) -> Result<ApiPrincipal, HttpResponse> {
    if session_username(state, request).is_some() {
        return Ok(ApiPrincipal::Administrator);
    }
    let Some(token) = api_token(request) else {
        return if state.allow_anonymous {
            Ok(ApiPrincipal::Anonymous)
        } else {
            Err(HttpResponse::error(401, "missing API token"))
        };
    };
    {
        let auth = state.admin_auth.read().expect("admin auth lock");
        if !auth.setup_required && constant_time_eq(&sha256_hex(token.as_bytes()), &auth.token_hash)
        {
            return Ok(ApiPrincipal::Administrator);
        }
    }
    let token_hash = sha256_hex(token.as_bytes());
    let Some(matched_hash) = matched_token_hash(state, &token_hash) else {
        return Err(HttpResponse::error(401, "invalid API token"));
    };
    let deferred = request.method == "POST"
        && canonical_api_path(request.path.split('?').next().unwrap_or(&request.path))
            == "/v1/responses"
        && Json::parse(&request.body)
            .ok()
            .is_some_and(|body| body.get("background").and_then(Json::as_bool) == Some(true));
    let batch_resource =
        batches::is_resource(request.path.split('?').next().unwrap_or(&request.path));
    if batch_resource {
        return match state.db.upload_token_active(&matched_hash, unix_seconds()) {
            Ok(true) => Ok(ApiPrincipal::ApiToken(matched_hash)),
            Ok(false) => Err(HttpResponse::error(401, "API token disabled or expired")),
            Err(error) => Err(HttpResponse::error(
                500,
                format!("batch authentication persistence failed: {error}"),
            )),
        };
    }
    let admission = if deferred {
        state.db.inspect_token(&matched_hash, unix_seconds())
    } else {
        state.quota_writer.admit(&matched_hash, unix_seconds())
    };
    match admission {
        Ok(quota) => {
            state
                .tokens
                .write()
                .expect("tokens lock")
                .insert(matched_hash.clone(), quota);
            Ok(if deferred {
                ApiPrincipal::DeferredToken(matched_hash, Arc::new(Mutex::new(false)))
            } else {
                ApiPrincipal::ApiToken(matched_hash)
            })
        }
        Err(error) => Err(token_admission_error(error)),
    }
}

pub(crate) fn token_admission_error(error: TokenAdmissionError) -> HttpResponse {
    match error {
        TokenAdmissionError::Missing => HttpResponse::error(401, "invalid API token"),
        TokenAdmissionError::Disabled => HttpResponse::error(401, "API token disabled or expired"),
        TokenAdmissionError::Budget => HttpResponse::error(429, "monetary budget exceeded"),
        TokenAdmissionError::RequestLimit => HttpResponse::error(429, "request quota exceeded"),
        TokenAdmissionError::TokenLimit => HttpResponse::error(429, "token quota exceeded"),
        TokenAdmissionError::Model => HttpResponse::error(403, "model is not allowed"),
        TokenAdmissionError::GroupBudget(group) => {
            HttpResponse::error(429, format!("group {group} monetary budget exceeded"))
        }
        TokenAdmissionError::GroupRequestLimit(group) => {
            HttpResponse::error(429, format!("group {group} request limit exceeded"))
        }
        TokenAdmissionError::Database(error) => {
            HttpResponse::error(500, format!("quota persistence failed: {error}"))
        }
    }
}

pub(crate) fn matched_token_hash(state: &AppState, presented: &str) -> Option<String> {
    let find = |tokens: &HashMap<String, TokenQuota>| {
        tokens.keys().fold(None, |matched, known| {
            if constant_time_eq(presented, known) {
                Some(known.clone())
            } else {
                matched
            }
        })
    };
    if let Some(hash) = find(&state.tokens.read().expect("tokens lock")) {
        return Some(hash);
    }
    let refreshed = state.db.load_tokens().ok()?;
    let matched = find(&refreshed);
    *state.tokens.write().expect("tokens lock") = refreshed;
    matched
}
pub(crate) fn bearer_token(request: &HttpRequest) -> Option<&str> {
    request.headers.get("authorization").and_then(|value| {
        let (scheme, token) = value.split_once(' ')?;
        scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
    })
}

pub(crate) fn api_token(request: &HttpRequest) -> Option<&str> {
    bearer_token(request).or_else(|| {
        request
            .headers
            .get("x-api-key")
            .map(String::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
    })
}
