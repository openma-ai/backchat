import { useAtomValue } from "@effect/atom-react";
import { errorDisplayMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  type EnvironmentId,
  type T3MigrationStatusResponse,
} from "@t3tools/contracts";
import { AsyncResult } from "effect/reactivity";
import { T, useGT, Var } from "gt-react-native";
import { useState } from "react";
import { View } from "react-native";

import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { ListActionRow as SettingsActionRow } from "../../components/ui/ListActionRow";
import { m } from "../../i18n/messages";
import { authEnvironment } from "../../state/auth";
import { useEnvironmentScope } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import { SettingsSection } from "./components/SettingsSection";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function T3MigrationSection({
  environmentId,
  environmentLabel,
  connected,
}: {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly connected: boolean;
}) {
  const canRead = useEnvironmentScope(environmentId, AuthAccessReadScope);
  if (!connected || !canRead) {
    return null;
  }
  return (
    <T3MigrationSectionContent
      key={environmentId}
      environmentId={environmentId}
      environmentLabel={environmentLabel}
    />
  );
}

function T3MigrationSectionContent({
  environmentId,
  environmentLabel,
}: {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
}) {
  const gt = useGT();
  const canWrite = useEnvironmentScope(environmentId, AuthAccessWriteScope);
  const statusResult = useAtomValue(
    authEnvironment.t3MigrationStatusAtom({ environmentId, input: null }),
  );
  const runImport = useAtomCommand(authEnvironment.importFromT3Code);

  const [importing, setImporting] = useState(false);
  const [notice, setNotice] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  const status: T3MigrationStatusResponse | null = AsyncResult.isSuccess(statusResult)
    ? statusResult.value
    : null;

  if (!status || !status.available || !status.counts) {
    return null;
  }

  const counts = status.counts;

  const confirmAndImport = () => {
    if (!canWrite || importing) return;
    Dialog.alert(
      gt`Import from T3 Code?`,
      gt`Copy ${{ projects: counts.projects }} projects and ${{ threads: counts.threads }} threads from T3 Code on ${{ environment: environmentLabel }}. Original ~/.t3 data is untouched, existing Backchat data is backed up, your phone stays paired, and the server will restart briefly.`,
      [
        { text: gt`Cancel`, style: "cancel" },
        {
          text: status.alreadyMigrated ? gt`Re-import` : gt`Import`,
          onPress: () => {
            setImporting(true);
            setError(null);
            setNotice(null);
            void runImport({ environmentId, input: {} }).then((result) => {
              setImporting(false);
              if (AsyncResult.isFailure(result)) {
                const cause = squashAtomCommandFailure(result);
                setError(
                  cause instanceof Error
                    ? (errorDisplayMessage(cause, m) ?? cause.message)
                    : gt`Could not import T3 Code data.`,
                );
                return;
              }
              const payload = result.value;
              setNotice(
                payload.willRestart
                  ? gt`Imported ${{ projects: payload.counts.projects }} projects and ${{ threads: payload.counts.threads }} threads. Reconnecting after server restart...`
                  : gt`Imported ${{ projects: payload.counts.projects }} projects and ${{ threads: payload.counts.threads }} threads. Restart the server on ${{ environment: environmentLabel }} to apply.`,
              );
            });
          },
        },
      ],
    );
  };

  return (
    <SettingsSection title={gt`Migration`}>
      <View className="gap-1 p-4">
        <Text className="text-base font-t3-medium text-foreground">
          {status.alreadyMigrated ? <T>T3 Code data imported</T> : <T>T3 Code detected</T>}
        </Text>
        <Text className="text-sm text-foreground-muted">
          <T>
            <Var>{counts.projects}</Var> projects · <Var>{counts.threads}</Var> threads ·{" "}
            <Var>{counts.messages}</Var> messages (<Var>{formatBytes(status.dbSizeBytes)}</Var>)
          </T>
        </Text>
        <Text className="text-xs text-foreground-muted">
          <T>
            Copies projects, threads, settings, keybindings, themes, and attachments without
            modifying ~/.t3. Your phone stays paired.
          </T>
        </Text>
        {notice ? <Text className="text-sm text-foreground">{notice}</Text> : null}
        {error ? (
          <Text selectable className="text-sm text-danger-foreground">
            {error}
          </Text>
        ) : null}
      </View>
      <SettingsActionRow
        icon="tray.and.arrow.down"
        label={status.alreadyMigrated ? gt`Re-import from T3 Code` : gt`Import from T3 Code`}
        disabled={!canWrite || importing}
        loading={importing}
        onPress={confirmAndImport}
      />
    </SettingsSection>
  );
}
