// Exact decimal helpers on bigint. Amounts never pass through floats on the
// way to a transaction; floats are only used to draw charts and bars.

const DECIMAL = /^\s*(\d*)(?:\.(\d*))?\s*$/;

/** Parses a non-negative decimal string into `decimals`-scaled units. */
export function parseUnits(text: string, decimals: number): bigint | null {
  const m = DECIMAL.exec(text);
  if (!m) return null;
  const whole = m[1] ?? "";
  const frac = m[2] ?? "";
  if (whole === "" && frac === "") return null;
  if (frac.length > decimals) {
    // Reject digits beyond the precision instead of silently rounding.
    if (/[1-9]/.test(frac.slice(decimals))) return null;
  }
  const padded = (frac + "0".repeat(decimals)).slice(0, decimals);
  return BigInt(whole || "0") * 10n ** BigInt(decimals) + BigInt(padded || "0");
}

/** Formats `decimals`-scaled units, trimming trailing zeros. */
export function formatUnits(value: bigint, decimals: number, maxFraction = decimals): string {
  const negative = value < 0n;
  let v = negative ? -value : value;
  const scale = 10n ** BigInt(decimals);
  if (maxFraction < decimals) {
    // Round half up to `maxFraction` digits.
    const drop = 10n ** BigInt(decimals - maxFraction);
    v = ((v + drop / 2n) / drop) * drop;
  }
  const whole = v / scale;
  let frac = (v % scale).toString().padStart(decimals, "0").slice(0, maxFraction);
  frac = frac.replace(/0+$/, "");
  const body = frac ? `${whole}.${frac}` : whole.toString();
  return negative ? `-${body}` : body;
}

/** Adds thousands separators to a plain decimal string. */
export function groupThousands(text: string): string {
  const [whole = "", frac] = text.split(".");
  const sign = whole.startsWith("-") ? "-" : "";
  const digits = sign ? whole.slice(1) : whole;
  const grouped = digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  return frac !== undefined ? `${sign}${grouped}.${frac}` : `${sign}${grouped}`;
}

/** Fixed number of fraction digits for display (pads with zeros). */
export function fixed(text: string, digits: number): string {
  const n = Number(text);
  if (!Number.isFinite(n)) return text;
  return n.toLocaleString("en-US", {
    minimumFractionDigits: digits,
    maximumFractionDigits: digits,
  });
}

/** Ceiling division for non-negative bigints. */
export function divCeil(a: bigint, b: bigint): bigint {
  return (a + b - 1n) / b;
}

/** Number of fraction digits needed to show `step` exactly. */
export function fractionDigits(step: string): number {
  const frac = step.split(".")[1];
  return frac ? frac.replace(/0+$/, "").length : 0;
}
