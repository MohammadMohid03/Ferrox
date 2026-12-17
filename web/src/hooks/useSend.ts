import { useCallback, useState } from "react";
import { useConnection, useWallet } from "@solana/wallet-adapter-react";
import { ComputeBudgetProgram, Transaction, type TransactionInstruction } from "@solana/web3.js";
import { explorerTx } from "../lib/config";
import { describeError } from "../lib/program";
import { useMarket, useToasts } from "../state";

export interface SendOptions {
  /** Toast title while pending, e.g. "Placing order". */
  label: string;
  /** Toast title on success. */
  success: string;
  /** Compute-unit limit (default: runtime default). */
  computeUnits?: number;
}

/**
 * Signs with the connected wallet, sends, waits for confirmation and reports
 * progress as a toast with an explorer link. Returns the signature, or null
 * if the user rejected or the transaction failed.
 */
export function useSend() {
  const { connection } = useConnection();
  const { publicKey, sendTransaction } = useWallet();
  const { config } = useMarket();
  const toasts = useToasts();
  const [busy, setBusy] = useState(false);

  const send = useCallback(
    async (ixs: TransactionInstruction[], opts: SendOptions): Promise<string | null> => {
      if (!publicKey) {
        toasts.push({ kind: "error", title: "Connect a wallet first" });
        return null;
      }
      setBusy(true);
      const id = toasts.push({ kind: "pending", title: opts.label, body: "Approve in your wallet…" });
      try {
        const latest = await connection.getLatestBlockhash("confirmed");
        const tx = new Transaction({ feePayer: publicKey, ...latest });
        if (opts.computeUnits) tx.add(ComputeBudgetProgram.setComputeUnitLimit({ units: opts.computeUnits }));
        tx.add(...ixs);
        const signature = await sendTransaction(tx, connection, { preflightCommitment: "confirmed" });
        toasts.update(id, { kind: "pending", title: opts.label, body: "Confirming…" });
        const result = await connection.confirmTransaction({ signature, ...latest }, "confirmed");
        if (result.value.err) throw new Error(JSON.stringify(result.value.err));
        toasts.update(id, {
          kind: "success",
          title: opts.success,
          link: { href: explorerTx(config, signature), label: "View transaction" },
        });
        return signature;
      } catch (err) {
        toasts.update(id, { kind: "error", title: `${opts.label} failed`, body: describeError(err) });
        return null;
      } finally {
        setBusy(false);
      }
    },
    [connection, publicKey, sendTransaction, config, toasts],
  );

  return { send, busy };
}
