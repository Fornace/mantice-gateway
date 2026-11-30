use crate::*;

const PREFIX: &str = "resp_mantice1_";
const MAX_LOCATOR_BYTES: usize = 8192;

/// A provider-owned response reference. Credentials and caller token hashes must
/// never be placed in these fields: locators are authenticated, not encrypted.
#[derive(Clone)]
pub(crate) struct Binding {
    pub job_id: String,
    pub provider_id: String,
    pub deployment_id: String,
    pub upstream_model: String,
    pub upstream_id: String,
    pub transport_fingerprint: String,
    pub created_streaming: bool,
}

/// Deliberately not Debug: the persistent secret must not enter operational logs.
pub(crate) struct LocatorKey(String);

impl LocatorKey {
    pub(crate) fn load(database: &Database) -> Result<Self, String> {
        let connection = database.connect()?;
        let mut statement =
            connection.prepare("SELECT secret FROM response_job_signing_key WHERE id=1")?;
        if statement.step()? != SQLITE_ROW {
            return Err("Responses job signing key is unavailable".to_string());
        }
        let secret = statement.text(0);
        super::validate_key(&secret)?;
        Ok(Self(secret))
    }

    fn digest(&self, domain: &str, value: &str) -> String {
        let message = format!("mantice:responses:{domain}:v1\0{value}");
        crypto::hex_encode(&crypto::hmac_sha256(self.0.as_bytes(), message.as_bytes()))
    }

    fn owner(&self, principal: &ApiPrincipal) -> String {
        let identity = match principal {
            ApiPrincipal::ApiToken(hash) | ApiPrincipal::DeferredToken(hash, _) => {
                format!("token:{hash}")
            }
            ApiPrincipal::Administrator => "administrator".to_string(),
            ApiPrincipal::Anonymous => "anonymous".to_string(),
            ApiPrincipal::Internal => "internal".to_string(),
        };
        self.digest("owner", &identity)
    }

    pub(crate) fn encode(
        &self,
        binding: &Binding,
        principal: &ApiPrincipal,
    ) -> Result<String, String> {
        binding.validate()?;
        let payload = object([
            ("j", Json::string(&binding.job_id)),
            ("p", Json::string(&binding.provider_id)),
            ("d", Json::string(&binding.deployment_id)),
            ("m", Json::string(&binding.upstream_model)),
            ("r", Json::string(&binding.upstream_id)),
            ("t", Json::string(&binding.transport_fingerprint)),
            ("s", Json::Bool(binding.created_streaming)),
            ("o", Json::string(self.owner(principal))),
        ])
        .encode();
        let encoded = crypto::hex_encode(payload.as_bytes());
        let locator = format!("{PREFIX}{encoded}_{}", self.digest("locator", &encoded));
        if locator.len() > MAX_LOCATOR_BYTES {
            return Err("Responses job reference exceeds the gateway limit".to_string());
        }
        Ok(locator)
    }

    /// None intentionally conflates an unknown, malformed, tampered, and
    /// differently owned reference. Callers must not contact a provider on None.
    pub(crate) fn decode(&self, locator: &str, principal: &ApiPrincipal) -> Option<Binding> {
        let value = self.payload(locator)?;
        let owner = value.get("o")?.as_str()?;
        if !matches!(principal, ApiPrincipal::Administrator)
            && !constant_time_eq(owner, &self.owner(principal))
        {
            return None;
        }
        let binding = Binding {
            job_id: value.get("j")?.as_str()?.to_string(),
            provider_id: value.get("p")?.as_str()?.to_string(),
            deployment_id: value.get("d")?.as_str()?.to_string(),
            upstream_model: value.get("m")?.as_str()?.to_string(),
            upstream_id: value.get("r")?.as_str()?.to_string(),
            transport_fingerprint: value.get("t")?.as_str()?.to_string(),
            created_streaming: value.get("s")?.as_bool()?,
        };
        binding.validate().ok()?;
        Some(binding)
    }

    /// Compare authenticated owner commitments without reconstructing a caller
    /// from billing metadata or granting administrators creation ownership.
    pub(super) fn same_owner(&self, left: &str, right: &str) -> bool {
        let pair = self.payload(left).zip(self.payload(right));
        pair.is_some_and(|(left, right)| {
            left.get("o")
                .and_then(Json::as_str)
                .zip(right.get("o").and_then(Json::as_str))
                .is_some_and(|(left, right)| constant_time_eq(left, right))
        })
    }

    fn payload(&self, locator: &str) -> Option<Json> {
        if locator.len() > MAX_LOCATOR_BYTES {
            return None;
        }
        let (encoded, signature) = locator.strip_prefix(PREFIX)?.rsplit_once('_')?;
        if signature.len() != 64 || !constant_time_eq(&self.digest("locator", encoded), signature) {
            return None;
        }
        Json::parse(&decode_hex(encoded)?).ok()
    }

    /// A private proposal authorizes only lookup of its durable submission,
    /// not provider retrieval. This handle discloses no provider/account ID.
    pub(super) fn submission_handle(&self, reference: &super::context::Reference) -> String {
        format!(
            "resp_mantice_job1_{}_{}",
            reference.binding.job_id,
            self.digest("submission", &reference.locator)
        )
    }
}

impl Binding {
    fn validate(&self) -> Result<(), String> {
        if self.job_id.len() != 48 || !self.job_id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid Responses accounting identity".into());
        }
        for (value, limit) in [
            (&self.provider_id, 256),
            (&self.deployment_id, 256),
            (&self.upstream_model, 512),
            (&self.upstream_id, 512),
        ] {
            if value.is_empty() || value.len() > limit || value.chars().any(char::is_control) {
                return Err("invalid Responses job reference field".to_string());
            }
        }
        if self.transport_fingerprint.len() != 64
            || !self
                .transport_fingerprint
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit())
        {
            return Err("invalid Responses job transport fingerprint".to_string());
        }
        Ok(())
    }
}

fn decode_hex(value: &str) -> Option<Vec<u8>> {
    if value.len() % 2 != 0 {
        return None;
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let high = (pair[0] as char).to_digit(16)?;
            let low = (pair[1] as char).to_digit(16)?;
            Some((high * 16 + low) as u8)
        })
        .collect()
}
