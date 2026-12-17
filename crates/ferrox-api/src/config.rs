//! Command-line / environment configuration.

use std::net::SocketAddr;

use clap::Parser;
use secrecy::SecretString;

/// Ferrox REST + WebSocket API.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Config {
    /// Listen address.
    #[arg(long, env = "FERROX_API_BIND", default_value = "0.0.0.0:8080")]
    pub bind: SocketAddr,

    /// PostgreSQL connection string (the indexer's database).
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    pub database_url: SecretString,

    /// HTTP policy (CORS, rate limiting, timeouts).
    #[command(flatten)]
    pub http: HttpConfig,

    /// Log as JSON lines.
    #[arg(long, env = "FERROX_LOG_JSON")]
    pub log_json: bool,
}

/// HTTP policy settings.
#[derive(Clone, Debug, clap::Args)]
pub struct HttpConfig {
    /// Allowed CORS origins, comma separated, or `*` for any.
    #[arg(
        long,
        env = "FERROX_CORS_ORIGINS",
        default_value = "*",
        value_delimiter = ','
    )]
    pub cors_origins: Vec<String>,

    /// Sustained requests per second per client IP (0 disables limiting).
    #[arg(long, env = "FERROX_RATE_LIMIT_RPS", default_value_t = 20)]
    pub rate_limit_rps: u32,

    /// Burst size per client IP.
    #[arg(long, env = "FERROX_RATE_LIMIT_BURST", default_value_t = 40)]
    pub rate_limit_burst: u32,

    /// Per-request timeout in seconds.
    #[arg(long, env = "FERROX_REQUEST_TIMEOUT_SECS", default_value_t = 10)]
    pub request_timeout_secs: u64,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            cors_origins: vec!["*".into()],
            rate_limit_rps: 0,
            rate_limit_burst: 1,
            request_timeout_secs: 10,
        }
    }
}
