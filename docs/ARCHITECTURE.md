# Architecture

Ferrox is a central limit order book (CLOB) on Solana. This document covers
the end-to-end data flow, the on-chain program and shared engine (Phase 1),
the indexer and API (Phase 2) and how it is all tested (Phase 4). The bot
(Phase 3) builds on the same crates and is described in [BOT.md](BOT.md).

## Data flow: client → program → event queue → crank → indexer → API → bot

```mermaid
sequenceDiagram
    autonumber
    participant C as Client / bot (ferrox-client)
    participant P as ferrox_clob program
    participant Q as EventQueue account
    participant K as Crank (anyone)
    participant I as ferrox-indexer
    participant D as PostgreSQL
    participant A as ferrox-api
    participant B as Bot / UI

    C->>P: place_order (signed by owner)
    P->>P: match against BookSide (ferrox-core)
    P->>Q: push Fill + Out events (maker side)
    P-->>P: self-CPI OrderPlaced {order, fills}
    Note over P: taker settled in the same instruction
    K->>P: consume_events (permissionless, maker OpenOrders)
    P->>Q: pop up to `limit` events
    P->>P: credit makers' OpenOrders balances
    I->>P: getSignaturesForAddress + getTransaction (from cursor)
    I->>D: one DB transaction per Solana tx: orders, fills, candles, book levels, cursor
    D-->>A: NOTIFY market
    A->>D: read new rows (repeatable-read snapshot)
    A-->>B: WS trades / book deltas, REST snapshots
    B->>C: re-quote (cancel_all + post-only), crank own fills
```

