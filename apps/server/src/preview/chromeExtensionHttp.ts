import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  PreviewAutomationClientId,
  type PreviewAutomationConnectionId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as PreviewAutomationBroker from "../mcp/PreviewAutomationBroker.ts";
import {
  CHROME_EXTENSION_CLIENT_ID,
  CHROME_EXTENSION_PREVIEW_OPERATIONS,
  ChromeExtensionBridgeHub,
  ChromeExtensionRegisterPayload,
  PickedDomElement,
  ensureChromeExtensionPairingToken,
  formatPickedElementMarkdown,
  translatePreviewRequestToExtensionCommand,
  verifyChromeExtensionPairingToken,
} from "./ChromeExtensionBridge.ts";

const CORS_HEADERS = {
  "cache-control": "no-store",
  "access-control-allow-origin": "*",
  "access-control-allow-methods": "GET, POST, OPTIONS",
  "access-control-allow-headers": "content-type, authorization, x-backchat-extension-token",
  "access-control-allow-private-network": "true",
} as const;

const hubByStateDir = new Map<string, ChromeExtensionBridgeHub>();
const brokerFiberByStateDir = new Map<string, Fiber.Fiber<void, never>>();

function getHub(stateDir: string): ChromeExtensionBridgeHub {
  let hub = hubByStateDir.get(stateDir);
  if (!hub) {
    hub = new ChromeExtensionBridgeHub();
    hubByStateDir.set(stateDir, hub);
  }
  return hub;
}

const json = (body: unknown, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: CORS_HEADERS });

const optionsOk = () => HttpServerResponse.empty({ status: 204, headers: CORS_HEADERS });

