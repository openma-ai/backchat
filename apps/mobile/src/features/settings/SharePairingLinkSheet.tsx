import { useAtomValue } from "@effect/atom-react";
import { errorDisplayMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import type { AuthPairingCredentialResult, EnvironmentId } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { AsyncResult } from "effect/reactivity";
import * as Clipboard from "expo-clipboard";
import * as Haptics from "expo-haptics";
import { useGT, useMessages } from "gt-react-native";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Platform, Pressable, ScrollView, Share, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import Svg, { Path } from "react-native-svg";

import { AppActivityIndicator } from "../../components/ui/AppActivityIndicator";
import { AppText as Text } from "../../components/ui/AppText";
import { Button } from "../../components/ui/Button";
import { Sheet } from "../../components/ui/Sheet";
import { environmentCatalog } from "../../connection/catalog";
import { cn } from "../../lib/cn";
import { authEnvironment } from "../../state/auth";
import { environmentSession } from "../../state/session";
import { useAtomCommand } from "../../state/use-atom-command";
import {
  buildQrSvgPath,
  buildShareablePairingUrl,
  resolveDelegatablePairingScopes,
  selectShareablePairingRoutes,
  type ShareablePairingRoute,
} from "../connection/sharePairingLink";

const QR_SIZE = 212;
const COPY_FEEDBACK_MS = 2_000;

function routeKindLabel(kind: ShareablePairingRoute["kind"], gt: ReturnType<typeof useGT>): string {
  switch (kind) {
    case "public":
      return gt`Public`;
    case "tailnet":
      return "Tailscale";
    case "vpn":
      return "VPN";
    case "lan":
      return "LAN";
    case "loopback":
      return gt`Loopback`;
    default:
      return kind;
  }
}

function formatExpiryLabel(
  expiresAtMs: number,
  nowMs: number,
  gt: ReturnType<typeof useGT>,
): { readonly expired: boolean; readonly text: string } {
  const remainingMs = expiresAtMs - nowMs;
  if (remainingMs <= 0) {
    return {
      expired: true,
      text: gt`Link expired. Generate a new one.`,
    };
  }
  const minutes = Math.max(1, Math.ceil(remainingMs / 60_000));
  return {
    expired: false,
    text: gt`One-time link · expires in ~${{ minutes }} min`,
  };
}

export function SharePairingLinkSheet(props: {
  readonly environmentId: EnvironmentId;
  readonly environmentLabel: string;
  readonly fallbackDisplayUrl?: string;
  readonly onClose: () => void;
}) {
  const gt = useGT();
  const m = useMessages();
  const insets = useSafeAreaInsets();
  const catalogEntry = useAtomValue(environmentCatalog.catalogValueAtom).entries.get(
    props.environmentId,
  );
  const session = useAtomValue(environmentSession.sessionStateValueAtom(props.environmentId));
  const createCredential = useAtomCommand(authEnvironment.createPairingCredential, {
    label: "share pairing link",
    reportFailure: false,
    reportDefect: false,
  });
  const revokeLink = useAtomCommand(authEnvironment.revokePairingLink, {
    label: "revoke shared pairing link",
    reportFailure: false,
    reportDefect: false,
  });

  const routes = useMemo(
    () => selectShareablePairingRoutes(catalogEntry, props.fallbackDisplayUrl),
    [catalogEntry, props.fallbackDisplayUrl],
  );
  const [selectedRouteId, setSelectedRouteId] = useState<string | null>(null);
  const activeRoute = routes.find((route) => route.id === selectedRouteId) ?? routes[0] ?? null;

  const [minted, setMinted] = useState<AuthPairingCredentialResult | null>(null);
  const [minting, setMinting] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [nowMs, setNowMs] = useState(Date.now);

  const initialMintStartedRef = useRef(false);
  const mintedRef = useRef<AuthPairingCredentialResult | null>(null);
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const mintNewLink = useCallback(
    async (revokePrevious: boolean) => {
      if (routes.length === 0) {
        setError(gt`No reachable address is saved for this environment.`);
        return;
      }
      const delegatableScopes = resolveDelegatablePairingScopes(session);
      if (delegatableScopes.length === 0) {
        setError(gt`This session cannot mint pairing links for this environment.`);
        return;
      }

      setMinting(true);
      setError(null);
      setCopied(false);

      const previous = mintedRef.current;
      if (revokePrevious && previous !== null) {
        void revokeLink({
          environmentId: props.environmentId,
          input: { id: previous.id },
        });
      }

      const result = await createCredential({
        environmentId: props.environmentId,
        input: {
          label: gt`Shared from mobile`,
          scopes: [...delegatableScopes],
        },
      });
      setMinting(false);

      if (AsyncResult.isFailure(result)) {
        const cause = squashAtomCommandFailure(result);
        setError(
          cause instanceof Error
            ? (errorDisplayMessage(cause, m) ?? cause.message)
            : gt`Could not create a pairing link. Try again.`,
        );
        return;
      }

      mintedRef.current = result.value;
      setMinted(result.value);
      setNowMs(Date.now());
    },
    [createCredential, gt, m, props.environmentId, revokeLink, routes.length, session],
  );

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Mints a one-time pairing credential on the remote server once when this sheet mounts.
  useEffect(() => {
    if (initialMintStartedRef.current) return;
    initialMintStartedRef.current = true;
    void mintNewLink(false);
  }, [mintNewLink]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Keeps the expiry countdown synced with a 15s interval timer until unmount.
  useEffect(() => {
    const timer = setInterval(() => setNowMs(Date.now()), 15_000);
    return () => {
      clearInterval(timer);
      if (copyTimerRef.current !== null) {
        clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const pairingUrl = useMemo(() => {
    if (!minted || !activeRoute) return "";
    return buildShareablePairingUrl(activeRoute.baseUrl, minted.credential);
  }, [activeRoute, minted]);

  const qrSvg = useMemo(() => {
    if (!pairingUrl) return null;
    try {
      return buildQrSvgPath(pairingUrl);
    } catch {
      return null;
    }
  }, [pairingUrl]);

  const expiry = useMemo(() => {
    if (!minted) return null;
    return formatExpiryLabel(DateTime.toEpochMillis(minted.expiresAt), nowMs, gt);
  }, [gt, minted, nowMs]);

  const handleCopyLink = async () => {
    if (!pairingUrl) return;
    await Clipboard.setStringAsync(pairingUrl);
    void Haptics.notificationAsync(Haptics.NotificationFeedbackType.Success);
    setCopied(true);
    if (copyTimerRef.current !== null) {
      clearTimeout(copyTimerRef.current);
    }
    copyTimerRef.current = setTimeout(() => setCopied(false), COPY_FEEDBACK_MS);
  };

  const handleShareLink = async () => {
    if (!pairingUrl) return;
    try {
      await Share.share(
        Platform.OS === "ios"
          ? {
              message: gt`Pair with ${{ environment: props.environmentLabel }}`,
              url: pairingUrl,
            }
          : {
              title: gt`Pair with ${{ environment: props.environmentLabel }}`,
              message: pairingUrl,
            },
      );
    } catch {}
  };

  const handleRevoke = async () => {
    const current = mintedRef.current;
    if (!current || revoking) return;
    setRevoking(true);
    await revokeLink({
      environmentId: props.environmentId,
      input: { id: current.id },
    });
    mintedRef.current = null;
    setMinted(null);
    setRevoking(false);
    props.onClose();
  };

  return (
    <Sheet title={gt`Share pairing link`} onClose={props.onClose}>
      <ScrollView
        contentInsetAdjustmentBehavior="automatic"
        className="flex-1"
        contentContainerStyle={{
          paddingHorizontal: 20,
          paddingTop: 16,
          paddingBottom: Math.max(insets.bottom, 20) + 20,
          gap: 16,
        }}
      >
        <View className="gap-1">
          <Text className="text-lg font-t3-bold text-foreground">{props.environmentLabel}</Text>
          <Text className="text-sm text-foreground-muted">
            {expiry
              ? expiry.text
              : gt`Minting a one-time pairing link directly on ${{ environment: props.environmentLabel }}…`}
          </Text>
        </View>

        {routes.length > 1 ? (
          <View className="flex-row flex-wrap gap-2">
            {routes.map((route) => {
              const selected = activeRoute?.id === route.id;
              return (
                <Pressable
                  key={route.id}
                  accessibilityRole="button"
                  accessibilityState={{ selected }}
                  onPress={() => setSelectedRouteId(route.id)}
                  className={cn(
                    "rounded-full border px-3 py-1.5",
                    selected ? "border-primary bg-primary" : "border-input-border bg-grouped-card",
                  )}
                >
                  <Text
                    className={cn(
                      "text-xs font-t3-medium",
                      selected ? "text-primary-foreground" : "text-foreground",
                    )}
                    numberOfLines={1}
                  >
                    {routeKindLabel(route.kind, gt)} · {route.host}
                  </Text>
                </Pressable>
              );
            })}
          </View>
        ) : null}

        {activeRoute?.kind === "loopback" ? (
          <Text className="text-xs text-danger-foreground">
            {gt`This address is loopback-only and cannot be reached from another device.`}
          </Text>
        ) : null}

        {error ? (
          <View className="gap-3 rounded-[20px] bg-grouped-card p-4">
            <Text selectable className="text-sm text-danger-foreground">
              {error}
            </Text>
            <Button
              label={gt`Try again`}
              icon="arrow.clockwise"
              tone="primary"
              fullWidth
              loading={minting}
              onPress={() => {
                void mintNewLink(false);
              }}
            />
          </View>
        ) : minting && !minted ? (
          <View className="items-center justify-center rounded-[24px] bg-grouped-card py-14">
            <AppActivityIndicator colorClassName="accent-foreground-muted" />
          </View>
        ) : minted && pairingUrl ? (
          <>
            {qrSvg ? (
              <View className="items-center rounded-[24px] bg-grouped-card px-5 py-6">
                <View className="rounded-[18px] bg-white p-3.5">
                  <Svg
                    width={QR_SIZE}
                    height={QR_SIZE}
                    viewBox={`0 0 ${qrSvg.viewBoxSize} ${qrSvg.viewBoxSize}`}
                  >
                    <Path d={qrSvg.pathData} fill="#000000" />
                  </Svg>
                </View>
                <Text className="mt-3 text-center text-xs text-foreground-muted">
                  {gt`Scan on another phone or paste the link on another Mac`}
                </Text>
              </View>
            ) : null}

            <View className="gap-2 rounded-[20px] bg-grouped-card p-4">
              <Text className="text-xs font-t3-medium uppercase tracking-[0.6px] text-foreground-muted">
                {gt`Pairing URL`}
              </Text>
              <Text selectable className="font-mono text-xs leading-5 text-foreground">
                {pairingUrl}
              </Text>
              <View className="mt-1 flex-row items-center justify-between border-t border-border pt-2.5">
                <Text className="text-xs text-foreground-muted">{gt`One-time code`}</Text>
                <Text selectable className="font-mono text-sm font-t3-bold text-foreground">
                  {minted.credential}
                </Text>
              </View>
            </View>

            <View className="gap-2.5">
              <Button
                label={copied ? gt`Copied link` : gt`Copy pairing link`}
                icon={copied ? "checkmark" : "doc.on.doc"}
                tone="primary"
                fullWidth
                disabled={expiry?.expired}
                onPress={() => {
                  void handleCopyLink();
                }}
              />
              <Button
                label={gt`Share…`}
                icon="square.and.arrow.up"
                tone="secondary"
                fullWidth
                disabled={expiry?.expired}
                onPress={() => {
                  void handleShareLink();
                }}
              />
            </View>

            <View className="flex-row items-center justify-between pt-1">
              <Button
                label={gt`New link`}
                icon="arrow.clockwise"
                tone="text"
                size="compact"
                loading={minting}
                onPress={() => {
                  void mintNewLink(true);
                }}
              />
              <Button
                label={gt`Revoke`}
                tone="danger"
                size="compact"
                loading={revoking}
                onPress={() => {
                  void handleRevoke();
                }}
              />
            </View>
          </>
        ) : null}
      </ScrollView>
    </Sheet>
  );
}
