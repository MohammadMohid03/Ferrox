//! Request metrics and logging.
//!
//! | Metric | Type | Meaning |
//! |---|---|---|
//! | `ferrox_api_requests_total{method,route,status}` | counter | Requests served |
//! | `ferrox_api_request_duration_seconds{method,route,status}` | histogram | Latency |
//! | `ferrox_api_ws_connections` | gauge | Open WebSocket sessions |
//! | `ferrox_api_ws_messages_total{channel}` | counter | Feed messages sent |

use std::time::Instant;

use axum::extract::{MatchedPath, Request};
use axum::middleware::Next;
use axum::response::Response;
use metrics_exporter_prometheus::{Matcher, PrometheusBuilder, PrometheusHandle};

/// See the module table.
pub const REQUESTS: &str = "ferrox_api_requests_total";
/// See the module table.
pub const REQUEST_SECONDS: &str = "ferrox_api_request_duration_seconds";
/// See the module table.
pub const WS_CONNECTIONS: &str = "ferrox_api_ws_connections";
/// See the module table.
pub const WS_MESSAGES: &str = "ferrox_api_ws_messages_total";

/// Installs the global Prometheus recorder; render it at `/metrics`.
pub fn install_metrics() -> anyhow::Result<PrometheusHandle> {
    let handle = PrometheusBuilder::new()
        .set_buckets_for_metric(
            Matcher::Full(REQUEST_SECONDS.to_string()),
            &[
                0.0005, 0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5,
            ],
        )?
        .install_recorder()?;
    metrics::describe_counter!(REQUESTS, "Requests served");
    metrics::describe_histogram!(REQUEST_SECONDS, metrics::Unit::Seconds, "Request latency");
    metrics::describe_gauge!(WS_CONNECTIONS, "Open WebSocket sessions");
    metrics::describe_counter!(WS_MESSAGES, "Feed messages sent to WebSocket clients");
    Ok(handle)
}

/// Middleware recording [`REQUESTS`] and [`REQUEST_SECONDS`], labelled by
/// the route template (not the raw path) to keep label cardinality bounded.
pub async fn track(req: Request, next: Next) -> Response {
    let started = Instant::now();
    let method = req.method().to_string();
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map_or_else(|| "unmatched".to_string(), |p| p.as_str().to_string());
    let response = next.run(req).await;
    let labels = [
        ("method", method),
        ("route", route),
        ("status", response.status().as_u16().to_string()),
    ];
    metrics::counter!(REQUESTS, &labels).increment(1);
    metrics::histogram!(REQUEST_SECONDS, &labels).record(started.elapsed().as_secs_f64());
    response
}

/// Initialises `tracing` (filter from `RUST_LOG`, default `info`).
pub fn init_tracing(json: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info,tower_http=info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
}
