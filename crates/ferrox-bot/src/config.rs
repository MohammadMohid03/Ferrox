//! Bot configuration: a TOML file plus environment overrides.
//!
//! Every key can be overridden with `FERROX_BOT__<SECTION>__<KEY>`, for
//! example `FERROX_BOT__RISK__MAX_POSITION_LOTS=500`. Endpoint URLs (which
//! often embed provider API keys) and API keys are [`SecretString`]s: they
//! are never printed, including by `Debug`. The signing key is only ever a
//! file path; there is no way to put key material in the config.
//!
//! Amounts are human decimal strings (`"25.5"`), converted exactly with
//! the market's decimals once it is loaded.

use std::path::{Path, PathBuf};

use figment::providers::{Env, Format, Toml};
use figment::Figment;
use secrecy::SecretString;
use serde::Deserialize;

/// Environment prefix for overrides.
pub const ENV_PREFIX: &str = "FERROX_BOT__";

/// Decimal amounts are kept as exact text. Environment overrides arrive
/// already parsed (`1.5` becomes a float), so numbers are accepted and turned
/// back into text: integers exactly, floats only when their shortest form has
/// at most 15 significant digits, which an `f64` reproduces exactly.
mod decimal {
    use serde::de::Error;
    use serde::{Deserialize, Deserializer};

    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Raw {
        Text(String),
        Unsigned(u64),
        Signed(i64),
        Float(f64),
    }

    fn text<E: Error>(raw: Raw) -> Result<String, E> {
        match raw {
            Raw::Text(s) => Ok(s),
            Raw::Unsigned(n) => Ok(n.to_string()),
            Raw::Signed(n) => Ok(n.to_string()),
            Raw::Float(f) => {
                let s = f.to_string();
                let significant = s
                    .chars()
                    .filter(char::is_ascii_digit)
                    .skip_while(|&c| c == '0')
                    .count();
                if f.is_finite() && significant <= 15 {
                    Ok(s)
                } else {
                    Err(E::custom(format!(
                        "{s} is not exact as a number: quote it as a string"
                    )))
                }
            }
        }
    }

    pub(super) fn de<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        text(Raw::deserialize(d)?)
    }

    pub(super) fn de_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        Option::<Raw>::deserialize(d)?.map(text).transpose()
    }
}

/// Full configuration.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Cluster connection and signer.
    pub cluster: ClusterConfig,
    /// Market to trade.
    pub market: MarketConfig,
    /// Reference price.
    pub reference: ReferenceConfig,
    /// Quoting parameters.
    #[serde(default)]
    pub strategy: StrategyConfig,
    /// Risk limits.
    pub risk: RiskConfig,
    /// Transaction pipeline.
    #[serde(default)]
    pub execution: ExecutionConfig,
    /// Paper arbitrage (optional).
    pub arb: Option<ArbConfig>,
    /// Paper trading of the market maker.
    #[serde(default)]
    pub paper: PaperConfig,
    /// Prometheus exporter.
    #[serde(default)]
    pub metrics: MetricsConfig,
}

/// Cluster connection.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClusterConfig {
    /// JSON-RPC endpoint of a devnet, testnet or local cluster.
    pub rpc_url: SecretString,
    /// Path of the signing keypair file (live mode only).
    pub keypair_path: Option<PathBuf>,
}

/// Market to trade.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MarketConfig {
    /// Market account address.
    pub address: String,
    /// Ferrox API base URL (book and trades for paper mode, mid for the
    /// `ferrox_mid` reference source and arbitrage).
    #[serde(default = "default_api_url")]
    pub api_url: String,
}

fn default_api_url() -> String {
    "http://127.0.0.1:8080".into()
}

/// Where the reference price comes from.
#[derive(Debug, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    /// A Pyth price account (pull oracle `PriceUpdateV2`), read over RPC.
    Pyth,
    /// A constant.
    Fixed,
    /// The Ferrox book's own mid price, from the API.
    FerroxMid,
}

/// Reference price.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceConfig {
    /// Source.
    pub source: ReferenceSource,
    /// RPC endpoint to read the Pyth account from (default: Solana devnet).
    #[serde(default = "default_pyth_rpc")]
    pub pyth_rpc_url: SecretString,
    /// Pyth price account (default: SOL/USD).
    #[serde(default = "default_pyth_account")]
    pub pyth_account: String,
    /// Reject Pyth prices older than this.
    #[serde(default = "default_staleness")]
    pub max_staleness_secs: u64,
    /// Reject Pyth prices whose confidence interval is wider than this.
    #[serde(default = "default_confidence")]
    pub max_confidence_bps: u64,
    /// Price for `fixed` (quote per base).
    #[serde(default, deserialize_with = "decimal::de_opt")]
    pub fixed_price: Option<String>,
}

