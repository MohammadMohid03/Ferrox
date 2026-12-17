import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useWallet } from "@solana/wallet-adapter-react";
import { useWalletModal } from "@solana/wallet-adapter-react-ui";
import type { Level } from "../lib/api";
import { fixed, groupThousands } from "../lib/decimal";
import { placeOrderIx, type OrderType, type Side } from "../lib/program";
import type { WalletAccount } from "../hooks/useWalletAccount";
import { useSend } from "../hooks/useSend";
import { useMarket, useTicket } from "../state";
import { Spinner } from "./Icons";

type Kind = "limit" | "market" | "postOnly";
type Tif = "gtc" | "ioc" | "fok";

/** Market orders are IOC limits at most this far through the best price. */
const MARKET_SLIPPAGE_BPS = 500n;
const MAX_FILLS = 24;

interface Props {
  account: WalletAccount;
  bestBid: Level | undefined;
  bestAsk: Level | undefined;
  onDeposit(): void;
}

export function OrderForm({ account, bestBid, bestAsk, onDeposit }: Props) {
  const { units, keys, baseSymbol, quoteSymbol } = useMarket();
  const { ticket } = useTicket();
  const { connected } = useWallet();
  const { setVisible } = useWalletModal();
  const { send, busy } = useSend();

  const [side, setSide] = useState<Side>("bid");
  const [kind, setKind] = useState<Kind>("limit");
  const [tif, setTif] = useState<Tif>("gtc");
  const [price, setPrice] = useState("");
  const [size, setSize] = useState("");
  const [pct, setPct] = useState(0);

  // Clicking a price in the book or tape fills the price field (only new
  // clicks: the nonce changes on each one).
  const clickNonce = ticket?.nonce;
  useEffect(() => {
    if (clickNonce === undefined || !ticket) return;
    setPrice(ticket.price);
    setKind((k) => (k === "market" ? "limit" : k));
  }, [clickNonce]);

  // Prefill the best price on the chosen side, once per side switch.
  const prefilled = useRef<Side | null>(null);
  useEffect(() => {
    if (prefilled.current === side) return;
    const best = side === "bid" ? bestBid : bestAsk;
    if (!best) return;
    prefilled.current = side;
    setPrice(best.price);
  }, [bestBid, bestAsk, side]);

  const oo = account.openOrders;
  const free = side === "bid" ? (oo?.quoteFree ?? 0n) : (oo?.baseFree ?? 0n);
  const feeBps = units.takerBps > units.makerBps ? units.takerBps : units.makerBps;

  const order = useMemo(() => {
    const lots = units.sizeToLots(size || "0") ?? null;
    let ticks: bigint | null;
    if (kind === "market") {
      const best = side === "bid" ? bestAsk : bestBid;
      if (!best) ticks = null;
      else {
        const b = BigInt(best.price_ticks);
        ticks = side === "bid" ? (b * (10_000n + MARKET_SLIPPAGE_BPS)) / 10_000n : (b * (10_000n - MARKET_SLIPPAGE_BPS)) / 10_000n;
        if (ticks < 1n) ticks = 1n;
      }
    } else {
      ticks = units.priceToTicks(price || "0");
    }
    const ok = lots !== null && lots > 0n && ticks !== null && ticks > 0n;
    // Conservative lock: the order may take (taker fee) or rest (maker fee).
    const notional = ok ? units.notional(ticks!, lots!) : 0n;
    const fee = ok ? units.fee(notional, feeBps) : 0n;
    const lock = ok ? (side === "bid" ? notional + fee : units.askLock(lots!)) : 0n;
    return { lots, ticks, ok, notional, fee, lock };
  }, [units, size, price, kind, side, bestAsk, bestBid, feeBps]);

  // Slider: fraction of the free balance.
  const applyPct = (p: number) => {
    setPct(p);
    if (free === 0n) {
      setSize("");
      return;
    }
    const budget = (free * BigInt(p)) / 100n;
    let lots: bigint;
    if (side === "ask") lots = budget / units.lotSize;
    else {
      const ticks = kind === "market" ? order.ticks : units.priceToTicks(price || "0");
      if (!ticks || ticks <= 0n) return;
      const perLot = units.notional(ticks, 1n);
      lots = (budget * 10_000n) / (perLot * (10_000n + feeBps));
    }
    setSize(lots > 0n ? units.lotsToSize(lots) : "");
  };

  const problem = (() => {
    if (!connected) return null;
    if (!oo) return "Enable trading first";
    if (kind === "market" && order.ticks === null) return `No ${side === "bid" ? "asks" : "bids"} to match`;
    if (kind !== "market" && price && order.ticks === null) return "Invalid price";
    if (size && (order.lots === null || order.lots === 0n)) return `Minimum size is ${units.market.min_size}`;
    if (order.ok && order.lock > free) return `Not enough ${side === "bid" ? quoteSymbol : baseSymbol} in Ferrox`;
    return null;
  })();

  const submit = async () => {
    if (!account.owner || !order.ok) return;
    const orderType: OrderType =
      kind === "market" ? "ioc" : kind === "postOnly" ? "postOnly" : tif === "gtc" ? "limit" : tif;
    const verb = side === "bid" ? "Buy" : "Sell";
    const sig = await send(
      [
        placeOrderIx(keys, account.owner, {
          side,
          priceTicks: order.ticks!,
          lots: order.lots!,
          orderType,
          clientOrderId: BigInt(Date.now()),
          maxFills: MAX_FILLS,
        }),
      ],
      {
        label: `${verb} ${units.lotsToSize(order.lots!)} ${baseSymbol}`,
        success: `${verb} order placed`,
      },
    );
    if (sig) {
      setSize("");
      setPct(0);
      account.refresh();
    }
  };

  const isBid = side === "bid";
  const effectivePrice = order.ticks ? units.ticksToPrice(order.ticks) : null;

  return (
    <div className="panel p-4">
      <div className="grid grid-cols-2 gap-1 rounded-lg bg-bg/60 p-1">
        <button
          className={`rounded-md py-2 text-sm font-semibold transition ${
            isBid ? "bg-buy text-bg shadow-[0_0_20px_-6px_rgb(31_201_142/0.7)]" : "text-muted hover:text-text"
          }`}
          onClick={() => setSide("bid")}
        >
          Buy
        </button>
        <button
          className={`rounded-md py-2 text-sm font-semibold transition ${
            !isBid ? "bg-sell text-white shadow-[0_0_20px_-6px_rgb(246_70_93/0.7)]" : "text-muted hover:text-text"
          }`}
          onClick={() => setSide("ask")}
        >
          Sell
        </button>
      </div>

      <div className="mt-3 flex items-center justify-between">
        <div className="flex gap-1">
          {(
            [
              ["limit", "Limit"],
              ["market", "Market"],
              ["postOnly", "Post only"],
            ] as [Kind, string][]
          ).map(([k, label]) => (
            <button key={k} className={`tab ${kind === k ? "tab-active" : ""}`} onClick={() => setKind(k)}>
              {label}
            </button>
          ))}
        </div>
        {kind === "limit" && (
          <select
            value={tif}
            onChange={(e) => setTif(e.target.value as Tif)}
            className="rounded-md border border-line-2 bg-panel-2 px-1.5 py-1 text-xs text-muted outline-none"
            title="Time in force"
          >
            <option value="gtc">GTC</option>
            <option value="ioc">IOC</option>
            <option value="fok">FOK</option>
          </select>
        )}
      </div>

      <div className="mt-3 space-y-2.5">
        <label className="field">
          <span className="text-xs whitespace-nowrap text-muted">Price</span>
          {kind === "market" ? (
            <input value="Best available" disabled className="!text-muted" />
          ) : (
            <input
              inputMode="decimal"
              placeholder="0.00"
              value={price}
              onChange={(e) => setPrice(e.target.value)}
            />
          )}
          <span className="ml-2 text-xs text-dim">{quoteSymbol}</span>
        </label>
        <label className="field">
          <span className="text-xs whitespace-nowrap text-muted">Size</span>
          <input
            inputMode="decimal"
            placeholder={units.market.min_size}
            value={size}
            onChange={(e) => {
              setSize(e.target.value);
              setPct(0);
            }}
          />
          <span className="ml-2 text-xs text-dim">{baseSymbol}</span>
        </label>

        <div className="px-0.5 pt-1">
          <input
            type="range"
            min={0}
            max={100}
            step={1}
            value={pct}
            onChange={(e) => applyPct(Number(e.target.value))}
            className={`w-full ${isBid ? "accent-buy" : "accent-sell"}`}
            disabled={!oo}
          />
          <div className="mt-1 flex justify-between">
            {[0, 25, 50, 75, 100].map((p) => (
              <button
                key={p}
                className="text-[10.5px] text-dim transition hover:text-text disabled:opacity-40"
                onClick={() => applyPct(p)}
                disabled={!oo}
              >
                {p}%
              </button>
            ))}
          </div>
        </div>
      </div>

      <dl className="mt-3 space-y-1.5 rounded-lg bg-bg/50 px-3 py-2.5 text-xs">
        <Row label="Available">
          <span className="num">
            {groupThousands(isBid ? units.quote(free, 2) : units.base(free, 4))} {isBid ? quoteSymbol : baseSymbol}
          </span>
          {connected && oo && (
            <button className="ml-2 text-accent hover:underline" onClick={onDeposit}>
              Deposit
            </button>
          )}
        </Row>
        <Row label={kind === "market" ? "Price limit" : "Order price"}>
          <span className="num">{effectivePrice ? `${fixed(effectivePrice, units.priceDigits)} ${quoteSymbol}` : "—"}</span>
        </Row>
        <Row label={kind === "market" ? "Max total" : "Total"}>
          <span className="num">
            {order.ok ? `${groupThousands(units.quote(order.notional, 4))} ${quoteSymbol}` : "—"}
          </span>
        </Row>
        <Row label={`Max fee (${Number(feeBps) / 100}%)`}>
          <span className="num">{order.ok ? `${units.quote(order.fee, 6)} ${quoteSymbol}` : "—"}</span>
        </Row>
      </dl>

      {!connected ? (
        <button className="btn-accent mt-4 w-full py-3" onClick={() => setVisible(true)}>
          Connect wallet
        </button>
      ) : (
        <button
          className={`btn mt-4 w-full py-3 ${
            isBid ? "bg-buy text-bg hover:brightness-110" : "bg-sell text-white hover:brightness-110"
          }`}
          disabled={busy || !order.ok || problem !== null}
          onClick={() => void submit()}
        >
          {busy && <Spinner />}
          {problem ?? `${isBid ? "Buy" : "Sell"} ${baseSymbol}`}
        </button>
      )}
      <p className="mt-2.5 text-center text-[10.5px] text-dim">
        Matched on-chain by the Ferrox program · fills settle via the event-queue crank
      </p>
    </div>
  );
}

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between">
      <dt className="text-muted">{label}</dt>
      <dd className="flex items-center text-text">{children}</dd>
    </div>
  );
}
