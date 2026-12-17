# ferrox-bot

Market maker and paper arbitrage for Ferrox. **Devnet, localnet or paper
only:** before it signs anything, the bot reads the cluster's genesis hash
and refuses mainnet-beta. The arbitrage mode has no signer at all.

```text
ferrox-bot --config bot.toml mm --paper    # simulated quotes against live Ferrox market data
ferrox-bot --config bot.toml mm --live     # real post-only orders (devnet / localnet)
ferrox-bot --config bot.toml arb           # Ferrox book vs Jupiter quotes, simulated PnL
ferrox-bot --config bot.toml deposit --base-account <ata> --quote-account <ata> --base 10 --quote 500
```

Start from [`config/bot.example.toml`](../config/bot.example.toml). Every key
can be overridden with `FERROX_BOT__<SECTION>__<KEY>`.

## Modules

```mermaid
flowchart LR
    cfg[config] --> main
    main --> guard
    guard -->|NonMainnet proof| exec
    price[price: Pyth / fixed / Ferrox mid] --> mm
    mm -->|quotes| strategy
    mm -->|caps + halts| risk
    mm --> venue{Venue}
    venue --> live[live: chain]
    venue --> paper[paper: simulation]
    live --> exec[exec: budget, fees, resend]
    exec --> rpc[(RPC)]
    paper --> api[(Ferrox API)]
    arb --> api
    arb --> jup[(Jupiter quote API)]
```

| Module | Role |
|---|---|
| `config` | TOML + env (figment), `deny_unknown_fields`, validation. URLs and API keys are `SecretString`; the signer is a file path only. |
| `guard` | `getGenesisHash` check. Produces a `NonMainnet` token that `Executor::new` requires, so no code path can sign without passing it. |
| `price` | Reference price. Pyth `PriceUpdateV2` read from devnet RPC, with staleness and confidence limits; a fixed price; or the Ferrox mid from the API. |
| `strategy` | Pure quote ladder: reservation price skewed by inventory, spread, levels, clamped behind the external best price so post-only orders never cross. |
| `risk` | Max position, max order notional, balance caps (exact on-chain lock math), drawdown stop, kill switch (Ctrl-C or a file). Halts are sticky. |
| `exec` | Transaction pipeline (below). Optional Jito bundles behind the `jito` feature. |
| `mm` | The loop, generic over a `Venue`. |
| `live` | On-chain venue: state read, self-crank, atomic replace, deposit. |
| `paper` | Simulated venue over the Ferrox API. |
| `arb` | Read-only arbitrage scanner. |
| `telemetry` | Prometheus metrics and tracing. |

## Reference price

`pyth` reads the SOL/USD `PriceUpdateV2` account on devnet over RPC (the
Hermes HTTP service now needs an API key). This is a *pull* oracle account:
it only changes when someone posts an update, so on devnet it can be many
minutes old. The bot then refuses to quote (`price is N s old`), which is
the intended behaviour. For a demo, either raise `max_staleness_secs`, or
use `fixed` or `ferrox_mid`.

## Market maker

Each tick (default 1 s):

1. **Kill switch / halt.** A tripped switch or a drawdown halt cancels all
   orders once and stops quoting until restart.
2. **Reference price.** If it is stale, too uncertain or unavailable, the
   quotes are pulled. The bot never quotes on bad data.
3. **Snapshot.** One atomic `getMultipleAccounts` read of the bot's
   `OpenOrders`, the event queue and both book sides. If the event queue
   holds events, the bot cranks `consume_events` first, so its own maker
   fills settle into `OpenOrders`.
4. **PnL** is marked to the reference price, measured from the holdings at
   start. It feeds the drawdown stop.
5. **Re-quote** when the interval elapses, the reference moves more than
   `requote_threshold_bps`, holdings change (a fill), or the resting set
   changes. Quotes are then sized:
   - **Inventory skew.** The reservation price moves against the position,
     linearly up to `max_skew_bps` at `max_position_lots`.
   - **Risk caps.** The quotes are capped by position room and order
     notional, then by the available balance (bids include the maker fee).
   - **Atomic replace.** One transaction carries `cancel_all` and the new
     post-only orders, so the bot is never double-quoted or briefly
     unquoted. If a large ladder does not fit in one transaction, it is
     split: the first transaction carries the cancel and the innermost
     levels.

