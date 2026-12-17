# Ferrox CLOB: Security Notes

Scope: the on-chain program `programs/ferrox_clob` and the engine it runs,
`crates/ferrox-core`. Ferrox is a portfolio project for **localnet and devnet
only**. It has not been audited.

## Trust model

| Actor | Can | Cannot |
|---|---|---|
| Trader (owner of an `OpenOrders`) | deposit, withdraw free funds, place and cancel own orders | touch another trader's balances or orders |
| Cranker (anyone) | run `consume_events` and `settle_funds` | reorder or skip events, or redirect funds |
| Market authority | collect accrued fees | touch user balances, change parameters, pause |
| Mint authorities | whatever their mint allows | use extensions that move vault funds (rejected at market creation) |

## Threats and mitigations

### Missing signer
- Every instruction that spends or moves a user's funds (`deposit`,
  `withdraw`, `place_order`, `cancel_*`) takes `owner: Signer`. The
  open-orders PDA is derived from that signer's key, so a valid signature for
  one wallet can never address another wallet's account.
- `initialize_market` needs the `authority` signature, so nobody can create
  markets in someone else's name. `collect_fees` needs it as well, enforced
  with `has_one = authority`.
- `settle_funds` and `consume_events` are permissionless on purpose: they
  only ever credit the rightful owner (see *Fake destination* below).
- Tests: `rejects_missing_authority_signature`,
  `create_open_orders_requires_owner_signature`,
  `withdraw_requires_owner_signature`, `place_order_requires_owner_signature`,
  `collect_fees_authority_only`.

### Fake vault or fake market accounts
- `Market` stores every related address: mints, both vaults, bids, asks and
  the event queue. Each instruction re-checks them with `has_one`.
- Vaults are PDAs (`["base_vault", market]`, `["quote_vault", market]`)
  owned by the market-authority PDA. They are created by the program at
  market creation.
- Mints are checked with `mint::token_program = <token program>`, and user
  token accounts with `token::mint` and `token::token_program`. A
  wrong-program or wrong-mint account fails before any handler code runs.
- Tests: `deposit_rejects_fake_vault`, `collect_fees_rejects_fake_vault`,
  `deposit_rejects_wrong_mint_account`,
  `place_order_rejects_swapped_or_foreign_books`,
  `rejects_mismatched_token_program`.

### PDA spoofing
- Every PDA is re-derived on use: market authority, vaults and open orders.
  Bumps are stored at creation and checked with `bump = stored_bump`, so the
  canonical bump is the only one accepted.
- The large book and event-queue accounts are keypair accounts. They must be
  owned by this program, carry the right Anchor discriminator, and match the
  address stored in `Market`.
- `initialize_market` accepts only never-initialised accounts (`zero`
  constraint) of the exact expected size, and requires the three to be
  distinct.
- Tests: `deposit_rejects_spoofed_market_authority`,
  `deposit_into_someone_elses_open_orders_rejected`,
  `rejects_wrong_size_book_account`, `rejects_book_account_not_owned_by_program`,
  `rejects_duplicate_book_accounts`, `rejects_reinitialization`.

### Integer overflow and underflow
- All arithmetic is integer fixed-point; there are no floats anywhere.
  Products such as `price × qty × tick` and `amount × bps` are computed in
  `u128` with `checked_*` and narrowed with `try_from`.
- The release profile sets `overflow-checks = true` as a second line of
  defence.
- Locked balances are subtracted with an "invariant violation" error rather
  than saturating, so broken accounting halts instead of silently clamping.
- Tests: `notional_overflow_detected`, `fee_rounds_up`, and the property
  tests (random fee and lot parameters).

### Rounding drift
- The direction is fixed: amounts charged to users round up (fees), amounts
  credited round down.
- An order's lock is a pure function of its remaining quantity. Each fill
  releases `lock(before) - lock(after)`, so the releases telescope to exactly
  the original lock, however many partial fills there are. The maker fee uses
  the same telescoping form.
- Tests: `maker_fee_deltas_telescope` and the conservation property tests.
  Those check, to the atom and across thousands of random sequences, that
  vault balance = Σ open-orders balances + accrued fees.

### Re-entrancy via CPI
- The only CPIs are `transfer_checked` into the SPL Token or Token-2022
  program, validated through `Interface<TokenInterface>`.
- Mints are checked against an **allowlist** of Token-2022 extensions at
  market creation. `TransferHook` (arbitrary callback code),
  `TransferFeeConfig`, `PermanentDelegate`, `NonTransferable`,
  `DefaultAccountState`, confidential transfers and any unknown future
  extension are rejected. No third-party code can run during a transfer.
