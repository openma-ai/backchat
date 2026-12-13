import "~/index.css";

import {
  EnvironmentId,
  PRIMARY_LOCAL_ENVIRONMENT_ID,
  ProjectId,
  ProviderDriverKind,
  ProviderInstanceId,
  type ServerProvider,
} from "@t3tools/contracts";
import { expect, it, vi } from "vite-plus/test";
import { page } from "vite-plus/test/browser";

import { __resetDesktopPrimaryAuthForTests } from "~/environments/primary/desktopAuth";
import { render, stubGlobal } from "../../../test/render";
import { CoordinatorIssuesPanel } from "./CoordinatorIssuesPanel";
import type { CoordinatorPulseDto } from "./coordinatorApi";
import { SidebarCoordinatorPin, type SidebarCoordinatorProjectItem } from "./SidebarCoordinatorPin";

const SAMPLE_PROVIDERS: ReadonlyArray<ServerProvider> = [
  {
    instanceId: ProviderInstanceId.make("codex"),
    driver: ProviderDriverKind.make("codex"),
    displayName: "Codex",
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-12-08T00:00:00.000Z",
    models: [
      {
        slug: "gpt-5.4",
        name: "GPT-5.4",
        shortName: "GPT-5.4",
        isDefault: true,
        isCustom: false,
        capabilities: {},
      },
      {
        slug: "gpt-5.3-codex",
        name: "GPT-5.3 Codex",
        shortName: "GPT-5.3",
        isCustom: false,
        capabilities: {},
      },
    ],
    slashCommands: [],
    skills: [],
  },
  {
    instanceId: ProviderInstanceId.make("claudeAgent"),
    driver: ProviderDriverKind.make("claudeAgent"),
    displayName: "Claude Code",
    enabled: true,
    installed: true,
    version: "1.0.0",
    status: "ready",
    auth: { status: "authenticated" },
    checkedAt: "2026-12-08T00:00:00.000Z",
    models: [
      {
        slug: "claude-opus-4-6",
        name: "Claude Opus 4.6",
        shortName: "Opus 4.6",
        isDefault: true,
        isCustom: false,
        capabilities: {},
      },
      {
        slug: "claude-sonnet-4-6",
        name: "Claude Sonnet 4.6",
        shortName: "Sonnet 4.6",
        isCustom: false,
        capabilities: {},
      },
    ],
    slashCommands: [],
    skills: [],
  },
];

