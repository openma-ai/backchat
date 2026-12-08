import { AuthAccessReadScope, AuthAccessWriteScope } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import {
  McpAppDocumentRegistry,
  McpAppRegisterDocumentInput,
  authorizeMcpAppRpcMethod,
  buildMcpAppInitializeResult,
} from "./McpAppsBridge.ts";

const NO_STORE = { "cache-control": "no-store" } as const;
const registry = new McpAppDocumentRegistry();

const json = (body: unknown, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: NO_STORE });

const authenticate = Effect.fn("McpAppsHttp.authenticate")(function* (
  requiredScope: typeof AuthAccessReadScope | typeof AuthAccessWriteScope,
) {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const auth = yield* EnvironmentAuth.EnvironmentAuth;
  const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.option);
  if (Option.isNone(session)) {
    return { ok: false as const, response: json({ error: "unauthorized" }, 401) };
  }
  if (!session.value.scopes.includes(requiredScope)) {
    return { ok: false as const, response: json({ error: "insufficient_scope" }, 403) };
  }
  return { ok: true as const };
});

const decodeRegisterInput = Schema.decodeUnknownOption(McpAppRegisterDocumentInput);

const RpcRequestBody = Schema.Struct({
  docId: Schema.String,
  method: Schema.String,
  params: Schema.optionalKey(Schema.Record(Schema.String, Schema.Unknown)),
  theme: Schema.optionalKey(Schema.Literals(["light", "dark"])),
});
const decodeRpcBody = Schema.decodeUnknownOption(RpcRequestBody);

const registerRoute = HttpRouter.add(
  "POST",
  "/api/mcp-apps/register",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeRegisterInput(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid MCP App document payload" }, 400);
    }

    const now = yield* DateTime.now;
    const registered = yield* Effect.try({
      try: () => registry.register(parsed.value, DateTime.toEpochMillis(now)),
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);
    if (Result.isFailure(registered)) {
      return json({ error: registered.failure }, 400);
    }
    const doc = registered.success;
    return json({
      ok: true,
      docId: doc.docId,
      title: doc.title,
      resourceUri: doc.resourceUri,
      url: `/api/mcp-apps/doc/${doc.docId}`,
    });
  }),
);

const serveDocRoute = HttpRouter.add(
  "GET",
  "/api/mcp-apps/doc/:docId",
  Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest;
    const url = new URL(request.url, "http://127.0.0.1");
    const docId = url.pathname.split("/").pop()?.trim() ?? "";
    const now = yield* DateTime.now;
    const doc = registry.get(docId, DateTime.toEpochMillis(now));
    if (!doc) {
      return HttpServerResponse.text("MCP App document not found or expired", {
        status: 404,
        headers: NO_STORE,
      });
    }
    return HttpServerResponse.text(doc.html, {
      status: 200,
      headers: {
        ...NO_STORE,
        "content-type": "text/html; charset=utf-8",
        "content-security-policy": doc.cspHeader,
        "x-content-type-options": "nosniff",
        "referrer-policy": "no-referrer",
      },
    });
  }),
);

const rpcRoute = HttpRouter.add(
  "POST",
  "/api/mcp-apps/rpc",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeRpcBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid MCP App RPC payload" }, 400);
    }

    const now = yield* DateTime.now;
    const doc = registry.get(parsed.value.docId, DateTime.toEpochMillis(now));
    const toolName =
      typeof parsed.value.params?.name === "string" ? parsed.value.params.name : undefined;
    const authz = authorizeMcpAppRpcMethod({
      method: parsed.value.method,
      ...(toolName ? { toolName } : {}),
      doc,
    });
    if (!authz.ok) {
      return json({ error: authz.reason }, 403);
    }

    if (parsed.value.method === "ui/initialize") {
      return json({
        ok: true,
        result: buildMcpAppInitializeResult({
          theme: parsed.value.theme ?? "dark",
          ...(doc?.title ? { title: doc.title } : {}),
        }),
      });
    }
    if (parsed.value.method === "ping") {
      return json({ ok: true, result: {} });
    }
    return json({ ok: true, result: { accepted: true, method: parsed.value.method } });
  }),
);

export const layer = Layer.mergeAll(registerRoute, serveDocRoute, rpcRoute);
