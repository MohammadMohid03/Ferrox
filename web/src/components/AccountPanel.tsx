import { useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useWallet } from "@solana/wallet-adapter-react";
import { useWalletModal } from "@solana/wallet-adapter-react-ui";
import { groupThousands, parseUnits } from "../lib/decimal";
import {
  createAtaIdempotentIx,
  createOpenOrdersIx,
  depositIx,
  withdrawIx,
} from "../lib/program";
import type { WalletAccount } from "../hooks/useWalletAccount";
import { useSend } from "../hooks/useSend";
import { useMarket, useToasts } from "../state";
import { Check, Cross, Drop, Spinner } from "./Icons";

/** Starter deposit offered when enabling trading (whole tokens). */
const STARTER_BASE = "50";
const STARTER_QUOTE = "10000";
const MIN_SOL = 10_000_000n; // 0.01 SOL for fees and rent

export type FundsDialog = "deposit" | "withdraw" | null;

interface Props {
  account: WalletAccount;
  dialog: FundsDialog;
  setDialog(d: FundsDialog): void;
}

export function AccountPanel({ account, dialog, setDialog }: Props) {
  const { config, units, keys, baseSymbol, quoteSymbol } = useMarket();
  const { connected } = useWallet();
  const { setVisible } = useWalletModal();
  const { send, busy } = useSend();
  const faucet = useFaucet(account);

  const oo = account.openOrders;
  const hasFunds = account.sol >= MIN_SOL && (account.walletBase > 0n || account.walletQuote > 0n);
  const needsTokens = connected && account.loaded && !oo && !hasFunds;

  const enableTrading = async () => {
    if (!account.owner || !account.baseAta || !account.quoteAta) return;
    const base = minBig(parseUnits(STARTER_BASE, units.baseDecimals) ?? 0n, account.walletBase);
    const quote = minBig(parseUnits(STARTER_QUOTE, units.quoteDecimals) ?? 0n, account.walletQuote);
    const ixs = [createOpenOrdersIx(keys, account.owner)];
    if (base > 0n || quote > 0n) {
      ixs.push(depositIx(keys, account.owner, account.baseAta, account.quoteAta, base, quote));
    }
    const sig = await send(ixs, { label: "Enabling trading", success: "Trading enabled" });
    if (sig) account.refresh();
  };

  return (
    <div className="panel p-4">
      <div className="flex items-center justify-between">
        <h3 className="text-[11px] font-semibold tracking-[0.12em] text-muted uppercase">Account</h3>
        {config.faucet && connected && (
          <button
            className="inline-flex items-center gap-1.5 text-xs font-medium text-accent transition hover:brightness-125 disabled:opacity-50"
            onClick={() => void faucet.request()}
            disabled={faucet.busy}
            title="Airdrop SOL and mint test tokens (localnet)"
          >
            {faucet.busy ? <Spinner className="h-3.5 w-3.5" /> : <Drop className="h-3.5 w-3.5" />}
            Faucet
          </button>
        )}
      </div>

      {!connected || !oo ? (
        <ol className="mt-3 space-y-2">
          <Step n={1} done={connected} title="Connect a wallet" hint="Phantom, Solflare or the built-in demo wallet">
            {!connected && (
              <button className="btn-accent w-full" onClick={() => setVisible(true)}>
                Connect wallet
              </button>
            )}
          </Step>
          <Step
            n={2}
            done={connected && hasFunds}
            title="Get test tokens"
            hint={`SOL for fees, plus ${baseSymbol} and ${quoteSymbol}`}
          >
            {needsTokens && config.faucet && (
              <button className="btn-ghost w-full" onClick={() => void faucet.request()} disabled={faucet.busy}>
                {faucet.busy ? <Spinner /> : <Drop />} Request from faucet
              </button>
            )}
          </Step>
          <Step
            n={3}
            done={!!oo}
            title="Enable trading"
            hint={`Creates your Ferrox account and deposits up to ${STARTER_BASE} ${baseSymbol} + ${groupThousands(STARTER_QUOTE)} ${quoteSymbol}`}
          >
            {connected && hasFunds && !oo && (
              <button className="btn-accent w-full" onClick={() => void enableTrading()} disabled={busy}>
                {busy && <Spinner />} Enable trading
              </button>
            )}
          </Step>
        </ol>
      ) : (
        <>
          <table className="mt-3 w-full text-xs">
            <thead>
              <tr className="text-[10.5px] text-dim">
                <th className="pb-1.5 text-left font-normal">Asset</th>
                <th className="pb-1.5 text-right font-normal">Available</th>
                <th className="pb-1.5 text-right font-normal">In orders</th>
                <th className="pb-1.5 text-right font-normal">Wallet</th>
              </tr>
            </thead>
            <tbody className="num">
              <BalanceRow
                symbol={baseSymbol}
                free={units.base(oo.baseFree, 4)}
                locked={units.base(oo.baseLocked, 4)}
                wallet={units.base(account.walletBase, 4)}
              />
              <BalanceRow
                symbol={quoteSymbol}
                free={units.quote(oo.quoteFree, 2)}
                locked={units.quote(oo.quoteLocked, 2)}
                wallet={units.quote(account.walletQuote, 2)}
              />
              <tr className="border-t border-line text-muted">
                <td className="pt-2 font-sans">SOL</td>
                <td className="pt-2 text-right" colSpan={3}>
                  {(Number(account.sol) / 1e9).toFixed(3)} <span className="text-dim">for fees</span>
                </td>
              </tr>
            </tbody>
          </table>
          <div className="mt-3 grid grid-cols-2 gap-2">
            <button className="btn-ghost" onClick={() => setDialog("deposit")}>
              Deposit
            </button>
            <button className="btn-ghost" onClick={() => setDialog("withdraw")}>
              Withdraw
            </button>
          </div>
        </>
      )}

      {dialog &&
        oo &&
        // Portal: the panel's backdrop-filter would otherwise become the
        // containing block of the fixed overlay.
        createPortal(<FundsModal kind={dialog} account={account} onClose={() => setDialog(null)} />, document.body)}
    </div>
  );
}

