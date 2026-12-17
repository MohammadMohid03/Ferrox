import { useEffect, useMemo, useState } from "react";
import { ConnectionProvider, WalletProvider, useConnection, useWallet } from "@solana/wallet-adapter-react";
import { WalletModalProvider } from "@solana/wallet-adapter-react-ui";
import { UnsafeBurnerWalletAdapter } from "@solana/wallet-adapter-unsafe-burner";
import { PublicKey } from "@solana/web3.js";
import { Api } from "./lib/api";
import type { AppConfig } from "./lib/config";
import type { ApiMarket } from "./lib/market";
import { marketKeys, TOKEN_PROGRAM_ID } from "./lib/program";
import { useMarketFeed } from "./hooks/useMarketFeed";
import { useWalletAccount } from "./hooks/useWalletAccount";
import {
  MarketProvider,
  TicketProvider,
  ToastProvider,
  makeMarketValue,
  useMarket,
  type MarketContextValue,
} from "./state";
import { AccountPanel, type FundsDialog } from "./components/AccountPanel";
import { Header } from "./components/Header";
import { Logo, Spinner } from "./components/Icons";
import { MarketStats } from "./components/MarketStats";
import { OrderBook } from "./components/OrderBook";
import { OrderForm } from "./components/OrderForm";
import { PriceChart } from "./components/PriceChart";
import { Toasts } from "./components/Toasts";
import { TradesTape } from "./components/TradesTape";
import { UserTables } from "./components/UserTables";

export function App({ config }: { config: AppConfig }) {
  // Phantom, Solflare and other Wallet Standard wallets register
  // themselves. The burner wallet (a throwaway key in this browser) is
  // offered only on localnet, for one-click demos.
  const wallets = useMemo(() => (config.cluster === "localnet" ? [new UnsafeBurnerWalletAdapter()] : []), [config]);
  return (
    <ConnectionProvider endpoint={config.rpcUrl} config={{ commitment: "confirmed" }}>
      <WalletProvider wallets={wallets} autoConnect>
        <WalletModalProvider>
          <ToastProvider>
            <TicketProvider>
              <MarketLoader config={config} />
              <Toasts />
            </TicketProvider>
          </ToastProvider>
        </WalletModalProvider>
      </WalletProvider>
    </ConnectionProvider>
  );
}

type Load =
  | { state: "loading" }
  | { state: "error"; message: string }
  | { state: "empty" }
  | { state: "ready"; markets: ApiMarket[]; value: MarketContextValue };

function MarketLoader({ config }: { config: AppConfig }) {
  const { connection } = useConnection();
  const api = useMemo(() => new Api(config.apiUrl), [config.apiUrl]);
  const [selected, setSelected] = useState<string>(
    () => new URLSearchParams(window.location.search).get("market") ?? config.market,
  );
  const [load, setLoad] = useState<Load>({ state: "loading" });
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let alive = true;
    (async () => {
      try {
        const markets = await api.markets();
        if (!alive) return;
        if (markets.length === 0) {
          setLoad({ state: "empty" });
          return;
        }
        const market = markets.find((m) => m.address === selected) ?? markets[0]!;
        // The token program of each mint is its account owner.
        const mints = await connection.getMultipleAccountsInfo([
          new PublicKey(market.base_mint),
          new PublicKey(market.quote_mint),
        ]);
        const keys = marketKeys(market, mints[0]?.owner ?? TOKEN_PROGRAM_ID, mints[1]?.owner ?? TOKEN_PROGRAM_ID);
        if (alive) setLoad({ state: "ready", markets, value: makeMarketValue(config, api, market, keys) });
      } catch (err) {
        if (alive) setLoad({ state: "error", message: err instanceof Error ? err.message : String(err) });
      }
    })();
    return () => {
      alive = false;
    };
  }, [api, config, connection, selected, attempt]);

  // Keep retrying while the stack is starting.
  useEffect(() => {
    if (load.state !== "error" && load.state !== "empty") return;
    const id = setTimeout(() => setAttempt((a) => a + 1), 4000);
    return () => clearTimeout(id);
  }, [load]);

  if (load.state !== "ready") return <Splash load={load} config={config} />;
  return (
    <MarketProvider value={load.value}>
      <TradeScreen
        markets={load.markets}
        onSelectMarket={(m) => {
          setSelected(m);
          const url = new URL(window.location.href);
          url.searchParams.set("market", m);
          window.history.replaceState(null, "", url);
        }}
      />
    </MarketProvider>
  );
}

