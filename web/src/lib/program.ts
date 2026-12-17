// Ferrox program client for the browser: PDAs, instruction encoding and the
// OpenOrders account layout. Mirrors crates/ferrox-client; discriminators,
// program id and error messages are read from the generated IDL, so they
// cannot drift from the program.

import { PublicKey, SystemProgram, TransactionInstruction, type AccountMeta } from "@solana/web3.js";
import idl from "../../../idl/ferrox_clob.json";
import type { ApiMarket } from "./market";

export const PROGRAM_ID = new PublicKey(idl.address);
export const TOKEN_PROGRAM_ID = new PublicKey("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
export const ASSOCIATED_TOKEN_PROGRAM_ID = new PublicKey("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");

const enc = new TextEncoder();

function discriminator(name: string): Uint8Array {
  const ix = idl.instructions.find((i) => i.name === name);
  if (!ix) throw new Error(`instruction ${name} missing from IDL`);
  return Uint8Array.from(ix.discriminator);
}

function pda(seeds: Uint8Array[]): PublicKey {
  return PublicKey.findProgramAddressSync(seeds, PROGRAM_ID)[0];
}

export const eventAuthority = pda([enc.encode("__event_authority")]);

/** Every address an instruction on one market needs. */
export interface MarketKeys {
  market: PublicKey;
  marketAuthority: PublicKey;
  baseMint: PublicKey;
  quoteMint: PublicKey;
  baseVault: PublicKey;
  quoteVault: PublicKey;
  bids: PublicKey;
  asks: PublicKey;
  eventQueue: PublicKey;
  baseTokenProgram: PublicKey;
  quoteTokenProgram: PublicKey;
}

export function marketKeys(
  m: ApiMarket,
  baseTokenProgram: PublicKey = TOKEN_PROGRAM_ID,
  quoteTokenProgram: PublicKey = TOKEN_PROGRAM_ID,
): MarketKeys {
  const market = new PublicKey(m.address);
  const seed = market.toBytes();
  return {
    market,
    marketAuthority: pda([enc.encode("market_authority"), seed]),
    baseMint: new PublicKey(m.base_mint),
    quoteMint: new PublicKey(m.quote_mint),
    baseVault: pda([enc.encode("base_vault"), seed]),
    quoteVault: pda([enc.encode("quote_vault"), seed]),
    bids: new PublicKey(m.bids),
    asks: new PublicKey(m.asks),
    eventQueue: new PublicKey(m.event_queue),
    baseTokenProgram,
    quoteTokenProgram,
  };
}

export function openOrdersAddress(market: PublicKey, owner: PublicKey): PublicKey {
  return pda([enc.encode("open_orders"), market.toBytes(), owner.toBytes()]);
}

export function associatedTokenAddress(owner: PublicKey, mint: PublicKey, tokenProgram: PublicKey): PublicKey {
  return PublicKey.findProgramAddressSync(
    [owner.toBytes(), tokenProgram.toBytes(), mint.toBytes()],
    ASSOCIATED_TOKEN_PROGRAM_ID,
  )[0];
}

// ---------------------------------------------------------------- encoding

class Writer {
  private bytes: number[] = [];
  constructor(prefix: Uint8Array) {
    this.bytes.push(...prefix);
  }
  u8(v: number): this {
    this.bytes.push(v & 0xff);
    return this;
  }
  u16(v: number): this {
    return this.u8(v).u8(v >> 8);
  }
  u64(v: bigint): this {
    if (v < 0n || v >= 1n << 64n) throw new RangeError("u64 out of range");
    for (let i = 0n; i < 8n; i++) this.u8(Number((v >> (8n * i)) & 0xffn));
    return this;
  }
  u128(v: bigint): this {
    return this.u64(v & ((1n << 64n) - 1n)).u64(v >> 64n);
  }
  build(): Buffer {
    return Buffer.from(this.bytes);
  }
}

const w = (pubkey: PublicKey): AccountMeta => ({ pubkey, isSigner: false, isWritable: true });
const r = (pubkey: PublicKey): AccountMeta => ({ pubkey, isSigner: false, isWritable: false });
const signer = (pubkey: PublicKey): AccountMeta => ({ pubkey, isSigner: true, isWritable: false });

function ix(keys: AccountMeta[], data: Buffer): TransactionInstruction {
  return new TransactionInstruction({ programId: PROGRAM_ID, keys, data });
}

/** The `MarketTokens` account group, in declaration order. */
function tokenAccounts(k: MarketKeys): AccountMeta[] {
  return [
    r(k.market),
    r(k.marketAuthority),
    r(k.baseMint),
    r(k.quoteMint),
    w(k.baseVault),
    w(k.quoteVault),
    r(k.baseTokenProgram),
    r(k.quoteTokenProgram),
  ];
}

export function createOpenOrdersIx(k: MarketKeys, owner: PublicKey): TransactionInstruction {
  return ix(
    [
      { pubkey: owner, isSigner: true, isWritable: true }, // payer
      signer(owner),
      r(k.market),
      w(openOrdersAddress(k.market, owner)),
      r(SystemProgram.programId),
    ],
    new Writer(discriminator("create_open_orders")).build(),
  );
}

export function depositIx(
  k: MarketKeys,
  owner: PublicKey,
  userBase: PublicKey,
  userQuote: PublicKey,
  baseAmount: bigint,
  quoteAmount: bigint,
): TransactionInstruction {
  return ix(
    [signer(owner), ...tokenAccounts(k), w(openOrdersAddress(k.market, owner)), w(userBase), w(userQuote)],
    new Writer(discriminator("deposit")).u64(baseAmount).u64(quoteAmount).build(),
  );
}

export function withdrawIx(
  k: MarketKeys,
  owner: PublicKey,
  destBase: PublicKey,
  destQuote: PublicKey,
  baseAmount: bigint,
  quoteAmount: bigint,
): TransactionInstruction {
  return ix(
    [signer(owner), ...tokenAccounts(k), w(openOrdersAddress(k.market, owner)), w(destBase), w(destQuote)],
    new Writer(discriminator("withdraw")).u64(baseAmount).u64(quoteAmount).build(),
  );
}

export type Side = "bid" | "ask";
export type OrderType = "limit" | "postOnly" | "ioc" | "fok";

const ORDER_TYPE: Record<OrderType, number> = { limit: 0, postOnly: 1, ioc: 2, fok: 3 };

export interface PlaceOrderArgs {
  side: Side;
  priceTicks: bigint;
  lots: bigint;
  orderType: OrderType;
  clientOrderId: bigint;
  maxFills: number;
}

export function placeOrderIx(k: MarketKeys, owner: PublicKey, a: PlaceOrderArgs): TransactionInstruction {
  return ix(
    [
      signer(owner),
      w(k.market),
      w(openOrdersAddress(k.market, owner)),
      w(k.bids),
      w(k.asks),
      w(k.eventQueue),
      r(eventAuthority),
      r(PROGRAM_ID),
    ],
    new Writer(discriminator("place_order"))
      .u8(a.side === "bid" ? 0 : 1)
      .u64(a.priceTicks)
      .u64(a.lots)
      .u8(ORDER_TYPE[a.orderType])
      .u8(1) // self-trade: cancel the taking order
      .u64(a.clientOrderId)
      .u16(a.maxFills)
      .build(),
  );
}

function cancelAccounts(k: MarketKeys, owner: PublicKey): AccountMeta[] {
  return [
    signer(owner),
    r(k.market),
    w(openOrdersAddress(k.market, owner)),
    w(k.bids),
    w(k.asks),
    r(eventAuthority),
    r(PROGRAM_ID),
  ];
}

export function cancelOrderIx(k: MarketKeys, owner: PublicKey, orderId: bigint): TransactionInstruction {
  return ix(cancelAccounts(k, owner), new Writer(discriminator("cancel_order")).u128(orderId).build());
}

export function cancelAllIx(k: MarketKeys, owner: PublicKey, limit = 32): TransactionInstruction {
  return ix(cancelAccounts(k, owner), new Writer(discriminator("cancel_all")).u8(limit).build());
}

/** Associated Token Account `CreateIdempotent`. */
export function createAtaIdempotentIx(
  payer: PublicKey,
  ata: PublicKey,
  owner: PublicKey,
  mint: PublicKey,
  tokenProgram: PublicKey,
): TransactionInstruction {
  return new TransactionInstruction({
    programId: ASSOCIATED_TOKEN_PROGRAM_ID,
    keys: [
      { pubkey: payer, isSigner: true, isWritable: true },
      w(ata),
      r(owner),
      r(mint),
      r(SystemProgram.programId),
      r(tokenProgram),
    ],
    data: Buffer.from([1]),
  });
}

// ---------------------------------------------------------------- accounts

export const OPEN_ORDERS_SIZE = 1136;
const SLOTS = 32;

export interface OrderSlot {
  orderId: bigint;
  clientOrderId: bigint;
  side: Side;
  /** Price in ticks: the high 64 bits of the order id. */
  priceTicks: bigint;
}

export interface OpenOrdersState {
  baseFree: bigint;
  baseLocked: bigint;
  quoteFree: bigint;
  quoteLocked: bigint;
  slots: OrderSlot[];
}

/** Decodes the zero-copy `OpenOrders` account (8-byte discriminator first). */
export function decodeOpenOrders(data: Uint8Array): OpenOrdersState | null {
  if (data.length < OPEN_ORDERS_SIZE) return null;
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const u64 = (o: number) => view.getBigUint64(o, true);
  const state = 80;
  const slots: OrderSlot[] = [];
  for (let i = 0; i < SLOTS; i++) {
    const o = state + 32 + i * 32;
    if (view.getUint8(o + 25) === 0) continue;
    const hi = u64(o + 8);
    slots.push({
      orderId: u64(o) | (hi << 64n),
      clientOrderId: u64(o + 16),
      side: view.getUint8(o + 24) === 0 ? "bid" : "ask",
      priceTicks: hi,
    });
  }
  return {
    baseFree: u64(state),
    baseLocked: u64(state + 8),
    quoteFree: u64(state + 16),
    quoteLocked: u64(state + 24),
    slots,
  };
}

/** SPL token account amount (bytes 64..72), or 0 for a missing account. */
export function tokenAmount(data: Uint8Array | undefined | null): bigint {
  if (!data || data.length < 72) return 0n;
  return new DataView(data.buffer, data.byteOffset, data.byteLength).getBigUint64(64, true);
}

// ---------------------------------------------------------------- errors

const PROGRAM_ERRORS = new Map<number, string>((idl.errors ?? []).map((e) => [e.code, e.msg]));

/** A readable message for a failed transaction. */
export function describeError(err: unknown): string {
  const text = err instanceof Error ? err.message : String(err);
  const custom = /custom program error: 0x([0-9a-f]+)/i.exec(text);
  if (custom?.[1]) {
    const code = parseInt(custom[1], 16);
    const msg = PROGRAM_ERRORS.get(code);
    if (msg) return msg;
    return `Program error ${code}`;
  }
  const anchor = /"Custom":(\d+)/.exec(text);
  if (anchor?.[1]) {
    const msg = PROGRAM_ERRORS.get(Number(anchor[1]));
    if (msg) return msg;
  }
  if (/User rejected|rejected the request/i.test(text)) return "Request rejected in wallet";
  if (/insufficient (funds|lamports)/i.test(text)) return "Not enough SOL for fees — use the faucet";
  return text.length > 160 ? `${text.slice(0, 160)}…` : text;
}