1. **Client → program.** The client builds instructions with
   `ferrox-client` (PDA derivation, account lists) and signs them. The bot's
   pipeline simulates first, sizes the CU limit and re-sends until
   confirmation ([BOT.md](BOT.md#transaction-pipeline)).
2. **Program.** `place_order` validates every account against the market,
   then runs the same `ferrox-core` matching code that is unit-, property-
   and fuzz-tested off-chain. The **taker** is settled immediately: its
   OpenOrders balances change in this instruction.
3. **Event queue.** The **maker** side of every fill (and every order that
   leaves the book) is written to the market's `EventQueue`, a 256-slot
   ring buffer. Makers are not touched by the taker's transaction, so a
   taker never needs every maker's account.
4. **Crank.** `consume_events` is permissionless. It pops events in order
   and credits the makers' OpenOrders accounts passed in. The bot cranks its
   own fills; anyone can crank anyone's.
5. **Indexer.** Reads the program's signature history (never only a
   subscription), decodes the authenticated self-CPI events and writes them
   to PostgreSQL in one database transaction per Solana transaction
   ([details](#off-chain-data-flow-phase-2)).
6. **API.** REST reads and a WebSocket feed. Commits trigger
   `LISTEN/NOTIFY`; the feed reads the new rows and pushes sequenced trades
   and book deltas ([API.md](API.md)).
7. **Bot.** Consumes the API (paper mode) or the chain directly (live mode),
   decides quotes and sends them back through step 1.
8. **Web UI.** Renders the API's book, trades and candles; reads the
   wallet's `OpenOrders` account and token balances straight from RPC; and
   builds the same instructions as `ferrox-client`, signed in the user's
   wallet (step 1).

The demo (`scripts/demo.sh`) runs this whole loop on localnet: a market
maker quoting, a taker hitting it, and the API's trade feed printed live.

## Crates

| Crate | Role |
|---|---|
| `crates/ferrox-core` | The whole order book engine, with no Solana dependency: fixed-point units, critbit tree, event queue, open-orders accounting, matching. `#![forbid(unsafe_code)]`. |
| `programs/ferrox_clob` | Anchor program. Thin layer: account validation, token CPIs, events. All book logic calls into `ferrox-core`. |
| `crates/ferrox-client` | PDA derivation, instruction builders and the event decoder, shared by tests, the indexer and the bot. |
| `crates/ferrox-indexer` | Reads program events from RPC into PostgreSQL. |
| `crates/ferrox-api` | REST + WebSocket API over the indexed data (axum). |
| `tests` | LiteSVM integration tests against the compiled `.so`. |
| `crates/ferrox-bot` | Market maker, paper arbitrage and transaction pipeline ([BOT.md](BOT.md)). Uses `ferrox-core` for the exact lock and fee math. |
| `crates/ferrox-e2e` | End-to-end tests against the docker-compose stack. |
| `crates/ferrox-demo` | Localnet demo: seeds a market, runs a taker, serves the web UI and a test-token faucet. |
| `web` | React trading UI: reads the API and the chain, signs with the user's wallet ([WEB.md](WEB.md)). |

Keeping the engine in a plain library means the exact matching code that
runs on-chain is also unit-tested and property-tested natively in
milliseconds, and the off-chain services can replay it.

## Accounts

| Account | Kind | Size | Address |
|---|---|---:|---|
| `Market` | borsh | small | PDA `["market", base_mint, quote_mint, authority]` |
| market authority | none (signer only) | — | PDA `["market_authority", market]` |
| base / quote vault | token account | 165+ | PDA `["base_vault" \| "quote_vault", market]`, owned by the market authority |
| `BookSide` (bids, asks) | zero-copy | 81,912 B | client keypair, `#[account(zero)]` |
| `EventQueueAccount` | zero-copy | 36,920 B | client keypair, `#[account(zero)]` |
| `OpenOrders` | zero-copy | 1,136 B | PDA `["open_orders", market, owner]` |

The book sides and the queue exceed the 10 KiB a program can allocate in one
CPI, so the client creates them with `system_program::create_account` in the
same transaction as `initialize_market`. The program checks each one's exact
size, that it is zeroed, and that all three are distinct.

The `Market` stores every related address and the PDA bumps; every other
instruction validates accounts against it with `has_one` and seed
constraints.

## Units

- **Base lots.** A quantity of `base_lot_size` base atoms.
- **Price ticks.** A price, in quote atoms per lot, equal to
  `price × quote_tick_size`. Never zero.
- **Notional.** `price × qty × quote_tick_size` quote atoms, computed in
  `u128` and checked back into `u64`.

These are newtypes (`PriceTicks`, `BaseLots`, `OrderId`) so mixing them up is
a compile error.

## Order book: critbit tree

Each side is a critbit (crit-bit / PATRICIA) tree over `u128` order ids,
stored in a fixed pool of 1,023 80-byte nodes (512 leaves at most).
- Free nodes form a free list, and `bump_index` marks the never-used tail. An
  all-zero account is therefore a valid empty tree, so initialisation is free.
- Insert, remove and find are O(key bits), with no rebalancing.
- `min_leaf` and `max_leaf` give the best ask and best bid.

**Order id.** `price << 64 | seq` for asks and `price << 64 | !seq` for bids,
where `seq` is the market-wide counter. Ascending keys are price-time
priority for asks, and descending keys are the same for bids.

`u128` keys are stored as `PodU128([u64; 2])` because `u128` alignment
differs between x86-64 and SBF, and the layout must be identical on both.

## Matching

`ferrox_core::matching::match_order` runs in two passes:

1. **Plan (read-only).** Walk the opposite side from the best price while it
   crosses. Apply self-trade prevention, the order-type rules
   (post-only / IOC / FOK), the `max_fills` limit, the taker's funds, the slot
   and queue capacity, and full-book eviction. Every possible error is raised
   here.
2. **Execute.** Apply the plan: shrink or remove maker leaves, push fill and
   out events, post the remainder.

Because nothing is written until the plan has succeeded, a failed order
leaves the book and balances untouched, even off-chain. The property tests
check this against snapshots.

| Order type | Behaviour |
|---|---|
| Limit | Match, then post the remainder. |
| PostOnly | Fail with `PostOnlyWouldCross` if it would take. |
| ImmediateOrCancel | Match, then drop the remainder. |
| FillOrKill | Fail with `FillOrKillNotFilled` unless fully matched. |

| Self-trade | Behaviour |
|---|---|
| CancelResting | Remove the taker's own resting order (Out event) and keep matching. |
| CancelTaking | Stop matching; the remainder is not posted. |
| AbortTransaction | Fail with `SelfTrade`. |

**Capacity.**
- A full side evicts its worst order (Out event) only for a strictly better
  price; otherwise the order fails with `BookFull`.
- If `max_fills` (at most 64) runs out while the book still crosses, the
  remainder expires instead of posting, which would leave the book crossed.

## Settlement: deposit-first plus crank

Traders deposit into their `OpenOrders` (`base_free`, `quote_free`).
Placing an order moves funds from free to locked.

- **Taker side: immediate.** The taker's fills, fee and locks are applied in
  `place_order` itself.
- **Maker side: deferred.** Each fill appends a `FillEvent` to the queue.
  The permissionless `consume_events` crank applies events strictly FIFO to
  the open-orders accounts passed as remaining accounts. It stops at the
  first event whose account is missing, so settlement is never skipped or
  reordered.
- **Withdrawals.** `withdraw` (owner-signed) and `settle_funds`
  (permissionless, but pays only into the owner's token accounts) move free
  balances out of the vaults.

This keeps `place_order` to a fixed account list (no maker accounts), which
is what makes a deep sweep possible in one transaction.

## Rounding and fees

- Fees round **up** (`fee_ceil`), so the protocol never under-collects.
- A resting bid locks `notional + maker_fee(notional)`, and a fill releases
  `lock(before) − lock(after)`. The lock is a pure function of the remaining
  quantity, so partial fills telescope exactly and there is no rounding
  drift. Locked funds always equal the sum of what the open orders imply.
- The maker fee is charged the same way, as
  `fee(notional_before) − fee(notional_after)`, so a fully filled order pays
  exactly `fee(total notional)`, however it was split.
- Fees accrue in `Market.fees_accrued`. `collect_fees` (market authority
  only) sends that amount from the quote vault, resets it to zero and adds
  it to the lifetime `fees_collected` total.

The property tests assert, after every random step, that vault balances
equal the sum of free, locked and uncollected-fee balances.

## Events

The indexer needs every fill, and Anchor's `emit!` writes to the
transaction log, which the runtime truncates at 10 KB. A 64-fill sweep
would lose fills. The three events that carry book state are therefore
emitted by **self-CPI** (the `emit_cpi` pattern): the program invokes
itself with the event as instruction data, and the event is stored in the
transaction's inner instructions, which are never truncated.

| Event | Emitted by | Content |
|---|---|---|
| `MarketInitialized` | `initialize_market` | Every market parameter and account |
| `OrderPlaced` | `place_order` | The order, its outcome (filled, posted, expired), **all** its fills (maker, order id, price, quantity, maker-out flag) and any orders it removed (self-trade cancels, eviction) |
| `OrdersCancelled` | `cancel_order*`, `cancel_all` | Each removed order, in one batched event |

Details:

- **Authentication.** The self-CPI is signed by the `__event_authority`
  PDA, and the program's event handler rejects any invocation without
  that signature. Nobody else can inject events: see
  `forged_event_instruction_is_rejected`.
- **Heap.** SBF's 32 KiB heap is a bump allocator that never frees, so
  each event is serialized into a buffer of exactly its encoded size
  (`EncodedLen`, checked against borsh in a test). The buffer is moved
  into the instruction without a copy. The 64-fill event uses about 5.4 KB.
- **Cost.** A CPI has a fixed cost of about 1.7–2.1k CU, paid once per
  order instead of one log per fill. It breaks even at about 5 fills and is
  cheaper beyond that. See [BENCHMARKS.md](BENCHMARKS.md).
- **Informational events.** `FundsMoved`, `EventsConsumed` and
  `FeesCollected` stay as `emit!` logs. They are not indexed.

The IDL (`idl/ferrox_clob.json`) describes every event and account,
including the zero-copy layouts.

## Off-chain data flow (Phase 2)

```
validator ──logsSubscribe (wake-up only)──┐
    │                                     ▼
    └──getSignaturesForAddress ──► ferrox-indexer ──► PostgreSQL ──LISTEN/NOTIFY──► ferrox-api ──► REST / WS
       getTransaction (inner ixs)        │                 ▲
       getMultipleAccounts ◄─────────────┘ reconciliation  └── reads (repeatable-read snapshots)
```

### Ingestion

- **The source of truth is the signature history, not the subscription.**
  `logsSubscribe` only wakes the loop early; a periodic poll covers
  dropped sockets. Each pass lists the program's signatures newer than the
  stored cursor with `getSignaturesForAddress`, oldest first, so a restart
  or outage backfills exactly what it missed. On a first run,
  `FERROX_START_SLOT` bounds the history.
- **Fetch in parallel, apply in order.** Transactions are fetched with
  bounded concurrency (`buffered`, which preserves order) and applied one
  at a time.
- **One database transaction per Solana transaction.** The transaction
  inserts its events, updates orders/fills/candles/book levels, advances
  the cursor and queues a notification, then commits. A crash leaves
  either all of a transaction's effects or none.
- **Idempotency.** Every event is first inserted into `events` keyed by
  `(signature, event_index)` with `ON CONFLICT DO NOTHING`. Only a new row
  goes on to update state, so re-reading history (a crash between commit
  and cursor read, or an operator resetting the cursor) changes nothing.
  Fills are also unique by `(market, seq_num)`, and candles only update
  when a fill row is new.
- **Gaps are impossible by construction.** If the node cannot serve a
  listed transaction yet, the pass stops before it and retries; it never
  skips ahead. Failed transactions advance the cursor without a fetch.
  Undecodable data, such as a newer program version, stalls the indexer
  loudly (error log plus a growing lag metric) rather than skipping data.
- **Commitment.** Indexing runs at `confirmed` by default, about 0.5 s
  behind the tip. A confirmed block is rolled back only in rare
  supermajority failures; when that happens the index keeps the orphaned
  transaction. `FERROX_COMMITMENT=finalized` removes the risk at roughly
  13 s of extra latency. For a trading UI on devnet, confirmed is the right
  trade-off.

### Schema

All u64/u128 on-chain values are `NUMERIC(20,0)` or `NUMERIC(39,0)`, never
floats. Aggregates (notional, volume) use `NUMERIC(40,0)`.

| Table | Key | Content |
|---|---|---|
| `markets` | address | Parameters and accounts |
| `events` | (signature, event_index) | Raw borsh of every indexed event: the dedupe gate and a replay archive |
| `orders` | id; unique (signature, event_index); partial unique (market, order_id) | Each placement with filled/remaining lots and status. CHECK constraints keep `status = 'open'` ⇔ `remaining > 0` and `filled + remaining <= original` |
| `fills` | id; unique (market, seq_num) | Both sides, price, quantity, exact quote notional |
| `candles` | (market, resolution, bucket) | 1m/5m/1h OHLCV, updated incrementally |
| `book_updates` | id (the delta `seq`) | New total per touched price level; pruned after 24 h |
| `indexer_cursor` | program_id | Last applied signature and slot |

### Order book view

The API builds the book from open rows in `orders`, aggregated per level
inside one `REPEATABLE READ` transaction, together with the latest
`book_updates` id. Each indexed transaction appends one `book_updates` row
per price level it touched, holding the level's new total. Those rows feed
WebSocket deltas: the delta `seq` is that row's id. Clients apply deltas
newer than their snapshot's `seq`. See [API.md](API.md).

### Reconciliation

Every 30 s the indexer reads each market's on-chain `BookSide` accounts
with `getMultipleAccounts` (one atomic read) and decodes them with
`ferrox-core`'s own critbit code. It then compares each resting order's
id and quantity with the open rows in `orders`. Chain and database are
read at slightly different moments, so only differences seen in **two
consecutive** checks count. Those are exported as
`ferrox_indexer_book_mismatched_orders{market}` and logged. A non-zero value
means an indexer bug or missing history: alert on it.

## Token support

SPL Token and Token-2022 mints are both supported, through `transfer_checked`.
Token-2022 mints are checked against an extension allowlist (metadata,
group, interest-bearing and close-authority extensions). Mints with transfer
fees, transfer hooks, confidential transfers or other extensions that change
how transfers work are rejected, since they would break the
vault-equals-balances invariant.

## Testing strategy (Phase 4)

| Layer | Tool | What it proves |
|---|---|---|
| Engine | unit + `proptest` (`ferrox-core`) | Matching equals a `BTreeMap` model; failed orders change nothing (byte snapshots). |
| Program | LiteSVM (`tests/`) | Every instruction and error path against the compiled `.so`; CU regression. |
| Program | Trident fuzzing (`trident-tests/`) | Random flows of `place_order`, `cancel_order`, `consume_events` and `withdraw` keep the invariants below. |
| Services | `#[sqlx::test]` | Indexer and API against a fresh database per test. |
| System | docker-compose e2e | SDK → program → indexer → API, and the bot trading on a real validator. |
| Speed | criterion (`ferrox-core`) | Off-chain matching and book math ([BENCHMARKS.md](BENCHMARKS.md#off-chain-engine-criterion)). |

### Fuzzing

`trident-tests/` is a separate Cargo workspace. Trident 0.13 embeds an Agave
2.x SVM, while the main workspace uses the Solana 4 crates, so the two never
share a lockfile. The fuzz crate still reuses `ferrox-client` to build
instructions and `ferrox-core` to read zero-copy accounts; keys and
instructions cross between the two SDK generations as plain bytes.

The program is loaded as a compiled `.so`. The default build targets SBPF
v3, which the Agave 2.x loader rejects, so `scripts/fuzz.sh` builds an SBPF
v0 binary into `target/fuzz-sbf/` (`cargo build-sbf --arch v0`). The source
is identical; only the bytecode version differs.

Each iteration creates a fresh market with random fees and three funded
traders, then runs a random sequence of flows. After **every** flow:

- the book is uncrossed (best bid < best ask);
- every resting order belongs to a known OpenOrders account and is listed in
  its slots.

Per flow:

- `cancel_order` of one's own resting order succeeds, frees its slot and
  removes it from the book; an order that was filled but not yet cranked
  returns `OrderNotFound` and keeps its slot; other owners' or random ids
  are rejected;
- `consume_events` pops exactly `min(limit, queued)` events;
- `withdraw` succeeds exactly when free balance covers it, and moves exactly
  that amount.

At the end of each iteration the queue is cranked to empty, then:

- locked balances equal the locks of each owner's resting orders;
- every used slot is on the book;
- base vault = Σ base balances; quote vault = Σ quote balances + accrued fees.

Program panics and invariant failures exit non-zero (`TRIDENT_EXIT_CODE_MODE=all`)
and print the seed; `TRIDENT_FUZZ_DEBUG=<seed>` replays it. A 2-million-flow
campaign (20,000 iterations × 100 flows) found no failures; CI runs 400,000
flows on every push.
