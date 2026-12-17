//! `watch`: live trades from the API's WebSocket feed, plus the bot's
//! inventory and PnL from its Prometheus endpoint.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use tokio_tungstenite::tungstenite::Message;

use crate::seed::DemoInfo;

/// Reads `name` (unlabelled) from a Prometheus text exposition.
fn metric(text: &str, name: &str) -> Option<f64> {
    text.lines().filter(|l| !l.starts_with('#')).find_map(|l| {
        l.strip_prefix(name)
            .and_then(|r| r.strip_prefix(' '))
            .and_then(|v| v.trim().parse().ok())
    })
}

/// Sum of a labelled counter over all its label sets.
fn metric_sum(text: &str, name: &str) -> f64 {
    text.lines()
        .filter(|l| l.starts_with(name) && l[name.len()..].starts_with('{'))
        .filter_map(|l| l.rsplit(' ').next().and_then(|v| v.parse::<f64>().ok()))
        .sum()
}

/// Streams until Ctrl-C or `duration` elapses.
pub async fn run(
    info_path: &Path,
    api: &str,
    metrics_url: &str,
    duration: Option<Duration>,
) -> anyhow::Result<()> {
    let info: DemoInfo = serde_json::from_str(&std::fs::read_to_string(info_path)?)?;
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .build()?;

    // Wait for the indexer to pick up the market.
    let started = Instant::now();
    loop {
        let ok = http
            .get(format!("{api}/markets/{}", info.market))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success());
        if ok {
            break;
        }
        if started.elapsed() > Duration::from_secs(60) {
            bail!("the API never reported market {}", info.market);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    let ws_url = format!("{}/ws", api.replacen("http", "ws", 1));
    let (mut ws, _) = tokio_tungstenite::connect_async(ws_url.as_str())
        .await
        .context("websocket")?;
    let sub = serde_json::json!({"op": "subscribe", "channel": "trades", "market": info.market});
    ws.send(Message::Text(sub.to_string().into())).await?;

    println!(
        "market {}  reference {}  (Ctrl-C to stop)\n",
        info.market, info.reference_price
    );
    println!(
        "{:<10} {:<5} {:>10} {:>10}   maker",
        "time", "side", "size", "price"
    );
    let deadline = duration.map(|d| tokio::time::Instant::now() + d);
    let mut status = tokio::time::interval(Duration::from_secs(5));
    let stop = async {
        match deadline {
            Some(d) => tokio::time::sleep_until(d).await,
            None => std::future::pending().await,
        }
    };
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(stop, ctrl_c);
    loop {
        tokio::select! {
            msg = ws.next() => {
                let Some(msg) = msg else { bail!("websocket closed") };
                let Message::Text(text) = msg? else { continue };
                let v: Value = serde_json::from_str(&text)?;
                if v["type"] == "trade" {
                    let time = v["time"].as_str().and_then(|t| t.get(11..19)).unwrap_or("");
                    let maker = if v["maker"] == info.bot.as_str() { "bot" } else { "other" };
                    println!(
                        "{:<10} {:<5} {:>10} {:>10}   {}",
                        time,
                        v["side"].as_str().unwrap_or("").to_uppercase(),
                        v["size"].as_str().unwrap_or(""),
                        v["price"].as_str().unwrap_or(""),
                        maker
                    );
                }
            }
            _ = status.tick() => {
                if let Ok(text) = http.get(metrics_url).send().await.and_then(|r| r.error_for_status()) {
                    let text = text.text().await.unwrap_or_default();
                    println!(
                        "  ── bot: inventory {:+} lots | pnl {:+.4} | quotes {} | fill rate {:.1}% ──",
                        metric(&text, "ferrox_bot_inventory_lots").unwrap_or(0.0),
                        metric(&text, "ferrox_bot_pnl").unwrap_or(0.0),
                        metric_sum(&text, "ferrox_bot_quotes_placed_total"),
                        metric(&text, "ferrox_bot_fill_rate").unwrap_or(0.0) * 100.0,
                    );
                }
            }
            () = &mut stop => return Ok(()),
            _ = &mut ctrl_c => return Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prometheus_text() {
        let text = "# HELP x\nferrox_bot_pnl 1.25\nferrox_bot_quotes_placed_total{side=\"bid\"} 3\nferrox_bot_quotes_placed_total{side=\"ask\"} 4\n";
        assert_eq!(metric(text, "ferrox_bot_pnl"), Some(1.25));
        assert_eq!(metric_sum(text, "ferrox_bot_quotes_placed_total"), 7.0);
        assert_eq!(metric(text, "ferrox_bot_missing"), None);
    }
}
