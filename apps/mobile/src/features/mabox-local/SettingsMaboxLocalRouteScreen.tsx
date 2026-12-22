import * as Clipboard from "expo-clipboard";
import * as Haptics from "expo-haptics";
import { T, useGT, Var } from "gt-react-native";
import { useState, useSyncExternalStore } from "react";
import { Platform, Share, TextInput, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Path } from "react-native-svg";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { ListActionRow as SettingsActionRow } from "../../components/ui/ListActionRow";
import { ScreenScrollView as ScrollView } from "../../components/ui/ScreenScrollView";
import { buildQrSvgPath } from "../connection/sharePairingLink";
import { SettingsScreen } from "../settings/components/SettingsScreen";
import { SettingsSection } from "../settings/components/SettingsSection";
import { SettingsSwitchRow } from "../settings/components/SettingsSwitchRow";
import {
  getMobileLocalRuntimeController,
  useMobileLocalRuntimeSnapshot,
} from "./MobileLocalRuntimeHost";
import {
  DEFAULT_MOBILE_TUNNEL_RELAY_URL,
  formatPairCodeDisplay,
  MobileTunnelHost,
  type MobileTunnelHostSnapshot,
} from "./mobileTunnelHost";
import type { MobileSandboxSummary } from "./mobileWasmProtocol";

const QR_SIZE = 196;

const sharedTunnelHost = new MobileTunnelHost({
  controller: getMobileLocalRuntimeController(),
  label: Platform.OS === "ios" ? "Backchat iOS (Mabox)" : "Backchat Android (Mabox)",
  platformOs: Platform.OS === "ios" ? "darwin" : "linux",
});

function subscribeTunnelHost(onStoreChange: () => void): () => void {
  return sharedTunnelHost.subscribe(onStoreChange);
}

function getTunnelHostSnapshot(): MobileTunnelHostSnapshot {
  return sharedTunnelHost.getSnapshot();
}

function useMobileTunnelHostSnapshot(): MobileTunnelHostSnapshot {
  return useSyncExternalStore(subscribeTunnelHost, getTunnelHostSnapshot, getTunnelHostSnapshot);
}

