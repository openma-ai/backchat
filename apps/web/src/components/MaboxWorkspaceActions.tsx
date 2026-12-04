import type { EnvironmentId } from "@t3tools/contracts";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import { msg, T, useGT } from "gt-react";
import {
  BookmarkPlusIcon,
  BoxIcon,
  FileDiffIcon,
  GitBranchPlusIcon,
  RotateCcwIcon,
} from "lucide-react";
import { memo, useState } from "react";

import { m } from "../i18n/messages";
import { maboxEnvironment } from "../state/mabox";
import { useAtomCommand } from "../state/use-atom-command";
import { ComposerControl } from "./chat/ComposerControl";
import { useComposerMenuProps } from "./chat/composerEventScope";
import { ComposerContextLabel } from "./ComposerContextLabel";
import { Menu, MenuGroup, MenuGroupLabel, MenuItem, MenuPopup, MenuTrigger } from "./ui/menu";
import { stackedThreadToast, toastManager } from "./ui/toast";

interface MaboxWorkspaceActionsProps {
  readonly environmentId: EnvironmentId;
  readonly cwd: string;
}

export const MaboxWorkspaceActions = memo(function MaboxWorkspaceActions({
  environmentId,
  cwd,
}: MaboxWorkspaceActionsProps) {
  const gt = useGT();
  const composerFloatingLayerProps = useComposerMenuProps();
  const [busyAction, setBusyAction] = useState<string | null>(null);
  const runPublish = useAtomCommand(maboxEnvironment.publish);
  const runStep = useAtomCommand(maboxEnvironment.step);
  const runRollback = useAtomCommand(maboxEnvironment.rollback);
  const runDiff = useAtomCommand(maboxEnvironment.diff);

  const reportError = (title: string, error: unknown) => {
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title,
        description: thrownErrorMessage(error, m) ?? m(msg("An error occurred.")),
      }),
    );
  };

  const handlePublish = async () => {
    if (busyAction !== null) return;
    setBusyAction("publish");
    try {
      const result = await runPublish({
        environmentId,
        input: { cwd, mode: "branch", verify: false },
      });
      if (result._tag === "Success") {
        toastManager.add(
          stackedThreadToast({
            type: "success",
            title: gt`Published Mabox changes`,
            description: result.value.branch
              ? gt`Exported ${{ count: result.value.filesChanged }} files to branch ${{ branch: result.value.branch }}.`
              : gt`Exported ${{ count: result.value.filesChanged }} changed files.`,
          }),
        );
      } else if (result._tag === "Failure") {
        reportError(gt`Failed to publish Mabox changes`, squashAtomCommandFailure(result));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleStep = async () => {
    if (busyAction !== null) return;
    setBusyAction("step");
    try {
      const result = await runStep({
        environmentId,
        input: { cwd, message: gt`Manual savepoint` },
      });
      if (result._tag === "Success") {
        toastManager.add(
          stackedThreadToast({
            type: "success",
            title: gt`Mabox savepoint created`,
            description: gt`Step #${{ step: result.value.stepIndex }} (${{ sha: result.value.commitSha.slice(0, 8) }})`,
          }),
        );
      } else if (result._tag === "Failure") {
        reportError(gt`Failed to create savepoint`, squashAtomCommandFailure(result));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleRollback = async () => {
    if (busyAction !== null) return;
    setBusyAction("rollback");
    try {
      const result = await runRollback({
        environmentId,
        input: { cwd },
      });
      if (result._tag === "Success") {
        toastManager.add(
          stackedThreadToast({
            type: "success",
            title: gt`Rolled back Mabox microVM`,
            description: result.value.detail || result.value.worktreeName,
          }),
        );
      } else if (result._tag === "Failure") {
        reportError(gt`Failed to roll back microVM`, squashAtomCommandFailure(result));
      }
    } finally {
      setBusyAction(null);
    }
  };

  const handleDiff = async () => {
    if (busyAction !== null) return;
    setBusyAction("diff");
    try {
      const result = await runDiff({
        environmentId,
        input: { cwd },
      });
      if (result._tag === "Success") {
        const count = result.value.filesChanged;
        const changedFiles = [
          ...result.value.added,
          ...result.value.modified,
          ...result.value.deleted,
        ];
        toastManager.add(
          stackedThreadToast({
            type: "info",
            title:
              count === 0
                ? gt`Mabox microVM is clean`
                : gt`${{ count }} changed files in Mabox microVM`,
            description:
              changedFiles.slice(0, 8).join(", ") ||
              `+${result.value.insertions} / -${result.value.deletions}`,
          }),
        );
      } else if (result._tag === "Failure") {
        reportError(gt`Failed to inspect Mabox diff`, squashAtomCommandFailure(result));
      }
    } finally {
      setBusyAction(null);
    }
  };

  return (
    <Menu>
      <MenuTrigger
        render={<ComposerControl size="xs" />}
        disabled={busyAction !== null}
        aria-label={gt`Mabox microVM actions`}
        data-composer-context-control
      >
        <BoxIcon className="size-3 shrink-0" />
        <ComposerContextLabel>
          {busyAction === "publish" ? <T>Publishing…</T> : <T>MicroVM</T>}
        </ComposerContextLabel>
      </MenuTrigger>
      <MenuPopup align="end" side="top" {...composerFloatingLayerProps}>
        <MenuGroup>
          <MenuGroupLabel>
            <T>Mabox MicroVM</T>
          </MenuGroupLabel>
          <MenuItem onClick={() => void handlePublish()}>
            <GitBranchPlusIcon className="size-3.5" />
            <T>Publish to host branch</T>
          </MenuItem>
          <MenuItem onClick={() => void handleStep()}>
            <BookmarkPlusIcon className="size-3.5" />
            <T>Create savepoint</T>
          </MenuItem>
          <MenuItem onClick={() => void handleRollback()}>
            <RotateCcwIcon className="size-3.5" />
            <T>Rollback to savepoint</T>
          </MenuItem>
          <MenuItem onClick={() => void handleDiff()}>
            <FileDiffIcon className="size-3.5" />
            <T>Inspect VM diff summary</T>
          </MenuItem>
        </MenuGroup>
      </MenuPopup>
    </Menu>
  );
});
