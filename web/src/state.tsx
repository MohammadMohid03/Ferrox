// App-wide state: config, API, the selected market, the trade ticket and
// toasts. Wallet state lives in the wallet adapter; on-chain balances in
// `useWalletAccount`.

import { createContext, useCallback, useContext, useMemo, useRef, useState, type ReactNode } from "react";
import type { PublicKey } from "@solana/web3.js";
import type { Api } from "./lib/api";
import type { AppConfig } from "./lib/config";
import type { ApiMarket } from "./lib/market";
import { Units } from "./lib/market";
import type { MarketKeys } from "./lib/program";

export interface MarketContextValue {
  config: AppConfig;
  api: Api;
  market: ApiMarket;
  units: Units;
  keys: MarketKeys;
  baseSymbol: string;
  quoteSymbol: string;
}

const MarketContext = createContext<MarketContextValue | null>(null);

export function MarketProvider({ value, children }: { value: MarketContextValue; children: ReactNode }) {
  return <MarketContext.Provider value={value}>{children}</MarketContext.Provider>;
}

export function useMarket(): MarketContextValue {
  const v = useContext(MarketContext);
  if (!v) throw new Error("useMarket outside MarketProvider");
  return v;
}

export function makeMarketValue(
  config: AppConfig,
  api: Api,
  market: ApiMarket,
  keys: MarketKeys,
): MarketContextValue {
  const isConfigured = market.address === config.market;
  return {
    config,
    api,
    market,
    units: new Units(market),
    keys,
    baseSymbol: isConfigured ? config.baseSymbol : short(market.base_mint),
    quoteSymbol: isConfigured ? config.quoteSymbol : short(market.quote_mint),
  };
}

export function short(key: string | PublicKey, n = 4): string {
  const s = key.toString();
  return s.length <= 2 * n + 1 ? s : `${s.slice(0, n)}…${s.slice(-n)}`;
}

// ---------------------------------------------------------------- ticket

/** Clicking a price in the book or tape fills the order form. */
export interface Ticket {
  price: string;
  nonce: number;
}

interface TicketContextValue {
  ticket: Ticket | null;
  setPrice(price: string): void;
}

const TicketContext = createContext<TicketContextValue>({ ticket: null, setPrice: () => undefined });

export function TicketProvider({ children }: { children: ReactNode }) {
  const [ticket, setTicket] = useState<Ticket | null>(null);
  const setPrice = useCallback((price: string) => setTicket((t) => ({ price, nonce: (t?.nonce ?? 0) + 1 })), []);
  const value = useMemo(() => ({ ticket, setPrice }), [ticket, setPrice]);
  return <TicketContext.Provider value={value}>{children}</TicketContext.Provider>;
}

export const useTicket = () => useContext(TicketContext);

// ---------------------------------------------------------------- toasts

export type ToastKind = "pending" | "success" | "error" | "info";

export interface Toast {
  id: number;
  kind: ToastKind;
  title: string;
  body?: string;
  link?: { href: string; label: string };
}

interface ToastContextValue {
  toasts: Toast[];
  push(t: Omit<Toast, "id">): number;
  update(id: number, t: Omit<Toast, "id">): void;
  dismiss(id: number): void;
}

const ToastContext = createContext<ToastContextValue | null>(null);

export function ToastProvider({ children }: { children: ReactNode }) {
  const [toasts, setToasts] = useState<Toast[]>([]);
  const next = useRef(1);
  const timers = useRef(new Map<number, ReturnType<typeof setTimeout>>());

  const dismiss = useCallback((id: number) => {
    setToasts((ts) => ts.filter((t) => t.id !== id));
    const timer = timers.current.get(id);
    if (timer) clearTimeout(timer);
    timers.current.delete(id);
  }, []);

  const schedule = useCallback(
    (id: number, kind: ToastKind) => {
      const old = timers.current.get(id);
      if (old) clearTimeout(old);
      if (kind === "pending") return;
      timers.current.set(id, setTimeout(() => dismiss(id), kind === "error" ? 9000 : 6000));
    },
    [dismiss],
  );

  const push = useCallback(
    (t: Omit<Toast, "id">) => {
      const id = next.current++;
      setToasts((ts) => [...ts.slice(-4), { ...t, id }]);
      schedule(id, t.kind);
      return id;
    },
    [schedule],
  );

  const update = useCallback(
    (id: number, t: Omit<Toast, "id">) => {
      setToasts((ts) => ts.map((x) => (x.id === id ? { ...t, id } : x)));
      schedule(id, t.kind);
    },
    [schedule],
  );

  const value = useMemo(() => ({ toasts, push, update, dismiss }), [toasts, push, update, dismiss]);
  return <ToastContext.Provider value={value}>{children}</ToastContext.Provider>;
}

export function useToasts(): ToastContextValue {
  const v = useContext(ToastContext);
  if (!v) throw new Error("useToasts outside ToastProvider");
  return v;
}
