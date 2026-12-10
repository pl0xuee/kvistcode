import { describe, expect, it } from "vitest";
import { renderToString } from "@/test/render";
import { CertificateRow } from "./CertificateRow";

const FINGERPRINT = "AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89:AB:CD:EF:01:23:45:67:89";

describe("CertificateRow", () => {
  it("shows the server's certificate fingerprint over its own HTTPS", () => {
    const html = renderToString(<CertificateRow fingerprint={FINGERPRINT} />);
    expect(html).toContain(FINGERPRINT);
    expect(html).toContain("SHA-256");
  });

  it("renders nothing over plain HTTP, Tailscale or from older servers", () => {
    expect(renderToString(<CertificateRow fingerprint={null} />)).toBe("");
    expect(renderToString(<CertificateRow fingerprint={undefined} />)).toBe("");
  });
});
