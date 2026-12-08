import "~/index.css";

import { PRIMARY_LOCAL_ENVIRONMENT_ID } from "@t3tools/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

import { __resetDesktopPrimaryAuthForTests } from "~/environments/primary/desktopAuth";
import { render, stubGlobal } from "../../../test/render";
import type { CoordinatorPulseDto } from "./coordinatorApi";
import { SidebarCoordinatorPin } from "./SidebarCoordinatorPin";

const SAMPLE_PULSE: CoordinatorPulseDto = {
  projectId: "proj-mabox",
  backend: "local",
  remoteSlug: null,
  scratchpadDir: "/tmp/coordinators/proj-mabox/workspace",
  config: {
    coordinatorThreadId: "thread-steward-existing",
    maxConcurrency: 4,
    autopilot: false,
    maboxPreferred: true,
  },
  plan: {
    hasCycle: false,
    cyclePath: [],
    criticalPath: ["#1", "#2"],
    issues: [],
    readyFrontier: [],
    counts: {
      total: 2,
      done: 0,
      inReview: 0,
      running: 0,
      ready: 1,
      blocked: 1,
      failed: 0,
      blockedByFailure: 0,
    },
  },
  dispatchPlan: {
    items: [
      {
        issue: {
          node: {
            key: "#1",
            title: "Define Coordinator API contract",
            state: "open",
            labels: ["spec"],
          },
          lane: "ready",
          blockedBy: [],
          blocks: ["#2"],
          criticalPathDepth: 2,
          onCriticalPath: true,
        },
        route: {
          status: "ready",
          target: { providerInstanceId: "codex", model: "gpt-5.4" },
          source: "default",
        },
        isolation: "mabox",
        branchFromDep: null,
      },
    ],
    availableSlots: 4,
    maboxAvailable: true,
    recommendMabox: false,
    maboxRecommendationReason: null,
  },
  needsYou: [],
  conflicts: [],
  unreadEvents: [],
  decision: "silent",
};

it("portals the Coordinator dialog out of the sidebar stacking context and loads pulse with desktop bearer auth", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubGlobal("desktopBridge", {
    getLocalEnvironmentEnabled: () => true,
    getLocalEnvironmentBootstraps: () => [
      {
        id: PRIMARY_LOCAL_ENVIRONMENT_ID,
        label: "Local",
        httpBaseUrl: "http://127.0.0.1:43210",
        wsBaseUrl: "ws://127.0.0.1:43210",
      },
    ],
    getLocalEnvironmentBearerToken: () => Promise.resolve("desktop-test-token"),
  });

  using fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async () => {
    return new Response(JSON.stringify(SAMPLE_PULSE), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  });

  const onStartCoordinatorThread = vi.fn();

  await using screen = await render(
    <>
      <div
        data-testid="sidebar-trap"
        style={{
          position: "relative",
          zIndex: 1,
          overflow: "hidden",
          transform: "translateZ(0)",
          width: 240,
          height: 120,
        }}
      >
        <SidebarCoordinatorPin
          projectId="proj-mabox"
          projectName="mabox"
          onStartCoordinatorThread={onStartCoordinatorThread}
        />
      </div>
      {/* Simulates the main pane composer overlay to the right of the sidebar that previously covered the non-portaled deck. */}
      <div
        data-testid="main-pane-composer"
        style={{
          position: "fixed",
          top: 0,
          right: 0,
          bottom: 0,
          left: 260,
          zIndex: 40,
          pointerEvents: "auto",
        }}
      />
    </>,
  );

  // Pin badge loads live ready count from the local server.
  await expect.element(screen.getByText("1 ready")).toBeVisible();

  await screen.getByTestId("sidebar-coordinator-pin").click();

  const dialog = page.getByRole("dialog", { name: "mabox Coordinator" });
  await expect.element(dialog).toBeVisible();
  await expect.element(page.getByText("Define Coordinator API contract")).toBeVisible();

  // Dialog must be portaled outside the sidebar stacking-context container.
  const sidebarTrap = document.querySelector('[data-testid="sidebar-trap"]');
  const dialogNode = document.querySelector('[role="dialog"]');
  expect(sidebarTrap).not.toBeNull();
  expect(dialogNode).not.toBeNull();
  expect(sidebarTrap?.contains(dialogNode)).toBe(false);

  // Verify the fetch used desktop bearer auth with credentials: "omit" and unencoded `?`.
  expect(fetchSpy).toHaveBeenCalled();
  const [url, init] = fetchSpy.mock.calls[0]!;
  expect(url).toBe("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-mabox");
  expect(init?.credentials).toBe("omit");
  expect(new Headers(init?.headers).get("authorization")).toBe("Bearer desktop-test-token");

  // Real pointer click (no force) proves the portaled dialog sits ABOVE the z-40 main pane overlay.
  await page.getByRole("button", { name: "Chat with Steward" }).click();
  expect(onStartCoordinatorThread).toHaveBeenCalledWith(SAMPLE_PULSE);
  await expect.element(dialog).not.toBeInTheDocument();
});
