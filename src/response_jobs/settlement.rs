use super::*;

pub(super) struct Settled {
    pub usage: UsageEvent,
    pub route_group: String,
    pub balance: Option<charges::Balance>,
}

pub(super) fn explicit_usage(resource: &Json) -> Option<NormalizedUsage> {
    let usage = resource.get("usage")?;
    let input_tokens = usage.get("input_tokens")?.as_u64()?;
    let output_tokens = usage.get("output_tokens")?.as_u64()?;
    let total = input_tokens.checked_add(output_tokens)?;
    if total > i64::MAX as u64 {
        return None;
    }
    if let Some(reported) = usage.get("total_tokens") {
        if reported.as_u64()? != total {
            return None;
        }
    }
    let cached_input_tokens = usage
        .get("input_tokens_details")
        .and_then(|details| details.get("cached_tokens"))
        .and_then(Json::as_u64)
        .unwrap_or(0)
        .min(input_tokens);
    Some(NormalizedUsage {
        input_tokens,
        cached_input_tokens,
        output_tokens,
    })
}

/// Called only while the ledger's IMMEDIATE transaction is held. The usage
/// event, original token/group charge and settled marker commit together.
pub(super) fn charge(
    connection: &DbConnection,
    metadata: &Json,
    terminal: &str,
    created_at: u64,
    usage: NormalizedUsage,
) -> Result<Settled, String> {
    let text = |key| {
        metadata
            .get(key)
            .and_then(Json::as_str)
            .ok_or("invalid accounting metadata")
    };
    let price = |key| {
        metadata
            .get(key)
            .and_then(Json::as_f64)
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or("invalid accounting price")
    };
    // `cached_input_price` is absent from metadata written before the field
    // existed; those rows were created under the two-price contract, so a
    // missing cached price keeps their original zero-cached-cost semantics.
    let cached_input_price = metadata
        .get("cached_input_price")
        .and_then(Json::as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0);
    let cost = usage_cost(
        usage,
        price("input_price")?,
        cached_input_price,
        price("output_price")?,
    );
    if !cost.is_finite() || cost < 0.0 {
        return Err("Responses usage price overflow".into());
    }
    let token_hash = text("token_hash")?;
    let event = UsageEvent {
        token_hash: (!token_hash.is_empty()).then(|| token_hash.to_string()),
        provider_id: text("provider_id")?.to_string(),
        deployment_id: text("deployment_id")?.to_string(),
        model: text("model")?.to_string(),
        status: match terminal {
            "completed" => 200,
            "cancelled" => 499,
            _ => 502,
        },
        latency_ms: unix_seconds()
            .saturating_sub(created_at)
            .saturating_mul(1000),
        input_tokens: usage.input_tokens,
        cached_input_tokens: usage.cached_input_tokens,
        output_tokens: usage.output_tokens,
        cost_usd: cost,
        metadata: UsageMetadata::default(),
    };
    let mut insert = connection.prepare(
        "INSERT INTO usage_events(at,token_hash,provider_id,deployment_id,model,status,latency_ms,input_tokens,cached_input_tokens,output_tokens,cost_usd) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
    )?;
    insert.bind_i64(1, unix_seconds() as i64)?;
    insert.bind_text(2, token_hash)?;
    insert.bind_text(3, &event.provider_id)?;
    insert.bind_text(4, &event.deployment_id)?;
    insert.bind_text(5, &event.model)?;
    insert.bind_i64(6, event.status as i64)?;
    insert.bind_i64(7, event.latency_ms.min(i64::MAX as u64) as i64)?;
    insert.bind_i64(8, usage.input_tokens as i64)?;
    insert.bind_i64(9, usage.cached_input_tokens as i64)?;
    insert.bind_i64(10, usage.output_tokens as i64)?;
    insert.bind_f64(11, cost)?;
    insert.done()?;
    drop(insert);
    charges::changed_one(connection)?;
    let balance = charges::apply(
        connection,
        token_hash,
        text("billing_group")?,
        usage.input_tokens + usage.output_tokens,
        cost,
    )?;
    Ok(Settled {
        usage: event,
        route_group: text("route_group")?.to_string(),
        balance,
    })
}
