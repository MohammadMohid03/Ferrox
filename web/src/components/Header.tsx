import { WalletMultiButton } from "@solana/wallet-adapter-react-ui";
import type { ApiMarket } from "../lib/market";
import { short, useMarket } from "../state";
import { Logo } from "./Icons";

interface Props {
  connected: boolean;
  markets: ApiMarket[];
  onSelectMarket(address: string): void;
}

export function Header({ connected, markets, onSelectMarket }: Props) {
  const { market, baseSymbol, quoteSymbol, config } = useMarket();
  return (
    <header className="sticky top-0 z-30 border-b border-line bg-bg/80 backdrop-blur-md">
      <div className="mx-auto flex h-16 max-w-[1680px] items-center gap-4 px-4 lg:px-6">
        <a href="/" className="flex items-center gap-2.5">
          <Logo className="h-8 w-8" />
          <span className="hidden text-lg font-bold tracking-tight sm:inline">
            Ferrox
            <span className="ml-1.5 bg-gradient-to-r from-accent to-accent-2 bg-clip-text text-transparent">DEX</span>
          </span>
        </a>

        <div className="mx-2 hidden h-6 w-px bg-line-2 md:block" />

        <div className="flex items-center gap-2 rounded-lg border border-line-2 bg-panel-2 py-1.5 pr-2 pl-1.5">
          <PairIcon />
          {markets.length > 1 ? (
            <select
              className="bg-transparent text-sm font-semibold outline-none"
              value={market.address}
              onChange={(e) => onSelectMarket(e.target.value)}
            >
              {markets.map((m) => (
                <option key={m.address} value={m.address} className="bg-panel-2">
                  {m.address === market.address ? `${baseSymbol} / ${quoteSymbol}` : short(m.address)}
                </option>
              ))}
            </select>
          ) : (
            <span className="text-sm font-semibold whitespace-nowrap">
              {baseSymbol} <span className="text-dim">/</span> {quoteSymbol}
            </span>
          )}
        </div>

        <span className="hidden items-center gap-1.5 rounded-full border border-accent-2/30 bg-accent-2/10 px-2.5 py-1 text-[11px] font-semibold tracking-wide text-accent-2 uppercase sm:inline-flex">
          {config.cluster}
        </span>

        <nav className="ml-4 hidden items-center gap-1 text-sm lg:flex">
          <a className="rounded-md px-3 py-1.5 font-medium text-text" href="/">
            Trade
          </a>
          <a
            className="rounded-md px-3 py-1.5 text-muted transition hover:text-text"
            href="https://github.com/MohammadMohid03/Ferrox"
            target="_blank"
            rel="noreferrer"
          >
            GitHub
          </a>
          <a
            className="rounded-md px-3 py-1.5 text-muted transition hover:text-text"
            href="https://github.com/MohammadMohid03/Ferrox/blob/main/docs/ARCHITECTURE.md"
            target="_blank"
            rel="noreferrer"
          >
            Architecture
          </a>
        </nav>

        <div className="ml-auto flex items-center gap-3">
          <span
            className="hidden items-center gap-2 text-xs text-muted sm:flex"
            title={connected ? "Live feed connected" : "Reconnecting to the feed"}
          >
            <span
              className={`h-2 w-2 rounded-full ${connected ? "animate-pulse-dot bg-buy" : "bg-sell"}`}
            />
            {connected ? "Live" : "Offline"}
          </span>
          <WalletMultiButton />
        </div>
      </div>
    </header>
  );
}

function PairIcon() {
  return (
    <span className="relative flex h-6 w-9 items-center">
      <span className="absolute left-0 h-6 w-6 rounded-full bg-gradient-to-br from-accent to-buy ring-2 ring-panel-2" />
      <span className="absolute left-3.5 h-6 w-6 rounded-full bg-gradient-to-br from-accent-2 to-[#6366f1] ring-2 ring-panel-2" />
    </span>
  );
}