function BalanceRow({ symbol, free, locked, wallet }: { symbol: string; free: string; locked: string; wallet: string }) {
  return (
    <tr>
      <td className="py-1 font-sans font-medium">{symbol}</td>
      <td className="py-1 text-right">{groupThousands(free)}</td>
      <td className="py-1 text-right text-muted">{groupThousands(locked)}</td>
      <td className="py-1 text-right text-muted">{groupThousands(wallet)}</td>
    </tr>
  );
}

function Step({
  n,
  done,
  title,
  hint,
  children,
}: {
  n: number;
  done: boolean;
  title: string;
  hint: string;
  children?: ReactNode;
}) {
  return (
    <li className={`rounded-lg border p-3 transition ${done ? "border-buy/25 bg-buy/5" : "border-line-2 bg-bg/40"}`}>
      <div className="flex items-start gap-3">
        <span
          className={`flex h-6 w-6 shrink-0 items-center justify-center rounded-full text-xs font-bold ${
            done ? "bg-buy text-bg" : "bg-raised text-muted"
          }`}
        >
          {done ? <Check className="h-3.5 w-3.5" /> : n}
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-medium">{title}</p>
          <p className="text-[11px] text-muted">{hint}</p>
        </div>
      </div>
      {children && <div className="mt-2.5">{children}</div>}
    </li>
  );
}

// ---------------------------------------------------------------- deposit / withdraw

