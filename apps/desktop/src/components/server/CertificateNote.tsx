import { ShieldCheck } from "lucide-react";
import { cn } from "@/lib/utils";

/**
 * The server's own HTTPS certificate (`kvistcode-server --lan --https`): its SHA-256 fingerprint, to
 * compare once with the browser's certificate details and with what the server printed at startup.
 */
export function CertificateNote({ fingerprint, className }: { fingerprint: string; className?: string }) {
  return (
    <div role="note" className={cn("flex gap-3 rounded-xl border border-line bg-card/60 px-4 py-3 edge", className)}>
      <ShieldCheck className="mt-0.5 h-4 w-4 shrink-0 text-ok" />
      <div className="min-w-0 flex-1">
        <div className="text-body font-medium">Encrypted with the server's own certificate</div>
        <p className="mt-0.5 text-small leading-relaxed text-muted">
          Browsers warn about it once, because no authority signed it. Check that the fingerprint your browser shows
          matches this one and the one the server printed when it started:
        </p>
        <p className="selectable mt-1.5 break-all font-mono text-caption text-fg/90">{fingerprint}</p>
      </div>
    </div>
  );
}
