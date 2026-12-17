// Runtime configuration, served as /config.json by `ferrox-demo serve` (or
// any static host). Nothing is baked in at build time, so one build works on
// localnet and devnet.

export type Cluster = "localnet" | "devnet";

export interface AppConfig {
  cluster: Cluster;
  rpcUrl: string;
  apiUrl: string;
  programId: string;
  /** Market to open first; the API's first market if empty. */
  market: string;
  baseSymbol: string;
  quoteSymbol: string;
  /** `POST /faucet` is available (localnet demo). */
  faucet: boolean;
}

const DEFAULTS: AppConfig = {
  cluster: "localnet",
  rpcUrl: "http://127.0.0.1:8899",
  apiUrl: "http://127.0.0.1:8080",
  programId: "",
  market: "",
  baseSymbol: "BASE",
  quoteSymbol: "QUOTE",
  faucet: false,
};

export async function loadConfig(): Promise<AppConfig> {
  try {
    const res = await fetch("/config.json", { cache: "no-store" });
    if (!res.ok) return DEFAULTS;
    const raw = (await res.json()) as Partial<AppConfig>;
    const cluster: Cluster = raw.cluster === "devnet" ? "devnet" : "localnet";
    return { ...DEFAULTS, ...raw, cluster };
  } catch {
    return DEFAULTS;
  }
}

export function explorerTx(config: AppConfig, signature: string): string {
  const cluster =
    config.cluster === "devnet"
      ? "cluster=devnet"
      : `cluster=custom&customUrl=${encodeURIComponent(config.rpcUrl)}`;
  return `https://explorer.solana.com/tx/${signature}?${cluster}`;
}
