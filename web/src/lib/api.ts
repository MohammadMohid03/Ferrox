// Ferrox API client: REST snapshots plus the WebSocket feed (docs/API.md).

import type { ApiMarket } from "./market";

export interface Level {
  price: string;
  price_ticks: string;
  size: string;
  lots: string;
  orders: number;
}

export interface OrderBook {
  market: string;
  seq: number;
  bids: Level[];
  asks: Level[];
}

export interface Trade {
  id: number;
  seq_num: string;
  signature: string;
  slot: number;
  time: string;
  /** Taker side. */
  side: "buy" | "sell";
  price: string;
  price_ticks: string;
  size: string;
  lots: string;
  quote_amount: string;
  taker: string;
  maker: string | null;
}

export interface Candle {
  time: string;
  open: string;
  high: string;
  low: string;
  close: string;
  base_volume: string;
  quote_volume: string;
  trades: number;
}

export type OrderStatus = "open" | "filled" | "cancelled" | "closed";

export interface UserOrder {
  id: number;
  market: string;
  order_id: string | null;
  client_order_id: string;
  side: "buy" | "sell";
  order_type: string;
  price: string;
  price_ticks: string;
  size: string;
  filled: string;
  remaining: string;
  status: OrderStatus;
  close_reason: string | null;
  signature: string;
  placed_slot: number;
  placed_at: string;
  updated_at: string;
}

interface Page<T> {
  data: T[];
  next_cursor: number | string | null;
}

export type Resolution = "1m" | "5m" | "1h";

export class Api {
  constructor(readonly base: string) {}

  private async get<T>(path: string): Promise<T> {
    const res = await fetch(`${this.base}${path}`);
    if (!res.ok) {
      let message = `${res.status} ${res.statusText}`;
      try {
        const body = (await res.json()) as { error?: { message?: string } };
        if (body.error?.message) message = body.error.message;
      } catch {
        // keep the status line
      }
      throw new Error(message);
    }
    return (await res.json()) as T;
  }

  async markets(): Promise<ApiMarket[]> {
    return (await this.get<Page<ApiMarket>>("/markets?limit=100")).data;
  }

  market(id: string): Promise<ApiMarket> {
    return this.get(`/markets/${id}`);
  }

  async trades(id: string, limit = 60): Promise<Trade[]> {
    return (await this.get<Page<Trade>>(`/markets/${id}/trades?limit=${limit}`)).data;
  }

  candles(id: string, resolution: Resolution, limit = 500): Promise<Candle[]> {
    return this.get(`/markets/${id}/candles?resolution=${resolution}&limit=${limit}`);
  }

  async orders(owner: string, market: string, status?: OrderStatus, limit = 100): Promise<UserOrder[]> {
    const s = status ? `&status=${status}` : "";
    return (await this.get<Page<UserOrder>>(`/users/${owner}/orders?market=${market}&limit=${limit}${s}`)).data;
  }

  wsUrl(): string {
    return `${this.base.replace(/^http/, "ws")}/ws`;
  }
}

// ---------------------------------------------------------------- feed

type BookDelta = {
  type: "book_delta";
  seq: number;
  side: "bids" | "asks";
  price: string;
  price_ticks: string;
  size: string;
  lots: string;
};

type ServerMessage =
  | ({ type: "book_snapshot" } & OrderBook)
  | BookDelta
  | ({ type: "trade" } & Trade)
  | { type: "subscribed" | "unsubscribed"; channel: string; market: string }
  | { type: "error"; code: string; message: string };

export interface FeedHandlers {
  onSnapshot(book: OrderBook): void;
  onDelta(delta: BookDelta): void;
  onTrade(trade: Trade): void;
  onStatus(connected: boolean): void;
}

/**
 * Subscribes to a market's `book` and `trades` channels, reconnecting with
 * backoff. A reconnect (or a `lagged` error) re-subscribes, which delivers a
 * fresh snapshot. Returns a function that closes the feed.
 */
export function openFeed(api: Api, market: string, h: FeedHandlers): () => void {
  let socket: WebSocket | null = null;
  let closed = false;
  let retry = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let bookSeq = -1;

  const subscribe = (ws: WebSocket, channel: "book" | "trades") =>
    ws.send(JSON.stringify({ op: "subscribe", channel, market }));

  const connect = () => {
    if (closed) return;
    const ws = new WebSocket(api.wsUrl());
    socket = ws;
    ws.onopen = () => {
      retry = 0;
      h.onStatus(true);
      subscribe(ws, "book");
      subscribe(ws, "trades");
    };
    ws.onmessage = (ev) => {
      let msg: ServerMessage;
      try {
        msg = JSON.parse(String(ev.data)) as ServerMessage;
      } catch {
        return;
      }
      switch (msg.type) {
        case "book_snapshot":
          bookSeq = msg.seq;
          h.onSnapshot(msg);
          break;
        case "book_delta":
          // Deltas older than the snapshot are already in it.
          if (msg.seq > bookSeq) h.onDelta(msg);
          break;
        case "trade":
          h.onTrade(msg);
          break;
        case "error":
          if (msg.code === "lagged") {
            subscribe(ws, "book");
            subscribe(ws, "trades");
          }
          break;
        default:
          break;
      }
    };
    ws.onclose = () => {
      h.onStatus(false);
      if (closed) return;
      const delay = Math.min(10_000, 500 * 2 ** retry);
      retry += 1;
      timer = setTimeout(connect, delay);
    };
    ws.onerror = () => ws.close();
  };

  connect();
  return () => {
    closed = true;
    if (timer) clearTimeout(timer);
    socket?.close();
  };
}
