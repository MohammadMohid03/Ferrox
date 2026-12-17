import { useMemo, useState } from "react";
import type { Level, Trade } from "../lib/api";
import { fixed } from "../lib/decimal";
import { useMarket, useTicket } from "../state";

interface Props {
  bids: Level[];
  asks: Level[];
  lastTrade: Trade | null;
  /** Price ticks of the wallet's own resting orders, to mark them. */
  ownTicks: Set<string>;
}

type View = "both" | "bids" | "asks";

/** Aggregated live book with cumulative depth bars. */
export function OrderBook({ bids, asks, lastTrade, ownTicks }: Props) {
  const { units, baseSymbol, quoteSymbol } = useMarket();
  const { setPrice } = useTicket();
  const [view, setView] = useState<View>("both");
  const rows = view === "both" ? 11 : 22;

  const { askRows, bidRows, max } = useMemo(() => {
    const cumulate = (levels: Level[]) => {
      let total = 0;
      return levels.slice(0, rows).map((l) => {
        total += Number(l.size);
        return { level: l, total };
      });
    };
    const a = cumulate(asks);
    const b = cumulate(bids);
    const max = Math.max(a.at(-1)?.total ?? 0, b.at(-1)?.total ?? 0, 1e-12);
    return { askRows: a.reverse(), bidRows: b, max };
  }, [asks, bids, rows]);

  const bestBid = bids[0];
  const bestAsk = asks[0];
  const spread =
    bestBid && bestAsk ? units.ticksToPrice(BigInt(bestAsk.price_ticks) - BigInt(bestBid.price_ticks)) : null;
  const spreadPct =
    bestBid && bestAsk ? ((Number(bestAsk.price) - Number(bestBid.price)) / Number(bestAsk.price)) * 100 : null;
  const pd = units.priceDigits;

  return (
    <div className="panel flex h-full flex-col overflow-hidden">
      <div className="panel-title">
        <span>Order book</span>
        <div className="flex gap-0.5 rounded-md bg-bg/60 p-0.5">
          {(["both", "bids", "asks"] as View[]).map((v) => (
            <button
              key={v}
              className={`rounded px-1.5 py-1 transition ${view === v ? "bg-raised" : "opacity-60 hover:opacity-100"}`}
              onClick={() => setView(v)}
              title={v === "both" ? "Bids and asks" : `Only ${v}`}
            >
              <BookGlyph view={v} />
            </button>
          ))}
        </div>
      </div>
      <div className="grid grid-cols-3 px-4 pb-1.5 text-[10.5px] text-dim">
        <span>Price ({quoteSymbol})</span>
        <span className="text-right">Size ({baseSymbol})</span>
        <span className="text-right">Total</span>
      </div>

      <div className="flex min-h-0 flex-1 flex-col text-[12.5px]">
        {view !== "bids" && (
          <div className={`flex flex-col justify-end ${view === "both" ? "flex-1" : "flex-1"}`}>
            {askRows.length === 0 && <EmptySide label="No asks" />}
            {askRows.map(({ level, total }) => (
              <Row
                key={level.price_ticks}
                level={level}
                total={total}
                max={max}
                side="ask"
                own={ownTicks.has(`ask:${level.price_ticks}`)}
                digits={pd}
                onPick={setPrice}
              />
            ))}
          </div>
        )}

        {view === "both" && (
          <div className="my-1 flex items-center justify-between border-y border-line bg-bg/40 px-4 py-2">
            <span
              className={`num text-base font-semibold ${lastTrade?.side === "sell" ? "text-sell" : "text-buy"}`}
            >
              {lastTrade ? fixed(lastTrade.price, pd) : bestBid ? fixed(bestBid.price, pd) : "—"}
              <span className="ml-1 text-xs">{lastTrade?.side === "sell" ? "↓" : "↑"}</span>
            </span>
            <span className="text-[11px] text-muted">
              Spread{" "}
              <span className="num text-text">
                {spread ? fixed(spread, pd) : "—"}
                {spreadPct !== null && <span className="text-muted"> ({spreadPct.toFixed(3)}%)</span>}
              </span>
            </span>
          </div>
        )}

        {view !== "asks" && (
          <div className="flex-1">
            {bidRows.map(({ level, total }) => (
              <Row
                key={level.price_ticks}
                level={level}
                total={total}
                max={max}
                side="bid"
                own={ownTicks.has(`bid:${level.price_ticks}`)}
                digits={pd}
                onPick={setPrice}
              />
            ))}
            {bidRows.length === 0 && <EmptySide label="No bids" />}
          </div>
        )}
      </div>
    </div>
  );
}

interface RowProps {
  level: Level;
  total: number;
  max: number;
  side: "bid" | "ask";
  own: boolean;
  digits: number;
  onPick(price: string): void;
}

function Row({ level, total, max, side, own, digits, onPick }: RowProps) {
  const width = `${Math.min(100, (total / max) * 100)}%`;
  return (
    <button
      className="group relative grid w-full grid-cols-3 px-4 py-[3px] text-left transition hover:bg-raised/70"
      onClick={() => onPick(level.price)}
      title="Use this price"
    >
      <span
        className={`absolute inset-y-0 right-0 ${side === "bid" ? "bg-buy/12" : "bg-sell/12"} transition-[width] duration-300`}
        style={{ width }}
      />
      <span className={`num relative flex items-center gap-1.5 ${side === "bid" ? "text-buy" : "text-sell"}`}>
        {fixed(level.price, digits)}
        {own && <span className="h-1.5 w-1.5 rounded-full bg-accent" title="Your order" />}
      </span>
      <span className="num relative text-right text-text/90">{fixed(level.size, 3)}</span>
      <span className="num relative text-right text-muted">{total.toFixed(3)}</span>
    </button>
  );
}

function EmptySide({ label }: { label: string }) {
  return <div className="px-4 py-6 text-center text-xs text-dim">{label}</div>;
}

function BookGlyph({ view }: { view: View }) {
  const top = view === "bids" ? "#1fc98e" : "#f6465d";
  const bottom = view === "asks" ? "#f6465d" : "#1fc98e";
  return (
    <svg viewBox="0 0 14 14" className="h-3.5 w-3.5" aria-hidden>
      <rect x="1" y="1.5" width="12" height="4.5" rx="1" fill={top} opacity="0.85" />
      <rect x="1" y="8" width="12" height="4.5" rx="1" fill={bottom} opacity="0.85" />
    </svg>
  );
}
