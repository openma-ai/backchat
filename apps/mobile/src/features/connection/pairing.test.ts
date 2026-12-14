import { resolveRemotePairingTarget } from "@t3tools/shared/remote";
import { describe, expect, it } from "vite-plus/test";

import { buildPairingUrl, extractPairingUrlFromQrPayload, parsePairingUrl } from "./pairing";

describe("buildPairingUrl", () => {
  it("uses HTTP for a schemeless IP address", () => {
    expect(buildPairingUrl("192.168.1.100:3773", "pairing-token")).toBe(
      "http://192.168.1.100:3773/#token=pairing-token",
    );
  });

  it("keeps HTTPS as the default for a schemeless hostname", () => {
    expect(buildPairingUrl("remote.example.com", "pairing-token")).toBe(
      "https://remote.example.com/#token=pairing-token",
    );
  });

  it("pairs with the address's own origin when the address carries a query", () => {
    const pairingUrl = buildPairingUrl(
      "https://remote.example.com/?host=https%3A%2F%2Fother.example.com",
      "pairing-token",
    );

    expect(pairingUrl).toBe("https://remote.example.com/#token=pairing-token");
    expect(resolveRemotePairingTarget({ pairingUrl })).toEqual({
      credential: "pairing-token",
      httpBaseUrl: "https://remote.example.com/",
      wsBaseUrl: "wss://remote.example.com/",
    });
  });
});

describe("extractPairingUrlFromQrPayload", () => {
  it("unwraps mobile deep links that carry an encoded pairing url", () => {
    expect(
      extractPairingUrlFromQrPayload(
        "t3code://pair?pairingUrl=https%3A%2F%2Fremote.example.com%2Fpair%23token%3Dpairing-token",
      ),
    ).toBe("https://remote.example.com/pair#token=pairing-token");
    expect(
      extractPairingUrlFromQrPayload(
        "backchat://pair?pairingUrl=https%3A%2F%2Fbc-demo.openma.ai%2Fpair%23token%3DABC123",
      ),
    ).toBe("https://bc-demo.openma.ai/pair#token=ABC123");
  });
});

describe("parsePairingUrl", () => {
  it("reads hosted pairing links and app deep links into backend host fields", () => {
    expect(
      parsePairingUrl(
        "https://app.t3.codes/pair?host=https%3A%2F%2Fdesktop.tailnet.ts.net%2F#token=pairing-token",
      ),
    ).toEqual({
      host: "https://desktop.tailnet.ts.net",
      code: "pairing-token",
    });
    expect(
      parsePairingUrl(
        "backchat://pair?pairingUrl=https%3A%2F%2Fbc-demo.openma.ai%2Fpair%23token%3DABC123",
      ),
    ).toEqual({
      host: "https://bc-demo.openma.ai",
      code: "ABC123",
    });
    expect(
      parsePairingUrl("https://bc-demo.openma.ai/pair#token=ABC123&e2ee=fp_PinValue-123"),
    ).toEqual({
      host: "https://bc-demo.openma.ai",
      code: "ABC123",
      e2ee: "fp_PinValue-123",
    });
    expect(buildPairingUrl("https://bc-demo.openma.ai", "ABC123", "fp_PinValue-123")).toBe(
      "https://bc-demo.openma.ai/#token=ABC123&e2ee=fp_PinValue-123",
    );
  });
});
