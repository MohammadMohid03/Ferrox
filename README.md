# Ferrox

Ferrox is a fully on-chain central limit order book DEX on Solana, written
in Rust with Anchor, plus the production-style stack around it. Orders match
on-chain against a zero-copy critbit book with price-time priority, fills
settle through a permissionless event-queue crank, an indexer streams every
event into PostgreSQL without gaps, an axum API serves REST and WebSocket
market data, and a market-making bot quotes, skews for inventory and
manages risk on devnet or localnet. A React trading UI ties it together:
live order book, candlestick chart and wallet trading. The matching engine is one plain Rust
crate shared by the program and the off-chain services, so the exact code
that runs on-chain is unit-tested, property-tested, fuzzed and benchmarked
natively.

> **Devnet / localnet only.** Ferrox is a portfolio and research project. It
> is not audited, is never deployed to mainnet, and its tooling refuses to
> use real funds.

```mermaid
flowchart LR
    subgraph clients[Clients]
        SDK[ferrox-client SDK]
        BOT[ferrox-bot<br/>market maker / paper arb]
    end
    subgraph chain[Solana validator]
        PROG[ferrox_clob program<br/>Anchor + ferrox-core]
        BOOK[(BookSide x2<br/>critbit, zero-copy)]
        EQ[(EventQueue<br/>ring buffer)]
        OO[(OpenOrders PDAs<br/>+ vaults)]
    end
    CRANK[crank<br/>consume_events]
    IDX[ferrox-indexer]
    PG[(PostgreSQL)]
    API[ferrox-api<br/>REST + WebSocket]

    SDK -- place / cancel / deposit --> PROG
    BOT -- quotes: cancel_all + post-only --> PROG
    PROG --> BOOK
    PROG -- maker fills / outs --> EQ
    PROG -- taker settled --> OO
    CRANK -- permissionless --> PROG
    EQ -. popped by crank .-> OO
    PROG -- self-CPI events --> IDX
    IDX -- one DB tx per Solana tx --> PG
    PG -- LISTEN / NOTIFY --> API
    API -- trades, book, candles --> BOT
```

![Ferrox trading UI](docs/images/ui-trade.png)

Data flow, step by step: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md#data-flow-client--program--event-queue--crank--indexer--api--bot).

## Quickstart

