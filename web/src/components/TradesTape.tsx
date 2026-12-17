import { useEffect, useRef } from "react";
import type { Trade } from "../lib/api";
import { fixed } from "../lib/decimal";
import { useMarket, useTicket } from "../state";

/** Market trades, newest first; new rows flash in the taker's color. */
export function TradesTape({ trades, wallet }: { trades: Trade[]; wallet: string | null }) {
  const { units, baseSymbol, quoteSymbol } = useMarket();
  const { setPrice } = useTicket();
  // Rows present at first render do not flash.
  const seen = useRef<Set<number> | null>(null);
  if (seen.current === null && trades.length) seen.current = new Set(trades.map((t) => t.id));
  useEffect(() => {
    trades.forEach((t) => seen.current?.add(t.id));
  }, [trades]);

  return (
    <div className="panel flex h-full flex-col overflow-hidden">
      <div className="panel-title">
        <span>Market trades</span>
        <span className="font-normal tracking-normal normal-case text-dim">{trades.length} latest</span>
      </div>
      <div className="grid grid-cols-[1.1fr_1fr_0.9fr] px-4 pb-1.5 text-[10.5px] text-dim">
        <span>Price ({quoteSymbol})</span>
        <span className="text-right">Size ({baseSymbol})</span>
        <span className="text-right">Time</span>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto text-[12.5px]">
        {trades.length === 0 && <div className="px-4 py-8 text-center text-xs text-dim">No trades yet</div>}
        {trades.map((t) => {
          const fresh = seen.current !== null && !seen.current.has(t.id);
          const mine = wallet !== null && (t.taker === wallet || t.maker === wallet);
          return (
            <button
              key={t.id}
              onClick={() => setPrice(t.price)}
              className={`grid w-full grid-cols-[1.1fr_1fr_0.9fr] px-4 py-[3px] text-left transition hover:bg-raised/70 ${
                fresh ? (t.side === "buy" ? "animate-flash-buy" : "animate-flash-sell") : ""
              }`}
              title={`${t.side === "buy" ? "Buy" : "Sell"} ${t.size} @ ${t.price}`}
            >
              <span className={`num flex items-center gap-1.5 ${t.side === "buy" ? "text-buy" : "text-sell"}`}>
                {fixed(t.price, units.priceDigits)}
                {mine && <span className="h-1.5 w-1.5 rounded-full bg-accent" title="Your trade" />}
              </span>
              <span className="num text-right text-text/90">{fixed(t.size, 3)}</span>
              <span className="num text-right text-muted">{time(t.time)}</span>
            </button>
          );
        })}
      </div>
    </div>
  );
}

function time(iso: string): string {
  return new Date(iso).toLocaleTimeString("en-GB", { hour12: false });
}
