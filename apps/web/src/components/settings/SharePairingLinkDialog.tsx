import { useAtomValue } from "@effect/atom-react";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import type { AuthPairingCredentialResult } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { AsyncResult } from "effect/reactivity";
import { T, useGT } from "gt-react";
import { CheckIcon, CopyIcon, RefreshCwIcon, Trash2Icon } from "lucide-react";
import { useEffect, useEffectEvent, useRef, useState } from "react";

import { useCopyToClipboard } from "~/hooks/useCopyToClipboard";
import { useNowSecond } from "~/hooks/useNowSecond";
import { m as resolveMessage } from "~/i18n/messages";
import { cn } from "~/lib/utils";
import { authEnvironment } from "~/state/auth";
import type { EnvironmentPresentation } from "~/state/environments";
import { environmentSession } from "~/state/session";
import { useAtomCommand } from "~/state/use-atom-command";
import { formatExpiresInLabel } from "~/timestampFormat";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { QRCodeSvg } from "../ui/qr-code";
import { Spinner } from "../ui/spinner";
import {
  buildDesktopShareablePairingUrl,
  resolveDesktopDelegatablePairingScopes,
  selectDesktopShareablePairingRoutes,
  type DesktopShareablePairingRoute,
} from "./sharePairingLink";

function routeKindLabel(
  kind: DesktopShareablePairingRoute["kind"],
  gt: ReturnType<typeof useGT>,
): string {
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

export function SharePairingLinkDialog({
  open,
  onOpenChange,
  environment,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly environment: EnvironmentPresentation;
}) {
  const gt = useGT();
  const nowMs = useNowSecond();
  const sessionResult = useAtomValue(
    environmentSession.sessionStateAtom(environment.environmentId),
  );
  const session = AsyncResult.getOrElse(sessionResult, () => null);
  const createCredential = useAtomCommand(authEnvironment.createPairingCredential, {
    reportFailure: false,
  });
  const revokeLink = useAtomCommand(authEnvironment.revokePairingLink, {
    reportFailure: false,
  });

  const routes = selectDesktopShareablePairingRoutes({
    entry: environment.entry,
    fallbackDisplayUrl: environment.displayUrl,
  });
  const [selectedRouteId, setSelectedRouteId] = useState<string | null>(null);
  const activeRoute = routes.find((route) => route.id === selectedRouteId) ?? routes[0] ?? null;

  const [minted, setMinted] = useState<AuthPairingCredentialResult | null>(null);
  const [minting, setMinting] = useState(false);
  const [revoking, setRevoking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const mintedRef = useRef<AuthPairingCredentialResult | null>(null);
  const lastOpenRef = useRef(false);

  const { copyToClipboard: copyUrl, isCopied: copiedUrl } = useCopyToClipboard();
  const { copyToClipboard: copyCode, isCopied: copiedCode } = useCopyToClipboard();

  const mintNewLink = async (revokePrevious: boolean) => {
    if (routes.length === 0) {
      setError(gt`No reachable address is saved for this environment.`);
      return;
    }
    const delegatableScopes = resolveDesktopDelegatablePairingScopes(session);
    if (delegatableScopes.length === 0) {
      setError(gt`This session cannot mint pairing links for this environment.`);
      return;
    }

    setMinting(true);
    setError(null);

    const previous = mintedRef.current;
    if (revokePrevious && previous !== null) {
      void revokeLink({
        environmentId: environment.environmentId,
        input: { id: previous.id },
      });
    }

    const result = await createCredential({
      environmentId: environment.environmentId,
      input: {
        label: gt`Shared from desktop`,
        scopes: [...delegatableScopes],
      },
    });
    setMinting(false);

    if (AsyncResult.isFailure(result)) {
      const cause = squashAtomCommandFailure(result);
      setError(
        cause instanceof Error
          ? (thrownErrorMessage(cause, resolveMessage) ?? cause.message)
          : gt`Could not create a pairing link. Try again.`,
      );
      return;
    }

    mintedRef.current = result.value;
    setMinted(result.value);
  };

  const mintOnOpen = useEffectEvent(() => {
    void mintNewLink(false);
  });

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- Mints a one-time pairing credential on the target environment when the dialog opens.
  useEffect(() => {
    if (open && !lastOpenRef.current) {
      lastOpenRef.current = true;
      mintOnOpen();
    } else if (!open && lastOpenRef.current) {
      lastOpenRef.current = false;
      mintedRef.current = null;
      setMinted(null);
      setError(null);
    }
  }, [open]);

  const pairingUrl =
    minted && activeRoute
      ? buildDesktopShareablePairingUrl(activeRoute.baseUrl, minted.credential)
      : "";

  const expiresAtMs = minted ? DateTime.toEpochMillis(minted.expiresAt) : null;
  const expiresAtIso = minted ? DateTime.formatIso(minted.expiresAt) : null;
  const expired = expiresAtMs !== null && expiresAtMs <= nowMs;

  const handleRevoke = async () => {
    const current = mintedRef.current;
    if (!current || revoking) return;
    setRevoking(true);
    await revokeLink({
      environmentId: environment.environmentId,
      input: { id: current.id },
    });
    mintedRef.current = null;
    setMinted(null);
    setRevoking(false);
    onOpenChange(false);
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogPopup className="max-w-md">
        <DialogHeader>
          <DialogTitle>{gt`Share pairing link · ${{ label: environment.label }}`}</DialogTitle>
          <DialogDescription>
            {expiresAtIso !== null
              ? expired
                ? gt`This one-time link has expired. Generate a new one.`
                : gt`One-time pairing link · ${{ expires: formatExpiresInLabel(expiresAtIso, nowMs) }}`
              : gt`Minting a one-time pairing link directly on ${{ label: environment.label }}…`}
          </DialogDescription>
        </DialogHeader>

        <DialogPanel>
          <div className="space-y-4">
            {routes.length > 1 ? (
              <div className="flex flex-wrap gap-1.5">
                {routes.map((route) => {
                  const selected = activeRoute?.id === route.id;
                  return (
                    <button
                      key={route.id}
                      type="button"
                      onClick={() => setSelectedRouteId(route.id)}
                      className={cn(
                        "rounded-full border px-2.5 py-1 text-xs font-medium transition-colors",
                        selected
                          ? "border-primary bg-primary text-primary-foreground"
                          : "border-border bg-muted/40 text-muted-foreground hover:text-foreground",
                      )}
                    >
                      {routeKindLabel(route.kind, gt)} · {route.host}
                    </button>
                  );
                })}
              </div>
            ) : null}

            {activeRoute?.kind === "loopback" ? (
              <p className="text-xs text-destructive">
                <T>This address is loopback-only and cannot be reached from another device.</T>
              </p>
            ) : null}

            {error ? (
              <div className="space-y-3 rounded-xl border border-destructive/30 bg-destructive/5 p-3.5">
                <p className="text-xs text-destructive">{error}</p>
                <Button
                  size="xs"
                  variant="outline"
                  disabled={minting}
                  onClick={() => void mintNewLink(false)}
                >
                  <RefreshCwIcon className="size-3" />
                  <T>Try again</T>
                </Button>
              </div>
            ) : minting && !minted ? (
              <div className="flex items-center justify-center py-12">
                <Spinner className="size-5" />
              </div>
            ) : minted && pairingUrl ? (
              <>
                <div className="flex flex-col items-center gap-2.5 rounded-xl border border-border/70 bg-muted/20 px-4 py-5">
                  <div className="rounded-xl bg-white p-3 shadow-xs">
                    <QRCodeSvg
                      value={pairingUrl}
                      size={196}
                      level="M"
                      marginSize={2}
                      title={gt`Pairing QR code for ${{ label: environment.label }}`}
                    />
                  </div>
                  <p className="text-center text-xs text-muted-foreground">
                    <T>Scan on iPhone / Android or paste the link on another computer</T>
                  </p>
                </div>

                <div className="space-y-2 rounded-xl border border-border/70 bg-muted/20 p-3">
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-2xs font-medium uppercase tracking-wide text-muted-foreground">
                      <T>Pairing URL</T>
                    </span>
                    <Button
                      size="xs"
                      variant="outline"
                      disabled={expired}
                      onClick={() => void copyUrl(pairingUrl)}
                    >
                      {copiedUrl ? (
                        <CheckIcon className="size-3" />
                      ) : (
                        <CopyIcon className="size-3" />
                      )}
                      {copiedUrl ? gt`Copied` : gt`Copy link`}
                    </Button>
                  </div>
                  <p className="select-all break-all font-mono text-xs text-foreground">
                    {pairingUrl}
                  </p>
                  <div className="flex items-center justify-between gap-2 border-t border-border/60 pt-2">
                    <div className="flex items-center gap-2">
                      <span className="text-xs text-muted-foreground">
                        <T>One-time code</T>
                      </span>
                      <code className="select-all font-mono text-xs font-semibold text-foreground">
                        {minted.credential}
                      </code>
                    </div>
                    <Button
                      size="xs"
                      variant="ghost"
                      disabled={expired}
                      onClick={() => void copyCode(minted.credential)}
                    >
                      {copiedCode ? (
                        <CheckIcon className="size-3" />
                      ) : (
                        <CopyIcon className="size-3" />
                      )}
                      {copiedCode ? gt`Copied` : gt`Copy code`}
                    </Button>
                  </div>
                </div>
              </>
            ) : null}
          </div>
        </DialogPanel>

        <DialogFooter className="flex-row items-center justify-between sm:justify-between">
          <div className="flex items-center gap-2">
            <Button
              size="xs"
              variant="outline"
              disabled={minting || revoking}
              onClick={() => void mintNewLink(true)}
            >
              <RefreshCwIcon className="size-3" />
              <T>New link</T>
            </Button>
            {minted ? (
              <Button
                size="xs"
                variant="destructive-outline"
                disabled={minting || revoking}
                onClick={() => void handleRevoke()}
              >
                <Trash2Icon className="size-3" />
                <T>Revoke</T>
              </Button>
            ) : null}
          </div>
          <Button size="xs" variant="default" onClick={() => onOpenChange(false)}>
            <T>Done</T>
          </Button>
        </DialogFooter>
      </DialogPopup>
    </Dialog>
  );
}
