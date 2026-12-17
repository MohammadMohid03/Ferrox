# Benchmarks

## On-chain compute units

Measured with LiteSVM (Agave 4.3 runtime) against the release SBF build
(`cargo build-sbf`, platform-tools v1.57). Each number is the whole
transaction's consumed CU for a single Ferrox instruction.

Reproduce (Linux/WSL):

```bash
scripts/cu-report.sh
```

The report is also a regression test (`tests/tests/compute_units.rs`): every
row must stay under 200,000 CU, the default per-instruction limit.

### Current (Phase 2)

| Instruction | Compute units |
|---|---:|
| initialize_market ¹ | 35,306 |
| create_open_orders ¹ | 6,598 |
| deposit (base + quote) | 18,962 |
| place_order: post (empty book) | 10,351 |
| place_order: post (31 resting) | 10,559 |
| place_order: take 1 fill | 11,463 |
| place_order: take 4 fills | 14,235 |
| place_order: take 16 fills | 24,956 |
| place_order: take 64 fills | 67,227 |
| place_order: take 1 fill, 200 events queued | 10,677 |
| cancel_order | 8,094 |
| cancel_order_by_client_id | 8,308 |
| cancel_all (8 orders) | 14,395 |
| consume_events: 1 event | 4,817 |
| consume_events: 16 events, 1 maker | 20,617 |
| consume_events: 16 events, 4 makers | 20,912 |
| withdraw (base + quote) | 19,015 |
| settle_funds | 19,008 |
| collect_fees | 10,465 |

¹ These instructions create PDAs with `find_program_address`, whose cost
depends on how many bump seeds are tried for the random test keys (about
1,500 CU per attempt). They vary between runs for that reason alone.

### Phase 1 optimisation: before and after

| Instruction | Before | After | Change |
|---|---:|---:|---:|
| place_order: post (empty book) | 8,520 | 8,364 | −1.8% |
| place_order: post (31 resting) | 8,728 | 8,572 | −1.8% |
| place_order: take 1 fill | 9,959 | 9,787 | −1.7% |
| place_order: take 4 fills | 13,823 | 13,602 | −1.6% |
| place_order: take 16 fills | 28,913 | 28,496 | −1.4% |
| **place_order: take 1 fill, 200 events queued** | **11,772** | **9,000** | **−23.5%** |
| cancel_order | 5,950 | 5,951 | — |
| cancel_order_by_client_id | 6,164 | 6,165 | — |
| cancel_all (8 orders) | 14,210 | 14,218 | — |
| consume_events: 1 event | 5,132 | 4,817 | −6.1% |
| **consume_events: 16 events, 1 maker** | **25,657** | **20,617** | **−19.6%** |
| **consume_events: 16 events, 4 makers** | **25,952** | **20,912** | **−19.4%** |
| deposit, withdraw, settle_funds, collect_fees | — | — | unchanged |

What changed:

1. **`place_order` read the whole event queue to log its own fills.** It
   filtered every pending event by sequence number, so its cost grew with the
   un-cranked backlog: 11.8k CU with 200 queued events, against 10.0k on an
   empty queue. `EventQueue::iter_since(seq)` now jumps straight to the
   events this order produced, so the cost no longer depends on queue depth.
   The extra benchmark row exists to catch this.
2. **Fee math avoided 128-bit division.** `fee_ceil` always computed
   `amount * bps / 10_000` in `u128`, and 128-bit division is a software
   routine on SBF. It now uses `u64` whenever the product fits (any amount
   below ~1.8e15 atoms) and falls back to `u128` otherwise. A property test
   checks the two paths agree for all inputs. Each maker settlement computes
   four fees, so `consume_events` dropped by ~20%.

Tried and rejected: **validating every `consume_events` remaining account
once, up front, and applying same-maker runs under one borrow.** Measured on
top of change 2:

| consume_events | Validate up front + batch | Per-event (kept) |
|---|---:|---:|
| 1 event | 5,056 | **4,817** |
| 16 events, 1 maker | **20,091** | 20,617 |
| 16 events, 4 interleaved makers | 23,314 | **20,912** |

Real cranks interleave many makers, where this was 11% worse. The original
per-event loop is also simpler, so it stays.

### Phase 2: indexed events via self-CPI

