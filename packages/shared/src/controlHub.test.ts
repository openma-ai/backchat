import { describe, expect, it } from "vite-plus/test";

import {
  CONTROL_HUB_MAX_FRAME_BYTES,
  decodeControlHubFrame,
  decryptControlHubE2eeText,
  deriveControlHubSharedAesKey,
  encodeControlHubFrame,
  encryptControlHubE2eeText,
  generateControlHubE2eeKeyPair,
  isControlHubMethodAllowed,
  isSensitiveFilePath,
  normalizeControlHubWsUrl,
  sanitizeToolItemForEgress,
  scrubOutboundText,
} from "./controlHub.ts";

describe("controlHub protocol & egress hygiene", () => {
  it("normalizes http/https/ws/wss hub URLs into node and console endpoints", () => {
    expect(normalizeControlHubWsUrl("https://hub.example.workers.dev", "node")).toBe(
      "wss://hub.example.workers.dev/v1/node",
    );
    expect(normalizeControlHubWsUrl("http://127.0.0.1:8787/", "console")).toBe(
      "ws://127.0.0.1:8787/v1/console",
    );
    expect(normalizeControlHubWsUrl("wss://hub.local/v1/node", "node")).toBe(
      "wss://hub.local/v1/node",
    );
    expect(normalizeControlHubWsUrl("ftp://bad.example.com", "node")).toBeNull();
  });

  it("enforces read-only vs chat-only method ceilings", () => {
    expect(isControlHubMethodAllowed("projects.list", "read-only")).toBe(true);
    expect(isControlHubMethodAllowed("threads.read", "read-only")).toBe(true);
    expect(isControlHubMethodAllowed("threads.send", "read-only")).toBe(false);
    expect(isControlHubMethodAllowed("threads.launch", "read-only")).toBe(false);
    expect(isControlHubMethodAllowed("pendingRequests.respond", "read-only")).toBe(false);
    expect(isControlHubMethodAllowed("threads.send", "chat-only")).toBe(true);
    expect(isControlHubMethodAllowed("pendingRequests.respond", "chat-only")).toBe(true);
  });

  it("encodes and decodes text-only frames and rejects oversized or binary inputs", () => {
    const encoded = encodeControlHubFrame({ v: 1, t: "ping", ts: 1234 });
    expect(decodeControlHubFrame(encoded)).toEqual({ v: 1, t: "ping", ts: 1234 });
    expect(decodeControlHubFrame(new Uint8Array([1, 2, 3]))).toBeNull();
    expect(() =>
      encodeControlHubFrame({
        v: 1,
        t: "hub.kick",
        reason: "x".repeat(CONTROL_HUB_MAX_FRAME_BYTES + 100),
      }),
    ).toThrow(/exceeds/u);
  });

  it("redacts secrets, private keys, binary data URLs, and host paths before egress", () => {
    const dirty = [
      "API key sk-proj-abcdefghijklmnopqrstuvwxyz123456",
      "GH token ghp_1234567890abcdefghij1234567890",
      "DB postgres://admin:supersecretpass@db.internal:5432/app",
      "Path /Users/alice/projects/secret-repo/src/index.ts",
      "Image data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwC",
      "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA\n-----END RSA PRIVATE KEY-----",
    ].join("\n");

    const scrubbed = scrubOutboundText(dirty, {
      dlpEnabled: true,
      stripBinary: true,
      scrubPaths: true,
      workspaceRoots: ["/Users/alice/projects/secret-repo"],
    });

    expect(scrubbed.text).not.toContain("sk-proj-");
    expect(scrubbed.text).not.toContain("ghp_123456");
    expect(scrubbed.text).not.toContain("supersecretpass");
    expect(scrubbed.text).not.toContain("/Users/alice");
    expect(scrubbed.text).not.toContain("BEGIN RSA PRIVATE KEY");
    expect(scrubbed.text).not.toContain("iVBORw0KGgo");
    expect(scrubbed.text).toContain("<workspace>/src/index.ts");
    expect(scrubbed.text).toContain("[BINARY_STRIPPED]");
    expect(scrubbed.text).toContain("[REDACTED_PRIVATE_KEY]");
    expect(scrubbed.strippedBinary).toBe(true);
    expect(scrubbed.redactionCount).toBeGreaterThanOrEqual(5);
  });

  it("enforces text-only tool summarization and blocks sensitive files in text-and-summary", () => {
    expect(isSensitiveFilePath(".env.production")).toBe(true);
    expect(isSensitiveFilePath("config/tls.pem")).toBe(true);
    expect(isSensitiveFilePath("src/app.ts")).toBe(false);

    const textOnly = sanitizeToolItemForEgress({
      toolName: "edit_file",
      summary: "Updated 1 file (+5/-2)",
      detailText: "secret implementation code that must not leave host",
      filePaths: ["/Users/alice/repo/src/app.ts"],
      egressLevel: "text-only",
      dlpEnabled: true,
    });
    expect(textOnly.text).toBe("[Tool: edit_file (app.ts)] Updated 1 file (+5/-2)");
    expect(textOnly.text).not.toContain("secret implementation code");

    const sensitiveSummary = sanitizeToolItemForEgress({
      toolName: "read_file",
      detailText: "STRIPE_SECRET=sk_live_123",
      filePaths: ["/Users/alice/repo/.env.local"],
      egressLevel: "text-and-summary",
      dlpEnabled: true,
    });
    expect(sensitiveSummary.text).toContain("[hidden: sensitive file path]");
    expect(sensitiveSummary.text).not.toContain("STRIPE_SECRET");
  });

  it("round-trips WebCrypto ECDH + AES-256-GCM E2EE envelopes", async () => {
    const hostPair = await generateControlHubE2eeKeyPair();
    const clientPair = await generateControlHubE2eeKeyPair();
    const hostKey = await deriveControlHubSharedAesKey(
      hostPair.privateKey,
      clientPair.publicKeyJwk,
      "session-1",
    );
    const clientKey = await deriveControlHubSharedAesKey(
      clientPair.privateKey,
      hostPair.publicKeyJwk,
      "session-1",
    );

    const envelope = await encryptControlHubE2eeText(hostKey, "hello clean world");
    expect(envelope.ct).not.toContain("hello");
    const decrypted = await decryptControlHubE2eeText(clientKey, envelope);
    expect(decrypted).toBe("hello clean world");
  });
});
