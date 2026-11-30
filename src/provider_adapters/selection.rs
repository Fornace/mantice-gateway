use super::*;

pub(crate) fn for_config(config: &ProviderConfig, model: &str) -> Arc<CompiledAdapter> {
    if let Some(adapter) = plugin::active_plugin().provider_adapter(config, model) {
        return adapter;
    }
    let value = config.adapters.get(model).or_else(|| {
        let basename = model_basename(model);
        config
            .adapters
            .iter()
            .find_map(|(key, value)| (model_basename(key) == basename).then_some(value))
    });
    compile(value).unwrap_or_else(|_| implicit())
}

pub(crate) fn compile_models(
    adapters: &BTreeMap<String, Json>,
) -> Result<BTreeMap<String, Arc<CompiledAdapter>>, String> {
    adapters
        .iter()
        .map(|(model, adapter)| {
            compile(Some(adapter))
                .map(|compiled| (model.clone(), compiled))
                .map_err(|error| format!("adapter {model}: {error}"))
        })
        .collect()
}

pub(crate) fn for_model(provider: &Provider, model: &str) -> Arc<CompiledAdapter> {
    provider
        .compiled_adapters
        .get(model)
        .cloned()
        .or_else(|| {
            let basename = model_basename(model);
            provider
                .compiled_adapters
                .iter()
                .find_map(|(key, value)| (model_basename(key) == basename).then(|| value.clone()))
        })
        .unwrap_or_else(implicit)
}
