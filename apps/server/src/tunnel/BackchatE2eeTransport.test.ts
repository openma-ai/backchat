// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-fetch-in-effect -- Integration harness binds a local Node HTTP server and exercises real fetch round-trips.
import * as NodeHttp from "node:http";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  AuthStandardClientScopes,
} from "@t3tools/contracts";
import {
  sealE2eeHttpRequest,
  unsealE2eeHttpResponse,
  verifyE2eeIdentityBundle,
} from "@t3tools/shared/e2eeChannel";
import { describe, expect, it } from "@effect/vitest";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import {
  FetchHttpClient,
  HttpRouter,
  HttpServer,
  HttpServerRequest,
  HttpServerResponse,
} from "effect/http";

import { makeDpopKey } from "../auth/dpop.testkit.ts";
import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as ServerSettings from "../serverSettings.ts";
import { getOrCreateBackchatE2eeIdentity } from "./BackchatE2eeIdentity.ts";
import { readPersistedTunnelConfig, writePersistedTunnelConfig } from "./BackchatTunnelState.ts";
import * as BackchatTunnelHttp from "./http.ts";

const makeTestHttpRoutes = Layer.mergeAll(
  HttpRouter.add(
    "GET",
    "/api/test/protected",
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.result);
      if (session._tag === "Failure") {
        return HttpServerResponse.jsonUnsafe(
          { error: "unauthorized", tag: session.failure._tag },
          { status: 401 },
        );
      }
      return HttpServerResponse.jsonUnsafe({
        ok: true,
        sessionId: session.success.sessionId,
        method: session.success.method,
        host: request.headers.host ?? null,
        proto: request.headers["x-forwarded-proto"] ?? null,
      });
    }),
  ),
  HttpRouter.add(
    "POST",
    "/api/test/echo",
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.result);
      if (session._tag === "Failure") {
        return HttpServerResponse.jsonUnsafe({ error: "unauthorized" }, { status: 401 });
      }
      const body = yield* request.text.pipe(Effect.orElseSucceed(() => ""));
      return HttpServerResponse.jsonUnsafe(
        {
          echoed: body,
          contentType: request.headers["content-type"] ?? null,
          sessionId: session.success.sessionId,
        },
        { status: 201, headers: { "x-inner-marker": "sealed-ok" } },
      );
    }),
  ),
  HttpRouter.add(
    "GET",
    "/api/test/boom",
    Effect.succeed(
      HttpServerResponse.jsonUnsafe(
        { error: "inner_boom" },
        { status: 500, headers: { "x-boom": "yes" } },
      ),
    ),
  ),
);

const buildTestServer = Effect.gen(function* () {
  const baseLayer = Layer.mergeAll(
    Layer.fresh(SqlitePersistence.layerMemory),
    ManagedPolicy.layerTest(),
  ).pipe(
    Layer.provideMerge(
      Layer.fresh(ServerConfig.layerTest(process.cwd(), { prefix: "t3-e2ee-http-test-" })),
    ),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer, FetchHttpClient.layer)),
  );

  const coreLayer = ServerSettings.layer.pipe(
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provideMerge(baseLayer),
  );

  const envAndAuthLayer = EnvironmentAuth.layer.pipe(
    Layer.provideMerge(ServerEnvironment.layer),
    Layer.provideMerge(coreLayer),
  );

  const httpServerLayer = NodeHttpServer.layer(NodeHttp.createServer, {
    host: "127.0.0.1",
    port: 0,
  });

  const fullLayer = HttpRouter.serve(Layer.mergeAll(BackchatTunnelHttp.layer, makeTestHttpRoutes), {
    disableListenLog: true,
  }).pipe(Layer.provideMerge(httpServerLayer), Layer.provideMerge(envAndAuthLayer));

  const context = yield* Layer.build(fullLayer);
  const server = Context.get(context, HttpServer.HttpServer);
  const config = Context.get(context, ServerConfig.ServerConfig);
  const envService = Context.get(context, ServerEnvironment.ServerEnvironment);
  const auth = Context.get(context, EnvironmentAuth.EnvironmentAuth);
  const descriptor = yield* envService.getDescriptor;
  const httpOrigin = HttpServer.formatAddress(server.address);
  const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);

  return {
    httpOrigin,
    stateDir: config.stateDir,
    environmentId: descriptor.environmentId,
    descriptor,
    identity,
    auth,
  };
});

