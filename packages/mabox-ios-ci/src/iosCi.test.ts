// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-date -- unit tests for standalone mabox-ios-ci engine.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { describe, expect, it } from "vite-plus/test";

import {
  createAscJwt,
  distributeTestFlightBuild,
  generateMonotonicBuildNumber,
  getIosRunner,
  loadIosBuildSpec,
  normalizeAscPrivateKeyPem,
  packageAppBundleToIpa,
  planMaboxCloudBuild,
  planMaboxLinuxBuild,
  preflightAscCredentials,
  renderExportOptionsPlist,
} from "./index.ts";

describe("@t3tools/mabox-ios-ci", () => {
  it("generates and verifies RFC 7515 ES256 App Store Connect JWTs", () => {
    const { privateKey, publicKey } = NodeCrypto.generateKeyPairSync("ec", {
      namedCurve: "prime256v1",
    });
    const privatePem = privateKey.export({ type: "pkcs8", format: "pem" }).toString();
    const base64Pem = Buffer.from(privatePem, "utf8").toString("base64");
    expect(normalizeAscPrivateKeyPem(base64Pem)).toContain("-----BEGIN PRIVATE KEY-----");

    const jwt = createAscJwt(
      {
        keyId: "KEY1234567",
        issuerId: "11111111-2222-3333-4444-555555555555",
        privateKeyPem: normalizeAscPrivateKeyPem(base64Pem),
      },
      1_700_000_000,
      600,
    );
    const parts = jwt.split(".");
    expect(parts).toHaveLength(3);
    const [headerB64, payloadB64, sigB64] = parts as [string, string, string];
    const header = JSON.parse(Buffer.from(headerB64, "base64url").toString("utf8")) as {
      readonly alg: string;
      readonly kid: string;
    };
    const payload = JSON.parse(Buffer.from(payloadB64, "base64url").toString("utf8")) as {
      readonly iss: string;
      readonly aud: string;
      readonly exp: number;
    };
    expect(header).toEqual({ alg: "ES256", kid: "KEY1234567", typ: "JWT" });
    expect(payload.iss).toBe("11111111-2222-3333-4444-555555555555");
    expect(payload.aud).toBe("appstoreconnect-v1");
    expect(payload.exp).toBe(1_700_000_600);

    const verified = NodeCrypto.verify(
      "sha256",
      Buffer.from(`${headerB64}.${payloadB64}`, "utf8"),
      { key: publicKey, dsaEncoding: "ieee-p1363" },
      Buffer.from(sigB64, "base64url"),
    );
    expect(verified).toBe(true);
  });

  it("handles App Store Connect preflight and TestFlight beta group distribution", async () => {
    const { privateKey } = NodeCrypto.generateKeyPairSync("ec", { namedCurve: "prime256v1" });
    const creds = {
      keyId: "K1",
      issuerId: "I1",
      privateKeyPem: privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
    };

    const agreementBlocked = await preflightAscCredentials(creds, async () => {
      return new Response('{"errors":[{"title":"Agreement pending"}]}', { status: 403 });
    });
    expect(agreementBlocked.ok).toBe(false);
    expect(agreementBlocked.detail).toContain("Agreements");

    const nonAdminKey = await preflightAscCredentials(creds, async (input) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.includes("/v1/apps")) {
        return new Response(JSON.stringify({ data: [] }), { status: 200 });
      }
      return new Response('{"errors":[{"title":"Forbidden"}]}', { status: 403 });
    });
    expect(nonAdminKey.ok).toBe(false);
    expect(nonAdminKey.detail).toContain("Admin");

    const adminKeyOk = await preflightAscCredentials(creds, async () => {
      return new Response(JSON.stringify({ data: [{ id: "1" }] }), { status: 200 });
    });
    expect(adminKeyOk.ok).toBe(true);
    expect(adminKeyOk.detail).toContain("cloud certificate access verified");

    const attachedRequests: string[] = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input.toString();
      if (url.includes("/v1/apps?filter[bundleId]=")) {
        return new Response(JSON.stringify({ data: [{ id: "app-1" }] }), { status: 200 });
      }
      if (url.includes("/v1/builds?")) {
        return new Response(
          JSON.stringify({ data: [{ id: "build-99", attributes: { processingState: "VALID" } }] }),
          { status: 200 },
        );
      }
      if (url.includes("/v1/betaBuildLocalizations")) {
        attachedRequests.push(`whatsNew:${init?.method ?? "GET"}`);
        return new Response("{}", { status: 201 });
      }
      if (url.includes("/betaGroups") && !url.includes("/relationships/")) {
        if (init?.method === "POST") {
          attachedRequests.push("createGroup:POST");
          return new Response(
            JSON.stringify({
              data: {
                id: "grp-beta",
                attributes: {
                  name: "Beta",
                  isInternalGroup: false,
                  publicLink: "https://testflight.apple.com/join/DEMO1234",
                },
              },
            }),
            { status: 201 },
          );
        }
        return new Response(
          JSON.stringify({
            data: [{ id: "grp-1", attributes: { name: "Internal", isInternalGroup: true } }],
          }),
          { status: 200 },
        );
      }
      if (url.includes("/betaGroups/grp-1/relationships/builds")) {
        attachedRequests.push(`attach:Internal:${init?.method ?? "GET"}`);
        return new Response(null, { status: 204 });
      }
      if (url.includes("/betaGroups/grp-beta/relationships/builds")) {
        attachedRequests.push(`attach:Beta:${init?.method ?? "GET"}`);
        return new Response(null, { status: 204 });
      }
      if (url.includes("/v1/betaAppReviewSubmissions")) {
        attachedRequests.push(`review:${init?.method ?? "GET"}`);
        return new Response("{}", { status: 201 });
      }
      return new Response("not found", { status: 404 });
    };

    const dist = await distributeTestFlightBuild(
      creds,
      {
        bundleId: "dev.openma.backchat.hub",
        buildNumber: "10042",
        groupName: "Internal,Beta",
        changelog: "Zero-click TestFlight release",
      },
      mockFetch,
    );
    expect(dist.distributed).toBe(true);
    expect(dist.detail).toContain("https://testflight.apple.com/join/DEMO1234");
    expect(attachedRequests).toEqual([
      "whatsNew:POST",
      "attach:Internal:POST",
      "createGroup:POST",
      "attach:Beta:POST",
      "review:POST",
    ]);
  });

  it("generates monotonic build numbers, automatic cloud signing plists, and Mabox Linux xtool plans", async () => {
    expect(generateMonotonicBuildNumber({ GITHUB_RUN_NUMBER: "42", GITHUB_RUN_ATTEMPT: "2" })).toBe(
      "10421",
    );
    expect(generateMonotonicBuildNumber({}, new Date("2026-12-04T09:05:00.000Z"))).toBe(
      "202612040905",
    );

    const plist = renderExportOptionsPlist({
      distribution: "testflight",
      teamId: "TEAM123456",
      uploadToTestFlight: true,
    });
    expect(plist).toContain("<string>app-store-connect</string>");
    expect(plist).toContain("<string>upload</string>");
    expect(plist).toContain("<string>automatic</string>");
    expect(plist).toContain("<string>TEAM123456</string>");

    const tempRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "mabox-ios-spec-"));
    try {
      const appDir = NodePath.join(tempRoot, "apps/ios-hub");
      NodeFS.mkdirSync(appDir, { recursive: true });
      const specPath = NodePath.join(appDir, "ios-ci.json");
      NodeFS.writeFileSync(
        specPath,
        JSON.stringify({
          projectType: "swiftpm",
          appName: "BackchatHub",
          bundleId: "dev.openma.backchat.hub",
          scheme: "BackchatHub",
          version: "0.1.0",
          defaultRunner: "mabox-linux",
          defaultDistribution: "testflight",
        }),
      );

      const spec = loadIosBuildSpec(specPath, {
        repoRoot: tempRoot,
        buildNumber: "10050",
        byoSdkPath: "/opt/custom-darwin-sdk",
      });
      const plan = planMaboxLinuxBuild(spec, { MABOX_IN_GUEST: "1" });
      expect(plan.inGuest).toBe(true);
      expect(plan.guestProjectRelPath).toBe("apps/ios-hub");
      expect(plan.guestCommands.join("\n")).toContain("xtool build --release");
      expect(plan.guestCommands.join("\n")).toContain("rcodesign sign");
      expect(plan.guestCommands.join("\n")).toContain("/opt/custom-darwin-sdk");

      const dryManifest = await getIosRunner("mabox-linux").build(spec, {
        credentials: null,
        dryRun: true,
      });
      expect(dryManifest.runner).toBe("mabox-linux");
      expect(dryManifest.notes.join("\n")).toContain("Dry-run plan");

      const cloudSpec = loadIosBuildSpec(specPath, {
        repoRoot: tempRoot,
        runner: "mabox-cloud",
        buildNumber: "10051",
        maboxEndpoint: "https://mabox.example.com/",
        maboxLinuxPool: "default",
        maboxMacosPool: "macos-arm64",
      });
      const cloudPlan = planMaboxCloudBuild(cloudSpec);
      expect(cloudPlan.endpoint).toBe("https://mabox.example.com");
      expect(cloudPlan.linuxPool).toBe("default");
      expect(cloudPlan.macosPool).toBe("macos-arm64");
      expect(cloudPlan.createArgs).toContain("--ephemeral");
      expect(cloudPlan.execArgsPrefix).toContain("--auto-apple");
      expect(cloudPlan.execArgsPrefix).toContain("macos-arm64");
      expect(cloudPlan.guestCommands.join("\n")).toContain("--runner local-macos");

      const cloudRunner = getIosRunner("mabox-cloud");
      expect(cloudRunner.supportsProjectType("swiftpm")).toBe(true);
      expect(cloudRunner.supportsProjectType("expo")).toBe(true);
      const cloudDry = await cloudRunner.build(cloudSpec, {
        credentials: null,
        dryRun: true,
      });
      expect(cloudDry.runner).toBe("mabox-cloud");
      expect(cloudDry.notes.join("\n")).toContain("linuxPool=default -> macosPool=macos-arm64");
    } finally {
      NodeFS.rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  it("packages and validates an unsigned .app bundle into a standard Payload IPA", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "mabox-ipa-test-"));
    try {
      const appDir = NodePath.join(tempDir, "BackchatHub.app");
      NodeFS.mkdirSync(appDir, { recursive: true });
      NodeFS.writeFileSync(NodePath.join(appDir, "Info.plist"), "<plist/>");
      NodeFS.writeFileSync(NodePath.join(appDir, "BackchatHub"), "binary-placeholder");

      const ipaPath = NodePath.join(tempDir, "out/BackchatHub.ipa");
      const result = await packageAppBundleToIpa({
        appBundlePath: appDir,
        ipaOutputPath: ipaPath,
        stagingDir: NodePath.join(tempDir, "stage"),
      });

      expect(NodeFS.existsSync(result.ipaPath)).toBe(true);
      expect(result.sha256).toMatch(/^[a-f0-9]{64}$/u);
      expect(result.entriesCount).toBeGreaterThanOrEqual(2);
    } finally {
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
