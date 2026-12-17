import { useEffect, useMemo, useState, type ReactNode } from "react";
import type { Candle, Trade } from "../lib/api";
import { fixed, groupThousands } from "../lib/decimal";
import { useMarket } from "../state";

interface Props {
  lastTrade: Trade | null;
  trades: Trade[];
}

/** Last price, 24h change, range and volume, from 1h candles plus live trades. */
export function MarketStats({ lastTrade, trades }: Props) {
  const { api, market, units, baseSymbol, quoteSymbol } = useMarket();
  const [candles, setCandles] = useState<Candle[]>([]);

  useEffect(() => {
    let alive = true;
    const load = () => {
      const from = Math.floor(Date.now() / 1000) - 24 * 3600;
      api
        .candles(market.address, "1h", 48)
        .then((cs) => alive && setCandles(cs.filter((c) => Date.parse(c.time) / 1000 >= from - 3600)))
        .catch(() => undefined);
    };
    load();
    const id = setInterval(load, 30_000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [api, market.address]);

  const stats = useMemo(() => {
    const last = lastTrade?.price ?? trades[0]?.price ?? candles.at(-1)?.close ?? null;
    if (!candles.length) return { last, open: null, high: last, low: last, base: "0", quote: "0" };
    let high = Number(candles[0]?.high ?? 0);
    let low = Number(candles[0]?.low ?? 0);
    let base = 0;
    let quote = 0;
    for (const c of candles) {
      high = Math.max(high, Number(c.high));
      low = Math.min(low, Number(c.low));
      base += Number(c.base_volume);
      quote += Number(c.quote_volume);
    }
    if (last) {
      high = Math.max(high, Number(last));
      low = Math.min(low, Number(last));
    }
    return {
      last,
      open: candles[0]?.open ?? null,
      high: String(high),
      low: String(low),
      base: String(base),
      quote: String(quote),
    };
  }, [candles, lastTrade, trades]);

  const change =
    stats.last && stats.open ? ((Number(stats.last) - Number(stats.open)) / Number(stats.open)) * 100 : null;
  const up = (change ?? 0) >= 0;
  const lastSide = lastTrade?.side ?? trades[0]?.side;
  const pd = units.priceDigits;

  return (
    <div className="panel flex flex-wrap items-center gap-x-8 gap-y-3 px-5 py-3">
      <div>
        <div
          className={`num text-2xl font-semibold transition-colors ${
            lastSide === "sell" ? "text-sell" : "text-buy"
          }`}
        >
          {stats.last ? fixed(stats.last, pd) : "—"}
        </div>
        <div className="text-[11px] text-muted">
          Last price · {quoteSymbol}
        </div>
      </div>
      <Stat label="24h change">
        <span className={change === null ? "text-muted" : up ? "text-buy" : "text-sell"}>
          {change === null ? "—" : `${up ? "+" : ""}${change.toFixed(2)}%`}
        </span>
      </Stat>
      <Stat label="24h high">{stats.high ? fixed(stats.high, pd) : "—"}</Stat>
      <Stat label="24h low">{stats.low ? fixed(stats.low, pd) : "—"}</Stat>
      <Stat label={`24h volume (${baseSymbol})`}>{groupThousands(Number(stats.base).toFixed(2))}</Stat>
      <Stat label={`24h volume (${quoteSymbol})`}>{groupThousands(Number(stats.quote).toFixed(2))}</Stat>
      <Stat label="Fees maker / taker">
        {market.maker_fee_bps / 100}% / {market.taker_fee_bps / 100}%
      </Stat>
    </div>
  );
}

function Stat({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div>
      <div className="num text-sm font-medium">{children}</div>
      <div className="text-[11px] text-muted">{label}</div>
    </div>
  );
}
