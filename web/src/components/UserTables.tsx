import { useEffect, useMemo, useState, type ReactNode } from "react";
import type { Trade, UserOrder } from "../lib/api";
import { explorerTx } from "../lib/config";
import { fixed, groupThousands } from "../lib/decimal";
import { cancelAllIx, cancelOrderIx, type OrderSlot } from "../lib/program";
import type { WalletAccount } from "../hooks/useWalletAccount";
import { useSend } from "../hooks/useSend";
import { useMarket } from "../state";
import { ArrowUpRight, Spinner } from "./Icons";

type Tab = "open" | "history" | "trades";

interface Props {
  account: WalletAccount;
  trades: Trade[];
}

export function UserTables({ account, trades }: Props) {
  const { api, market } = useMarket();
  const [tab, setTab] = useState<Tab>("open");
  const [orders, setOrders] = useState<UserOrder[]>([]);
  const owner = account.owner?.toBase58() ?? null;

  // Indexed orders for this wallet; refreshed on a timer and whenever the
  // on-chain account changes.
  useEffect(() => {
    if (!owner) {
      setOrders([]);
      return;
    }
    let alive = true;
    const load = () =>
      api
        .orders(owner, market.address, undefined, 100)
        .then((o) => alive && setOrders(o))
        .catch(() => undefined);
    void load();
    const id = setInterval(load, 3000);
    return () => {
      alive = false;
      clearInterval(id);
    };
  }, [api, market.address, owner, account.openOrders]);

  const slots = account.openOrders?.slots ?? [];
  const myTrades = useMemo(
    () => (owner ? trades.filter((t) => t.taker === owner || t.maker === owner) : []),
    [trades, owner],
  );
  const history = orders.filter((o) => o.status !== "open");

  return (
    <div className="panel flex h-full min-h-[260px] flex-col overflow-hidden">
      <div className="flex items-center gap-1 border-b border-line px-3 py-2">
        <TabButton active={tab === "open"} onClick={() => setTab("open")}>
          Open orders {slots.length > 0 && <Count n={slots.length} />}
        </TabButton>
        <TabButton active={tab === "history"} onClick={() => setTab("history")}>
          Order history
        </TabButton>
        <TabButton active={tab === "trades"} onClick={() => setTab("trades")}>
          My trades {myTrades.length > 0 && <Count n={myTrades.length} />}
        </TabButton>
      </div>
      <div className="min-h-0 flex-1 overflow-auto">
        {!owner ? (
          <Empty>Connect a wallet to see your orders.</Empty>
        ) : tab === "open" ? (
          <OpenOrders account={account} slots={slots} orders={orders} />
        ) : tab === "history" ? (
          <History orders={history} />
        ) : (
          <MyTrades trades={myTrades} owner={owner} />
        )}
      </div>
    </div>
  );
}

