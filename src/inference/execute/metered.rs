//! Attempt reporting only. This module never chooses retry or terminal delivery.
use super::*;

/// A zero-priced gateway route has a known gateway charge even on failure;
/// priced streams need both usage and successful completion.
fn known_charge(zero_price: bool, reported: bool, streaming: bool, success: bool) -> bool {
    zero_price || (reported && (!streaming || success))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_usage_never_establishes_a_known_stream_charge() {
        assert!(!known_charge(false, true, true, false));
        assert!(known_charge(false, true, true, true));
        assert!(!known_charge(false, false, true, true));
        assert!(known_charge(false, true, false, false));
        assert!(known_charge(true, true, true, false));
    }

    fn reported() -> Reports {
        Reports {
            items: vec![object([
                ("protocol", Json::string(metering::PROTOCOL)),
                ("charge_status", Json::string("known")),
                ("cost_usd", Json::number(0.0)),
            ])],
            ..Default::default()
        }
    }

    fn anthropic_message_response() -> HttpResponse {
        HttpResponse {
            status: 200,
            content_type: "application/json".into(),
            headers: Vec::new(),
            body: br#"{"id":"msg_1","type":"message","content":[]}"#.to_vec(),
        }
    }

    #[test]
    fn native_anthropic_final_body_stays_verbatim() {
        let mut native = anthropic_message_response();
        reported().attach(&mut native, "req_native", false);
        let body = Json::parse(&native.body).unwrap();
        assert!(
            body.get("mantice").is_none(),
            "native anthropic body must carry no mantice field"
        );
        assert_eq!(body.get("type").and_then(Json::as_str), Some("message"));
        assert!(
            native
                .headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("X-Mantice-Metering"))
        );
    }

    #[test]
    fn converted_final_body_keeps_the_report_field() {
        let mut converted = anthropic_message_response();
        reported().attach(&mut converted, "req_converted", true);
        assert!(
            Json::parse(&converted.body)
                .unwrap()
                .get("mantice")
                .is_some()
        );
    }
}

#[derive(Default)]
pub(super) struct Reports {
    items: Vec<Json>,
    measured: f64,
    pub(super) image_price: Option<Option<f64>>,
}

