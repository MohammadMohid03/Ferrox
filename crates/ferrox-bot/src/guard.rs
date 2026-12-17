//! Mainnet refusal.
//!
//! Before anything can be signed, the bot asks the node for its genesis
//! hash and refuses to run against mainnet-beta. A URL check alone could be
//! fooled by a proxy or a custom domain; the genesis hash cannot.
//!
//! [`NonMainnet`] can only be constructed by [`verify`], and the
//! transaction pipeline requires one, so no code path can send a
//! transaction without the check having passed.

use std::str::FromStr;

use solana_hash::Hash;

use crate::rpc::{ChainRpc, RpcError};

/// Genesis hash of mainnet-beta.
pub const MAINNET_GENESIS: &str = "5eykt4UsFv8P8NJdTREpY1vzqKqZKvdpKuc147dw2N9d";
/// Genesis hash of devnet.
pub const DEVNET_GENESIS: &str = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
/// Genesis hash of testnet.
pub const TESTNET_GENESIS: &str = "4uhcVJyU9pJkvQyS88uRDiswHXSCkY3zQawwpjk2NsNY";

/// A cluster the bot may trade on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cluster {
    /// Solana devnet.
    Devnet,
    /// Solana testnet.
    Testnet,
    /// Anything else: a local or private test validator.
    Local,
}

/// Proof that the connected cluster is not mainnet.
#[derive(Clone, Copy, Debug)]
pub struct NonMainnet {
    cluster: Cluster,
}

impl NonMainnet {
    /// The verified cluster.
    pub fn cluster(self) -> Cluster {
        self.cluster
    }

    /// For unit tests of components that require the proof.
    #[cfg(test)]
    pub(crate) fn for_tests() -> Self {
        Self {
            cluster: Cluster::Local,
        }
    }
}

/// Why the guard refused.
#[derive(Debug, thiserror::Error)]
pub enum GuardError {
    /// The node is mainnet-beta.
    #[error(
        "refusing to run: the RPC endpoint is Solana mainnet-beta (genesis {MAINNET_GENESIS})"
    )]
    Mainnet,
    /// The node could not be asked.
    #[error(transparent)]
    Rpc(#[from] RpcError),
}

/// Classifies a genesis hash.
pub fn classify(genesis: &Hash) -> Result<Cluster, GuardError> {
    let is = |s: &str| Hash::from_str(s).is_ok_and(|h| h == *genesis);
    if is(MAINNET_GENESIS) {
        Err(GuardError::Mainnet)
    } else if is(DEVNET_GENESIS) {
        Ok(Cluster::Devnet)
    } else if is(TESTNET_GENESIS) {
        Ok(Cluster::Testnet)
    } else {
        Ok(Cluster::Local)
    }
}

/// Checks the node behind `rpc`.
pub async fn verify(rpc: &impl ChainRpc) -> Result<NonMainnet, GuardError> {
    let cluster = classify(&rpc.genesis_hash().await?)?;
    tracing::info!(?cluster, "cluster verified (not mainnet)");
    Ok(NonMainnet { cluster })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_clusters() {
        let h = |s: &str| Hash::from_str(s).unwrap();
        assert!(matches!(
            classify(&h(MAINNET_GENESIS)),
            Err(GuardError::Mainnet)
        ));
        assert_eq!(classify(&h(DEVNET_GENESIS)).unwrap(), Cluster::Devnet);
        assert_eq!(classify(&h(TESTNET_GENESIS)).unwrap(), Cluster::Testnet);
        assert_eq!(
            classify(&Hash::new_from_array([7; 32])).unwrap(),
            Cluster::Local
        );
    }
}
