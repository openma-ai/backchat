import { describe, expect, it } from "vite-plus/test";

import { TunnelNodeDO } from "./nodeDo.ts";
import { isBlockedScannerPath } from "./worker.ts";

describe("Worker edge scanner shield", () => {
  it("blocks common vulnerability scanner probe paths before waking Durable Objects", () => {
    expect(isBlockedScannerPath("/.env")).toBe(true);
    expect(isBlockedScannerPath("/.git/config")).toBe(true);
    expect(isBlockedScannerPath("/adminer.php")).toBe(true);
    expect(isBlockedScannerPath("/wp-login.php")).toBe(true);
    expect(isBlockedScannerPath("/wp-admin/install.php")).toBe(true);
    expect(isBlockedScannerPath("/phpmyadmin/index.php")).toBe(true);

    // Valid Backchat routes must never be blocked.
    expect(isBlockedScannerPath("/")).toBe(false);
    expect(isBlockedScannerPath("/ws")).toBe(false);
    expect(isBlockedScannerPath("/api/coordinator/pulse")).toBe(false);
    expect(isBlockedScannerPath("/assets/main-abcd1234.js")).toBe(false);
  });
});

describe("NodeDO zero-SQLite in-memory warm bootstrap cache", () => {
  it("stores encrypted warm bootstrap in RAM, serves authenticated reads in 1 hop, and clears on revoke", async () => {
    const node = new TunnelNodeDO();

    // Fail-closed: reject unencrypted warm bootstrap blobs.
    const unencryptedRes = await node.fetch(
      new Request("https://node.internal/__tunnel/warm-bootstrap", {
        method: "PUT",
        headers: { "content-type": "application/octet-stream" },
        body: new Uint8Array([1, 2, 3]),
      }),
    );
    expect(unencryptedRes.status).toBe(400);

    // Accept encrypted ciphertext blob with sequence metadata.
    const ciphertext = new Uint8Array([10, 20, 30, 40]);
    const putRes = await node.fetch(
      new Request("https://node.internal/__tunnel/warm-bootstrap", {
        method: "PUT",
        headers: {
          "content-type": "application/octet-stream",
          "x-backchat-warm-encrypted": "1",
          "x-backchat-warm-seq": "42",
        },
        body: ciphertext,
      }),
    );
    expect(putRes.status).toBe(200);

    // Unauthenticated client read is rejected fail-closed.
    const unauthRead = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", { method: "GET" }),
    );
    expect(unauthRead.status).toBe(401);

    // Authenticated client read returns ciphertext directly from NodeDO RAM without a host tunnel.
    const authRead = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", {
        method: "GET",
        headers: { authorization: "Bearer test-session" },
      }),
    );
    expect(authRead.status).toBe(200);
    expect(authRead.headers.get("x-backchat-warm-seq")).toBe("42");
    expect(authRead.headers.get("x-backchat-warm-encrypted")).toBe("1");
    expect(new Uint8Array(await authRead.arrayBuffer())).toEqual(ciphertext);

    // Revoking node clears RAM warm cache immediately.
    const revokeRes = await node.fetch(
      new Request("https://node.internal/__tunnel/revoke", { method: "POST" }),
    );
    expect(revokeRes.status).toBe(200);

    const afterRevoke = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", {
        method: "GET",
        headers: { authorization: "Bearer test-session" },
      }),
    );
    expect(afterRevoke.status).toBe(204);
  });
});
