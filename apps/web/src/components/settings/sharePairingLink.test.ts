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
  buildDesktopShareablePairingUrl,
  resolveDesktopDelegatablePairingScopes,
  selectDesktopShareablePairingRoutes,
} from "./sharePairingLink";

function makeBearerRoute(connectionId: string, httpBaseUrl: string) {
  const environmentId = EnvironmentId.make("env-remote");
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

describe("desktop sharePairingLink", () => {
  it("ranks public HTTPS Tunnel ahead of Tailscale and LAN, omitting loopback when reachable routes exist", () => {
    const lan = makeBearerRoute("lan", "http://192.168.1.50:3773");
    const entry = {
      environmentId: EnvironmentId.make("env-remote"),
      target: lan.target,
      profile: lan.profile,
      alternateRoutes: [
        makeBearerRoute("loopback", "http://127.0.0.1:3773"),
        makeBearerRoute("tailnet", "https://mac-mini.tail123.ts.net"),
        makeBearerRoute("tunnel", "https://bc-nx7k2yg6wf924ntbozry.openma.ai"),
      ],
    } as unknown as ConnectionCatalogEntry;

    const routes = selectDesktopShareablePairingRoutes({ entry });
    expect(routes.map((r) => r.baseUrl)).toEqual([
      "https://bc-nx7k2yg6wf924ntbozry.openma.ai",
      "https://mac-mini.tail123.ts.net",
      "http://192.168.1.50:3773",
    ]);
  });

  it("builds canonical /pair#token= URLs", () => {
    expect(
      buildDesktopShareablePairingUrl("https://bc-nx7k2yg6wf924ntbozry.openma.ai/", "8PGFTYAFMV5M"),
    ).toBe("https://bc-nx7k2yg6wf924ntbozry.openma.ai/pair#token=8PGFTYAFMV5M");
  });

  it("attenuates scopes to what the current session holds", () => {
    const baseAuth: AuthSessionState["auth"] = {
      policy: "desktop-managed-local",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["bearer-access-token"],
      sessionCookieName: "t3_session",
    };
    const restricted: AuthSessionState = {
      authenticated: true,
      auth: baseAuth,
      permissions: [
        AuthOrchestrationReadScope,
        AuthOrchestrationOperateScope,
        AuthAccessWriteScope,
      ],
    };
    expect(resolveDesktopDelegatablePairingScopes(restricted)).toEqual([
      AuthOrchestrationReadScope,
      AuthOrchestrationOperateScope,
      AuthAccessWriteScope,
    ]);
    expect(
      resolveDesktopDelegatablePairingScopes({
        authenticated: true,
        auth: baseAuth,
        permissions: [...AuthStandardClientScopes],
      }),
    ).toEqual([...AuthStandardClientScopes]);
  });
});
