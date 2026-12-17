import { useEffect, useRef, useState } from "react";
import {
  CandlestickSeries,
  ColorType,
  CrosshairMode,
  HistogramSeries,
  LineStyle,
  createChart,
  type CandlestickData,
  type HistogramData,
  type IChartApi,
  type ISeriesApi,
  type UTCTimestamp,
} from "lightweight-charts";
import type { Resolution, Trade } from "../lib/api";
import { useMarket } from "../state";

const RESOLUTIONS: { id: Resolution; label: string; seconds: number }[] = [
  { id: "1m", label: "1m", seconds: 60 },
  { id: "5m", label: "5m", seconds: 300 },
  { id: "1h", label: "1H", seconds: 3600 },
];

const BUY = "#1fc98e";
const SELL = "#f6465d";

/** Candlestick + volume chart: history from REST, live bars from trades. */
export function PriceChart({ lastTrade }: { lastTrade: Trade | null }) {
  const { api, market, units, baseSymbol, quoteSymbol } = useMarket();
  const host = useRef<HTMLDivElement>(null);
  const chart = useRef<IChartApi | null>(null);
  const candles = useRef<ISeriesApi<"Candlestick"> | null>(null);
  const volume = useRef<ISeriesApi<"Histogram"> | null>(null);
  const lastBar = useRef<CandlestickData<UTCTimestamp> | null>(null);
  const lastVolume = useRef(0);
  const [resolution, setResolution] = useState<Resolution>("1m");
  const [empty, setEmpty] = useState(false);

  // Create the chart once.
  useEffect(() => {
    const el = host.current;
    if (!el) return;
    const c = createChart(el, {
      autoSize: true,
      layout: {
        background: { type: ColorType.Solid, color: "transparent" },
        textColor: "#7a8499",
        fontFamily: "JetBrains Mono Variable, ui-monospace, monospace",
        fontSize: 11,
        attributionLogo: false,
      },
      grid: {
        vertLines: { color: "rgba(37,46,68,0.35)" },
        horzLines: { color: "rgba(37,46,68,0.35)" },
      },
      crosshair: {
        mode: CrosshairMode.Normal,
        vertLine: { color: "#4f5870", style: LineStyle.Dashed, labelBackgroundColor: "#161d2e" },
        horzLine: { color: "#4f5870", style: LineStyle.Dashed, labelBackgroundColor: "#161d2e" },
      },
      rightPriceScale: { borderColor: "#1a2131" },
      timeScale: { borderColor: "#1a2131", timeVisible: true, secondsVisible: false, rightOffset: 4, barSpacing: 14 },
    });
    candles.current = c.addSeries(CandlestickSeries, {
      upColor: BUY,
      downColor: SELL,
      borderUpColor: BUY,
      borderDownColor: SELL,
      wickUpColor: BUY,
      wickDownColor: SELL,
      priceFormat: { type: "price", precision: units.priceDigits, minMove: Number(market.tick_price) || 0.01 },
    });
    volume.current = c.addSeries(HistogramSeries, {
      priceScaleId: "volume",
      priceFormat: { type: "volume" },
      lastValueVisible: false,
      priceLineVisible: false,
    });
    c.priceScale("volume").applyOptions({ scaleMargins: { top: 0.82, bottom: 0 } });
    candles.current.priceScale().applyOptions({ scaleMargins: { top: 0.08, bottom: 0.22 } });
    chart.current = c;
    return () => {
      c.remove();
      chart.current = null;
      candles.current = null;
      volume.current = null;
    };
  }, [units.priceDigits, market.tick_price]);

  // History for the selected resolution, refreshed every minute.
  useEffect(() => {
    let alive = true;
    const load = async () => {
      try {
        const cs = await api.candles(market.address, resolution, 500);
        if (!alive || !candles.current || !volume.current) return;
        const bars: CandlestickData<UTCTimestamp>[] = cs.map((c) => ({
          time: (Date.parse(c.time) / 1000) as UTCTimestamp,
          open: Number(c.open),
          high: Number(c.high),
          low: Number(c.low),
          close: Number(c.close),
        }));
        const vols: HistogramData<UTCTimestamp>[] = cs.map((c, i) => ({
          time: bars[i]!.time,
          value: Number(c.base_volume),
          color: Number(c.close) >= Number(c.open) ? "rgba(31,201,142,0.35)" : "rgba(246,70,93,0.35)",
        }));
        candles.current.setData(bars);
        volume.current.setData(vols);
        lastBar.current = bars.at(-1) ?? null;
        lastVolume.current = Number(cs.at(-1)?.base_volume ?? 0);
        setEmpty(bars.length === 0);
      } catch {
        // keep the current bars
      }
    };
    void load();
    const id = setInterval(load, 60_000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [api, market.address, resolution]);

  // Live bars from the trade feed.
  useEffect(() => {
    if (!lastTrade || !candles.current || !volume.current) return;
    const step = RESOLUTIONS.find((r) => r.id === resolution)?.seconds ?? 60;
    const t = Math.floor(Date.parse(lastTrade.time) / 1000);
    const bucket = (Math.floor(t / step) * step) as UTCTimestamp;
    const price = Number(lastTrade.price);
    const size = Number(lastTrade.size);
    const prev = lastBar.current;
    if (prev && bucket < prev.time) return;
    let bar: CandlestickData<UTCTimestamp>;
    if (prev && prev.time === bucket) {
      bar = { ...prev, high: Math.max(prev.high, price), low: Math.min(prev.low, price), close: price };
      lastVolume.current += size;
    } else {
      const open = prev?.close ?? price;
      bar = { time: bucket, open, high: Math.max(open, price), low: Math.min(open, price), close: price };
      lastVolume.current = size;
    }
    lastBar.current = bar;
    candles.current.update(bar);
    volume.current.update({
      time: bucket,
      value: lastVolume.current,
      color: bar.close >= bar.open ? "rgba(31,201,142,0.35)" : "rgba(246,70,93,0.35)",
    });
    setEmpty(false);
  }, [lastTrade, resolution]);

  return (
    <div className="panel flex h-full min-h-[420px] flex-col overflow-hidden">
      <div className="flex items-center justify-between border-b border-line px-4 py-2.5">
        <div className="flex items-center gap-3">
          <span className="text-sm font-semibold">
            {baseSymbol}/{quoteSymbol}
          </span>
          <div className="flex rounded-lg bg-bg/60 p-0.5">
            {RESOLUTIONS.map((r) => (
              <button
                key={r.id}
                className={`tab ${resolution === r.id ? "tab-active" : ""}`}
                onClick={() => setResolution(r.id)}
              >
                {r.label}
              </button>
            ))}
          </div>
        </div>
        <span className="text-[11px] text-dim">Candles from indexed fills · live</span>
      </div>
      <div className="relative min-h-0 flex-1">
        <div ref={host} className="absolute inset-0" />
        {empty && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-sm text-muted">
            No trades yet — the chart fills in as orders match.
          </div>
        )}
      </div>
    </div>
  );
}
