# Web trading UI

`web/` is a React + TypeScript single-page app for trading on Ferrox:
live order book, candlestick chart, trade tape and wallet trading on
localnet or devnet.

![Ferrox trading screen](images/ui-trade.png)

## Features

- **Live market data** from the Ferrox API: an order book kept in sync over
  the WebSocket feed (snapshot + sequenced deltas, see [API.md](API.md)),
  the trade tape, and 1m/5m/1h candles that update with every trade.
- **Wallet trading.** Phantom, Solflare and any Wallet Standard wallet;
  on localnet also a one-click burner wallet for demos.
  - Limit (GTC, IOC, FOK), post-only and market orders. A market order is
    an IOC limit capped 5% through the best price.
  - Cancel one order or all orders.
  - Deposit and withdraw between the wallet and the Ferrox account.
  - A guided first run: connect, get test tokens, enable trading (creates
    the `OpenOrders` account and deposits in one transaction).
- **Exact numbers.** Prices and sizes are parsed into ticks and lots with
  `bigint`, using the same lock and fee formulas as `ferrox-core`. Floats
  are used only to draw the chart and depth bars.
- **On-chain truth.** Open orders come from the wallet's `OpenOrders`
  account, read and decoded in the browser, so "Cancel" is offered for
  exactly the orders the program will accept. Details (fill %, order type,
  time) come from the indexer. A filled maker order shows "Settling…" until
  the event queue is cranked.
- **Readable failures.** Program errors are mapped to their messages from
  the IDL; every transaction gets a toast with an explorer link.

## How it talks to the chain

The app imports `idl/ferrox_clob.json` directly. Instruction
discriminators, the program id and error messages come from the IDL, so they
cannot drift from the program. Instructions are encoded by hand
(`src/lib/program.ts`), mirroring `crates/ferrox-client`. There is no
Anchor TypeScript client, so no version coupling with the Rust Anchor
release. Unit tests (`src/lib/lib.test.ts`) pin the byte layouts.

| File | Role |
|---|---|
| `src/lib/program.ts` | PDAs, instruction encoders, `OpenOrders` decoder, error mapping |
| `src/lib/market.ts` | Price/size ↔ ticks/lots, notional, fees, bid lock (as `ferrox-core`) |
| `src/lib/decimal.ts` | Exact decimal parsing and formatting on `bigint` |
| `src/lib/api.ts` | REST client and the reconnecting WebSocket feed |
| `src/hooks/` | Market feed, wallet balances (account subscriptions), transaction sender |
| `src/components/` | Header, stats, chart, order book, trades, order form, account, tables |

## Configuration

The app reads `/config.json` at startup, so one build serves any cluster:

| Field | Meaning |
|---|---|
| `cluster` | `localnet` or `devnet` (explorer links; the burner wallet is localnet-only) |
| `rpcUrl` | Solana RPC for the wallet and account reads |
| `apiUrl` | Ferrox API (REST + `/ws`) |
| `market` | Market opened first (`?market=<address>` overrides it) |
| `baseSymbol`, `quoteSymbol` | Display symbols for that market |
| `faucet` | Show the test-token faucet (`POST /faucet`) |

`ferrox-demo serve` serves the built app, this file and the faucet for the
localnet demo. For another deployment, put a `config.json` next to
`index.html` on any static host.

## Running

```bash
scripts/demo.sh                 # builds web/dist once, then http://127.0.0.1:3000
```

Development, with hot reload (keep `scripts/demo.sh` running for the
market, `/config.json` and `/faucet`; Vite proxies them to port 3000):

```bash
cd web
npm ci
npm run dev                     # http://127.0.0.1:5173
npm test                        # unit tests (vitest)
npm run build                   # typecheck + production build into web/dist
```

## Faucet

`POST /faucet {"owner": "<pubkey>"}` airdrops 5 SOL and mints 100 tSOL and
20,000 tUSDC to the owner's associated token accounts, at most once every
20 s per wallet. It exists only in `ferrox-demo serve`, which checks the
genesis hash and refuses to start against anything but a local validator.
The `t` prefix marks the demo's tokens as test tokens.
