// @effect-diagnostics nodeBuiltinImport:off - Creates isolated temporary directories for HTTP router tests.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { AuthOrchestrationOperateScope, AuthOrchestrationReadScope } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { HttpRouter } from "effect/http";
import { afterEach, describe, expect, it } from "vite-plus/test";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerHttp from "../http.ts";
import * as CoordinatorHttp from "./http.ts";

const tempDirs: Array<string> = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

type CoordinatorTestScope =
  | typeof AuthOrchestrationReadScope
  | typeof AuthOrchestrationOperateScope;

function makeFakeAuthLayer(tokens: Record<string, ReadonlyArray<CoordinatorTestScope>>) {
  return Layer.succeed(EnvironmentAuth.EnvironmentAuth, {
    authenticateHttpRequest: (request: {
      readonly headers: Record<string, string | undefined>;
    }) => {
      const authHeader = request.headers.authorization ?? "";
      const match = /^(?:Bearer|DPoP)\s+(.+)$/i.exec(authHeader.trim());
      const token = match?.[1]?.trim();
      const scopes = token ? tokens[token] : undefined;
      if (!scopes) {
        return Effect.fail("unauthorized");
      }
      return Effect.succeed({
        sessionId: `session-${token}`,
        subject: "test-user",
        scopes,
      });
    },
  } as unknown as EnvironmentAuth.EnvironmentAuth["Service"]);
}

function createCoordinatorTestHandler(tokens: Record<string, ReadonlyArray<CoordinatorTestScope>>) {
  const cwd = makeTempDir("coordinator-http-cwd-");
  const layerConfig = ServerConfig.layerTest(cwd, { prefix: "coordinator-http-state-" });
  const layerApp = Layer.merge(CoordinatorHttp.layer, ServerHttp.layerBrowserApiCors).pipe(
    Layer.provideMerge(makeFakeAuthLayer(tokens)),
    Layer.provideMerge(layerConfig),
    Layer.provideMerge(NodeServices.layer),
  );
  return HttpRouter.toWebHandler(layerApp, { disableLogger: true });
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && NodeFS.existsSync(dir)) {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  }
});

describe("CoordinatorHttp end-to-end", () => {
  it("allows packaged desktop CORS preflight from backchat://app", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({});
    try {
      const response = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-1", {
          method: "OPTIONS",
          headers: {
            origin: "backchat://app",
            "access-control-request-method": "GET",
            "access-control-request-headers": "authorization, content-type, dpop",
          },
        }),
      );

      expect(response.status).toBe(204);
      expect(response.headers.get("access-control-allow-origin")).toBe("*");
      const allowedHeaders = new Set(
        (response.headers.get("access-control-allow-headers") ?? "")
          .split(",")
          .map((value) => value.trim().toLowerCase()),
      );
      expect(allowedHeaders.has("authorization")).toBe(true);
      expect(allowedHeaders.has("content-type")).toBe(true);
      expect(allowedHeaders.has("dpop")).toBe(true);
    } finally {
      await dispose();
    }
  });

  it("enforces authentication and orchestration scopes", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({
      "read-only-token": [AuthOrchestrationReadScope],
    });
    try {
      const unauth = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-auth"),
      );
      expect(unauth.status).toBe(401);

      const readOk = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-auth", {
          headers: { authorization: "DPoP read-only-token" },
        }),
      );
      expect(readOk.status).toBe(200);

      const writeDenied = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: {
            authorization: "DPoP read-only-token",
            "content-type": "application/json",
          },
          body: JSON.stringify({ projectId: "proj-auth", title: "Should be forbidden" }),
        }),
      );
      expect(writeDenied.status).toBe(403);
    } finally {
      await dispose();
    }
  });

  it("serves pulse, issue DAG mutations, config updates, and Steward prompt end-to-end", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({
      "desktop-token": [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
    });
    const authHeaders = {
      authorization: "Bearer desktop-token",
      "content-type": "application/json",
    };

    try {
      const create1 = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            title: "Spec API contract",
            labels: ["spec"],
          }),
        }),
      );
      expect(create1.status).toBe(200);
      const issue1 = (await create1.json()) as { ok: boolean; issue: { key: string } };
      expect(issue1.ok).toBe(true);

      const create2 = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            title: "Implement handler",
            labels: ["backend"],
          }),
        }),
      );
      expect(create2.status).toBe(200);
      const issue2 = (await create2.json()) as { ok: boolean; issue: { key: string } };

      const link = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/blocks", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            fromKey: issue1.issue.key,
            toKey: issue2.issue.key,
          }),
        }),
      );
      expect(link.status).toBe(200);

      const updateConfig = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            coordinatorThreadId: "thread-steward-1",
            maboxPreferred: false,
          }),
        }),
      );
      expect(updateConfig.status).toBe(200);

      const pulseRes = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-dag", {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(pulseRes.status).toBe(200);
      const pulse = (await pulseRes.json()) as {
        backend: string;
        config: { coordinatorThreadId: string | null; maboxPreferred: boolean };
        plan: {
          criticalPath: ReadonlyArray<string>;
          counts: { total: number; ready: number; blocked: number };
        };
      };
      expect(pulse.backend).toBe("local");
      expect(pulse.config.coordinatorThreadId).toBe("thread-steward-1");
      expect(pulse.config.maboxPreferred).toBe(false);
      expect(pulse.plan.counts.total).toBe(2);
      expect(pulse.plan.counts.ready).toBe(1);
      expect(pulse.plan.counts.blocked).toBe(1);
      expect(pulse.plan.criticalPath).toEqual([issue1.issue.key, issue2.issue.key]);

      const promptRes = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/prompt?projectId=proj-dag", {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(promptRes.status).toBe(200);
      const prompt = (await promptRes.json()) as {
        projectId: string;
        scratchpadDir: string;
        systemPrompt: string;
      };
      expect(prompt.projectId).toBe("proj-dag");
      expect(NodeFS.existsSync(prompt.scratchpadDir)).toBe(true);
      expect(prompt.systemPrompt).toContain(issue1.issue.key);
    } finally {
      await dispose();
    }
  });
});