fn default_pyth_rpc() -> SecretString {
    SecretString::from("https://api.devnet.solana.com")
}

fn default_pyth_account() -> String {
    // Pyth SOL/USD price feed account (sponsored, shard 0).
    "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE".into()
}

fn default_staleness() -> u64 {
    60
}

fn default_confidence() -> u64 {
    50
}

/// Quoting parameters.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct StrategyConfig {
    /// Distance of the best quotes from the reference, each side.
    pub half_spread_bps: u32,
    /// Quote levels per side.
    pub levels: u8,
    /// Extra distance between successive levels.
    pub level_spacing_bps: u32,
    /// Size of each quote.
    pub size_lots: u64,
    /// Inventory the bot aims to hold (base lots, may be negative).
    pub target_inventory_lots: i64,
    /// Price shift at full position: quotes move against the inventory by
    /// up to this much, so the side that reduces it becomes more attractive.
    pub max_skew_bps: u32,
    /// Replace quotes at least this often.
    pub requote_interval_ms: u64,
    /// Replace early when the reference moves this far from the quoted mid.
    pub requote_threshold_bps: u32,
    /// Main loop tick.
    pub tick_ms: u64,
}

impl Default for StrategyConfig {
    fn default() -> Self {
        Self {
            half_spread_bps: 20,
            levels: 2,
            level_spacing_bps: 10,
            size_lots: 100,
            target_inventory_lots: 0,
            max_skew_bps: 30,
            requote_interval_ms: 10_000,
            requote_threshold_bps: 5,
            tick_ms: 1_000,
        }
    }
}

/// Risk limits.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct RiskConfig {
    /// Maximum |inventory − target| in base lots, counting resting orders
    /// as if they all filled.
    pub max_position_lots: u64,
    /// Maximum notional of one order (quote units).
    #[serde(deserialize_with = "decimal::de")]
    pub max_order_notional: String,
    /// Stop when PnL falls this far below its peak (quote units).
    #[serde(deserialize_with = "decimal::de")]
    pub max_drawdown: String,
    /// Creating this file trips the kill switch.
    pub kill_switch_file: Option<PathBuf>,
}

/// Transaction pipeline.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct ExecutionConfig {
    /// Percentile of recent priority fees to pay (0–100).
    pub priority_fee_percentile: u8,
    /// Floor, in micro-lamports per compute unit.
    pub min_priority_fee: u64,
    /// Cap, in micro-lamports per compute unit.
    pub max_priority_fee: u64,
    /// Compute-unit limit headroom over the simulated usage.
    pub cu_margin_pct: u32,
    /// Resend an unconfirmed transaction this often.
    pub resend_interval_ms: u64,
    /// New blockhashes to try after the previous one expired.
    pub max_resigns: u32,
    /// Optional Jito block engine (needs the `jito` feature).
    pub jito: Option<JitoConfig>,
}

impl Default for ExecutionConfig {
    fn default() -> Self {
        Self {
            priority_fee_percentile: 75,
            min_priority_fee: 0,
            max_priority_fee: 100_000,
            cu_margin_pct: 20,
            resend_interval_ms: 1_000,
            max_resigns: 3,
            jito: None,
        }
    }
}

/// Jito bundle submission.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct JitoConfig {
    /// Block engine JSON-RPC URL (`.../api/v1/bundles`).
    pub url: SecretString,
    /// Tip account to pay.
    pub tip_account: String,
    /// Tip per bundle.
    pub tip_lamports: u64,
}

