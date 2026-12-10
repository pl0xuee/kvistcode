/**
 * "Certificate" in the settings sheet, while the headless server runs `--lan --https` with its own
 * self-signed certificate: the SHA-256 fingerprint, to compare once with the browser's certificate details
 * and with what `kvistcode-server` printed. Renders nothing over plain HTTP or Tailscale.
 */
export function CertificateRow({ fingerprint }: { fingerprint: string | null | undefined }) {
  if (!fingerprint) return null;
  return (
    <section aria-label="Certificate" className="py-3">
      <p className="text-[14px] text-muted">Certificate fingerprint (SHA-256)</p>
      <p className="selectable mt-1 break-all font-mono text-[12.5px] leading-snug text-fg">{fingerprint}</p>
      <p className="mt-1 text-[12.5px] leading-snug text-muted">
        The server made this certificate itself. It should match the one your browser shows and the one the server
        printed when it started.
      </p>
    </section>
  );
}
