//! Jito bundle submission (cargo feature `jito`).
//!
//! Each transaction goes out as a one-transaction bundle via the block
//! engine's `sendBundle` JSON-RPC method, with a SOL transfer to a tip
//! account as its last instruction. Confirmation tracking is unchanged:
//! the pipeline polls the signature on the regular RPC.
//!
//! Devnet-safe: the client refuses any endpoint whose URL mentions mainnet.
//! The bot's cluster guard has already refused a mainnet RPC.

use anchor_lang::solana_program::instruction::{AccountMeta, Instruction};
use anchor_lang::solana_program::pubkey::Pubkey;
use base64::Engine;
use secrecy::{ExposeSecret, SecretString};
use solana_transaction::Transaction;

use super::ExecError;

/// Block-engine client.
pub struct JitoClient {
    http: reqwest::Client,
    url: SecretString,
    tip_account: Pubkey,
    tip_lamports: u64,
}

impl JitoClient {
    /// Creates a client; refuses mainnet block engines.
    pub fn new(
        http: reqwest::Client,
        url: SecretString,
        tip_account: Pubkey,
        tip_lamports: u64,
    ) -> Result<Self, ExecError> {
        if url.expose_secret().to_ascii_lowercase().contains("mainnet") {
            return Err(ExecError::Bundle("refusing a mainnet block engine".into()));
        }
        Ok(Self {
            http,
            url,
            tip_account,
            tip_lamports,
        })
    }

    /// `system_program::transfer` of the tip (instruction 2, lamports u64 LE).
    pub fn tip_instruction(&self, payer: &Pubkey) -> Instruction {
        let mut data = vec![2, 0, 0, 0];
        data.extend_from_slice(&self.tip_lamports.to_le_bytes());
        Instruction {
            program_id: anchor_lang::system_program::ID,
            accounts: vec![
                AccountMeta::new(*payer, true),
                AccountMeta::new(self.tip_account, false),
            ],
            data,
        }
    }

    /// Sends `txs` as one bundle; returns the bundle id.
    pub async fn send_bundle(&self, txs: &[Transaction]) -> Result<String, ExecError> {
        let encoded = txs
            .iter()
            .map(|tx| {
                bincode::serialize(tx)
                    .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
                    .map_err(|e| ExecError::Bundle(e.to_string()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let body = serde_json::json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "sendBundle",
            "params": [encoded, { "encoding": "base64" }],
        });
        let res: serde_json::Value = self
            .http
            .post(self.url.expose_secret())
            .json(&body)
            .send()
            .await
            .map_err(|e| ExecError::Bundle(e.without_url().to_string()))?
            .json()
            .await
            .map_err(|e| ExecError::Bundle(e.without_url().to_string()))?;
        match (res.get("result").and_then(|r| r.as_str()), res.get("error")) {
            (Some(id), _) => Ok(id.to_string()),
            (None, Some(err)) => Err(ExecError::Bundle(err.to_string())),
            (None, None) => Err(ExecError::Bundle("empty response".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;
    use axum::{Json, Router};
    use solana_keypair::Keypair;
    use solana_signer::Signer;
    use std::sync::{Arc, Mutex};

    #[test]
    fn refuses_mainnet_and_builds_tip() {
        let http = reqwest::Client::new();
        let tip = Pubkey::new_unique();
        assert!(JitoClient::new(
            http.clone(),
            "https://mainnet.block-engine.jito.wtf/api/v1/bundles"
                .to_string()
                .into(),
            tip,
            1
        )
        .is_err());
        let c = JitoClient::new(
            http,
            "http://127.0.0.1:1/api/v1/bundles".to_string().into(),
            tip,
            10_000,
        )
        .unwrap();
        let payer = Pubkey::new_unique();
        let ix = c.tip_instruction(&payer);
        assert_eq!(ix.data, [2, 0, 0, 0, 0x10, 0x27, 0, 0, 0, 0, 0, 0]);
        assert!(ix.accounts[0].is_signer && ix.accounts[1].pubkey == tip);
    }

    #[tokio::test]
    async fn sends_base64_bundle() {
        let seen: Arc<Mutex<Option<serde_json::Value>>> = Arc::default();
        let store = seen.clone();
        let app = Router::new().route(
            "/api/v1/bundles",
            post(move |Json(body): Json<serde_json::Value>| {
                let store = store.clone();
                async move {
                    *store.lock().unwrap() = Some(body);
                    Json(serde_json::json!({ "jsonrpc": "2.0", "id": 1, "result": "bundle-123" }))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let url = format!("http://{addr}/api/v1/bundles");
        let c = JitoClient::new(
            reqwest::Client::new(),
            url.into(),
            Pubkey::new_unique(),
            1_000,
        )
        .unwrap();
        let payer = Keypair::new();
        let tx = Transaction::new_signed_with_payer(
            &[c.tip_instruction(&payer.pubkey())],
            Some(&payer.pubkey()),
            &[&payer],
            solana_hash::Hash::new_from_array([3; 32]),
        );
        assert_eq!(
            c.send_bundle(std::slice::from_ref(&tx)).await.unwrap(),
            "bundle-123"
        );
        let body = seen.lock().unwrap().clone().unwrap();
        assert_eq!(body["method"], "sendBundle");
        assert_eq!(body["params"][1]["encoding"], "base64");
        let raw = base64::engine::general_purpose::STANDARD
            .decode(body["params"][0][0].as_str().unwrap())
            .unwrap();
        let back: Transaction = bincode::deserialize(&raw).unwrap();
        assert_eq!(back.signatures, tx.signatures);
    }
}
