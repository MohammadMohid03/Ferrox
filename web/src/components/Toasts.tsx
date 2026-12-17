import { useToasts, type Toast } from "../state";
import { ArrowUpRight, Check, Cross, Spinner } from "./Icons";

export function Toasts() {
  const { toasts, dismiss } = useToasts();
  return (
    <div className="pointer-events-none fixed right-4 bottom-4 z-50 flex w-[340px] flex-col gap-2">
      {toasts.map((t) => (
        <ToastCard key={t.id} toast={t} onClose={() => dismiss(t.id)} />
      ))}
    </div>
  );
}

function ToastCard({ toast, onClose }: { toast: Toast; onClose(): void }) {
  const tone =
    toast.kind === "success"
      ? "text-buy bg-buy/10"
      : toast.kind === "error"
        ? "text-sell bg-sell/10"
        : "text-accent bg-accent/10";
  return (
    <div className="pointer-events-auto animate-toast-in rounded-xl border border-line-2 bg-panel-2/95 p-3.5 shadow-2xl shadow-black/40 backdrop-blur">
      <div className="flex items-start gap-3">
        <span className={`mt-0.5 flex h-6 w-6 shrink-0 items-center justify-center rounded-full ${tone}`}>
          {toast.kind === "pending" ? <Spinner /> : toast.kind === "error" ? <Cross /> : <Check />}
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-sm font-semibold">{toast.title}</p>
          {toast.body && <p className="mt-0.5 text-xs break-words text-muted">{toast.body}</p>}
          {toast.link && (
            <a
              href={toast.link.href}
              target="_blank"
              rel="noreferrer"
              className="mt-1.5 inline-flex items-center gap-1 text-xs font-medium text-accent hover:underline"
            >
              {toast.link.label} <ArrowUpRight />
            </a>
          )}
        </div>
        <button className="text-dim transition hover:text-text" onClick={onClose} aria-label="Dismiss">
          <Cross className="h-3.5 w-3.5" />
        </button>
      </div>
    </div>
  );
}
