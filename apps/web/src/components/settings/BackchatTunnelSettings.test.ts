import { describe, expect, it } from "vite-plus/test";

import { buildTunnelPairingUrl, formatE2eeFingerprint } from "./BackchatTunnelSettings";

describe("BackchatTunnelSettings helpers", () => {
  it("builds pairing URLs with #token and optional #e2ee fingerprint", () => {
    expect(buildTunnelPairingUrl("https://my-host.backchat.test/", "pair-secret")).toBe(
      "https://my-host.backchat.test/pair#token=pair-secret",
    );
    expect(
      buildTunnelPairingUrl("https://my-host.backchat.test/", "pair-secret", "fp_AbC123-xyz"),
    ).toBe("https://my-host.backchat.test/pair#token=pair-secret&e2ee=fp_AbC123-xyz");
    expect(buildTunnelPairingUrl("https://my-host.backchat.test/", "pair-secret", null)).toBe(
      "https://my-host.backchat.test/pair#token=pair-secret",
    );
  });

  it("formats E2EE fingerprints into compact 4-character groups", () => {
    expect(formatE2eeFingerprint("ABCD1234EFGH5678")).toBe("ABCD 1234 EFGH 5678");
  });
});