function TradeScreen({ markets, onSelectMarket }: { markets: ApiMarket[]; onSelectMarket(m: string): void }) {
  const { api, market } = useMarket();
  const feed = useMarketFeed(api, market.address);
  const account = useWalletAccount();
  const { publicKey } = useWallet();
  const [dialog, setDialog] = useState<FundsDialog>(null);

  const ownTicks = useMemo(
    () => new Set((account.openOrders?.slots ?? []).map((s) => `${s.side}:${s.priceTicks}`)),
    [account.openOrders],
  );

  return (
    <div className="flex min-h-full flex-col">
      <Header connected={feed.connected} markets={markets} onSelectMarket={onSelectMarket} />
      <main className="mx-auto flex w-full max-w-[1680px] flex-1 flex-col gap-3 p-3 lg:px-6">
        <MarketStats lastTrade={feed.lastTrade} trades={feed.trades} />
        <div className="grid gap-3 xl:grid-cols-[minmax(0,1fr)_300px_340px] lg:grid-cols-[minmax(0,1fr)_300px]">
          <div className="h-[460px] xl:h-[540px]">
            <PriceChart lastTrade={feed.lastTrade} />
          </div>
          <div className="h-[460px] lg:h-[540px]">
            <OrderBook bids={feed.bids} asks={feed.asks} lastTrade={feed.lastTrade} ownTicks={ownTicks} />
          </div>
          <div className="flex flex-col gap-3 lg:col-span-2 xl:col-span-1 xl:row-span-2">
            <OrderForm
              account={account}
              bestBid={feed.bids[0]}
              bestAsk={feed.asks[0]}
              onDeposit={() => setDialog("deposit")}
            />
            <AccountPanel account={account} dialog={dialog} setDialog={setDialog} />
          </div>
          <div className="min-h-[300px]">
            <UserTables account={account} trades={feed.trades} />
          </div>
          <div className="h-[300px] xl:h-auto">
            <TradesTape trades={feed.trades} wallet={publicKey?.toBase58() ?? null} />
          </div>
        </div>
      </main>
      <Footer />
    </div>
  );
}

function Footer() {
  const { market, config } = useMarket();
  return (
    <footer className="border-t border-line">
      <div className="mx-auto flex max-w-[1680px] flex-wrap items-center gap-x-6 gap-y-1 px-6 py-3 text-[11px] text-dim">
        <span>
          Ferrox · fully on-chain central limit order book on Solana ·{" "}
          <span className="text-muted">{config.cluster} only, test tokens, not audited</span>
        </span>
        <span className="num ml-auto">market {market.address}</span>
      </div>
    </footer>
  );
}

function Splash({ load, config }: { load: Load; config: AppConfig }) {
  return (
    <div className="flex min-h-full flex-col items-center justify-center gap-5 p-6 text-center">
      <Logo className="h-14 w-14" />
      <div>
        <h1 className="text-2xl font-bold tracking-tight">
          Ferrox <span className="bg-gradient-to-r from-accent to-accent-2 bg-clip-text text-transparent">DEX</span>
        </h1>
        <p className="mt-1 text-sm text-muted">Fully on-chain order book on Solana</p>
      </div>
      {load.state === "loading" && (
        <p className="flex items-center gap-2 text-sm text-muted">
          <Spinner /> Loading markets…
        </p>
      )}
      {load.state === "empty" && (
        <div className="panel max-w-md p-5 text-sm text-muted">
          No markets yet. Start the demo with <code className="num text-text">scripts/demo.sh</code>, which creates
          one; this page retries automatically.
        </div>
      )}
      {load.state === "error" && (
        <div className="panel max-w-md p-5 text-sm">
          <p className="font-medium text-sell">Cannot reach the Ferrox API</p>
          <p className="num mt-1 text-xs text-muted">{config.apiUrl}</p>
          <p className="mt-2 text-xs text-dim">{load.message}</p>
          <p className="mt-3 flex items-center justify-center gap-2 text-xs text-muted">
            <Spinner className="h-3 w-3" /> Retrying…
          </p>
        </div>
      )}
    </div>
  );
}