describe("Zero-Knowledge E2EE Sealed HTTP & Policy Routes", () => {
  it.live(
    "round-trips 0-RTT sealed HTTP requests (Bearer + DPoP), forwards inner 4xx/5xx, and rejects replays/tampering/recursion/oversize",
    () =>
      Effect.gen(function* () {
        const env = yield* buildTestServer;
        expect(env.descriptor.capabilities.httpE2ee).toBe(true);
        expect(env.descriptor.capabilities.wsE2ee).toBe(true);
        expect(env.descriptor.e2eeIdentity).toBeDefined();

        const verifiedBundle = verifyE2eeIdentityBundle({
          bundle: env.descriptor.e2eeIdentity!,
          environmentId: env.environmentId,
          expectedFingerprint: env.identity.fingerprint,
        });

        const bearer = yield* env.auth.issueSession({
          scopes: AuthStandardClientScopes,
          label: "e2ee-http-bearer",
        });

        const pairing = yield* env.auth.createPairingLink({
          scopes: AuthStandardClientScopes,
          label: "e2ee-http-dpop",
        });
        const dpopKey = makeDpopKey();
        const dpopToken = yield* env.auth.exchangeBootstrapCredentialForAccessToken(
          pairing.credential,
          undefined,
          { label: "e2ee-dpop-client", deviceType: "desktop" },
          { proofKeyThumbprint: dpopKey.thumbprint },
        );

        // 1. Authenticated POST with Bearer inside sealed envelope
        const postBodyText = JSON.stringify({ secret: "zero-knowledge-payload" });
        const sealedPost = sealE2eeHttpRequest({
          serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
          environmentId: env.environmentId,
          request: {
            method: "POST",
            path: "/api/test/echo",
            headers: [
              ["authorization", `Bearer ${bearer.token}`],
              ["content-type", "application/json"],
            ],
            bodyBase64: Buffer.from(postBodyText, "utf8").toString("base64"),
          },
        });
        const postRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: sealedPost.envelope,
          }),
        );
        expect(postRes.status).toBe(200);
        expect(postRes.headers.get("content-type")).toContain("application/octet-stream");
        const postResBytes = new Uint8Array(yield* Effect.promise(() => postRes.arrayBuffer()));
        const unsealedPost = unsealE2eeHttpResponse({
          envelope: postResBytes,
          resKey: sealedPost.resKey,
          resNonce: sealedPost.resNonce,
          expectedRequestNonce: sealedPost.requestNonce,
        });
        expect(unsealedPost.status).toBe(201);
        expect(
          unsealedPost.headers.some(([k, v]) => k === "x-inner-marker" && v === "sealed-ok"),
        ).toBe(true);
        const parsedEcho = JSON.parse(
          Buffer.from(unsealedPost.bodyBase64 ?? "", "base64").toString("utf8"),
        ) as { echoed: string; sessionId: string };
        expect(parsedEcho.echoed).toBe(postBodyText);
        expect(parsedEcho.sessionId).toBe(bearer.sessionId);

        // 2. Replay of the exact same sealed HTTP envelope is rejected with 409 replay_detected
        const replayRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: sealedPost.envelope,
          }),
        );
        expect(replayRes.status).toBe(409);
        const replayJson = (yield* Effect.promise(() => replayRes.json())) as { error: string };
        expect(replayJson.error).toBe("replay_detected");

        // 3. Authenticated GET with DPoP + preserved outer X-Forwarded-Proto & Host
        const nowSec = Math.floor((yield* DateTime.now).epochMilliseconds / 1_000);
        const publicOrigin = `https://${new URL(env.httpOrigin).host}`;
        const dpopProof = dpopKey.sign({
          method: "GET",
          url: `${publicOrigin}/api/test/protected`,
          token: dpopToken.access_token,
          iat: nowSec,
        });
        const sealedDpop = sealE2eeHttpRequest({
          serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
          environmentId: env.environmentId,
          request: {
            method: "GET",
            path: "/api/test/protected",
            headers: [
              ["authorization", `DPoP ${dpopToken.access_token}`],
              ["dpop", dpopProof],
            ],
          },
        });
        const dpopRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: {
              "content-type": "application/octet-stream",
              "x-forwarded-proto": "https",
            },
            body: sealedDpop.envelope,
          }),
        );
        expect(dpopRes.status).toBe(200);
        const unsealedDpop = unsealE2eeHttpResponse({
          envelope: new Uint8Array(yield* Effect.promise(() => dpopRes.arrayBuffer())),
          resKey: sealedDpop.resKey,
          resNonce: sealedDpop.resNonce,
          expectedRequestNonce: sealedDpop.requestNonce,
        });
        expect(unsealedDpop.status).toBe(200);
        const parsedDpop = JSON.parse(
          Buffer.from(unsealedDpop.bodyBase64 ?? "", "base64").toString("utf8"),
        ) as { ok: boolean; method: string; proto: string };
        expect(parsedDpop.ok).toBe(true);
        expect(parsedDpop.method).toBe("dpop-access-token");
        expect(parsedDpop.proto).toBe("https");

        // 4. Inner 401 and 500 responses return outer HTTP 200 application/octet-stream with sealed inner status
        for (const [path, expectedInnerStatus] of [
          ["/api/test/protected", 401],
          ["/api/test/boom", 500],
        ] as const) {
          const sealedReq = sealE2eeHttpRequest({
            serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
            environmentId: env.environmentId,
            request: { method: "GET", path, headers: [] },
          });
          const outerRes = yield* Effect.promise(() =>
            fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
              method: "POST",
              headers: { "content-type": "application/octet-stream" },
              body: sealedReq.envelope,
            }),
          );
          expect(outerRes.status).toBe(200);
          const unsealed = unsealE2eeHttpResponse({
            envelope: new Uint8Array(yield* Effect.promise(() => outerRes.arrayBuffer())),
            resKey: sealedReq.resKey,
            resNonce: sealedReq.resNonce,
            expectedRequestNonce: sealedReq.requestNonce,
          });
          expect(unsealed.status).toBe(expectedInnerStatus);
        }

        // 5. Tampered envelope is rejected with 400
        const tampered = sealedPost.envelope.slice();
        tampered[tampered.byteLength - 1] = tampered[tampered.byteLength - 1]! ^ 0xff;
        const tamperedRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: tampered,
          }),
        );
        expect(tamperedRes.status).toBe(400);

        // 6. Recursive /api/tunnel/e2ee/http and traversal paths are rejected
        for (const [badPath, expectedStatus] of [
          ["/api/tunnel/e2ee/http", 403],
          ["/api/tunnel/e2ee/http?x=1", 403],
          ["/api/tunnel/../tunnel/e2ee/http", 400],
          ["//evil.example/api", 400],
        ] as const) {
          const sealedBad = sealE2eeHttpRequest({
            serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
            environmentId: env.environmentId,
            request: { method: "POST", path: badPath, headers: [] },
          });
          const badRes = yield* Effect.promise(() =>
            fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
              method: "POST",
              headers: { "content-type": "application/octet-stream" },
              body: sealedBad.envelope,
            }),
          );
          expect(badRes.status).toBe(expectedStatus);
        }

        // 7. Declared Content-Length > 16 MiB is rejected with 413
        const oversizeStatus = yield* Effect.promise(
          () =>
            new Promise<number>((resolve, reject) => {
              const url = new URL(`${env.httpOrigin}/api/tunnel/e2ee/http`);
              const req = NodeHttp.request(
                {
                  hostname: url.hostname,
                  port: Number(url.port),
                  path: url.pathname,
                  method: "POST",
                  headers: {
                    "content-type": "application/octet-stream",
                    "content-length": String(16 * 1024 * 1024 + 1),
                  },
                },
                (res) => {
                  res.resume();
                  resolve(res.statusCode ?? 0);
                },
              );
              req.on("error", reject);
              req.write(Buffer.alloc(64));
            }),
        );
        expect(oversizeStatus).toBe(413);
      }).pipe(Effect.scoped),
  );

  it.live(
    "exposes strictE2eeOnly & e2eeFingerprint in GET /api/tunnel/status and persists POST /api/tunnel/e2ee/policy",
    () =>
      Effect.gen(function* () {
        const env = yield* buildTestServer;
        const admin = yield* env.auth.issueSession({
          scopes: [AuthAccessReadScope, AuthAccessWriteScope],
          label: "tunnel-policy-admin",
        });
        const readOnly = yield* env.auth.issueSession({
          scopes: [AuthAccessReadScope],
          label: "tunnel-policy-reader",
        });

        // 1. Before tunnel is configured, POST /api/tunnel/e2ee/policy returns 503
        const unconfiguredPolicyRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(unconfiguredPolicyRes.status).toBe(503);
        expect(
          (yield* Effect.promise(() => unconfiguredPolicyRes.json())) as { error: string },
        ).toEqual({ error: "tunnel_not_configured" });

        // 2. Insufficient scope returns 403
        const forbiddenRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${readOnly.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(forbiddenRes.status).toBe(403);

        // 3. Configure tunnel, check status, then toggle strictE2eeOnly live
        writePersistedTunnelConfig(env.stateDir, {
          relayUrl: "http://127.0.0.1:1",
          slug: "bc-policy-test",
          publicUrl: "https://bc-policy-test.openma.ai",
          nodeToken: "test-node-token",
          environmentId: env.environmentId,
          registeredAt: "2026-06-20T00:00:00.000Z",
        });

        const initialStatusRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/status`, {
            headers: { authorization: `Bearer ${admin.token}` },
          }),
        );
        expect(initialStatusRes.status).toBe(200);
        const initialStatus = (yield* Effect.promise(() => initialStatusRes.json())) as {
          strictE2eeOnly: boolean;
          e2eeFingerprint: string;
        };
        expect(initialStatus.strictE2eeOnly).toBe(false);
        expect(initialStatus.e2eeFingerprint).toBe(env.identity.fingerprint);

        const enableStrictRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(enableStrictRes.status).toBe(200);
        expect(yield* Effect.promise(() => enableStrictRes.json())).toEqual({
          ok: true,
          strictE2eeOnly: true,
        });
        expect(readPersistedTunnelConfig(env.stateDir)?.strictE2eeOnly).toBe(true);

        const updatedStatusRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/status`, {
            headers: { authorization: `Bearer ${admin.token}` },
          }),
        );
        const updatedStatus = (yield* Effect.promise(() => updatedStatusRes.json())) as {
          strictE2eeOnly: boolean;
          e2eeFingerprint: string;
        };
        expect(updatedStatus.strictE2eeOnly).toBe(true);
        expect(updatedStatus.e2eeFingerprint).toBe(env.identity.fingerprint);
      }).pipe(Effect.scoped),
  );
});