/// Paper arbitrage against Jupiter.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct ArbConfig {
    /// Jupiter swap API base URL.
    #[serde(default = "default_jupiter")]
    pub jupiter_url: String,
    /// Optional Jupiter API key (sent as `x-api-key`).
    pub jupiter_api_key: Option<SecretString>,
    /// Real-world mint the Ferrox base token stands for (default: SOL).
    #[serde(default = "default_sol")]
    pub base_mint: String,
    /// Decimals of `base_mint` (SOL: 9).
    #[serde(default = "default_base_decimals")]
    pub base_mint_decimals: u8,
    /// Real-world mint the Ferrox quote token stands for (default: USDC).
    #[serde(default = "default_usdc")]
    pub quote_mint: String,
    /// Decimals of `quote_mint` (USDC: 6).
    #[serde(default = "default_quote_decimals")]
    pub quote_mint_decimals: u8,
    /// Size to evaluate, in Ferrox base lots.
    pub size_lots: u64,
    /// Report only opportunities at least this profitable after costs.
    #[serde(default = "default_min_profit")]
    pub min_profit_bps: u32,
    /// Fixed cost per round trip (network and priority fees), quote units.
    #[serde(default = "default_tx_cost", deserialize_with = "decimal::de")]
    pub tx_cost: String,
    /// Jupiter slippage tolerance.
    #[serde(default = "default_slippage")]
    pub slippage_bps: u32,
    /// Poll interval.
    #[serde(default = "default_arb_interval")]
    pub interval_ms: u64,
    /// Append every evaluation as a JSON line here.
    pub log_file: Option<PathBuf>,
}

fn default_jupiter() -> String {
    "https://lite-api.jup.ag/swap/v1".into()
}
fn default_sol() -> String {
    "So11111111111111111111111111111111111111112".into()
}
fn default_usdc() -> String {
    "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v".into()
}
fn default_base_decimals() -> u8 {
    9
}
fn default_quote_decimals() -> u8 {
    6
}
fn default_min_profit() -> u32 {
    10
}
fn default_tx_cost() -> String {
    "0.01".into()
}
fn default_slippage() -> u32 {
    50
}
fn default_arb_interval() -> u64 {
    5_000
}

/// Paper trading.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct PaperConfig {
    /// Starting base balance (base units).
    #[serde(deserialize_with = "decimal::de")]
    pub base: String,
    /// Starting quote balance (quote units).
    #[serde(deserialize_with = "decimal::de")]
    pub quote: String,
}

impl Default for PaperConfig {
    fn default() -> Self {
        Self {
            base: "10".into(),
            quote: "1000".into(),
        }
    }
}

/// Metrics exporter.
#[derive(Debug, Deserialize, Clone)]
#[serde(deny_unknown_fields, default)]
pub struct MetricsConfig {
    /// Listen address.
    pub addr: String,
}

impl Default for MetricsConfig {
    fn default() -> Self {
        Self {
            addr: "0.0.0.0:9200".into(),
        }
    }
}

/// Configuration errors.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file or an override could not be parsed.
    #[error(transparent)]
    Load(#[from] Box<figment::Error>),
    /// A value is out of range.
    #[error("invalid config: {0}")]
    Invalid(String),
}

