import "~/index.css";

import { PRIMARY_LOCAL_ENVIRONMENT_ID } from "@t3tools/contracts";
import { expect, it, vi } from "vite-plus/test";

import { __resetDesktopPrimaryAuthForTests } from "~/environments/primary/desktopAuth";
import { render, stubGlobal } from "../../../test/render";
import { CoordinatorIssuesPanel } from "./CoordinatorIssuesPanel";
import type { CoordinatorPulseDto } from "./coordinatorApi";
import { SidebarCoordinatorPin } from "./SidebarCoordinatorPin";

const SAMPLE_PULSE: CoordinatorPulseDto = {
  projectId: "proj-mabox",
  backend: "github",
  remoteSlug: "openma-ai/mabox",
  scratchpadDir: "/tmp/coordinators/proj-mabox/workspace",
  config: {
    coordinatorThreadId: "thread-steward-1",
    maxConcurrency: 4,
    autopilot: false,
    maboxPreferred: true,
  },
  plan: {
    hasCycle: false,
    cyclePath: [],
    criticalPath: ["#101", "#102"],
    issues: [
      {
        node: {
          key: "#101",
          title: "Wire Linux 6.9+ FUSE_PASSTHROUGH fast path",
          state: "open",
          labels: ["vfs", "kernel"],
          url: "https://github.com/openma-ai/mabox/issues/101",
        },
        lane: "ready",
        blockedBy: [],
        blocks: ["#102"],
        criticalPathDepth: 2,
        onCriticalPath: true,
      },
      {
        node: {
          key: "#102",
          title: "Modern Linux io_uring zero-copy block path",
          state: "open",
          labels: ["storage"],
        },
        lane: "blocked",
        blockedBy: ["#101"],
        blocks: [],
        criticalPathDepth: 1,
        onCriticalPath: true,
      },
    ],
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
            key: "#101",
            title: "Wire Linux 6.9+ FUSE_PASSTHROUGH fast path",
            state: "open",
            labels: ["vfs", "kernel"],
            url: "https://github.com/openma-ai/mabox/issues/101",
          },
          lane: "ready",
          blockedBy: [],
          blocks: ["#102"],
          criticalPathDepth: 2,
          onCriticalPath: true,
        },
        route: {
          status: "ready",
          target: { providerInstanceId: "codex" },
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

function stubDesktopEnvironment() {
  return stubGlobal("desktopBridge", {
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
}

it("clicking the sidebar Coordinator pin directly opens the Steward thread without any modal", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubDesktopEnvironment();
  using _fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
    new Response(JSON.stringify(SAMPLE_PULSE), {
      status: 200,
      headers: { "content-type": "application/json" },
    }),
  );

  const onOpenCoordinatorThread = vi.fn();
  await using screen = await render(
    <SidebarCoordinatorPin
      projectId="proj-mabox"
      projectName="mabox"
      activeThreadId="thread-steward-1"
      onOpenCoordinatorThread={onOpenCoordinatorThread}
    />,
  );

  const pin = screen.getByTestId("sidebar-coordinator-pin");
  await expect.element(screen.getByText("1 ready")).toBeVisible();
  await expect.element(pin).toHaveAttribute("aria-current", "page");

  await pin.click();
  expect(onOpenCoordinatorThread).toHaveBeenCalledWith(SAMPLE_PULSE);
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});

it("renders managed issues in the right panel, filters by lane, and creates new issues inline", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubDesktopEnvironment();
  using fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = String(input);
    if (url.includes("/api/coordinator/issues")) {
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify(SAMPLE_PULSE), {
      status: 200,
      headers: { "content-type": "application/json" },
    });
  });

  await using screen = await render(
    <div style={{ width: 380, height: 640 }}>
      <CoordinatorIssuesPanel projectId="proj-mabox" projectName="mabox" />
    </div>,
  );

  await expect
    .element(screen.getByText("Wire Linux 6.9+ FUSE_PASSTHROUGH fast path"))
    .toBeVisible();
  await expect
    .element(screen.getByText("Modern Linux io_uring zero-copy block path"))
    .toBeVisible();

  // Filtering to Ready hides blocked issues while keeping ready frontier work visible.
  await screen.getByRole("button", { name: /^Ready/ }).click();
  await expect
    .element(screen.getByText("Wire Linux 6.9+ FUSE_PASSTHROUGH fast path"))
    .toBeVisible();
  await expect
    .element(screen.getByText("Modern Linux io_uring zero-copy block path"))
    .not.toBeInTheDocument();

  // Toggle inline issue composer and submit a new issue.
  await screen.getByRole("button", { name: "Add issue or dependency" }).click();
  await screen.getByPlaceholder("New issue title").fill("Add VirtioFS cache bench");
  await screen.getByRole("button", { name: "Add", exact: true }).click();

  expect(fetchSpy).toHaveBeenCalledWith(
    "http://127.0.0.1:43210/api/coordinator/issues",
    expect.objectContaining({ method: "POST", credentials: "omit" }),
  );
});
