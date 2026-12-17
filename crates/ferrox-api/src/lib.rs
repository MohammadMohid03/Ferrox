//! Ferrox REST + WebSocket API.
//!
//! Serves the data the indexer writes to PostgreSQL:
//! - REST: `GET /markets`, `/markets/{id}`, `/markets/{id}/orderbook`,
//!   `/markets/{id}/trades`, `/markets/{id}/candles`, `/users/{pubkey}/orders`
//! - WebSocket: `GET /ws`, with `book` and `trades` channels (see [`ws`])
//! - `GET /openapi.json`, `GET /health`, `GET /metrics`

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod config;
pub mod error;
pub mod extract;
pub mod feed;
pub mod format;
pub mod routes;
pub mod state;
pub mod telemetry;
pub mod ws;

use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderName, HeaderValue, Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::get;
use axum::{middleware, Json, Router};
use tower_governor::governor::GovernorConfigBuilder;
use tower_governor::key_extractor::SmartIpKeyExtractor;
use tower_governor::GovernorLayer;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::config::HttpConfig;
use crate::state::AppState;

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");

/// The OpenAPI document and the routes it describes.
pub fn api_routes() -> (Router<AppState>, utoipa::openapi::OpenApi) {
    OpenApiRouter::<AppState>::with_openapi(routes::ApiDoc::openapi())
        .routes(routes!(routes::list_markets))
        .routes(routes!(routes::get_market))
        .routes(routes!(routes::orderbook))
        .routes(routes!(routes::trades))
        .routes(routes!(routes::candles))
        .routes(routes!(routes::user_orders))
        .split_for_parts()
}

/// Builds the application.
///
/// Serve it with `into_make_service_with_connect_info::<SocketAddr>()`:
/// the rate limiter keys on the client IP (`X-Forwarded-For` /
/// `X-Real-IP` / `Forwarded` when present, else the peer address).
pub fn app(state: AppState, http: &HttpConfig) -> anyhow::Result<Router> {
    let (api, openapi) = api_routes();
    let openapi = Arc::new(openapi);
    let mut limited = api.route("/ws", get(ws::handler));
    if http.rate_limit_rps > 0 {
        let per_ms = (1000 / u64::from(http.rate_limit_rps)).max(1);
        let governor = GovernorConfigBuilder::default()
            .per_millisecond(per_ms)
            .burst_size(http.rate_limit_burst.max(1))
            .key_extractor(SmartIpKeyExtractor)
            .finish()
            .ok_or_else(|| anyhow::anyhow!("invalid rate limit settings"))?;
        limited =
            limited.layer(GovernorLayer::new(governor).error_handler(|_| error::rate_limited()));
    }

    let cors = if http.cors_origins.iter().any(|o| o == "*") {
        CorsLayer::new().allow_origin(AllowOrigin::any())
    } else {
        let origins = http
            .cors_origins
            .iter()
            .map(|o| HeaderValue::from_str(o.trim()))
            .collect::<Result<Vec<_>, _>>()?;
        CorsLayer::new().allow_origin(origins)
    }
    .allow_methods([Method::GET])
    .max_age(Duration::from_secs(3600));

    let trace = TraceLayer::new_for_http().make_span_with(|req: &Request| {
        let request_id = req
            .headers()
            .get(&REQUEST_ID)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-");
        tracing::info_span!("request", method = %req.method(), path = %req.uri().path(), request_id)
    });

    Ok(Router::new()
        .merge(limited)
        .route(
            "/openapi.json",
            get(move || async move { Json(openapi.as_ref().clone()) }),
        )
        .route("/health", get(health))
        .route("/metrics", get(render_metrics))
        .layer(middleware::from_fn(telemetry::track))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            Duration::from_secs(http.request_timeout_secs),
        ))
        .layer(cors)
        .layer(PropagateRequestIdLayer::new(REQUEST_ID))
        .layer(trace)
        .layer(SetRequestIdLayer::new(REQUEST_ID, MakeRequestUuid))
        .with_state(state))
}

async fn health(State(state): State<AppState>) -> impl IntoResponse {
    match sqlx::query_scalar!("SELECT 1 AS \"one!\"")
        .fetch_one(&state.pool)
        .await
    {
        Ok(_) => (StatusCode::OK, Json(serde_json::json!({ "status": "ok" }))),
        Err(e) => {
            tracing::warn!(error = %e, "health check failed");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(serde_json::json!({ "status": "unavailable" })),
            )
        }
    }
}

async fn render_metrics(State(state): State<AppState>) -> impl IntoResponse {
    match &state.metrics {
        Some(handle) => (StatusCode::OK, handle.render()),
        None => (StatusCode::NOT_FOUND, String::new()),
    }
}