- Balances are updated before the transfer (checks-effects-interactions),
  and `place_order` makes no CPI at all.
- Test: `rejects_transfer_fee_mint`.

### Stale or reordered accounts and events
- Settlement is strictly FIFO. `consume_events` stops at the first event
  whose open-orders account was not supplied, and fails if it made no
  progress, so a cranker cannot skip or reorder events.
- Each supplied account must be writable, owned by this program, carry the
  `OpenOrders` discriminator, belong to this market, and equal the address
  recorded in the event.
- Cancel races: an order filled but not yet cranked has already left the
  book, so a cancel returns `OrderNotFound`, and its funds settle via the
  crank. A partially filled order can still be cancelled; the cancel and the
  later fill release complementary amounts.
- Tests: `consume_events_requires_accounts_in_order`,
  `consume_events_ignores_accounts_not_named_by_the_event`, `cancel_race_with_pending_fill`,
  `cancel_all_skips_pending_and_respects_limit`.

### Forged events
- Indexed events are self-CPIs signed by the `__event_authority` PDA. The
  program's event entry point rejects any call where that account is not
  a signer, and only the program can sign for its own PDA. A user cannot
  call the program directly with event-shaped data to fool the indexer.
- The indexer only decodes inner instructions whose program id is
  Ferrox's, and only from successful transactions.
- Test: `forged_event_instruction_is_rejected` (fails with
  `ConstraintSigner`).

### Off-chain services
- **No keys.** The indexer and API hold no keypairs; they only read chain
  data.
- **Secrets.** `DATABASE_URL` is a `secrecy::SecretString`, hidden from
  `--help` output and never logged.
- **Input validation.** Every path and query parameter is validated:
  base58 32-byte addresses, bounded limits and depths, enumerated
  statuses and resolutions. Failures return a structured 400. All SQL is
  parameterized and compile-time checked by sqlx.
- **Resource limits.** Per-IP rate limiting, 10 s request timeouts,
  bounded page sizes, a 4 KiB WebSocket message limit, at most 32
  subscriptions per socket, and bounded outbound buffers: slow clients are
  dropped, never buffered without limit.
- **Information leaks.** Internal errors are logged with their cause and
  returned only as `{"code": "internal"}`.
- **Data integrity.** Events are applied exactly once (dedupe table),
  atomically (one database transaction each), in ledger order. Any event
  that contradicts indexed state increments
  `ferrox_indexer_inconsistencies_total`. Book reconciliation compares
  against on-chain accounts.
- **Residual risk.** At `confirmed` commitment, a rolled-back block leaves
  orphaned rows (see ARCHITECTURE.md). The rate limiter trusts
  `X-Forwarded-For`, so the API must sit behind a proxy that overwrites it.

### Trading bot
- **Mainnet refusal.** At startup the bot compares the cluster's genesis
  hash with mainnet-beta's and refuses to continue. `Executor::new`
  requires the `NonMainnet` value, which only that check can create, so no
  signing path skips it. The Jito client refuses block-engine URLs
  containing `mainnet`. The arbitrage mode has no signer at all.
- **Keys.** The signer is only a keypair file path. The file contents are
  held in `secrecy` wrappers while parsing. RPC, Pyth and Jito URLs (which
  often embed provider keys) and the Jupiter API key are `SecretString`s,
  never logged or shown by `Debug`. HTTP errors are logged without their
  URL.
- **Unsafe transactions are never sent.** Each transaction is simulated
  first, and a failed simulation is reported, not sent. Re-signing only
  happens after the old blockhash has expired, so a transaction cannot land
  twice. Post-only orders, and prices clamped behind the external best,
  stop the bot from taking liquidity by accident.
- **Loss limits.** Position, order-notional and balance caps are applied to
  every quote. The drawdown stop and kill switch cancel everything and stay
  halted until restart. Without a fresh, confident reference price, quotes
  are pulled.
- **Residual risk.** A fill between the snapshot and the replace
  transaction is only seen on the next tick (at most `tick_ms`). PnL is
  marked to the reference price, not to the realisable exit price.

### Fake destination on permissionless settlement
- `settle_funds` only pays token accounts whose authority is the open-orders
  owner (`token::authority = owner`).
- Test: `settle_funds_is_permissionless_but_pays_owner_only`.

### Denial of service
- **Compute:** `max_fills ≤ 64` bounds work per `place_order`. If the limit
  is hit while the book still crosses, the remainder expires instead of
  posting, so the book is never left crossed. Crit-bit depth is bounded by
  the 128-bit key width.
