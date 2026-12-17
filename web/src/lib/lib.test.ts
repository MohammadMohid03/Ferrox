import { describe, expect, it } from "vitest";
import { Keypair, PublicKey } from "@solana/web3.js";
import idl from "../../../idl/ferrox_clob.json";
import { formatUnits, groupThousands, parseUnits } from "./decimal";
import { Units, type ApiMarket } from "./market";
import {
  OPEN_ORDERS_SIZE,
  cancelOrderIx,
  decodeOpenOrders,
  describeError,
  marketKeys,
  openOrdersAddress,
  placeOrderIx,
} from "./program";

// The localnet demo market (crates/ferrox-demo/src/seed.rs).
const market: ApiMarket = {
  address: Keypair.generate().publicKey.toBase58(),
  authority: Keypair.generate().publicKey.toBase58(),
  base_mint: Keypair.generate().publicKey.toBase58(),
  quote_mint: Keypair.generate().publicKey.toBase58(),
  bids: Keypair.generate().publicKey.toBase58(),
  asks: Keypair.generate().publicKey.toBase58(),
  event_queue: Keypair.generate().publicKey.toBase58(),
  base_decimals: 9,
  quote_decimals: 6,
  base_lot_size: "1000000",
  quote_tick_size: "10",
  min_size: "0.001",
  tick_price: "0.01",
  taker_fee_bps: 20,
  maker_fee_bps: 5,
  created_slot: 1,
  created_at: "2026-12-18T00:00:00Z",
};

describe("decimal", () => {
  it("parses exactly and rejects excess precision", () => {
    expect(parseUnits("1.5", 6)).toBe(1_500_000n);
    expect(parseUnits(".25", 2)).toBe(25n);
    expect(parseUnits("10", 0)).toBe(10n);
    expect(parseUnits("1.2300", 2)).toBe(123n);
    expect(parseUnits("1.234", 2)).toBeNull();
    expect(parseUnits("-1", 2)).toBeNull();
    expect(parseUnits("abc", 2)).toBeNull();
    expect(parseUnits("", 2)).toBeNull();
  });

  it("formats and rounds", () => {
    expect(formatUnits(1_500_000n, 6)).toBe("1.5");
    expect(formatUnits(1_000_000n, 6)).toBe("1");
    expect(formatUnits(1_234_567n, 6, 2)).toBe("1.23");
    expect(formatUnits(1_235_000n, 6, 2)).toBe("1.24");
    expect(groupThousands("1234567.891")).toBe("1,234,567.891");
  });
});

describe("units", () => {
  const u = new Units(market);

  it("converts prices to ticks and back", () => {
    expect(u.priceToTicks("150")).toBe(15_000n);
    expect(u.priceToTicks("149.99")).toBe(14_999n);
    expect(u.ticksToPrice(15_000n)).toBe("150");
    expect(u.ticksToPrice(14_999n)).toBe("149.99");
    expect(u.priceDigits).toBe(2);
  });

  it("converts sizes to lots, rounding down", () => {
    expect(u.sizeToLots("1")).toBe(1000n);
    expect(u.sizeToLots("0.0015")).toBe(1n);
    expect(u.lotsToSize(30n)).toBe("0.03");
  });

  it("matches the program's lock and fee math", () => {
    // 1 tSOL at 150: 1000 lots × 15000 ticks × 10 = 150_000_000 quote atoms.
    expect(u.notional(15_000n, 1000n)).toBe(150_000_000n);
    // Maker fee 5 bps, rounded up.
    expect(u.bidLock(15_000n, 1000n)).toBe(150_075_000n);
    expect(u.fee(1n, 5n)).toBe(1n);
    expect(u.askLock(1000n)).toBe(1_000_000_000n);
  });
});

describe("program", () => {
  const keys = marketKeys(market);
  const owner = Keypair.generate().publicKey;

  it("encodes place_order like Anchor/borsh", () => {
    const ix = placeOrderIx(keys, owner, {
      side: "ask",
      priceTicks: 15_000n,
      lots: 30n,
      orderType: "postOnly",
      clientOrderId: 7n,
      maxFills: 16,
    });
    const disc = idl.instructions.find((i) => i.name === "place_order")!.discriminator;
    const data = [...ix.data];
    expect(data.slice(0, 8)).toEqual(disc);
    // side u8, price u64, lots u64, type u8, stp u8, client id u64, max fills u16
    expect(data.length).toBe(8 + 1 + 8 + 8 + 1 + 1 + 8 + 2);
    expect(data[8]).toBe(1);
    expect(Buffer.from(ix.data).readBigUInt64LE(9)).toBe(15_000n);
    expect(Buffer.from(ix.data).readBigUInt64LE(17)).toBe(30n);
    expect(data[25]).toBe(1);
    expect(Buffer.from(ix.data).readUInt16LE(35)).toBe(16);
    expect(ix.keys.map((k) => k.isWritable)).toEqual([false, true, true, true, true, true, false, false]);
    expect(ix.keys[0]!.isSigner).toBe(true);
    expect(ix.keys[2]!.pubkey.equals(openOrdersAddress(keys.market, owner))).toBe(true);
  });

  it("encodes a u128 order id little-endian", () => {
    const id = (15_000n << 64n) | 42n;
    const ix = cancelOrderIx(keys, owner, id);
    expect(Buffer.from(ix.data).readBigUInt64LE(8)).toBe(42n);
    expect(Buffer.from(ix.data).readBigUInt64LE(16)).toBe(15_000n);
  });

  it("decodes the OpenOrders layout", () => {
    const buf = Buffer.alloc(OPEN_ORDERS_SIZE);
    buf.writeBigUInt64LE(5n, 80);
    buf.writeBigUInt64LE(6n, 88);
    buf.writeBigUInt64LE(7n, 96);
    buf.writeBigUInt64LE(8n, 104);
    const slot = 112 + 3 * 32; // slot 3
    buf.writeBigUInt64LE(~9n & ((1n << 64n) - 1n), slot); // bid: low = !seq
    buf.writeBigUInt64LE(14_950n, slot + 8);
    buf.writeBigUInt64LE(99n, slot + 16);
    buf.writeUInt8(0, slot + 24);
    buf.writeUInt8(1, slot + 25);
    const oo = decodeOpenOrders(buf)!;
    expect([oo.baseFree, oo.baseLocked, oo.quoteFree, oo.quoteLocked]).toEqual([5n, 6n, 7n, 8n]);
    expect(oo.slots).toHaveLength(1);
    expect(oo.slots[0]!.side).toBe("bid");
    expect(oo.slots[0]!.priceTicks).toBe(14_950n);
    expect(oo.slots[0]!.clientOrderId).toBe(99n);
    expect(decodeOpenOrders(Buffer.alloc(10))).toBeNull();
  });

  it("derives PDAs deterministically", () => {
    const again = marketKeys(market);
    expect(again.baseVault.equals(keys.baseVault)).toBe(true);
    expect(PublicKey.isOnCurve(keys.marketAuthority.toBytes())).toBe(false);
  });

  it("maps program errors to IDL messages", () => {
    const e = idl.errors[0]!;
    expect(describeError(new Error(`custom program error: 0x${e.code.toString(16)}`))).toBe(e.msg);
    expect(describeError(new Error('{"InstructionError":[0,{"Custom":' + e.code + "}]}"))).toBe(e.msg);
    expect(describeError(new Error("User rejected the request."))).toBe("Request rejected in wallet");
  });
});