impl Config {
    /// Loads `path`, then applies `FERROX_BOT__*` environment overrides.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        Self::from_figment(
            Figment::new()
                .merge(Toml::file_exact(path))
                .merge(Env::prefixed(ENV_PREFIX).split("__")),
        )
    }

    /// Parses a TOML string (tests and examples).
    pub fn from_toml(toml: &str) -> Result<Self, ConfigError> {
        Self::from_figment(Figment::new().merge(Toml::string(toml)))
    }

    fn from_figment(f: Figment) -> Result<Self, ConfigError> {
        let config: Self = f.extract().map_err(Box::new)?;
        config.validate()?;
        Ok(config)
    }

    /// Range checks that the types cannot express.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(m.to_string()));
        let s = &self.strategy;
        if s.half_spread_bps == 0 || s.half_spread_bps >= 5_000 {
            return bad("strategy.half_spread_bps must be in 1..5000");
        }
        if !(1..=8).contains(&s.levels) {
            return bad("strategy.levels must be in 1..=8");
        }
        if s.size_lots == 0 {
            return bad("strategy.size_lots must be positive");
        }
        if s.max_skew_bps >= 5_000 {
            return bad("strategy.max_skew_bps must be below 5000");
        }
        if s.tick_ms == 0 || s.requote_interval_ms < s.tick_ms {
            return bad("strategy.requote_interval_ms must be at least tick_ms (> 0)");
        }
        if self.risk.max_position_lots == 0 {
            return bad("risk.max_position_lots must be positive");
        }
        let e = &self.execution;
        if e.priority_fee_percentile > 100 || e.min_priority_fee > e.max_priority_fee {
            return bad("execution: percentile must be ≤ 100 and min ≤ max priority fee");
        }
        if e.resend_interval_ms == 0 {
            return bad("execution.resend_interval_ms must be positive");
        }
        if self.reference.source == ReferenceSource::Fixed && self.reference.fixed_price.is_none() {
            return bad("reference.fixed_price is required for source = \"fixed\"");
        }
        if let Some(arb) = &self.arb {
            if arb.size_lots == 0 {
                return bad("arb.size_lots must be positive");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use secrecy::ExposeSecret;

    #[test]
    fn decimal_fields_accept_exact_numbers_only() {
        let with = |v: &str| {
            Config::from_toml(
                &MINIMAL.replace("max_drawdown = \"25\"", &format!("max_drawdown = {v}")),
            )
        };
        assert_eq!(with("0.001").unwrap().risk.max_drawdown, "0.001");
        assert_eq!(with("25").unwrap().risk.max_drawdown, "25");
        assert!(with("0.12345678901234567").is_err(), "beyond f64 precision");
    }

    #[test]
    fn example_config_parses() {
        let text = include_str!("../../../config/bot.example.toml");
        let c = Config::from_toml(text).unwrap();
        assert_eq!(c.reference.source, ReferenceSource::Pyth);
        assert!(c.arb.is_some());
    }

    const MINIMAL: &str = r#"
        [cluster]
        rpc_url = "http://127.0.0.1:8899"
        keypair_path = "bot.json"
        [market]
        address = "11111111111111111111111111111111"
        [reference]
        source = "fixed"
        fixed_price = "57.12"
        [risk]
        max_position_lots = 1000
        max_order_notional = "100"
        max_drawdown = "25"
    "#;

    #[test]
    fn minimal_config_gets_defaults() {
        let c = Config::from_toml(MINIMAL).unwrap();
        assert_eq!(c.strategy.levels, 2);
        assert_eq!(c.execution.priority_fee_percentile, 75);
        assert_eq!(
            c.reference.pyth_account,
            "7UVimffxr9ow1uXYxsr4LHAcV58mLzhmwaeKvJ1pjLiE"
        );
        assert_eq!(c.cluster.rpc_url.expose_secret(), "http://127.0.0.1:8899");
        assert!(c.arb.is_none());
    }

    #[test]
    fn secrets_are_not_printed() {
        let toml = MINIMAL.replace(
            "http://127.0.0.1:8899",
            "https://rpc.example/?api-key=hunter2",
        );
        let c = Config::from_toml(&toml).unwrap();
        assert!(!format!("{c:?}").contains("hunter2"));
    }

    #[test]
    fn rejects_unknown_keys_and_bad_ranges() {
        assert!(Config::from_toml(&format!("{MINIMAL}\n[strategy]\nlevelz = 3\n")).is_err());
        assert!(Config::from_toml(&format!("{MINIMAL}\n[strategy]\nlevels = 0\n")).is_err());
        assert!(
            Config::from_toml(&format!("{MINIMAL}\n[strategy]\nhalf_spread_bps = 0\n")).is_err()
        );
        let no_price = MINIMAL.replace("fixed_price = \"57.12\"", "");
        assert!(matches!(
            Config::from_toml(&no_price),
            Err(ConfigError::Invalid(_))
        ));
        // A private key cannot be smuggled in: there is no such field.
        assert!(
            Config::from_toml(&format!("{MINIMAL}\n[cluster.extra]\nsecret_key = \"x\"\n"))
                .is_err()
        );
    }

    #[test]
    #[allow(
        clippy::result_large_err,
        reason = "figment::Jail fixes the closure error type"
    )]
    fn environment_overrides_file() {
        figment::Jail::expect_with(|jail| {
            jail.create_file("bot.toml", MINIMAL)?;
            jail.set_env("FERROX_BOT__RISK__MAX_POSITION_LOTS", "7");
            jail.set_env("FERROX_BOT__STRATEGY__LEVELS", "3");
            // Numeric-looking amounts arrive as numbers and become exact text.
            jail.set_env("FERROX_BOT__RISK__MAX_DRAWDOWN", "12.75");
            jail.set_env("FERROX_BOT__PAPER__BASE", "10");
            let c = Config::load(Path::new("bot.toml")).map_err(|e| e.to_string())?;
            assert_eq!(c.risk.max_position_lots, 7);
            assert_eq!(c.strategy.levels, 3);
            assert_eq!(c.risk.max_drawdown, "12.75");
            assert_eq!(c.paper.base, "10");
            Ok(())
        });
    }
}
