// The SHA-256 fingerprint of the server's own HTTPS certificate (`kvistcode-server --lan --https`),
// as `/api/session` reported it when this page connected. Null over plain HTTP, Tailscale and in the
// desktop app.

let current: string | null = null;

export function setServerCertificate(fingerprint: string | null) {
  current = fingerprint;
}

export function serverCertificate(): string | null {
  return current;
}