export function SettingsMaboxLocalRouteScreen() {
  const gt = useGT();
  const insets = useSafeAreaInsets();
  const snapshot = useMobileLocalRuntimeSnapshot();
  const tunnelSnapshot = useMobileTunnelHostSnapshot();
  const controller = getMobileLocalRuntimeController();
  const keepAliveStatus = controller.getKeepAliveStatus();

  const [activeSandboxId, setActiveSandboxId] = useState("sb-main");
  const [sandboxes, setSandboxes] = useState<ReadonlyArray<MobileSandboxSummary>>([]);
  const [controlUrl, setControlUrl] = useState("");
  const [relayUrl, setRelayUrl] = useState(DEFAULT_MOBILE_TUNNEL_RELAY_URL);
  const [inviteCode, setInviteCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [statusLog, setStatusLog] = useState<string>(
    () =>
      gt`Enable On-Device Runtime to boot the bundled 303 KiB Rust Wasm Dormant engine on this iPhone or iPad.`,
  );

  const runAction = async (work: () => Promise<void>) => {
    if (busy) return;
    setBusy(true);
    try {
      await work();
    } catch (error: unknown) {
      setStatusLog(String(error));
    }
    setBusy(false);
  };

  const applyControlUrl = (nextUrl: string) => {
    setControlUrl(nextUrl);
    const trimmed = nextUrl.trim().replace(/\/+$/, "");
    if (!trimmed) {
      controller.setCloudTarget(null);
      return;
    }
    controller.setCloudTarget({
      controlUrl: trimmed,
      tenant: "backchat-mobile",
      environmentId: "mobile-device",
      brainId: "mobile-shell",
      brainEpoch: 1,
    });
  };

  const handleRefreshSandboxes = () =>
    void runAction(async () => {
      const list = await controller.listSandboxes();
      setSandboxes(list);
      const entries = await controller.listDir(activeSandboxId, "/");
      setStatusLog(
        gt`Loaded ${{ count: list.length }} sandboxes, ${{ files: entries.length }} root entries in ${{ id: activeSandboxId }}.`,
      );
    });

  const handleWriteTestFile = () =>
    void runAction(async () => {
      const stamp = new Date().toISOString();
      const path = `/mobile-note-${Date.now().toString(36).slice(-4)}.md`;
      await controller.writeText(
        activeSandboxId,
        path,
        `# Mabox On-Device Note\nWritten offline in Rust Wasm Dormant at ${stamp}\n`,
      );
      const hits = await controller.grep(activeSandboxId, "/", "Mabox On-Device Note");
      const tar = await controller.exportUpperTar(activeSandboxId);
      const list = await controller.listSandboxes();
      setSandboxes(list);
      setStatusLog(
        gt`Wrote ${{ path }} -> grep ${{ hits: hits.length }} hits · tar ${{ bytes: tar.bytes }} B (sha256 ${{ sha: tar.sha256.slice(0, 12) }}).`,
      );
    });

  const handleCowFork = () =>
    void runAction(async () => {
      const forked = await controller.forkSandbox(activeSandboxId);
      setActiveSandboxId(forked.id);
      const list = await controller.listSandboxes();
      setSandboxes(list);
      setStatusLog(
        gt`O(1) CoW Fork ${{ src: activeSandboxId }} -> ${{ dst: forked.id }} (${{ bytes: forked.opfsBytes }} B OPFS tar).`,
      );
    });

  const handleToggleTrackedJob = () =>
    void runAction(async () => {
      if (snapshot.fsm.phase === "local_unkernel" || snapshot.fsm.phase === "local_bg_alive") {
        await controller.finishTrackedLocalJob();
        setStatusLog(gt`Finished local job and released any OS background keep-alive handle.`);
        return;
      }
      controller.startTrackedLocalJob(activeSandboxId, "on-device-keepalive-test");
      setStatusLog(
        gt`Active local job started. Lock your iPhone or iPad now to test native OS keep-alive, then unlock to verify zero cloud calls.`,
      );
    });

  const handleTestCloudEscalation = () =>
    void runAction(async () => {
      const outcome = await controller.execCommand(activeSandboxId, "uname -a", {
        requiresNativeCloudCompute: true,
      });
      if (outcome.ok) {
        setStatusLog(
          gt`Escalated (${{ route: outcome.route }}) exit=${{ code: outcome.exitCode }}: ${{ out: outcome.stdout.slice(0, 120) }}`,
        );
      } else {
        setStatusLog(gt`[${{ code: outcome.code }}] ${{ detail: outcome.detail }}`);
      }
    });

  const handleToggleTunnelShare = (enable: boolean) => {
    if (!enable) {
      sharedTunnelHost.stop();
      setStatusLog(gt`Stopped sharing this device over Backchat Tunnel.`);
      return;
    }
    if (!snapshot.enabled) {
      controller.setEnabled(true);
    }
    setStatusLog(gt`Registering this device on Backchat Tunnel and minting a one-time pair code…`);
    void sharedTunnelHost.start({
      relayUrl,
      ...(inviteCode.trim() ? { joinCode: inviteCode.trim() } : {}),
    });
  };

  const handleCopyPairUrl = () => {
    if (!tunnelSnapshot.pairUrl) return;
    void Clipboard.setStringAsync(tunnelSnapshot.pairUrl);
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    setStatusLog(gt`Copied pairing link to clipboard.`);
  };

  const handleCopyPairCode = () => {
    if (!tunnelSnapshot.pairCode) return;
    void Clipboard.setStringAsync(tunnelSnapshot.pairCode);
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    setStatusLog(gt`Copied one-time pair code to clipboard.`);
  };

  const handleSharePairLink = () => {
    if (!tunnelSnapshot.pairUrl) return;
    void Share.share({ message: tunnelSnapshot.pairUrl, url: tunnelSnapshot.pairUrl });
  };

  const qrSvg = tunnelSnapshot.pairUrl ? buildQrSvgPath(tunnelSnapshot.pairUrl) : null;

  const caps = snapshot.capabilities;
  const activeJobRunning =
    snapshot.fsm.phase === "local_unkernel" || snapshot.fsm.phase === "local_bg_alive";

  return (
    <SettingsScreen title={gt`Mabox Local Sandbox`}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        showsVerticalScrollIndicator={false}
        className="flex-1"
        contentContainerClassName="gap-5 px-5 pt-4"
        contentContainerStyle={{ paddingBottom: Math.max(insets.bottom, 18) + 24 }}
      >
        <SettingsSection title={gt`On-device runtime`}>
          <SettingsSwitchRow
            icon="cube"
            label={gt`Enable local Wasm sandbox`}
            subtitle={gt`Runs bundled 303 KiB Rust Dormant + OPFS offline inside WebView`}
            value={snapshot.enabled}
            onValueChange={(value) => {
              controller.setEnabled(value);
              setStatusLog(
                value
                  ? gt`Booting bundled 303 KiB Rust Wasm inside WebView…`
                  : gt`Stopped on-device WebView runtime (0 memory overhead).`,
              );
            }}
          />
        </SettingsSection>

        <SettingsSection title={gt`Live state & capabilities`}>
          <View className="gap-2 px-4 py-3">
            {snapshot.enabled && !snapshot.ready ? (
              <View className="flex-row items-center gap-2">
                <AppActivityIndicator />
                <Text className="text-sm text-foreground-muted">
                  <T>Initializing Rust Wasm runtime…</T>
                </Text>
              </View>
            ) : null}
            <TelemetryLine label={gt`FSM Phase`} value={snapshot.fsm.phase} />
            <TelemetryLine
              label={gt`Network`}
              value={snapshot.fsm.networkOnline ? gt`Online` : gt`Offline (local-first)`}
            />
            <TelemetryLine
              label={gt`Keep-Alive`}
              value={`${snapshot.fsm.bgKeepAlive} (${keepAliveStatus.supportedMode})`}
            />
            <TelemetryLine
              label={gt`Fence / OPFS`}
              value={`${snapshot.fsm.localFence}/${snapshot.fsm.activeFence} · ${snapshot.fsm.localDirty ? gt`Dirty` : gt`Clean`}`}
            />
            <TelemetryLine
              label={gt`Active Sandbox`}
              value={`${activeSandboxId} (${sandboxes.length || 1})`}
            />
            {caps ? (
              <TelemetryLine
                label={gt`WebView Engine`}
                value={`Wasm=${caps.dormantWasmLoaded ? "OK" : "No"} · JSPI=${caps.jspiSupported ? "On" : "Off"} · OPFS=${caps.opfsSupported ? "On" : "Mem"}`}
              />
            ) : null}
          </View>
        </SettingsSection>

        <SettingsSection title={gt`Share this device (QR & pair code)`}>
          <SettingsSwitchRow
            icon="square.and.arrow.up"
            label={gt`Share this phone/iPad via Backchat Tunnel`}
            subtitle={gt`Lets others scan your QR code or enter your one-time pair code`}
            value={tunnelSnapshot.enabled}
            onValueChange={handleToggleTunnelShare}
          />
          <View className="gap-2 px-4 py-3">
            <Text className="text-xs font-medium text-foreground-muted">
              <T>Relay URL &amp; optional invite code</T>
            </Text>
            <TextInput
              value={relayUrl}
              onChangeText={setRelayUrl}
              placeholder={gt`https://api.backchat.openma.ai`}
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="url"
              className="rounded-xl border border-border bg-input px-3 py-2 text-sm text-foreground"
            />
            <TextInput
              value={inviteCode}
              onChangeText={setInviteCode}
              placeholder={gt`Optional relay invite code (Mode C)`}
              autoCapitalize="none"
              autoCorrect={false}
              className="rounded-xl border border-border bg-input px-3 py-2 text-sm text-foreground"
            />
            <TelemetryLine label={gt`Tunnel status`} value={tunnelSnapshot.status} />
            {tunnelSnapshot.publicUrl ? (
              <TelemetryLine label={gt`Public URL`} value={tunnelSnapshot.publicUrl} />
            ) : null}
            <TelemetryLine
              label={gt`Paired sessions / WS`}
              value={`${tunnelSnapshot.activeSessions} / ${tunnelSnapshot.connectedWsClients}`}
            />
            {tunnelSnapshot.lastError ? (
              <Text className="font-mono text-xs text-danger-foreground" selectable>
                {tunnelSnapshot.lastError}
              </Text>
            ) : null}
          </View>
          {qrSvg && tunnelSnapshot.pairCode ? (
            <View className="items-center gap-3 px-4 pb-4">
              <View className="rounded-2xl bg-white p-3">
                <Svg
                  width={QR_SIZE}
                  height={QR_SIZE}
                  viewBox={`0 0 ${qrSvg.viewBoxSize} ${qrSvg.viewBoxSize}`}
                >
                  <Path d={qrSvg.pathData} fill="#090b10" />
                </Svg>
              </View>
              <Text
                className="font-mono text-lg font-t3-bold tracking-widest text-foreground"
                selectable
              >
                {formatPairCodeDisplay(tunnelSnapshot.pairCode)}
              </Text>
              <Text className="text-center text-xs text-foreground-muted" selectable>
                {tunnelSnapshot.pairUrl}
              </Text>
            </View>
          ) : null}
          {tunnelSnapshot.enabled ? (
            <>
              <SettingsActionRow
                icon="doc.on.doc"
                label={gt`Copy pair code`}
                disabled={!tunnelSnapshot.pairCode}
                onPress={handleCopyPairCode}
              />
              <SettingsActionRow
                icon="doc.on.doc"
                label={gt`Copy pairing link`}
                disabled={!tunnelSnapshot.pairUrl}
                onPress={handleCopyPairUrl}
              />
              <SettingsActionRow
                icon="square.and.arrow.up"
                label={gt`Share pairing link`}
                disabled={!tunnelSnapshot.pairUrl}
                onPress={handleSharePairLink}
              />
              <SettingsActionRow
                icon="arrow.clockwise"
                label={gt`Generate new pair code`}
                onPress={() => {
                  const nextCode = sharedTunnelHost.mintNewPairCode();
                  setStatusLog(
                    gt`Minted new one-time pair code: ${{ code: formatPairCodeDisplay(nextCode) }}`,
                  );
                }}
              />
              <SettingsActionRow
                icon="trash"
                label={gt`Revoke all paired sessions`}
                tone="danger"
                onPress={() => {
                  sharedTunnelHost.revokeAllSessions();
                  setStatusLog(gt`Revoked all active paired sessions and pair codes.`);
                }}
              />
            </>
          ) : null}
        </SettingsSection>

        <SettingsSection title={gt`Offline Dormant & CoW Fork tests`}>
          <SettingsActionRow
            icon="arrow.clockwise"
            label={gt`Refresh sandboxes & root files`}
            disabled={!snapshot.ready || busy}
            onPress={handleRefreshSandboxes}
          />
          <SettingsActionRow
            icon="doc.text"
            label={gt`Write file + 0-VM Rust grep + export tar`}
            disabled={!snapshot.ready || busy}
            onPress={handleWriteTestFile}
          />
          <SettingsActionRow
            icon="square.on.square"
            label={gt`O(1) CoW Fork active sandbox`}
            disabled={!snapshot.ready || busy}
            onPress={handleCowFork}
          />
        </SettingsSection>

        <SettingsSection title={gt`Lock-screen keep-alive & online cloud handoff`}>
          <SettingsActionRow
            icon={activeJobRunning ? "stop.fill" : "clock"}
            label={
              activeJobRunning
                ? gt`Finish active local job`
                : gt`Start local job (lock device to test)`
            }
            disabled={!snapshot.ready || busy}
            onPress={handleToggleTrackedJob}
          />
          <View className="gap-2 px-4 py-3">
            <Text className="text-xs font-medium text-foreground-muted">
              <T>Optional mabox-control URL (online escalation only)</T>
            </Text>
            <TextInput
              value={controlUrl}
              onChangeText={applyControlUrl}
              placeholder={gt`http://192.168.1.x:8080`}
              autoCapitalize="none"
              autoCorrect={false}
              keyboardType="url"
              className="rounded-xl border border-border bg-input px-3 py-2 text-sm text-foreground"
            />
          </View>
          <SettingsActionRow
            icon="cloud"
            label={gt`Test cloud compute escalation`}
            disabled={!snapshot.ready || busy}
            onPress={handleTestCloudEscalation}
          />
        </SettingsSection>

        <SettingsSection title={gt`Last result`}>
          <View className="px-4 py-3">
            <Text className="font-mono text-xs leading-5 text-foreground" selectable>
              {statusLog}
            </Text>
            {snapshot.lastError ? (
              <Text className="mt-2 font-mono text-xs text-danger-foreground" selectable>
                <T>
                  Last runtime error: <Var>{snapshot.lastError}</Var>
                </T>
              </Text>
            ) : null}
          </View>
        </SettingsSection>
      </ScrollView>
    </SettingsScreen>
  );
}

function TelemetryLine(props: { readonly label: string; readonly value: string }) {
  return (
    <View className="flex-row items-center justify-between gap-3">
      <Text className="text-xs text-foreground-muted">{props.label}</Text>
      <Text className="shrink font-mono text-xs text-foreground" numberOfLines={1}>
        {props.value}
      </Text>
    </View>
  );
}
