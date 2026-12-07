import { useAtomValue } from "@effect/atom-react";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  type EnvironmentId,
  type T3MigrationStatusResponse,
} from "@t3tools/contracts";
import { AsyncResult } from "effect/reactivity";
import { T, useGT, Var } from "gt-react";
import { useState } from "react";

import { m as resolveMessage } from "~/i18n/messages";
import { ensureLocalApi } from "~/localApi";
import { authEnvironment } from "~/state/auth";
import { usePrimaryEnvironmentId } from "~/state/environments";
import { useEnvironmentScope } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Spinner } from "../ui/spinner";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useOptionalSettingsScope } from "./SettingsScopeContext";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function useActiveMigrationEnvironmentId(): EnvironmentId | null {
  const scope = useOptionalSettingsScope();
  const primaryEnvironmentId = usePrimaryEnvironmentId();
  if (scope?.environment?.environmentId) {
    return scope.environment.environmentId;
  }
  return primaryEnvironmentId;
}

export function T3MigrationSettingsSection() {
  const environmentId = useActiveMigrationEnvironmentId();
  const canRead = useEnvironmentScope(environmentId, AuthAccessReadScope);
  if (!environmentId || !canRead) {
    return null;
  }
  return <T3MigrationEnvironmentCard key={environmentId} environmentId={environmentId} />;
}

function T3MigrationEnvironmentCard({ environmentId }: { readonly environmentId: EnvironmentId }) {
  const gt = useGT();
  const canWrite = useEnvironmentScope(environmentId, AuthAccessWriteScope);
  const statusResult = useAtomValue(
    authEnvironment.t3MigrationStatusAtom({ environmentId, input: null }),
  );
  const runImport = useAtomCommand(authEnvironment.importFromT3Code);
  const [importing, setImporting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [doneMessage, setDoneMessage] = useState<string | null>(null);

  const status: T3MigrationStatusResponse | null = AsyncResult.isSuccess(statusResult)
    ? statusResult.value
    : null;

  if (!status || !status.available || !status.counts) {
    return null;
  }

  const counts = status.counts;

  const handleImport = async () => {
    if (importing || !canWrite) return;
    const confirmed = await ensureLocalApi()
      .dialogs.confirm(
        gt`Import ${{ projects: counts.projects }} projects and ${{ threads: counts.threads }} threads from T3 Code? Original ~/.t3 files stay untouched, existing Backchat data is backed up automatically, and the Backchat server will restart to apply the import.`,
        { initialFocus: "confirm" },
      )
      .catch(() => false);
    if (!confirmed) return;

    setImporting(true);
    setError(null);
    setDoneMessage(null);
    const result = await runImport({ environmentId, input: {} });
    setImporting(false);
    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      const message =
        cause instanceof Error
          ? (thrownErrorMessage(cause, resolveMessage) ?? cause.message)
          : gt`Could not import T3 Code data.`;
      setError(message);
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`T3 Code import failed`,
          description: message,
        }),
      );
      return;
    }

    const payload = result.value;
    const summary = payload.willRestart
      ? gt`Imported ${{ projects: payload.counts.projects }} projects and ${{ threads: payload.counts.threads }} threads. Restarting server...`
      : gt`Imported ${{ projects: payload.counts.projects }} projects and ${{ threads: payload.counts.threads }} threads. Restart server to apply.`;
    setDoneMessage(summary);
    toastManager.add(
      stackedThreadToast({
        type: "success",
        title: gt`T3 Code data imported`,
        description: summary,
      }),
    );
  };

  return (
    <SettingsSection id="t3-migration" title={gt`Migration`}>
      <SettingsRow
        title={
          <span className="inline-flex items-center gap-2">
            <T>Import from T3 Code</T>
            {status.alreadyMigrated ? (
              <Badge variant="success" size="sm">
                <T>Imported</T>
              </Badge>
            ) : (
              <Badge variant="info" size="sm">
                <T>Detected</T>
              </Badge>
            )}
          </span>
        }
        description={
          <div className="space-y-1">
            <p>
              <T>
                <Var>{counts.projects}</Var> projects, <Var>{counts.threads}</Var> threads (
                <Var>{formatBytes(status.dbSizeBytes)}</Var>) in{" "}
                <code className="font-mono text-xs">~/.t3</code>. Original files stay untouched;
                paired devices stay connected.
              </T>
            </p>
            {doneMessage ? <p className="text-xs text-success">{doneMessage}</p> : null}
            {error ? <p className="text-xs text-destructive">{error}</p> : null}
          </div>
        }
        control={
          <Button
            size="sm"
            variant={status.alreadyMigrated ? "outline" : "default"}
            disabled={importing || !canWrite}
            onClick={() => void handleImport()}
          >
            {importing ? (
              <>
                <Spinner className="mr-1.5 size-3.5" />
                <T>Importing...</T>
              </>
            ) : status.alreadyMigrated ? (
              <T>Re-import from T3 Code</T>
            ) : (
              <T>Import from T3 Code</T>
            )}
          </Button>
        }
      />
    </SettingsSection>
  );
}