Needs Docker, plus Rust 1.100.1, Agave 4.4.x and Anchor 1.2.2 on Linux or
WSL ([full setup](#building-and-testing)).

```bash
docker compose up --build --wait     # validator + program, Postgres, indexer (:9100), API (:8080)
scripts/demo.sh                      # seed a market, run the bot, a taker and the web UI
```

Then open **http://127.0.0.1:3000**. Connect a wallet (the built-in burner
wallet works with no setup), press **Faucet** for test tokens, **Enable
trading**, and place orders against the market maker. See
[docs/WEB.md](docs/WEB.md).

`scripts/demo.sh` starts the compose stack itself if it is not running, so
the second line alone is enough. It:

1. creates two test mints and a market on the local validator, and funds a
   bot wallet and a taker wallet (localnet airdrops; it refuses any other
   cluster);
2. starts `ferrox-bot mm --live` quoting a 3-level ladder around a fixed
   reference price of 150;
3. starts a taker that sends random IOC orders every ~1.2 s;
4. serves the web trading UI on port 3000, with a localnet faucet;
5. prints every trade from the API's WebSocket feed, and every 5 s the bot's
   inventory, PnL, quote count and fill rate from its Prometheus metrics.

```
time       side        size      price   maker
15:27:33   BUY         0.016     150.08   bot
15:27:34   SELL        0.009     149.79   bot
15:27:36   SELL         0.03     149.76   bot
  ── bot: inventory +109 lots | pnl +0.0291 | quotes 78 | fill rate 14.0% ──
```

Ctrl-C stops everything: the bot cancels its quotes first, then the stack
is removed (`KEEP=1` keeps it running). `DEMO_SECONDS=75 scripts/demo.sh`
stops by itself, which suits a 60–90 second screen recording. Generated
keypairs and configs go to `demo/` (git-ignored). Building the UI the first
time needs Node.js 20+; `NO_WEB=1` skips it.

## Numbers

**On-chain compute units** (LiteSVM, release SBF build;
[all rows](docs/BENCHMARKS.md#on-chain-compute-units)):

| Instruction | CU |
|---|---:|
| place_order: post | 10,351 |
| place_order: take 1 fill | 11,463 |
| place_order: take 16 fills | 24,956 |
| place_order: take 64 fills | 67,227 |
| cancel_order | 8,094 |
| consume_events: 16 events | 20,617 |
| deposit / withdraw (base + quote) | 18,962 / 19,015 |

**Off-chain engine** (criterion, `ferrox-core`;
[method and all rows](docs/BENCHMARKS.md#off-chain-engine-criterion)):

| Operation | Time |
|---|---:|
| critbit lookup, 511-order side | 25 ns |
| critbit insert + remove, 511-order side | 105 ns |
| post an order into a 511-order book (then cancel) | 46 ns |
| take 64 levels (matching + events) | 2.7 µs (23.5 M fills/s) |
| fee with round-up | 0.9 ns |

i5-13420H, WSL2, Rust 1.100.1.

## Security

The threat model, with the mitigation and test for each threat, is in
[docs/SECURITY.md](docs/SECURITY.md). In short:

- Every account is validated against the market; PDAs are re-derived, and
  vaults are owned by a market-authority PDA.
- Checked fixed-point math with newtypes; fees round up and locks never
  drift. Matching is two-phase, so a failed order changes nothing.
- Fuzzed with Trident: 2 million random flows with conservation checks
  (vaults = balances + fees), and a bounded campaign on every CI run.
- The bot refuses mainnet (genesis-hash check plus a type-level proof
  needed to build the signer), loads keys from a file path only and keeps
  URLs and API keys in `secrecy` types.
- `cargo deny` and `cargo audit` in CI; every accepted advisory is
  justified in `deny.toml`.

## Status

| Phase | Scope | State |
|---|---|---|
| 1 | Anchor CLOB program, shared matching engine, LiteSVM tests, property tests, CU benchmarks, threat model | **Done** |
| 2 | Indexer, REST/WebSocket API, observability, docker-compose end-to-end test | **Done** |
| 3 | Market-making and arbitrage bot (devnet / paper trading) | **Done** |
| 4 | Trident fuzzing, criterion benches, CI, docs, demo | **Done** |

## What Phase 1 delivers

- **Order book.** Zero-copy critbit tree, 512 orders per side, price-time
  priority. Fill and out events go to a ring-buffer queue that a
  permissionless crank settles.
- **Orders.**
  - Types: limit, post-only, IOC and fill-or-kill.
  - Client order ids.
  - Three self-trade-prevention modes.
  - A bounded match limit.
  - Full-book eviction.
- **Funds.** Deposit-first accounting in per-user `OpenOrders` PDAs, with
  vaults owned by a market-authority PDA. Supports SPL Token and Token-2022
  (extension allowlist).
- **Correctness.**
  - Checked fixed-point math with newtypes.
  - Fees round up; locks are computed so partial fills never drift.
  - Matching is two-phase, so a failed order changes nothing.
  - Every account is validated against the market.
- **Tests: 79.**
  - 35 native engine tests, including property tests against a `BTreeMap`
    model and random order flow.
  - 44 LiteSVM tests against the compiled program: every instruction, every
    error path, partial fills, multi-level sweeps, STP, fees, cancel races,
    and an on-chain property test.
- **Measured.** Per-instruction compute units, before and after
  optimisation, in [docs/BENCHMARKS.md](docs/BENCHMARKS.md). A 16-maker
  sweep costs about 28.5k CU.

## What Phase 2 delivers

- **Complete events.** Book-changing events moved from logs, which are
  truncated at 10 KB, to authenticated self-CPI events. One `OrderPlaced`
  carries all of an order's fills; a 64-fill sweep (67k CU) arrives intact.
  Forged events are rejected on-chain.
- **`ferrox-indexer`.**
  - Gap-free ingestion: `getSignaturesForAddress` from a stored cursor,
    with `logsSubscribe` only as a wake-up signal. It backfills after any
    restart.
  - Idempotent: dedupe on `(signature, event_index)`, one atomic database
    transaction per Solana transaction.
  - Maintains `markets`, `orders`, `fills`, 1m/5m/1h `candles` and book
    deltas in PostgreSQL. Every query is checked against the schema at
    compile time (sqlx, with a committed offline cache).
  - Reconciles its book against the on-chain `BookSide` accounts.
- **`ferrox-api`** (axum).
  - REST endpoints for markets, orderbook, trades, candles and user orders,
    with keyset pagination, input validation and structured errors.
  - WebSocket `book` and `trades` channels, with gap-free snapshot and
    delta sequencing fed by Postgres LISTEN/NOTIFY.
  - CORS, per-IP rate limiting, timeouts, request ids, and an OpenAPI spec
    generated from the code.
  - Exact decimal strings, never floats.
- **Observability.** Tracing spans per request and per slot. Prometheus
  metrics for ingest lag (slots), events/s, apply time, RPC errors, book
  mismatches and API latency histograms.
- **Tests.**
  - 10 database tests (`#[sqlx::test]`, a fresh database each): trading
    sequences, idempotent replay, backfill with retry, every endpoint,
    errors, rate limits, the live feed.
  - Unit tests for decoding, candles and price formatting.
  - A docker-compose end-to-end test: validator + program + indexer + API.
    It places orders through the SDK and asserts the API reflects them.

## What Phase 3 delivers

- **`ferrox-bot` market maker** (`mm --live` on devnet/localnet, or
  `mm --paper`).
  - Quotes a ladder around a reference price: Pyth SOL/USD on devnet, a
    fixed price, or the Ferrox mid. It skews for inventory and is
    configurable for spread, levels and size.
  - Re-quotes on a timer, on price moves and on fills. Each re-quote is one
    atomic `cancel_all` + post-only transaction, and the bot cranks its own
    fills.
- **Paper arbitrage** (`arb`). Compares the Ferrox book with live Jupiter
  quotes in both directions after taker fees and transaction cost. It logs
  JSON lines and simulates PnL. It has no signer, so it cannot trade.
- **Transaction pipeline.**
  - Simulate, then set the CU limit to simulated units plus a margin.
  - The priority fee is a percentile of recent fees.
  - The same transaction is re-sent until it confirms; it is re-signed only
    after its blockhash expires.
  - Optional Jito bundles (`--features jito`, mainnet URLs refused).
- **Risk controls.** Max position, max order notional, balance caps that
  use the program's exact lock math, a drawdown stop, and a kill switch
  (Ctrl-C or a file). The bot refuses to sign on mainnet: it checks the
  genesis hash, and a type-level proof is required to build the executor.
- **Config.** TOML plus `FERROX_BOT__*` environment overrides. URLs and API
  keys are `secrecy` strings, and the signer is a keypair file path only.
- **Metrics.** Quotes placed, fill rate, inventory, PnL, drawdown, halts,
  transaction outcomes and latency, priority fee, arbitrage edge and PnL.
- **Tests.**
  - 47 unit and property tests (45 without `jito`), including a mock RPC, a fake venue, and
    mock Jupiter and Jito servers.
  - An end-to-end test where the bot trades against the real program on
    the compose validator.

See [docs/BOT.md](docs/BOT.md) for the bot.

## Web trading UI

- **Trading screen** (`web/`, React + TypeScript + Tailwind): candlestick
  chart with volume (TradingView Lightweight Charts), live order book with
  depth bars and spread, trade tape, 24h stats.
- **Wallet trading** on localnet/devnet: Phantom, Solflare or a burner
  wallet; limit, post-only, IOC, FOK and market orders; cancel and cancel
  all; deposit and withdraw; a three-step guided onboarding with a faucet.
- **Exact and in sync with the program.** `bigint` math with the program's
  lock and fee formulas; discriminators and errors read from the IDL; open
  orders decoded from the on-chain account; byte layouts pinned by tests.
- **Runs in the demo.** `ferrox-demo serve` hosts the app, its runtime
  config and a localnet-only test-token faucet.

<table>
  <tr>
    <td width="50%"><img src="docs/images/ui-onboarding.png" alt="First visit: guided onboarding"><br><sub>First visit: connect, faucet, enable trading</sub></td>
    <td width="50%"><img src="docs/images/ui-my-trades.png" alt="My trades tab"><br><sub>Fills by role (maker/taker) with explorer links</sub></td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/ui-deposit.png" alt="Deposit dialog"><br><sub>Deposit and withdraw between wallet and account</sub></td>
    <td width="50%" align="center"><img src="docs/images/ui-mobile.png" alt="Mobile layout" width="45%"><br><sub>Responsive down to phone width</sub></td>
  </tr>
</table>

Details: [docs/WEB.md](docs/WEB.md).

## What Phase 4 delivers

- **Fuzzing.** Trident targets for `place_order`, `cancel_order`,
  `consume_events` and `withdraw` against the compiled program, with
  conservation, book and lock invariants checked after every flow and every
  iteration ([details](docs/ARCHITECTURE.md#fuzzing)). 2 million flows, no
  failures.
- **Benchmarks.** criterion benches for the critbit tree, matching and
  fixed-point math, published with machine and toolchain details in
  [docs/BENCHMARKS.md](docs/BENCHMARKS.md#off-chain-engine-criterion).
- **CI** (`.github/workflows/ci.yml`, checked with actionlint):
  - `cargo fmt --check` and `clippy -D warnings`, with and without `jito`;
  - unit, property and database tests against a Postgres service;
  - `anchor build` + `anchor test`;
  - the docker-compose end-to-end tests;
  - a bounded Trident run;
  - `cargo deny` + `cargo audit`;
  - the web UI's typecheck, unit tests and build.
- **Demo.** `scripts/demo.sh` and the `ferrox-demo` crate (`seed`, `taker`,
  `watch`): one command from an empty machine to a market maker trading
  live on localnet.
- **Docs.** This README, the end-to-end data flow and testing strategy in
  [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), and fuzzing and supply-chain
  notes in [docs/SECURITY.md](docs/SECURITY.md).
- **Fixed along the way.** The WebSocket `trade` message now carries
  `taker`, `maker` and `quote_amount`, as [docs/API.md](docs/API.md) always
  said it did. The service image no longer downloads toolchain components
  on every build, which made `docker compose up --build` fail on flaky
  networks.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the design,
[docs/API.md](docs/API.md) for the API and metrics, and
[docs/SECURITY.md](docs/SECURITY.md) for the threat model.

## Layout

```
crates/ferrox-core     order book engine (no Solana deps, forbid(unsafe_code))
crates/ferrox-client   PDA helpers, instruction builders, event decoder
crates/ferrox-indexer  RPC → PostgreSQL indexer
crates/ferrox-api      REST + WebSocket API (axum)
crates/ferrox-bot      market maker, paper arbitrage, transaction pipeline
crates/ferrox-e2e      docker-compose end-to-end tests (SDK → API, bot → program)
crates/ferrox-demo     localnet demo: seed a market, taker, live trades, web server + faucet
web                    React trading UI (order book, chart, wallet trading)
trident-tests          Trident fuzz targets (separate workspace, Agave 2.x SVM)
.github                CI workflow and setup actions
config                 example bot configuration
programs/ferrox_clob   Anchor program
tests                  LiteSVM integration tests
migrations             PostgreSQL schema (sqlx)
.sqlx                  sqlx offline query cache (committed)
docker                 validator and service images
idl                    generated Anchor IDL (JSON + TypeScript)
docs                   architecture, API, bot, web UI, security, benchmarks
scripts                build / test / lint helpers (Linux or WSL)
```

## Building and testing

Toolchain: Rust 1.100.1 (pinned in `rust-toolchain.toml`), Agave/Solana CLI
4.4.x, Anchor CLI 1.2.2. The program and LiteSVM tests build on Linux (or
WSL on Windows). The engine crate also builds and tests natively on Windows.

```bash
scripts/setup-wsl.sh          # one-time: toolchain + anchor-cli (after installing Agave)
scripts/test.sh               # build the program, run every test in the workspace (needs Postgres, below)
scripts/lint.sh               # cargo fmt --check + clippy -D warnings (all targets, offline sqlx)
scripts/e2e.sh                # docker-compose stack + end-to-end test
scripts/demo.sh               # localnet demo: market maker + taker, live trades
scripts/fuzz.sh               # Trident fuzzing (FERROX_FUZZ_ITERATIONS, FERROX_FUZZ_FLOWS)
cargo bench -p ferrox-core    # criterion benchmarks
(cd web && npm ci && npm test && npm run build)   # web UI: tests + production build
cargo deny check && cargo audit   # supply chain (as in CI)
scripts/sqlx-prepare.sh       # after changing a query or migration: refresh .sqlx
scripts/cu-report.sh          # compute-unit table
scripts/build-idl.sh          # regenerate idl/
```

Database tests need a Postgres the test user can create databases on:

```bash
docker run -d --name ferrox-pg -p 5432:5432 \
  -e POSTGRES_USER=ferrox -e POSTGRES_PASSWORD=ferrox postgres:17-alpine
```

Run the whole stack locally (validator with the program, Postgres, indexer
on `:9100`, API on `:8080`):

```bash
scripts/build-program.sh
docker compose up --build -d
curl localhost:8080/markets
curl localhost:8080/openapi.json
docker compose down -v
```

Run the bot (paper mode needs the API; `mm --live` needs a funded devnet or
localnet keypair file):

```bash
cp config/bot.example.toml bot.toml     # set market.address
cargo run -p ferrox-bot -- -c bot.toml mm --paper
cargo run -p ferrox-bot -- -c bot.toml arb
cargo run -p ferrox-bot -- -c bot.toml deposit --base-account <ata> --quote-account <ata> --base 10 --quote 500
cargo run -p ferrox-bot -- -c bot.toml mm --live
curl localhost:9200/metrics | grep ferrox_bot_
```

Engine only (any OS):

```bash
cargo test -p ferrox-core
```

The program id `859smdS7G9dyi9vPuwBVJTZQnAij4tB5cPZko9RabHu5` is a localnet
and devnet key. Its keypair lives in `target/deploy` and is git-ignored.