function OpenOrders({ account, slots, orders }: { account: WalletAccount; slots: OrderSlot[]; orders: UserOrder[] }) {
  const { units, keys, baseSymbol } = useMarket();
  const { send, busy } = useSend();
  const [pending, setPending] = useState<string | null>(null);
  const byId = useMemo(() => new Map(orders.map((o) => [o.order_id ?? "", o])), [orders]);

  if (slots.length === 0) return <Empty>No open orders. Place one from the order form.</Empty>;

  const cancel = async (slot: OrderSlot) => {
    if (!account.owner) return;
    setPending(slot.orderId.toString());
    const sig = await send([cancelOrderIx(keys, account.owner, slot.orderId)], {
      label: "Cancelling order",
      success: "Order cancelled",
    });
    setPending(null);
    if (sig) account.refresh();
  };

  const cancelAll = async () => {
    if (!account.owner) return;
    const sig = await send([cancelAllIx(keys, account.owner)], {
      label: "Cancelling all orders",
      success: "All orders cancelled",
    });
    if (sig) account.refresh();
  };

  return (
    <table className="w-full text-xs">
      <thead className="sticky top-0 bg-panel">
        <tr className="text-[10.5px] text-dim">
          <Th left>Side</Th>
          <Th>Price</Th>
          <Th>Size ({baseSymbol})</Th>
          <Th>Filled</Th>
          <Th>Type</Th>
          <Th>Placed</Th>
          <th className="px-4 py-2 text-right font-normal">
            <button
              className="rounded-md border border-line-2 px-2 py-0.5 text-[11px] text-muted transition hover:border-sell/50 hover:text-sell disabled:opacity-40"
              onClick={() => void cancelAll()}
              disabled={busy}
            >
              Cancel all
            </button>
          </th>
        </tr>
      </thead>
      <tbody className="num">
        {slots.map((slot) => {
          const o = byId.get(slot.orderId.toString());
          // Filled orders keep their slot until the crank settles the maker.
          const settling = o !== undefined && o.status !== "open";
          const filledPct = o ? (Number(o.filled) / Number(o.size)) * 100 : 0;
          return (
            <tr key={slot.orderId.toString()} className="border-t border-line/60 hover:bg-raised/40">
              <td className={`px-4 py-2 font-sans font-semibold ${slot.side === "bid" ? "text-buy" : "text-sell"}`}>
                {slot.side === "bid" ? "Buy" : "Sell"}
              </td>
              <Td>{fixed(o?.price ?? units.ticksToPrice(slot.priceTicks), units.priceDigits)}</Td>
              <Td>{o ? o.size : "…"}</Td>
              <Td>
                {o ? (
                  <span className="inline-flex items-center gap-2">
                    <span className="h-1 w-12 overflow-hidden rounded-full bg-line-2">
                      <span className="block h-full bg-accent" style={{ width: `${filledPct}%` }} />
                    </span>
                    {filledPct.toFixed(0)}%
                  </span>
                ) : (
                  "—"
                )}
              </Td>
              <Td>{o ? orderType(o.order_type) : "—"}</Td>
              <Td>{o ? new Date(o.placed_at).toLocaleTimeString("en-GB") : "indexing…"}</Td>
              <td className="px-4 py-2 text-right font-sans">
                {settling ? (
                  <span className="text-[11px] text-accent-2" title="Filled; the maker side settles when the event queue is cranked">
                    Settling…
                  </span>
                ) : (
                  <button
                    className="rounded-md px-2 py-0.5 text-[11px] font-medium text-muted transition hover:bg-sell/10 hover:text-sell disabled:opacity-40"
                    onClick={() => void cancel(slot)}
                    disabled={busy}
                  >
                    {pending === slot.orderId.toString() ? <Spinner className="h-3 w-3" /> : "Cancel"}
                  </button>
                )}
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function History({ orders }: { orders: UserOrder[] }) {
  const { config, units } = useMarket();
  if (orders.length === 0) return <Empty>No filled or cancelled orders yet.</Empty>;
  return (
    <table className="w-full text-xs">
      <thead className="sticky top-0 bg-panel">
        <tr className="text-[10.5px] text-dim">
          <Th left>Side</Th>
          <Th>Price</Th>
          <Th>Size</Th>
          <Th>Filled</Th>
          <Th>Type</Th>
          <Th>Status</Th>
          <Th>Time</Th>
          <th className="px-4 py-2" />
        </tr>
      </thead>
      <tbody className="num">
        {orders.map((o) => (
          <tr key={o.id} className="border-t border-line/60 hover:bg-raised/40">
            <td className={`px-4 py-2 font-sans font-semibold ${o.side === "buy" ? "text-buy" : "text-sell"}`}>
              {o.side === "buy" ? "Buy" : "Sell"}
            </td>
            <Td>{fixed(o.price, units.priceDigits)}</Td>
            <Td>{o.size}</Td>
            <Td>{o.filled}</Td>
            <Td>{orderType(o.order_type)}</Td>
            <Td>
              <StatusPill order={o} />
            </Td>
            <Td>{new Date(o.updated_at).toLocaleTimeString("en-GB")}</Td>
            <td className="px-4 py-2 text-right">
              <a
                href={explorerTx(config, o.signature)}
                target="_blank"
                rel="noreferrer"
                className="inline-flex text-dim hover:text-accent"
                title="View transaction"
              >
                <ArrowUpRight />
              </a>
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function MyTrades({ trades, owner }: { trades: Trade[]; owner: string }) {
  const { config, units, quoteSymbol } = useMarket();
  if (trades.length === 0) return <Empty>Your fills on this market appear here.</Empty>;
  return (
    <table className="w-full text-xs">
      <thead className="sticky top-0 bg-panel">
        <tr className="text-[10.5px] text-dim">
          <Th left>Side</Th>
          <Th>Price</Th>
          <Th>Size</Th>
          <Th>Value ({quoteSymbol})</Th>
          <Th>Role</Th>
          <Th>Time</Th>
          <th className="px-4 py-2" />
        </tr>
      </thead>
      <tbody className="num">
        {trades.map((t) => {
          const taker = t.taker === owner;
          // Our side: the taker's side if we took, the opposite if we made.
          const buy = taker ? t.side === "buy" : t.side === "sell";
          return (
            <tr key={t.id} className="border-t border-line/60 hover:bg-raised/40">
              <td className={`px-4 py-2 font-sans font-semibold ${buy ? "text-buy" : "text-sell"}`}>
                {buy ? "Buy" : "Sell"}
              </td>
              <Td>{fixed(t.price, units.priceDigits)}</Td>
              <Td>{t.size}</Td>
              <Td>{groupThousands(Number(t.quote_amount).toFixed(2))}</Td>
              <Td>{taker ? "Taker" : "Maker"}</Td>
              <Td>{new Date(t.time).toLocaleTimeString("en-GB")}</Td>
              <td className="px-4 py-2 text-right">
                <a
                  href={explorerTx(config, t.signature)}
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex text-dim hover:text-accent"
                  title="View transaction"
                >
                  <ArrowUpRight />
                </a>
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

function StatusPill({ order }: { order: UserOrder }) {
  const tone =
    order.status === "filled"
      ? "bg-buy/10 text-buy"
      : order.status === "cancelled"
        ? "bg-sell/10 text-sell"
        : "bg-raised text-muted";
  const label =
    order.status === "closed"
      ? "Expired"
      : order.status === "cancelled" && order.close_reason && order.close_reason !== "owner"
        ? `Cancelled (${order.close_reason.replace("_", " ")})`
        : order.status[0]!.toUpperCase() + order.status.slice(1);
  return <span className={`rounded px-1.5 py-0.5 font-sans text-[10.5px] font-medium ${tone}`}>{label}</span>;
}

function orderType(t: string): string {
  const map: Record<string, string> = {
    limit: "Limit",
    post_only: "Post only",
    immediate_or_cancel: "IOC",
    fill_or_kill: "FOK",
  };
  return map[t] ?? t;
}

function TabButton({ active, onClick, children }: { active: boolean; onClick(): void; children: ReactNode }) {
  return (
    <button
      onClick={onClick}
      className={`relative rounded-md px-3 py-1.5 text-xs font-medium transition ${
        active ? "bg-raised text-text" : "text-muted hover:text-text"
      }`}
    >
      {children}
    </button>
  );
}

function Count({ n }: { n: number }) {
  return <span className="ml-1 rounded-full bg-accent/15 px-1.5 text-[10px] text-accent">{n}</span>;
}

function Th({ children, left }: { children?: ReactNode; left?: boolean }) {
  return <th className={`px-4 py-2 font-normal ${left ? "text-left" : "text-right"}`}>{children}</th>;
}

function Td({ children }: { children: ReactNode }) {
  return <td className="px-4 py-2 text-right text-text/90">{children}</td>;
}

function Empty({ children }: { children: ReactNode }) {
  return <div className="flex h-full min-h-[160px] items-center justify-center text-sm text-dim">{children}</div>;
}
