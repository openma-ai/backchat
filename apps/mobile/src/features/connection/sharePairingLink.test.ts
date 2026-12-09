import {
  BearerConnectionProfile,
  BearerConnectionTarget,
  type ConnectionCatalogEntry,
} from "@t3tools/client-runtime/connection";
import {
  AuthAccessWriteScope,
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  AuthStandardClientScopes,
  EnvironmentId,
  type AuthSessionState,
} from "@t3tools/contracts";
import * as Option from "effect/Option";
import { describe, expect, it } from "vite-plus/test";

import {
  buildQrSvgPath,
  buildShareablePairingUrl,
  resolveDelegatablePairingScopes,
  selectShareablePairingRoutes,
} from "./sharePairingLink";

function makeBearerRoute(connectionId: string, httpBaseUrl: string) {
  const environmentId = EnvironmentId.make("env-1");
  return {
    target: new BearerConnectionTarget({
      connectionId,
      label: connectionId,
      environmentId,
    }),
    profile: Option.some(
      new BearerConnectionProfile({
        connectionId,
        environmentId,
        label: connectionId,
        httpBaseUrl,
        wsBaseUrl: httpBaseUrl.replace(/^http/, "ws"),
      }),
    ),
  };
}

describe("sharePairingLink", () => {
  it("ranks public HTTPS tunnel ahead of tailnet and LAN, and omits loopback when reachable routes exist", () => {
    const lan = makeBearerRoute("lan", "http://192.168.1.50:3773");
    const tunnel = makeBearerRoute("tunnel", "https://bc-nx7k2yg6wf924ntbozry.openma.ai");
    const tailnet = makeBearerRoute("tailnet", "https://mac-mini.tail123.ts.net");
    const loopback = makeBearerRoute("loopback", "http://127.0.0.1:3773");
    const entry = {
      environmentId: EnvironmentId.make("env-1"),
      target: lan.target,
      profile: lan.profile,
      alternateRoutes: [loopback, tailnet, tunnel],
    } as unknown as ConnectionCatalogEntry;

    const routes = selectShareablePairingRoutes(entry);
    expect(routes.map((r) => r.baseUrl)).toEqual([
      "https://bc-nx7k2yg6wf924ntbozry.openma.ai",
      "https://mac-mini.tail123.ts.net",
      "http://192.168.1.50:3773",
    ]);
    expect(routes[0]?.kind).toBe("public");
  });

  it("falls back to displayUrl when catalog entry has no HTTP routes", () => {
    const routes = selectShareablePairingRoutes(
      undefined,
      "https://bc-s2arv5jjyfspvzjr9j3x.openma.ai",
    );
    expect(routes).toEqual([
      {
        id: "fallback",
        baseUrl: "https://bc-s2arv5jjyfspvzjr9j3x.openma.ai",
        host: "bc-s2arv5jjyfspvzjr9j3x.openma.ai",
        kind: "public",
        isHttps: true,
      },
    ]);
  });

  it("builds canonical /pair#token= URLs", () => {
    expect(
      buildShareablePairingUrl("https://bc-nx7k2yg6wf924ntbozry.openma.ai/", "8PGFTYAFMV5M"),
    ).toBe("https://bc-nx7k2yg6wf924ntbozry.openma.ai/pair#token=8PGFTYAFMV5M");
    expect(buildShareablePairingUrl("http://192.168.1.50:3773", "ABC123")).toBe(
      "http://192.168.1.50:3773/pair#token=ABC123",
    );
  });

  it("attenuates delegated scopes to what the current session holds", () => {
    const baseAuth: AuthSessionState["auth"] = {
      policy: "desktop-managed-local",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["bearer-access-token"],
      sessionCookieName: "t3_session",
    };
    const partialSession: AuthSessionState = {
      authenticated: true,
      auth: baseAuth,
      permissions: [
        AuthOrchestrationReadScope,
        AuthOrchestrationOperateScope,
        AuthAccessWriteScope,
      ],
    };
    expect(resolveDelegatablePairingScopes(partialSession)).toEqual([
      AuthOrchestrationReadScope,
      AuthOrchestrationOperateScope,
      AuthAccessWriteScope,
    ]);

    const fullSession: AuthSessionState = {
      authenticated: true,
      auth: baseAuth,
      permissions: [...AuthStandardClientScopes],
    };
    expect(resolveDelegatablePairingScopes(fullSession)).toEqual([...AuthStandardClientScopes]);
    expect(resolveDelegatablePairingScopes(null)).toEqual([]);
  });

  it("encodes pairing URLs into valid SVG QR path data", () => {
    const qr = buildQrSvgPath("https://bc-nx7k2yg6wf924ntbozry.openma.ai/pair#token=8PGFTYAFMV5M");
    expect(qr.viewBoxSize).toBeGreaterThanOrEqual(25);
    expect(qr.pathData).toContain("M");
    expect(qr.pathData).toContain("v1h-");
  });
});