Phase 2 moved the events the indexer depends on from program logs to
self-CPI events (see [ARCHITECTURE.md](ARCHITECTURE.md#events)). Logs are
cut off after 10 KB per transaction, so a deep sweep could lose fills. Fills
are now batched into one `OrderPlaced` per order.

| Instruction | Phase 1 (logs) | Phase 2 (CPI) | Change |
|---|---:|---:|---:|
| place_order: post (empty book) | 8,364 | 10,351 | +1,987 |
| place_order: take 1 fill | 9,787 | 11,463 | +1,676 |
| place_order: take 4 fills | 13,602 | 14,235 | +633 |
| place_order: take 16 fills | 28,496 | 24,956 | **−3,540** |
| place_order: take 64 fills | logs truncated | 67,227 | complete |
| cancel_order | 5,951 | 8,094 | +2,143 |
| cancel_all (8 orders) | 14,218 | 14,395 | +177 |

A CPI has a fixed cost of about 1.7–2.1k CU, while each `sol_log_data` call
paid per fill. Batching therefore breaks even at around 5 fills and is
cheaper beyond that.

The 64-fill case first failed with *out of memory*. The 32 KiB SBF heap is
a bump allocator that never frees, and `Event::data()` grows its buffer by
doubling. `emit_indexed` now serializes into one buffer sized exactly from
`EncodedLen` (checked against borsh in a unit test) and moves it into the
instruction without copying. That keeps the peak heap for the event to about
11 KB.

### Headroom

- The worst case per instruction, `max_fills = 64`, measures 67k CU,
  comfortably inside one instruction's 200k default and the 1.4M
  per-transaction cap.
- Account sizes: `BookSide` 81,912 bytes (512 orders), `EventQueue` 36,920
  bytes (256 events), `OpenOrders` 1,136 bytes (32 orders). All matching
  state is zero-copy; nothing large touches the 4 KiB stack frame. The only
  heap use is the event buffer above.

## Off-chain engine (criterion)

`ferrox-core` is the engine the program runs on-chain, built natively here.
These benchmarks show how fast the same code is off-chain (for replay,
simulation and the bot's lock math) and how its cost grows with book depth.

Reproduce:

```bash
cargo bench -p ferrox-core      # HTML report: target/criterion/report/index.html
```

Machine: Intel Core i5-13420H (12 threads), WSL2 (kernel 6.6.114), Rust
1.100.1, `--release` defaults, machine otherwise idle. Each number is the
criterion point estimate; the 95% confidence interval was within ±7% for
every row.

| Benchmark | What it measures | Time |
|---|---|---:|
| critbit insert_remove, 16 orders | insert + remove one key in a side of *n* orders | 35.0 ns |
| critbit insert_remove, 128 | | 70.1 ns |
| critbit insert_remove, 511 | | 104.6 ns |
| critbit find, 16 | look up one key | 7.8 ns |
| critbit find, 128 | | 22.0 ns |
| critbit find, 511 | | 25.4 ns |
| critbit best_price, 16 / 128 / 511 | best price of a side | 3.1 / 4.1 / 4.1 ns |
| matching post_then_cancel, 0 asks | `match_order` posting a non-crossing bid, then cancel it | 33.0 ns |
| matching post_then_cancel, 128 asks | | 45.8 ns |
| matching post_then_cancel, 511 asks | | 45.7 ns |
| matching take_fills, 1 level | `match_order` sweeping *k* one-lot levels, events included | 103 ns (9.7 M fills/s) |
| matching take_fills, 16 levels | | 738 ns (21.7 M fills/s) |
| matching take_fills, 64 levels | | 2.72 µs (23.5 M fills/s) |
| math bid_lock | quote atoms locked for a bid (checked u128) | 1.26 ns |
| math fee_ceil | fee rounded up (u64 fast path) | 0.89 ns |
| math order_id | 128-bit order id from price + sequence | 0.41 ns |
| events push_pop | one event through the 256-slot ring buffer | 10.2 ns |

Reading the numbers:

- **The book scales logarithmically.** A critbit lookup goes 16 → 511
  orders (32×) for 3.3× the time. The best price walks a single edge from
  the root to the outermost leaf, which stays at about 4 ns.
- **Posting costs the same in a full book.** 45.7 ns with 511 resting asks:
  a non-crossing order only checks the opposite best price, then inserts.
- **Sweeping costs ~40 ns per fill** once the fixed setup is amortized, so
  the engine itself is never the bottleneck: a 64-fill sweep that costs
  67k CU on-chain takes under 3 µs natively.
- The take benchmarks rebuild the book outside the timed section
  (`iter_batched_ref`), so they measure matching only.
