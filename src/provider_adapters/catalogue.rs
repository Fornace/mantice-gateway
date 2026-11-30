//! Adapter-owned model catalogues. Every provider protocol declares how its
//! models are listed; the admin discovery fetcher executes the declaration.
//! There is no hardcoded model fallback anywhere.

use crate::*;

pub(crate) struct Listing {
    pub(crate) url: ListingUrl,
    pub(crate) query: &'static [(&'static str, &'static str)],
    pub(crate) headers: &'static [(&'static str, &'static str)],
    pub(crate) pagination: Pagination,
    /// Upstreams that reject unknown query parameters cannot carry the
    /// cache-busting client_version suffix.
    pub(crate) cache_buster: bool,
}

pub(crate) enum ListingUrl {
    /// The resolved provider base URL plus this path.
    Provider { path: &'static str },
    /// The documented catalogue host differs from the execution host (fal).
    Fixed(&'static str),
}

pub(crate) enum Pagination {
    None,
    /// Cursor pagination. `missing_stops` distinguishes an optional cursor
    /// (Gemini omits nextPageToken on the last page) from a mandatory one
    /// (fal always reports next_cursor, null only at the end).
    PageToken {
        next_field: &'static str,
        page_param: &'static str,
        missing_stops: bool,
    },
    /// Anthropic walks after_id cursors while has_more holds.
    AfterId,
}

/// The catalogue a provider's protocol and kind declare. Fails loud when a
/// shape has no catalogue implementation; callers surface the error verbatim.
pub(crate) fn catalogue_for(config: &ProviderConfig) -> Result<Listing, String> {
    match config.kind.as_str() {
        "bedrock" => Err(format!(
            "provider {} requires AWS Bedrock control-plane discovery; no catalogue implementation is configured",
            config.id
        )),
        // The queue host executes models; the documented Platform API lists them.
        "fal" => Ok(Listing {
            url: ListingUrl::Fixed("https://api.fal.ai/v1/models"),
            query: &[("limit", "100")],
            headers: &[],
            pagination: Pagination::PageToken {
                next_field: "next_cursor",
                page_param: "cursor",
                missing_stops: false,
            },
            cache_buster: false,
        }),
        "anthropic" => Ok(Listing {
            url: ListingUrl::Provider { path: "/v1/models" },
            query: &[("limit", "1000")],
            headers: &[("anthropic-version", "2023-06-01")],
            pagination: Pagination::AfterId,
            cache_buster: false,
        }),
        // The public Gemini API rejects unknown query parameters (HTTP 400),
        // so this listing never carries the client_version suffix.
        "gemini" => Ok(Listing {
            url: ListingUrl::Provider {
                path: "/v1beta/models",
            },
            query: &[("pageSize", "1000")],
            headers: &[],
            pagination: Pagination::PageToken {
                next_field: "nextPageToken",
                page_param: "pageToken",
                missing_stops: true,
            },
            cache_buster: false,
        }),
        "elevenlabs" => Ok(Listing {
            url: ListingUrl::Provider { path: "/v2/voices" },
            query: &[("page_size", "100")],
            headers: &[],
            pagination: Pagination::None,
            cache_buster: true,
        }),
        "cartesia" => Ok(Listing {
            url: ListingUrl::Provider { path: "/voices" },
            query: &[("limit", "100")],
            headers: &[("Cartesia-Version", "2026-08-14")],
            pagination: Pagination::None,
            cache_buster: true,
        }),
        _ => Ok(Listing {
            url: ListingUrl::Provider { path: "/models" },
            query: &[],
            headers: &[],
            pagination: Pagination::None,
            cache_buster: true,
        }),
    }
}