On shutdown (Ctrl-C) the bot cancels all quotes.

**Paper mode** uses the same loop with a simulated venue. A virtual quote
fills only when a real trade prints *strictly through* its price. At an
equal price it would be queued behind real orders, so it does not fill.
Fills pay the market's maker fee.

## Transaction pipeline

For every submission:

1. **Priority fee.** The configured percentile of
   `getRecentPrioritizationFees` over the writable accounts, clamped to
   `[min, max]`.
2. **Compute budget.** Simulate with the maximum CU limit, then set the
   limit to simulated units + `cu_margin_pct` + 1 000. A failed simulation
   is never sent; its logs are returned.
3. **Send and track.** Send with `skip_preflight` and `max_retries = 0`.
   Re-send the *same* signed transaction every `resend_interval_ms` while
   polling its status.
4. **Blockhash expiry.** Only when the block height passes
   `last_valid_block_height` is the transaction re-signed with a fresh
   blockhash. Re-signing before then could land twice. This repeats up to
   `max_resigns` times.
5. **Jito** (`--features jito`). The transaction is sent as a bundle with a
   tip instruction. Block-engine URLs containing `mainnet` are refused.

## Paper arbitrage

Every `interval_ms`, for `size_lots`:

- **Buy Ferrox → sell Jupiter.** Walk the Ferrox asks for the size, adding
  the taker fee (rounded up, as on-chain). Compare with a Jupiter `ExactIn`
  quote for selling that base.
- **Buy Jupiter → sell Ferrox.** A Jupiter `ExactOut` quote against walking
  the Ferrox bids, minus the taker fee.

Profit is proceeds minus cost minus `tx_cost`. Jupiter amounts already
include AMM fees and price impact. A result of at least `min_profit_bps`
becomes a simulated trade. The same unchanged book side is not counted
twice. Every evaluation is written as a JSON line to `log_file`.

The test market's tokens are mapped onto real mints (SOL/USDC by default)
and rescaled for decimals, so the scanner runs against real prices.

## Metrics (`metrics.addr`, default `:9200`)

| Metric | Type | Labels |
|---|---|---|
| `ferrox_bot_quotes_placed_total` | counter | `side` |
| `ferrox_bot_quoted_lots_total` | counter | `side` |
| `ferrox_bot_fills_total` | counter | `side` |
| `ferrox_bot_filled_lots_total` | counter | `side` |
| `ferrox_bot_fill_rate` | gauge | filled ÷ quoted lots |
| `ferrox_bot_inventory_lots` | gauge | |
| `ferrox_bot_pnl` | gauge | quote units, marked to reference |
| `ferrox_bot_drawdown` | gauge | |
| `ferrox_bot_reference_price` | gauge | |
| `ferrox_bot_halts_total` | counter | `reason` |
| `ferrox_bot_tx_total` | counter | `result` |
| `ferrox_bot_tx_seconds` | histogram | |
| `ferrox_bot_priority_fee` | gauge | micro-lamports / CU |
| `ferrox_bot_arb_evaluations_total` | counter | `direction`, `result` |
| `ferrox_bot_arb_best_edge_bps` | gauge | `direction` |
| `ferrox_bot_arb_pnl` | gauge | simulated |

## Tests

- **Unit and property tests** (`cargo test -p ferrox-bot --features jito`):
  - Units: exact decimal parsing, rounding, Pyth decoding against a real
    devnet account.
  - The quote ladder: never crosses, skew direction, monotonic levels.
  - Risk: limits and balance caps never exceeded, sticky halts.
  - Pipeline, against a mock RPC: budget instructions, resend of the same
    signature, re-sign only after expiry, failing simulations never sent.
  - The loop, against a fake venue: re-quote on fill, drawdown and kill
    switch.
  - Paper fills, arbitrage math, and Jupiter and Jito requests against
    local mock servers.
- **End to end** (`scripts/e2e.sh`): `market_maker_requotes_and_skews_after_a_fill`
  runs the real bot against the program on the compose validator:
  - It deposits and quotes 1.485 / 1.515.
  - It holds when nothing changes.
  - A taker sells into its bid; the bot cranks the fill and atomically
    re-quotes lower on both sides.
  - The kill switch then cancels everything.
