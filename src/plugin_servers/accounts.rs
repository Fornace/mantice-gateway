use super::*;

pub(crate) fn valid_plugin_id(id: &str) -> bool {
    repo::valid_id(id)
}

pub(crate) fn external_account(config: &ProviderConfig) -> bool {
    config.plugin_id.is_some() || config.protocol == "plugin"
}

pub(crate) fn check_account_identity(
    existing: &ProviderConfig,
    proposed: &ProviderConfig,
) -> Result<(), String> {
    if existing.plugin_id != proposed.plugin_id
        || ((external_account(existing) || external_account(proposed))
            && (existing.kind != proposed.kind || existing.protocol != proposed.protocol))
    {
        return Err(
            "plugin provider ownership, kind and protocol are immutable; create a new account"
                .into(),
        );
    }
    Ok(())
}

pub(super) fn quarantine<'a>(
    registry: &'a mut RoutingRegistry,
    row: &store::Installed,
) -> Vec<&'a ProviderConfig> {
    let mut quarantined = Vec::new();
    for provider in &mut registry.providers {
        if provider.plugin_id.as_deref() == Some(&row.id)
            || (provider.plugin_id.is_none()
                && items(&row.manifest, "providerTypes")
                    .iter()
                    .any(|kind| text(kind, "id") == provider.kind))
        {
            // Legacy accounts have no provable owner. Keep them quarantined,
            // without assigning their credentials to the currently installed ID.
            if provider.plugin_id.is_none() {
                provider.protocol = "plugin".into();
            }
            provider.enabled = false;
            provider.credential = Json::Null;
            quarantined.push(&*provider);
        }
    }
    quarantined
}

impl ExternalPluginRuntime {
    pub(super) fn declared_owner(&self, config: &ProviderConfig) -> Option<Owner> {
        self.kinds
            .read()
            .expect("plugin kinds lock")
            .get(&config.kind)
            .cloned()
    }

    pub(super) fn owns(&self, config: &ProviderConfig) -> Option<Owner> {
        self.declared_owner(config)
            .filter(|owner| config.plugin_id.as_deref() == Some(owner.id.as_str()))
    }

    pub(super) fn handles_account(&self, config: &ProviderConfig) -> bool {
        external_account(config) || self.declared_owner(config).is_some()
    }

    pub(super) fn require_owner(&self, config: &ProviderConfig) -> Result<Owner, String> {
        self.owns(config)
            .ok_or_else(|| "no plugin server owns this provider account".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin::ManticePlugin;

    #[test]
    fn replacement_plugin_cannot_inherit_an_account_of_the_same_kind() {
        let runtime = ExternalPluginRuntime::new();
        let manifest = Json::parse(br#"{"providerTypes":[{"id":"custom"}]}"#).unwrap();
        let original = store::Installed {
            id: "original".into(),
            manifest: manifest.clone(),
            ..Default::default()
        };
        let replacement = store::Installed {
            id: "replacement".into(),
            manifest,
            ..Default::default()
        };
        let account = provider_from_json(&Json::parse(br#"{"id":"account","kind":"custom","protocol":"openai","base_url":"plugin://custom","plugin_id":"original","credential":{"opaque":"secret"}}"#).unwrap()).unwrap();
        let account = provider_from_json(&provider_to_json(&account)).unwrap();
        runtime.publish(std::slice::from_ref(&original));
        assert!(runtime.owns(&account).is_some());
        runtime.publish(&[replacement]);
        assert!(runtime.require_owner(&account).is_err());
        assert_eq!(runtime.redact_credential(&account), Some(Json::Null));
        assert!(
            runtime
                .discover_models(&account, UpstreamHttpLimits::default())
                .unwrap()
                .is_err()
        );
        let mut reassigned = account.clone();
        reassigned.plugin_id = Some("replacement".into());
        assert!(check_account_identity(&account, &reassigned).is_err());
        let mut legacy = account.clone();
        legacy.id = "legacy".into();
        legacy.plugin_id = None;
        assert!(runtime.owns(&legacy).is_none());
        let mut registry = RoutingRegistry {
            providers: vec![account, legacy, reassigned],
            ..Default::default()
        };
        assert_eq!(quarantine(&mut registry, &original).len(), 2);
        assert!(
            registry.providers[..2]
                .iter()
                .all(|provider| !provider.enabled && provider.credential == Json::Null)
        );
        assert_eq!(registry.providers[0].plugin_id.as_deref(), Some("original"));
        assert!(registry.providers[2].enabled);
    }
}