impl Reports {
    pub(super) fn observe(
        &mut self,
        body: Option<&Json>,
        s: &settlement::Settlement<'_>,
        outcome: &inference_stream::Outcome,
        principal: &ApiPrincipal,
        requested_model: &str,
    ) {
        let (status, content_type, raw) = match &outcome.response {
            Ok(response) => (
                response.status,
                response.content_type.as_str(),
                response.body.clone(),
            ),
            Err(error) => (502, "text/plain", format!("{error:?}").into_bytes()),
        };
        let upstream_status = outcome
            .response
            .as_ref()
            .ok()
            .and_then(|response| response.wire.as_ref())
            .map(|wire| wire.status);
        let mut reported = false;
        crate::usage::visit_responses(&raw, content_type, |value| {
            reported |= usage_from_json(value).is_some();
        });
        let success = (200..300).contains(&status) && outcome.upstream_failed.is_none();
        if outcome.streaming && !success {
            reported = false;
        }
        // A streamed attempt's response body is empty: usage frames were
        // relayed to the client, not buffered. Retained frames are the
        // upstream's own accounting and take precedence over estimation,
        // but only for an attempt that fully succeeded. Frames retained from
        // a failed or interrupted stream stay recorded as observations while
        // the charge stays unknown; a partial stream never becomes a
        // known-complete bill.
        if success {
            crate::usage::visit_responses(&outcome.usage_frames, "text/event-stream", |value| {
                reported |= usage_from_json(value).is_some();
            });
        }
        let request_input_estimate = body
            .map(|value| estimate_tokens(value.encode().as_bytes()))
            .unwrap_or(0);
        // A rejected request and its error text are not consumed tokens.
        // Keep the request-size estimate separately from upstream usage.
        let usage = if !success && !reported {
            NormalizedUsage::default()
        } else if outcome.usage_frames.is_empty() {
            normalized_usage(&raw, content_type, request_input_estimate)
        } else {
            normalized_usage(&outcome.usage_frames, "text/event-stream", 0)
        };
        // Informational only: the three-rate cost model has no cache-write
        // price, but the reported write size explains cache economics.
        let cache_write = cache_write_tokens(&raw, content_type).max(cache_write_tokens(
            &outcome.usage_frames,
            "text/event-stream",
        ));
        let (prices, _) = batches::context::sync_prices(&s.candidate.deployment.config);
        let zero_price = prices.input == 0.0 && prices.cached_input == 0.0 && prices.output == 0.0;
        // A priced ambiguous failure establishes no charge. Zero-price gateway
        // routes have a known gateway charge, distinct from a provider invoice.
        // Terminal streaming usage is authoritative only on complete success.
        let minimax_video = s.shape == ClientShape::VideoGeneration
            && s.candidate
                .provider
                .config
                .read()
                .expect("provider config lock")
                .kind
                == "minimax";
        let known = self.image_price.map_or_else(
            || !minimax_video && known_charge(zero_price, reported, outcome.streaming, success),
            |price| success && price.is_some(),
        );
        let estimated = self.image_price.is_none() && !minimax_video && success && !known;
        let billed = usage_cost(usage, prices.input, prices.cached_input, prices.output);
        let cost = self.image_price.flatten().unwrap_or(billed);
        let charge_status = if known {
            "known"
        } else if estimated {
            "estimated"
        } else {
            "unknown"
        };
        let mut record = object([
            ("protocol", Json::string(metering::PROTOCOL)),
            ("request_id", Json::string(s.trace.request_id())),
            ("group", Json::string(&s.candidate.group)),
            (
                "deployment_id",
                Json::string(&s.candidate.deployment.config.id),
            ),
            (
                "provider_id",
                Json::string(&s.candidate.deployment.config.provider_id),
            ),
            ("input_tokens", Json::number(usage.input_tokens)),
            (
                "request_input_estimate",
                Json::number(request_input_estimate),
            ),
            (
                "cached_input_tokens",
                Json::number(usage.cached_input_tokens),
            ),
            ("cache_write_input_tokens", Json::number(cache_write)),
            ("output_tokens", Json::number(usage.output_tokens)),
            ("settled", Json::Bool(known)),
            (
                "cost_usd",
                if known || estimated {
                    Json::number(cost)
                } else {
                    Json::Null
                },
            ),
            ("attempt", Json::number(s.attempt)),
            ("record_kind", Json::string("attempt")),
            ("upstream_model", Json::string(s.model)),
            ("http_status", Json::number(status)),
            (
                "upstream_http_status",
                upstream_status.map(Json::number).unwrap_or(Json::Null),
            ),
            (
                "status_scope",
                Json::string(if outcome.response.is_ok() {
                    "upstream_http"
                } else {
                    "gateway_transport_failure"
                }),
            ),
            (
                "raw_kind",
                Json::string(if outcome.response.is_ok() {
                    "http_response_body"
                } else {
                    "transport_error_text"
                }),
            ),
            ("charge_status", Json::string(charge_status)),
            (
                "charge_usd",
                if known || estimated {
                    Json::number(cost)
                } else {
                    Json::Null
                },
            ),
            (
                "usage_basis",
                Json::string(if reported {
                    "upstream"
                } else if success {
                    "estimated"
                } else {
                    "unknown"
                }),
            ),
            ("response_sha256", Json::string(sha256_hex(&raw))),
            ("response_body_base64", Json::string(base64_encode(&raw))),
            (
                "upstream_usage_frames_base64",
                Json::string(base64_encode(&outcome.usage_frames)),
            ),
        ]);
        if let Err(upstream_http::Error::Transport {
            evidence: Some(evidence),
            ..
        }) = &outcome.response
            && let Json::Object(fields) = &mut record
        {
            fields.insert("failed_transfer".into(), evidence.report());
        }
        let mut metadata = UsageMetadata::for_response(
            Json::Null,
            &raw,
            content_type,
            &s.candidate.deployment.config,
        );
        if success && outcome.signature_error.is_none() {
            if let Json::Object(fields) = &mut record {
                fields.remove("response_body_base64");
            }
        }
        metadata.accounting = record.clone();
        let event = UsageEvent {
            token_hash: principal.token_hash().map(str::to_owned),
            provider_id: s.candidate.deployment.config.provider_id.clone(),
            deployment_id: s.candidate.deployment.config.id.clone(),
            model: requested_model.into(),
            status,
            latency_ms: s.latency / 1000,
            input_tokens: usage.input_tokens,
            cached_input_tokens: usage.cached_input_tokens,
            output_tokens: usage.output_tokens,
            cost_usd: if known { cost } else { 0.0 },
            metadata,
        };
        let persisted = if known && success {
            record_success(
                s.state,
                &event.provider_id,
                &event.deployment_id,
                &s.candidate.group,
                requested_model,
                event.token_hash,
                status,
                Duration::from_micros(s.latency),
                usage.input_tokens,
                usage.cached_input_tokens,
                usage.output_tokens,
                cost,
                event.metadata,
            )
        } else if known {
            record_failed_charge(s.state, event)
        } else {
            if success {
                s.state.stats.successes.fetch_add(1, Ordering::Relaxed);
            } else {
                s.state.stats.failures.fetch_add(1, Ordering::Relaxed);
            }
            match s.state.db.record_usage(&event) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("attempt usage reporting failed: {error}");
                    false
                }
            }
        };
        if let Json::Object(fields) = &mut record {
            fields.remove("response_body_base64"); // Full bytes stay in the ledger, not HTTP headers.
            fields.remove("upstream_usage_frames_base64");
            fields.remove("failed_transfer"); // Private original bytes remain only in the ledger.
            fields.insert("persisted".into(), Json::Bool(persisted));
            if known && !persisted {
                fields.insert("charge_status".into(), Json::string("estimated"));
                fields.insert("settled".into(), Json::Bool(false));
            }
        }
        if known && persisted {
            self.measured += cost;
        }
        self.items.push(record);
    }

    /// Attach the final attempt report. `include_body` is false for native
    /// Anthropic final responses: their body is the client's own protocol
    /// and must stay verbatim, so the receipt rides headers only.
    pub(super) fn attach(&self, response: &mut HttpResponse, request_id: &str, include_body: bool) {
        if self.items.is_empty() {
            return;
        }
        let mut fields = match self.items.last().cloned() {
            Some(Json::Object(fields)) => fields,
            _ => unreachable!("nonempty attempt reports"),
        };
        fields.insert("request_id".into(), Json::string(request_id));
        let measured = round_usd(self.measured);
        let all_known = self
            .items
            .iter()
            .all(|item| item.get("charge_status").and_then(Json::as_str) == Some("known"));
        let any_unknown = self
            .items
            .iter()
            .any(|item| item.get("charge_status").and_then(Json::as_str) == Some("unknown"));
        let reported = self
            .items
            .iter()
            .filter_map(|item| item.get("cost_usd").and_then(Json::as_f64))
            .sum::<f64>();
        fields.insert("measured_cost_usd".into(), Json::number(measured));
        fields.insert(
            "charge_status".into(),
            Json::string(if all_known {
                "known"
            } else if any_unknown {
                "unknown"
            } else {
                "estimated"
            }),
        );
        fields.insert(
            "cost_usd".into(),
            if any_unknown {
                Json::Null
            } else {
                Json::number(round_usd(reported))
            },
        );
        fields.insert(
            "charge_usd".into(),
            if any_unknown {
                Json::Null
            } else {
                Json::number(round_usd(reported))
            },
        );
        fields.insert("attempt_reports".into(), Json::Array(self.items.clone()));
        fields.insert("settled".into(), Json::Bool(all_known));
        metering::attach(response, Json::Object(fields), include_body);
    }
}
