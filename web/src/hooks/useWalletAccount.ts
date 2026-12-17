import { useCallback, useEffect, useMemo, useState } from "react";
import { useConnection, useWallet } from "@solana/wallet-adapter-react";
import type { PublicKey } from "@solana/web3.js";
import {
  associatedTokenAddress,
  decodeOpenOrders,
  openOrdersAddress,
  tokenAmount,
  type OpenOrdersState,
} from "../lib/program";
import { useMarket } from "../state";

export interface WalletAccount {
  owner: PublicKey | null;
  /** Lamports. */
  sol: bigint;
  /** Wallet token balances (associated token accounts), atoms. */
  walletBase: bigint;
  walletQuote: bigint;
  baseAta: PublicKey | null;
  quoteAta: PublicKey | null;
  /** The OpenOrders account, or null if the wallet has not enabled trading. */
  openOrders: OpenOrdersState | null;
  loaded: boolean;
  refresh(): void;
}

/** Balances of the connected wallet, kept live with account subscriptions. */
export function useWalletAccount(): WalletAccount {
  const { connection } = useConnection();
  const { publicKey } = useWallet();
  const { keys } = useMarket();
  const [state, setState] = useState({
    sol: 0n,
    walletBase: 0n,
    walletQuote: 0n,
    openOrders: null as OpenOrdersState | null,
    loaded: false,
  });
  const [tick, setTick] = useState(0);
  const refresh = useCallback(() => setTick((t) => t + 1), []);

  const addrs = useMemo(() => {
    if (!publicKey) return null;
    return {
      openOrders: openOrdersAddress(keys.market, publicKey),
      baseAta: associatedTokenAddress(publicKey, keys.baseMint, keys.baseTokenProgram),
      quoteAta: associatedTokenAddress(publicKey, keys.quoteMint, keys.quoteTokenProgram),
    };
  }, [publicKey, keys]);

  useEffect(() => {
    if (!publicKey || !addrs) {
      setState({ sol: 0n, walletBase: 0n, walletQuote: 0n, openOrders: null, loaded: false });
      return;
    }
    let alive = true;
    const load = async () => {
      try {
        const infos = await connection.getMultipleAccountsInfo(
          [publicKey, addrs.baseAta, addrs.quoteAta, addrs.openOrders],
          "confirmed",
        );
        if (!alive) return;
        const [wallet, base, quote, oo] = infos;
        setState({
          sol: BigInt(wallet?.lamports ?? 0),
          walletBase: tokenAmount(base?.data),
          walletQuote: tokenAmount(quote?.data),
          openOrders: oo ? decodeOpenOrders(oo.data) : null,
          loaded: true,
        });
      } catch {
        // RPC hiccup: keep the last good state; subscriptions retry.
      }
    };
    void load();
    // Push updates: any change to these accounts reloads all four, which
    // keeps the panel consistent (a fill changes balances and slots).
    const subs = [publicKey, addrs.baseAta, addrs.quoteAta, addrs.openOrders].map((a) =>
      connection.onAccountChange(a, () => void load(), { commitment: "confirmed" }),
    );
    // Fills by other takers change the OpenOrders only when cranked; a slow
    // poll covers any missed notification.
    const poll = setInterval(() => void load(), 8000);
    return () => {
      alive = false;
      clearInterval(poll);
      subs.forEach((id) => void connection.removeAccountChangeListener(id));
    };
  }, [connection, publicKey, addrs, tick]);

  return {
    owner: publicKey,
    ...state,
    baseAta: addrs?.baseAta ?? null,
    quoteAta: addrs?.quoteAta ?? null,
    refresh,
  };
}
