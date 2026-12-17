// Market parameters from the API and the unit conversions of ferrox-core
// (crates/ferrox-core/src/params.rs), reproduced exactly with bigint.

import { divCeil, formatUnits, fractionDigits, parseUnits } from "./decimal";

/** `GET /markets/{id}` */
export interface ApiMarket {
  address: string;
  authority: string;
  base_mint: string;
  quote_mint: string;
  bids: string;
  asks: string;
  event_queue: string;
  base_decimals: number;
  quote_decimals: number;
  base_lot_size: string;
  quote_tick_size: string;
  min_size: string;
  tick_price: string;
  taker_fee_bps: number;
  maker_fee_bps: number;
  created_slot: number;
  created_at: string;
}

const BPS = 10_000n;

export class Units {
  readonly baseDecimals: number;
  readonly quoteDecimals: number;
  readonly lotSize: bigint;
  readonly tickSize: bigint;
  readonly takerBps: bigint;
  readonly makerBps: bigint;
  /** Fraction digits that show any price / size exactly. */
  readonly priceDigits: number;
  readonly sizeDigits: number;

  constructor(readonly market: ApiMarket) {
    this.baseDecimals = market.base_decimals;
    this.quoteDecimals = market.quote_decimals;
    this.lotSize = BigInt(market.base_lot_size);
    this.tickSize = BigInt(market.quote_tick_size);
    this.takerBps = BigInt(market.taker_fee_bps);
    this.makerBps = BigInt(market.maker_fee_bps);
    this.priceDigits = fractionDigits(market.tick_price);
    this.sizeDigits = fractionDigits(market.min_size);
  }

  /**
   * Price (quote per whole base) to ticks, rounded to the nearest tick.
   * price = ticks · tick_size · 10^bd / (lot_size · 10^qd)
   */
  priceToTicks(price: string): bigint | null {
    const scaled = parseUnits(price, 18);
    if (scaled === null) return null;
    const num = scaled * this.lotSize * 10n ** BigInt(this.quoteDecimals);
    const den = this.tickSize * 10n ** BigInt(this.baseDecimals) * 10n ** 18n;
    return (num + den / 2n) / den;
  }

  ticksToPrice(ticks: bigint): string {
    // Price in quote atoms per whole base, as an exact quote-decimal string.
    const quoteAtomsPerBase = (ticks * this.tickSize * 10n ** BigInt(this.baseDecimals)) / this.lotSize;
    return formatUnits(quoteAtomsPerBase, this.quoteDecimals);
  }

  /** Size (whole base) to lots, rounded down. */
  sizeToLots(size: string): bigint | null {
    const atoms = parseUnits(size, this.baseDecimals);
    if (atoms === null) return null;
    return atoms / this.lotSize;
  }

  lotsToSize(lots: bigint): string {
    return formatUnits(lots * this.lotSize, this.baseDecimals);
  }

  /** Quote atoms exchanged for `lots` at `ticks`. */
  notional(ticks: bigint, lots: bigint): bigint {
    return ticks * lots * this.tickSize;
  }

  /** `fee_ceil`: fees always round up. */
  fee(amount: bigint, bps: bigint): bigint {
    return divCeil(amount * bps, BPS);
  }

  /** Quote atoms a bid locks: notional plus the maker fee (`bid_lock`). */
  bidLock(ticks: bigint, lots: bigint): bigint {
    const n = this.notional(ticks, lots);
    return n + this.fee(n, this.makerBps);
  }

  /** Base atoms an ask locks. */
  askLock(lots: bigint): bigint {
    return lots * this.lotSize;
  }

  base(atoms: bigint, maxFraction?: number): string {
    return formatUnits(atoms, this.baseDecimals, maxFraction);
  }

  quote(atoms: bigint, maxFraction?: number): string {
    return formatUnits(atoms, this.quoteDecimals, maxFraction);
  }
}