- **Book spam:** each side holds 512 orders. When a side is full, a strictly
  better-priced order evicts the worst one: the evicted owner gets an `Out`
  event and their funds back. An attacker filling the book with far-off
  orders cannot block real liquidity.
- **Event queue full:** `place_order` fails cleanly with `EventQueueFull`
  until anyone runs the crank (test `event_queue_full_then_crank_recovers`).
- **Per-user limits:** 32 open orders per account (`TooManyOpenOrders`).

### Self-trade
- Detected by comparing the open-orders account of the maker and the taker.
  Three modes: `CancelResting`, `CancelTaking` (the remainder never posts) and
  `AbortTransaction`.
- Test: `self_trade_prevention_modes`.

### Memory and layout safety
- `#![forbid(unsafe_code)]` in `ferrox-core`; the program has no `unsafe`.
- Zero-copy layouts are `#[repr(C)]` with explicit padding, and
  `bytemuck::Pod` refuses implicit padding.
- 128-bit order ids are stored as `[u64; 2]` because `u128` alignment
  differs between x86_64 (16) and SBF (8), which would otherwise give the host
  and the program different layouts.
- Large structures are never put on the stack: zero-copy accounts are
  borrowed in place, and `Market` and token accounts are `Box`ed.

### Atomic engine
`match_order` plans everything read-only, then executes. Every failure
condition is detected before the first write, so a failed call leaves the
book, the queue and the balances untouched. This holds even off-chain, where
there is no runtime rollback; the property tests compare byte snapshots to
check it.

### Web UI
- **No custody.** The app never sees a private key: transactions are built
  in the browser and signed in the user's wallet, which shows them before
  signing. The burner wallet (a throwaway key in browser storage) is offered
  only when the config says `localnet`.
- **Faucet is localnet-only.** `ferrox-demo serve`, the only server with a
  faucet, checks the genesis hash and refuses to start against any other
  cluster. Requests are rate-limited per wallet, and the response never
  includes key material.
- **Exact amounts.** User input is parsed into ticks, lots and atoms with
  `bigint`; input with more precision than the token has is rejected
  instead of being rounded. Market orders carry a 5% price cap, so a thin
  book cannot fill them at a runaway price.
- **Defense in depth.** The UI's balance checks are advisory; the program
  re-validates every order, lock and account.

## Verification

### Fuzzing
Trident fuzz targets drive random sequences of `place_order`,
`cancel_order`, `consume_events` and `withdraw` against the compiled program
and check conservation after every iteration: base vault = Σ OpenOrders base
balances, quote vault = Σ quote balances + accrued fees, locks equal the
locks of resting orders, the book is uncrossed and every resting order is
owned by a real OpenOrders account. Inputs include extreme prices (up to
`u32::MAX` ticks), every order type and STP mode, cancels of other users'
orders and over-withdrawals. Full list:
[ARCHITECTURE.md](ARCHITECTURE.md#fuzzing). No failure was found in 2 million
flows; CI runs a bounded campaign on every push.

### Supply chain
CI runs `cargo deny check` (advisories, licenses, banned crates, sources:
crates.io only, no git dependencies, no OpenSSL) and `cargo audit`.
Exceptions are listed with reasons in `deny.toml`:

| Advisory | Crate | Why it is accepted |
|---|---|---|
| RUSTSEC-2026-0620 | curve25519-dalek 4.1.3 | Bug in the AVX-512 IFMA backend, which is compiled only on a nightly rustc (`cfg(nightly)`). Ferrox builds with stable 1.100.1, and SBF builds never use the SIMD backends. Required by the Solana SDK. |
| RUSTSEC-2025-0141 | bincode 1.3 | Unmaintained, no vulnerability. It is Solana's transaction wire format. |
| RUSTSEC-2026-0543 | chrono | Unmaintained, no vulnerability. Used for timestamps in the indexer and API. |

Other unmaintained crates reached only through the Solana SDK (`derivative`,
`paste`, `ansi_term`, `libsecp256k1`) are reported as warnings, not errors.

## Known limitations
- No market parameter updates, pause switch or market close (by design for
  this phase).
- A classic SPL mint's freeze authority can still freeze a vault. Choose
  mints without a freeze authority for anything beyond testing.
- Informational `emit!` logs (`FundsMoved`, `EventsConsumed`,
  `FeesCollected`) can be truncated by the runtime. Nothing depends on
  them: settlement uses the event queue, and the indexer uses the self-CPI
  events.
