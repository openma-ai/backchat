import { describe, expect, it } from "vite-plus/test";
import type { OrchestrationV2ProjectedTurnItem, ProjectEntry } from "@t3tools/contracts";
import type { ThreadCheckpointSummary } from "@t3tools/client-runtime/state/thread-checkpoints";

import { collectSessionDeliveredFiles, selectProjectDocEntries } from "./sessionDeliveredFiles";

describe("collectSessionDeliveredFiles", () => {
  it("collects newest-first delivered files from file changes, checkpoints, and assistant links", () => {
    const turnItems = [
      {
        item: {
          type: "file_change",
          fileName: "/repo/src/old.ts",
          changes: [{ path: "/repo/src/old.ts", operation: "modified" }],
        },
      },
      {
        item: {
          type: "assistant_message",
          text: [
            "Delivered [design doc](file:///repo/docs/spec.md#L10-L20) and [summary](./REPORT.md).",
            "External [site](https://example.com/foo.md) and outside [secret](file:///etc/passwd) should be ignored.",
          ].join("\n"),
        },
      },
      {
        item: {
          type: "file_change",
          fileName: "src/app.ts",
          changes: [
            { path: "src/app.ts", operation: "modified" },
            { path: "src/removed.ts", operation: "delete" },
          ],
        },
      },
    ] as unknown as ReadonlyArray<OrchestrationV2ProjectedTurnItem>;

    const checkpoints = [
      {
        files: [
          { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3 },
          { path: "src/removed.ts", kind: "deleted", additions: 0, deletions: 8 },
          { path: "README.md", kind: "modified", additions: 4, deletions: 1 },
        ],
      },
    ] as unknown as ReadonlyArray<ThreadCheckpointSummary>;

    const result = collectSessionDeliveredFiles({
      cwd: "/repo",
      checkpoints,
      turnItems,
    });

    expect(result).toEqual([
      { path: "src/app.ts", kind: "modified", additions: 12, deletions: 3, source: "file_change" },
      { path: "REPORT.md", source: "assistant_link" },
      { path: "docs/spec.md", source: "assistant_link" },
      { path: "src/old.ts", kind: "modified", source: "file_change" },
      { path: "README.md", kind: "modified", additions: 4, deletions: 1, source: "checkpoint" },
    ]);
  });
});

describe("selectProjectDocEntries", () => {
  it("selects only root-level README and markdown docs in priority order", () => {
    const entries: ReadonlyArray<ProjectEntry> = [
      { path: "src", kind: "directory" },
      { path: "src/README.md", kind: "file" },
      { path: "package.json", kind: "file" },
      { path: "NOTES.md", kind: "file" },
      { path: "CHANGELOG.md", kind: "file" },
      { path: "AGENTS.md", kind: "file" },
      { path: "README.md", kind: "file" },
    ];

    expect(selectProjectDocEntries(entries).map((entry) => entry.path)).toEqual([
      "README.md",
      "AGENTS.md",
      "CHANGELOG.md",
      "NOTES.md",
    ]);
  });
});
