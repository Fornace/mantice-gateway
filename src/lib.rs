//! Mantice: a dependency-free, OpenAI- and Anthropic-compatible LLM gateway.
//!
//! The crate root re-exports each module's items, so any module can reach the
//! shared vocabulary (`Json`, `AppState`, `HttpResponse`, ...) with `use crate::*`.
//! Add new code to the module that owns the responsibility; do not use `include!`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::ffi::{CStr, CString, c_char, c_int, c_long, c_void};
use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
#[cfg(unix)]
use std::os::fd::FromRawFd;
use std::process;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, mpsc};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ---- Shared primitives: no knowledge of gateway domain concepts.
pub mod crypto;
pub mod http;
pub mod json;
mod malloc_policy;
pub mod multipart;
mod sqlite;
pub mod sse;
pub mod timeout_policy;
pub mod util;
pub use crypto::*;
pub use http::*;
pub use json::*;
pub use multipart::base64_encode;
pub(crate) use multipart::*;

pub use util::*;

// ---- Domain vocabulary and persistence.
pub mod db;
pub mod types;
pub use db::Database;
pub(crate) use db::usage_stats::*;
pub use types::*;

// ---- Edge: process lifecycle, connection handling, and the browser console.
mod console;
mod dispatch;
mod server;
pub(crate) use console::*;
pub(crate) use dispatch::*;
pub(crate) use server::*;
pub mod plugin;
mod plugin_servers;

mod http_workers;
pub mod live_events;
pub mod secure_random;
mod ui_assets;
use http_workers::ThreadPool;

// ---- Routing: candidate selection, registry lifecycle, circuit health.
mod batches;
mod capability_limits;
mod context_diet;
pub mod error_contract;
mod reasoning_routing;
pub mod response_content;
mod response_jobs;
pub mod responses_incomplete;
mod route_circuit_sync;
mod route_failure_events;
mod routing;
mod session_recovery;
mod session_scope;
pub mod sticky_routing;
pub(crate) use capability_limits::*;
pub(crate) use error_contract::*;
pub(crate) use reasoning_routing::*;
pub(crate) use routing::*;
pub(crate) use sticky_routing::*;

// ---- Upstream I/O: request preparation, response normalisation, transports.
pub mod adapter_warnings;
pub mod anthropic_openai;
mod cartesia;
mod gemini_images;
pub mod gemini_signatures;
pub mod gemini_terminal;
mod legacy_completions;
mod media_tasks;
mod normalize;
mod prepare;
mod provider_adapter_admin;
pub mod provider_adapters;
mod provider_config_json;
pub mod provider_probe_admin;
mod reasoning_stream;
pub mod responses_chat_stream;
mod systemone;
mod task_journal;
pub mod upstream_event_error;
pub mod upstream_http;
mod video_tasks;
pub(crate) use legacy_completions::*;
pub(crate) use media_tasks::*;
pub(crate) use normalize::*;
pub(crate) use prepare::*;
pub use upstream_http::{
    Limits as UpstreamHttpLimits, Response as CurlResponse, request as curl_request,
};

mod credential_lineage;
pub mod oauth_refresh;

// ---- Inference pipeline.
mod generation;
mod inference;
mod inference_admission;
mod inference_connection;
mod inference_entry;
mod inference_normalize;
mod inference_stream;
use generation::GenerationState;
use inference_admission::InferenceAdmission;

// ---- Model intelligence: capability cards and the classification pass.
mod modality;
mod modality_bridge;
mod model_card_helpers;
mod model_card_limits;
mod model_card_profiles;
mod model_cards;
mod model_intelligence;
mod model_intelligence_adopt;
mod model_intelligence_db;
mod model_intelligence_judge;
mod provider_model_capabilities;
pub(crate) use modality::*;
pub(crate) use model_intelligence_adopt::*;
pub(crate) use provider_model_capabilities::*;

pub(crate) use model_card_helpers::*;
pub(crate) use model_card_limits::*;
pub(crate) use model_card_profiles::*;
pub(crate) use model_cards::*;
pub(crate) use model_intelligence::*;
pub(crate) use model_intelligence_db::*;
pub(crate) use model_intelligence_judge::*;

// ---- Admin and control plane.
pub mod admin;
mod admin_benchmarks;
mod admin_circuits;
mod admin_groups;
mod admin_inject;
mod admin_sessions;
mod admin_tokens;
mod admin_users;
mod deploy_quiesce;
pub mod deployment_retirement;
mod favilla_connect;
mod pending_injects;
pub(crate) use admin::*;
use admin_circuits::{admin_clear_route_circuits, admin_route_circuits};
use admin_tokens::{admin_create_token, admin_create_user, admin_list_tokens};

// ---- Usage accounting and token admission.
mod metering;
mod token_admission;
mod token_issuance;
mod usage;
mod usage_retention;
mod user_usage;
use token_admission::AdmissionError as TokenAdmissionError;
pub(crate) use usage::*;

/// Run the standalone gateway with external plugin servers.
pub fn run() -> Result<(), String> {
    plugin::install_default_plugin(Arc::new(plugin_servers::ExternalPluginRuntime::new()));
    run_installed()
}

fn run_installed() -> Result<(), String> {
    let arguments: Vec<_> = env::args().skip(1).collect();
    if let Some(result) = plugin::active_plugin().command(&arguments) {
        return result;
    }
    if arguments
        .first()
        .is_some_and(|value| value == "--prepare-ideogram-edit")
    {
        return prepare_ideogram_edit_file(&arguments[1..]);
    }
    malloc_policy::apply();
    if arguments.iter().any(|value| value == "--check") {
        return repository_format_check();
    }
    server::run()
}

/// Install a process-wide plugin, then run the gateway.
pub fn run_with_plugin(plugin: Arc<dyn plugin::ManticePlugin>) -> Result<(), String> {
    plugin::install_plugin(Arc::new(plugin::CompositePlugin::new([
        plugin,
        Arc::new(plugin_servers::ExternalPluginRuntime::new()),
    ])))?;
    run_installed()
}

pub use console::{html_escape, percent_decode_only, request_query, session_token};
pub use inference_stream::buffered_stream_failure;
pub use json::JsonParser;
pub use model_card_helpers::supports_gemini_xhigh;
pub use prepare::{
    apply_provider_auth, canonical_messages, credential_string, json_content_text,
    resolved_provider_base_url,
};
pub use prepare::{
    openai_chat_request, pi_client_identity, prepare_gemini_native,
    provider_credentials_configured, reject_image_fields, requested_output_cap,
};
pub use provider_config_json::{provider_from_json, provider_to_json};
pub use provider_model_capabilities::DiscoveredModel;
pub use reasoning_routing::disables_reasoning;
pub use route_failure_events::CircuitTrigger;
pub use routing::{
    apply_routing_snapshot, clear_provider_circuits, deployment_to_json, deployment_vision,
    emit_circuit_change, open_route_circuit, reset_timestamp, route_failure_generation_is_current,
    routing_revision, validate_routing_registry, validate_routing_transition,
};
pub use sqlite::{DbConnection, DbStatement, SQLITE_DONE, SQLITE_ROW};

pub use normalize::{gemini_finish_reason, gemini_tool_calls, gemini_usage};

pub use normalize::extract_response_text;

pub use capability_limits::find_string_in_json;
pub use prepare::anthropic_oauth_credential;

pub use prepare::{prepare_media_multipart, prepare_openai_image};