const SAMPLE_PULSE: CoordinatorPulseDto = {
  projectId: "proj-mabox",
  backend: "github",
  remoteSlug: "openma-ai/mabox",
  scratchpadDir: "/tmp/coordinators/proj-mabox/workspace",
  config: {
    coordinatorThreadId: "thread-steward-1",
    defaultTarget: { providerInstanceId: "codex", model: "gpt-5.4" },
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

function makeSidebarProject(projectId: string, displayName: string): SidebarCoordinatorProjectItem {
  const environmentId = EnvironmentId.make(PRIMARY_LOCAL_ENVIRONMENT_ID);
  const id = ProjectId.make(projectId);
  const ref = {
    environmentId,
    projectId: id,
  };
  const project = {
    id,
    environmentId,
    workspaceRoot: `/tmp/${displayName}`,
    title: displayName,
    faviconPath: null,
    projectIcon: null,
  };
  return {
    ...project,
    projectKey: `${environmentId}:${projectId}`,
    displayName,
    memberProjects: [project],
    memberProjectRefs: [ref],
  };
}

it("clicking a sidebar Coordinator avatar directly opens the Steward thread without any modal", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubDesktopEnvironment();
  using _fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(
    async () =>
      new Response(JSON.stringify(SAMPLE_PULSE), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
  );

  const maboxProject = makeSidebarProject("proj-mabox", "mabox");
  const webProject = makeSidebarProject("proj-web", "backchat-web");
  const onOpenCoordinatorThread = vi.fn();
  await using screen = await render(
    <SidebarCoordinatorPin
      projects={[maboxProject, webProject]}
      activeThreadId="thread-steward-1"
      onOpenCoordinatorThread={onOpenCoordinatorThread}
    />,
  );

  await expect.element(screen.getByTestId("sidebar-coordinator-strip")).toBeVisible();
  const maboxAvatar = screen.getByRole("button", { name: "mabox Coordinator" });
  const webAvatar = screen.getByRole("button", { name: "backchat-web Coordinator" });
  await expect.element(maboxAvatar).toBeVisible();
  await expect.element(webAvatar).toBeVisible();
  await expect.element(maboxAvatar).toHaveAttribute("aria-current", "page");
  await expect
    .element(screen.getByTestId("sidebar-coordinator-badge").first())
    .toHaveTextContent("1");

  await maboxAvatar.click();
  expect(onOpenCoordinatorThread).toHaveBeenCalledWith(
    maboxProject.memberProjectRefs[0],
    SAMPLE_PULSE,
  );
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});

it("collapses overflowing Coordinator avatars into a single row and remembers expanded state", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubDesktopEnvironment();
  using _fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(
    async () =>
      new Response(JSON.stringify(SAMPLE_PULSE), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
  );
  window.localStorage.removeItem("backchat:sidebar-coordinator-strip-expanded");

  const projects = [
    makeSidebarProject("proj-1", "alpha"),
    makeSidebarProject("proj-2", "beta"),
    makeSidebarProject("proj-3", "gamma"),
    makeSidebarProject("proj-4", "delta"),
    makeSidebarProject("proj-5", "epsilon"),
    makeSidebarProject("proj-6", "zeta"),
  ];

  const first = await render(
    <div style={{ width: 220 }}>
      <SidebarCoordinatorPin projects={projects} onOpenCoordinatorThread={vi.fn()} />
    </div>,
  );
  try {
    const strip = first.getByTestId("sidebar-coordinator-strip");
    const toggle = first.getByTestId("sidebar-coordinator-toggle");
    await expect.element(strip).toHaveAttribute("data-expanded", "false");
    await expect.element(toggle).toHaveAttribute("aria-expanded", "false");

    await toggle.click();
    await expect.element(strip).toHaveAttribute("data-expanded", "true");
    await expect.element(toggle).toHaveAttribute("aria-expanded", "true");
  } finally {
    await first.unmount();
  }

  await using second = await render(
    <div style={{ width: 220 }}>
      <SidebarCoordinatorPin projects={projects} onOpenCoordinatorThread={vi.fn()} />
    </div>,
  );
  const remountedStrip = second.getByTestId("sidebar-coordinator-strip");
  const remountedToggle = second.getByTestId("sidebar-coordinator-toggle");
  await expect.element(remountedStrip).toHaveAttribute("data-expanded", "true");
  await remountedToggle.click();
  await expect.element(remountedStrip).toHaveAttribute("data-expanded", "false");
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
      <CoordinatorIssuesPanel
        projectId="proj-mabox"
        projectName="mabox"
        providersOverride={SAMPLE_PROVIDERS}
      />
    </div>,
  );

  await expect
    .element(screen.getByText("Wire Linux 6.9+ FUSE_PASSTHROUGH fast path"))
    .toBeVisible();
  await expect
    .element(screen.getByText("Modern Linux io_uring zero-copy block path"))
    .toBeVisible();

  await screen.getByRole("button", { name: /^Ready/ }).click();
  await expect
    .element(screen.getByText("Wire Linux 6.9+ FUSE_PASSTHROUGH fast path"))
    .toBeVisible();
  await expect
    .element(screen.getByText("Modern Linux io_uring zero-copy block path"))
    .not.toBeInTheDocument();

  await screen.getByRole("button", { name: "Add issue or dependency" }).click();
  await screen.getByPlaceholder("New issue title").fill("Add VirtioFS cache bench");
  await screen.getByRole("button", { name: "Add", exact: true }).click();

  expect(fetchSpy).toHaveBeenCalledWith(
    "http://127.0.0.1:43210/api/coordinator/issues",
    expect.objectContaining({ method: "POST", credentials: "omit" }),
  );
});

it("lets users pick both project default and per-issue harness and model", async () => {
  using _authReset = { [Symbol.dispose]: () => __resetDesktopPrimaryAuthForTests() };
  using _bridge = stubDesktopEnvironment();
  const requests: Array<{ readonly url: string; readonly body: unknown }> = [];

  using _fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    if (init?.method === "POST") {
      requests.push({
        url,
        body: typeof init.body === "string" ? JSON.parse(init.body) : null,
      });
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
    <div style={{ width: 400, height: 640 }}>
      <CoordinatorIssuesPanel
        projectId="proj-mabox"
        projectName="mabox"
        providersOverride={SAMPLE_PROVIDERS}
      />
    </div>,
  );

  await expect
    .element(screen.getByText("Wire Linux 6.9+ FUSE_PASSTHROUGH fast path"))
    .toBeVisible();

  // 1. Change project default worker harness & model to Claude Code / Opus 4.6.
  await screen.getByRole("button", { name: "Default worker harness and model" }).click();
  await page.getByRole("button", { name: "Claude Code", exact: true }).click();
  await page.getByRole("option", { name: /Claude Opus 4\.6/ }).click();

  await vi.waitFor(() => {
    expect(requests).toContainEqual({
      url: "http://127.0.0.1:43210/api/coordinator/config",
      body: {
        projectId: "proj-mabox",
        defaultTarget: {
          providerInstanceId: "claudeAgent",
          model: "claude-opus-4-6",
        },
      },
    });
  });

  await expect
    .element(page.getByRole("option", { name: /Claude Opus 4\.6/ }))
    .not.toBeInTheDocument();

  // Override a specific blocked issue's harness and model.
  await screen.getByRole("button", { name: "Select harness and model for #102" }).click();
  await page.getByRole("button", { name: "Claude Code", exact: true }).click();
  await page.getByRole("option", { name: /Claude Sonnet 4\.6/ }).click();

  await vi.waitFor(() => {
    expect(requests).toContainEqual({
      url: "http://127.0.0.1:43210/api/coordinator/issues/meta",
      body: {
        projectId: "proj-mabox",
        issueKey: "#102",
        meta: {
          version: 1,
          route: {
            providerInstanceId: "claudeAgent",
            model: "claude-sonnet-4-6",
          },
        },
      },
    });
  });

  // Toggle per-issue isolation from Mabox to Worktree.
  await screen.getByRole("button", { name: "Toggle isolation for #101" }).click();

  await vi.waitFor(() => {
    expect(requests).toContainEqual({
      url: "http://127.0.0.1:43210/api/coordinator/issues/meta",
      body: {
        projectId: "proj-mabox",
        issueKey: "#101",
        meta: {
          version: 1,
          isolation: "worktree",
        },
      },
    });
  });
});