const authenticateUser = Effect.fn("ChromeExtensionHttp.authenticateUser")(function* (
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

const authenticateExtension = Effect.fn("ChromeExtensionHttp.authenticateExtension")(function* () {
  const config = yield* ServerConfig.ServerConfig;
  const request = yield* HttpServerRequest.HttpServerRequest;
  const expectedToken = ensureChromeExtensionPairingToken(config.stateDir);
  const tokenHeader = request.headers["x-backchat-extension-token"] ?? null;
  if (verifyChromeExtensionPairingToken(expectedToken, tokenHeader)) {
    return { ok: true as const };
  }
  const userAuth = yield* authenticateUser(AuthAccessWriteScope);
  if (userAuth.ok) {
    return { ok: true as const };
  }
  return { ok: false as const, response: json({ error: "invalid_extension_token" }, 401) };
});

/** Synchronizes the Chrome extension's PreviewAutomationBroker host registration with its preferred state. */
const syncBrokerRegistration = Effect.fn("ChromeExtensionHttp.syncBrokerRegistration")(function* (
  stateDir: string,
  hub: ChromeExtensionBridgeHub,
) {
  const shouldBeRegistered = hub.isConnected() && hub.isPreferred();
  const existingFiber = brokerFiberByStateDir.get(stateDir);

  if (!shouldBeRegistered) {
    if (existingFiber) {
      brokerFiberByStateDir.delete(stateDir);
      yield* Fiber.interrupt(existingFiber).pipe(Effect.ignore);
    }
    return;
  }

  if (existingFiber) {
    return;
  }

  const brokerOpt = yield* Effect.serviceOption(PreviewAutomationBroker.PreviewAutomationBroker);
  const envOpt = yield* Effect.serviceOption(ServerEnvironment.ServerEnvironment);
  if (Option.isNone(brokerOpt) || Option.isNone(envOpt)) {
    return;
  }

  const broker = brokerOpt.value;
  const environmentId = yield* envOpt.value.getEnvironmentId;
  const clientId = PreviewAutomationClientId.make(CHROME_EXTENSION_CLIENT_ID);

  const sessionEffect = broker
    .connect(
      {
        clientId,
        environmentId,
        supportedOperations: [...CHROME_EXTENSION_PREVIEW_OPERATIONS],
      },
      { preferred: true },
    )
    .pipe(
      Effect.flatMap((events) =>
        events.pipe(
          Stream.runForEach((event) => {
            if (event.type === "connected") {
              return broker.focusHost({
                clientId,
                environmentId,
                connectionId: event.connectionId,
                focused: true,
              });
            }
            const connectionId: PreviewAutomationConnectionId = event.connectionId;
            return Effect.tryPromise({
              try: async () => {
                const command = translatePreviewRequestToExtensionCommand(event.request);
                return hub.enqueueCommand(command, event.request.timeoutMs);
              },
              catch: (error) => (error instanceof Error ? error.message : String(error)),
            }).pipe(
              Effect.result,
              Effect.flatMap((outcome) => {
                if (Result.isSuccess(outcome)) {
                  return broker.respond({
                    clientId,
                    connectionId,
                    requestId: event.request.requestId,
                    ok: true,
                    result: outcome.success,
                  });
                }
                return broker.respond({
                  clientId,
                  connectionId,
                  requestId: event.request.requestId,
                  ok: false,
                  error: {
                    _tag: "PreviewAutomationExecutionError",
                    message: outcome.failure,
                  },
                });
              }),
              Effect.ignore,
            );
          }),
        ),
      ),
      Effect.ignore,
      Effect.ensuring(
        Effect.sync(() => {
          brokerFiberByStateDir.delete(stateDir);
        }),
      ),
    );

  const fiber = yield* Effect.forkDetach(sessionEffect);
  brokerFiberByStateDir.set(stateDir, fiber);
});

const decodeRegisterPayload = Schema.decodeUnknownOption(ChromeExtensionRegisterPayload);

const CommandResultBody = Schema.Struct({
  id: Schema.String,
  ok: Schema.Boolean,
  result: Schema.optionalKey(Schema.Unknown),
  error: Schema.optionalKey(Schema.String),
});
const decodeCommandResultBody = Schema.decodeUnknownOption(CommandResultBody);

const PickerSubmitBody = Schema.Struct({
  id: Schema.optionalKey(Schema.String),
  url: Schema.String,
  title: Schema.String,
  selector: Schema.String,
  domPath: Schema.String,
  tagName: Schema.String,
  text: Schema.String,
  outerHtmlSnippet: Schema.String,
  attributes: Schema.Record(Schema.String, Schema.String),
  rect: PickedDomElement.fields.rect,
  note: Schema.optionalKey(Schema.NullOr(Schema.String)),
});
const decodePickerSubmitBody = Schema.decodeUnknownOption(PickerSubmitBody);

const PreferBody = Schema.Struct({
  preferred: Schema.Boolean,
});
const decodePreferBody = Schema.decodeUnknownOption(PreferBody);

const ConsumePickedBody = Schema.Struct({
  id: Schema.String,
});
const decodeConsumePickedBody = Schema.decodeUnknownOption(ConsumePickedBody);

const StartPickerBody = Schema.Struct({
  tabId: Schema.optionalKey(Schema.String),
});
const decodeStartPickerBody = Schema.decodeUnknownOption(StartPickerBody);

const optionsRoutes = Layer.mergeAll(
  HttpRouter.add("OPTIONS", "/api/chrome-extension/register", Effect.succeed(optionsOk())),
  HttpRouter.add("OPTIONS", "/api/chrome-extension/commands/next", Effect.succeed(optionsOk())),
  HttpRouter.add("OPTIONS", "/api/chrome-extension/commands/result", Effect.succeed(optionsOk())),
  HttpRouter.add("OPTIONS", "/api/chrome-extension/picker/submit", Effect.succeed(optionsOk())),
  HttpRouter.add("OPTIONS", "/api/chrome-extension/status", Effect.succeed(optionsOk())),
);

const registerRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/register",
  Effect.gen(function* () {
    const authResult = yield* authenticateExtension();
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeRegisterPayload(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid Chrome extension register payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const now = yield* DateTime.now;
    const registration = hub.register(
      parsed.value,
      DateTime.formatIso(now),
      DateTime.toEpochMillis(now),
    );
    yield* syncBrokerRegistration(config.stateDir, hub);
    return json({ ok: true, registration, preferred: hub.isPreferred() });
  }),
);

const pollNextCommandRoute = HttpRouter.add(
  "GET",
  "/api/chrome-extension/commands/next",
  Effect.gen(function* () {
    const authResult = yield* authenticateExtension();
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const url = new URL(request.url, "http://127.0.0.1");
    const instanceId = url.searchParams.get("instanceId")?.trim() ?? "";
    const waitMsRaw = Number(url.searchParams.get("waitMs") ?? "20000");
    const waitMs = Number.isFinite(waitMsRaw) ? waitMsRaw : 20_000;
    if (!instanceId) {
      return json({ error: "instanceId query parameter is required" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const command = yield* Effect.promise(() => hub.pollNextCommand(instanceId, waitMs));
    if (!command) {
      return HttpServerResponse.empty({ status: 204, headers: CORS_HEADERS });
    }
    return json({ command });
  }),
);

const commandResultRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/commands/result",
  Effect.gen(function* () {
    const authResult = yield* authenticateExtension();
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeCommandResultBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid command result payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const matched = hub.completeCommand(parsed.value);
    return json({ ok: true, matched });
  }),
);

const pickerSubmitRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/picker/submit",
  Effect.gen(function* () {
    const authResult = yield* authenticateExtension();
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodePickerSubmitBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid picked DOM element payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const now = yield* DateTime.now;
    const element: PickedDomElement = {
      id: parsed.value.id ?? `pick-${DateTime.toEpochMillis(now)}`,
      url: parsed.value.url,
      title: parsed.value.title,
      selector: parsed.value.selector,
      domPath: parsed.value.domPath,
      tagName: parsed.value.tagName,
      text: parsed.value.text,
      outerHtmlSnippet: parsed.value.outerHtmlSnippet,
      attributes: parsed.value.attributes,
      rect: parsed.value.rect,
      capturedAt: DateTime.formatIso(now),
      ...(parsed.value.note !== undefined ? { note: parsed.value.note } : {}),
    };
    hub.recordPickedElement(element);
    return json({ ok: true, element, markdown: formatPickedElementMarkdown(element) });
  }),
);

const statusRoute = HttpRouter.add(
  "GET",
  "/api/chrome-extension/status",
  Effect.gen(function* () {
    const authResult = yield* authenticateUser(AuthAccessReadScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const now = yield* DateTime.now;
    const pairingToken = ensureChromeExtensionPairingToken(config.stateDir);
    const status = hub.getStatus(DateTime.toEpochMillis(now));
    return json({
      ...status,
      pairingToken,
      pickedElementsWithMarkdown: status.pickedElements.map((element) => ({
        element,
        markdown: formatPickedElementMarkdown(element),
      })),
    });
  }),
);

const preferRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/prefer",
  Effect.gen(function* () {
    const authResult = yield* authenticateUser(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodePreferBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid prefer payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    hub.setPreferred(parsed.value.preferred);
    yield* syncBrokerRegistration(config.stateDir, hub);
    return json({ ok: true, preferred: hub.isPreferred() });
  }),
);

const startPickerRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/picker/start",
  Effect.gen(function* () {
    const authResult = yield* authenticateUser(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => ({})));
    const parsed = decodeStartPickerBody(rawBody ?? {});
    const tabId = Option.isSome(parsed) ? parsed.value.tabId : undefined;

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const now = yield* DateTime.now;
    const outcome = yield* Effect.tryPromise({
      try: () =>
        hub.enqueueCommand(
          {
            id: `picker-${DateTime.toEpochMillis(now)}`,
            type: "picker.start",
            ...(tabId ? { tabId } : {}),
            payload: {},
          },
          60_000,
        ),
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(outcome)) {
      return json({ error: outcome.failure }, 502);
    }
    return json({ ok: true, result: outcome.success });
  }),
);

const consumePickedRoute = HttpRouter.add(
  "POST",
  "/api/chrome-extension/picker/consume",
  Effect.gen(function* () {
    const authResult = yield* authenticateUser(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeConsumePickedBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid consume payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const hub = getHub(config.stateDir);
    const consumed = hub.consumePickedElement(parsed.value.id);
    if (!consumed) {
      return json({ error: "Picked element not found" }, 404);
    }
    return json({
      ok: true,
      element: consumed,
      markdown: formatPickedElementMarkdown(consumed),
    });
  }),
);

export const layer = Layer.mergeAll(
  optionsRoutes,
  registerRoute,
  pollNextCommandRoute,
  commandResultRoute,
  pickerSubmitRoute,
  statusRoute,
  preferRoute,
  startPickerRoute,
  consumePickedRoute,
);
