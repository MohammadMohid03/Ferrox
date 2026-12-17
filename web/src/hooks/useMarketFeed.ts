import { useEffect, useMemo, useRef, useState } from "react";
import { openFeed, type Api, type Level, type Trade } from "../lib/api";

export interface BookSide {
  /** Best first. */
  levels: Level[];
}

export interface MarketFeed {
  bids: Level[];
  asks: Level[];
  trades: Trade[];
  connected: boolean;
  /** Bumps on every new trade (for chart updates and flashes). */
  lastTrade: Trade | null;
}

const MAX_TRADES = 80;

/** Live order book and trades for one market. */
export function useMarketFeed(api: Api, market: string | null): MarketFeed {
  const bids = useRef(new Map<string, Level>());
  const asks = useRef(new Map<string, Level>());
  const [version, setVersion] = useState(0);
  const [trades, setTrades] = useState<Trade[]>([]);
  const [lastTrade, setLastTrade] = useState<Trade | null>(null);
  const [connected, setConnected] = useState(false);

  useEffect(() => {
    if (!market) return;
    let alive = true;
    bids.current.clear();
    asks.current.clear();
    setTrades([]);
    setLastTrade(null);

    // Seed the tape from REST; the feed only carries new trades.
    api
      .trades(market, MAX_TRADES)
      .then((t) => {
        if (!alive) return;
        setTrades((cur) => {
          const seen = new Set(cur.map((x) => x.id));
          return [...cur, ...t.filter((x) => !seen.has(x.id))].slice(0, MAX_TRADES);
        });
      })
      .catch(() => undefined);

    // Coalesce bursts of deltas into one render per animation frame.
    let frame = 0;
    const bump = () => {
      if (frame) return;
      frame = requestAnimationFrame(() => {
        frame = 0;
        setVersion((v) => v + 1);
      });
    };

    const close = openFeed(api, market, {
      onSnapshot(book) {
        bids.current = new Map(book.bids.map((l) => [l.price_ticks, l]));
        asks.current = new Map(book.asks.map((l) => [l.price_ticks, l]));
        bump();
      },
      onDelta(d) {
        const side = d.side === "bids" ? bids.current : asks.current;
        if (d.lots === "0") side.delete(d.price_ticks);
        else
          side.set(d.price_ticks, {
            price: d.price,
            price_ticks: d.price_ticks,
            size: d.size,
            lots: d.lots,
            orders: side.get(d.price_ticks)?.orders ?? 1,
          });
        bump();
      },
      onTrade(t) {
        setTrades((cur) => (cur.some((x) => x.id === t.id) ? cur : [t, ...cur].slice(0, MAX_TRADES)));
        setLastTrade(t);
      },
      onStatus: setConnected,
    });
    return () => {
      alive = false;
      if (frame) cancelAnimationFrame(frame);
      close();
    };
  }, [api, market]);

  const sorted = useMemo(() => {
    const byTicks = (a: Level, b: Level) => {
      const x = BigInt(a.price_ticks);
      const y = BigInt(b.price_ticks);
      return x < y ? -1 : x > y ? 1 : 0;
    };
    return {
      bids: [...bids.current.values()].sort(byTicks).reverse(),
      asks: [...asks.current.values()].sort(byTicks),
    };
    // `version` is the change signal for the refs.
  }, [version]);

  return { ...sorted, trades, connected, lastTrade };
}