function FundsModal({
  kind,
  account,
  onClose,
}: {
  kind: "deposit" | "withdraw";
  account: WalletAccount;
  onClose(): void;
}) {
  const { units, keys, baseSymbol, quoteSymbol } = useMarket();
  const { send, busy } = useSend();
  const [base, setBase] = useState("");
  const [quote, setQuote] = useState("");
  const oo = account.openOrders;

  const maxBase = kind === "deposit" ? account.walletBase : (oo?.baseFree ?? 0n);
  const maxQuote = kind === "deposit" ? account.walletQuote : (oo?.quoteFree ?? 0n);
  const b = base ? parseUnits(base, units.baseDecimals) : 0n;
  const q = quote ? parseUnits(quote, units.quoteDecimals) : 0n;
  const invalid = b === null || q === null;
  const tooMuch = !invalid && (b! > maxBase || q! > maxQuote);
  const nothing = !invalid && b === 0n && q === 0n;

  const submit = async () => {
    if (!account.owner || !account.baseAta || !account.quoteAta || invalid) return;
    const ixs =
      kind === "deposit"
        ? [depositIx(keys, account.owner, account.baseAta, account.quoteAta, b!, q!)]
        : [
            // The destination accounts may not exist yet.
            createAtaIdempotentIx(account.owner, account.baseAta, account.owner, keys.baseMint, keys.baseTokenProgram),
            createAtaIdempotentIx(account.owner, account.quoteAta, account.owner, keys.quoteMint, keys.quoteTokenProgram),
            withdrawIx(keys, account.owner, account.baseAta, account.quoteAta, b!, q!),
          ];
    const label = kind === "deposit" ? "Depositing" : "Withdrawing";
    const sig = await send(ixs, { label, success: kind === "deposit" ? "Deposited" : "Withdrawn" });
    if (sig) {
      account.refresh();
      onClose();
    }
  };

  return (
    <div className="fixed inset-0 z-40 flex items-center justify-center bg-black/60 p-4 backdrop-blur-sm" onClick={onClose}>
      <div className="panel w-full max-w-sm p-5 shadow-2xl" onClick={(e) => e.stopPropagation()}>
        <div className="flex items-center justify-between">
          <h3 className="text-base font-semibold">{kind === "deposit" ? "Deposit to Ferrox" : "Withdraw to wallet"}</h3>
          <button className="text-dim hover:text-text" onClick={onClose} aria-label="Close">
            <Cross />
          </button>
        </div>
        <p className="mt-1 text-xs text-muted">
          {kind === "deposit"
            ? "Moves tokens from your wallet into your Ferrox account, where orders can use them."
            : "Moves free balance (not locked in orders) back to your wallet."}
        </p>
        <div className="mt-4 space-y-3">
          <AmountField
            label={baseSymbol}
            value={base}
            onChange={setBase}
            max={units.base(maxBase)}
            maxLabel={groupThousands(units.base(maxBase, 4))}
          />
          <AmountField
            label={quoteSymbol}
            value={quote}
            onChange={setQuote}
            max={units.quote(maxQuote)}
            maxLabel={groupThousands(units.quote(maxQuote, 2))}
          />
        </div>
        {(invalid || tooMuch) && (
          <p className="mt-3 text-xs text-sell">{invalid ? "Enter valid amounts" : "Amount exceeds the available balance"}</p>
        )}
        <button
          className="btn-accent mt-5 w-full py-2.5"
          disabled={busy || invalid || tooMuch || nothing}
          onClick={() => void submit()}
        >
          {busy && <Spinner />}
          {kind === "deposit" ? "Deposit" : "Withdraw"}
        </button>
      </div>
    </div>
  );
}

function AmountField({
  label,
  value,
  onChange,
  max,
  maxLabel,
}: {
  label: string;
  value: string;
  onChange(v: string): void;
  max: string;
  maxLabel: string;
}) {
  return (
    <div>
      <div className="mb-1 flex justify-between text-[11px] text-muted">
        <span>{label}</span>
        <button className="hover:text-text" onClick={() => onChange(max === "0" ? "" : max)}>
          Max <span className="num text-text">{maxLabel}</span>
        </button>
      </div>
      <label className="field">
        <input inputMode="decimal" placeholder="0" value={value} onChange={(e) => onChange(e.target.value)} />
        <span className="ml-2 text-xs text-dim">{label}</span>
      </label>
    </div>
  );
}

// ---------------------------------------------------------------- faucet

function useFaucet(account: WalletAccount) {
  const { baseSymbol, quoteSymbol } = useMarket();
  const toasts = useToasts();
  const [busy, setBusy] = useState(false);
  const request = async () => {
    if (!account.owner) return;
    setBusy(true);
    const id = toasts.push({ kind: "pending", title: "Requesting test tokens" });
    try {
      const res = await fetch("/faucet", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ owner: account.owner.toBase58() }),
      });
      const body = (await res.json().catch(() => ({}))) as {
        error?: string;
        sol?: string;
        base?: string;
        quote?: string;
      };
      if (!res.ok) throw new Error(body.error ?? `faucet returned ${res.status}`);
      toasts.update(id, {
        kind: "success",
        title: "Test tokens received",
        body: `${body.sol} SOL · ${body.base} ${baseSymbol} · ${groupThousands(body.quote ?? "")} ${quoteSymbol}`,
      });
      account.refresh();
    } catch (err) {
      toasts.update(id, {
        kind: "error",
        title: "Faucet request failed",
        body: err instanceof Error ? err.message : String(err),
      });
    } finally {
      setBusy(false);
    }
  };
  return { request, busy };
}

function minBig(a: bigint, b: bigint): bigint {
  return a < b ? a : b;
}
