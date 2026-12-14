import { appendE2eeFingerprintToUrl } from "@t3tools/shared/e2eeChannel";
import { T, useGT } from "gt-react";
import { QrCodeIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { readDesktopPrimaryBearerToken } from "~/environments/primary/desktopAuth";
import { resolvePrimaryEnvironmentHttpUrl } from "~/environments/primary/target";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { QRCodeSvg } from "../ui/qr-code";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { SettingsRow } from "./settingsLayout";

interface TunnelPolicyPayload {
  readonly openBeta: boolean;
  readonly inviteRequired: boolean;
  readonly tunnelDomain: string;
  readonly subdomainPrefix: string;
}

interface TunnelStatusPayload {
  readonly configured: boolean;
  readonly connected: boolean;
  readonly publicUrl: string | null;
  readonly slug: string | null;
  readonly relayUrl: string;
  readonly label: string | null;
  readonly registeredAt: string | null;
  readonly policy: TunnelPolicyPayload | null;
  readonly strictE2eeOnly?: boolean;
  readonly e2eeFingerprint?: string | null;
}

interface IssuedPairingLinkPayload {
  readonly id: string;
  readonly credential: string;
  readonly expiresAt: string;
}

export function buildTunnelPairingUrl(
  publicUrl: string,
  credential: string,
  e2eeFingerprint?: string | null,
): string {
  const url = new URL(publicUrl);
  url.pathname = "/pair";
  url.search = "";
  url.hash = new URLSearchParams([["token", credential]]).toString();
  const baseUrl = url.toString();
  const trimmedFp = e2eeFingerprint?.trim() ?? "";
  return trimmedFp.length > 0 ? appendE2eeFingerprintToUrl(baseUrl, trimmedFp) : baseUrl;
}

export function formatE2eeFingerprint(fingerprint: string): string {
  const trimmed = fingerprint.trim();
  const chunks: Array<string> = [];
  for (let i = 0; i < trimmed.length; i += 4) {
    chunks.push(trimmed.slice(i, i + 4));
  }
  return chunks.join(" ");
}

async function fetchPrimaryJson<T>(path: string, init: RequestInit = {}): Promise<T> {
  const url = resolvePrimaryEnvironmentHttpUrl(path);
  const headers = new Headers(init.headers);
  headers.set("accept", "application/json");
  if (init.body && !headers.has("content-type")) {
    headers.set("content-type", "application/json");
  }

  let credentials: RequestCredentials = "include";
  if (typeof window !== "undefined" && window.desktopBridge !== undefined) {
    credentials = "omit";
    const bearer = await readDesktopPrimaryBearerToken();
    if (bearer) {
      headers.set("authorization", `Bearer ${bearer}`);
    }
  }

  const response = await fetch(url, {
    ...init,
    headers,
    credentials,
  });
  const payload = (await response.json().catch(() => ({}))) as {
    message?: string;
    error?: string;
  };
  if (!response.ok) {
    throw new Error(payload.message ?? payload.error ?? `Request failed (${response.status})`);
  }
  return payload as T;
}

export function BackchatTunnelSettingsRow({
  canWrite,
  onChanged,
}: {
  readonly canWrite: boolean;
  readonly onChanged?: () => void;
}) {
  const gt = useGT();
  const [status, setStatus] = useState<TunnelStatusPayload | null>(null);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [mintingPair, setMintingPair] = useState(false);
  const [updatingStrictE2ee, setUpdatingStrictE2ee] = useState(false);
  const [inviteCode, setInviteCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [pairingLink, setPairingLink] = useState<{
    readonly url: string;
    readonly code: string;
    readonly expiresAt: string;
  } | null>(null);
  const [copiedLink, setCopiedLink] = useState(false);
  const [copiedFingerprint, setCopiedFingerprint] = useState(false);

  const refreshStatus = async (): Promise<TunnelStatusPayload | null> => {
    const result = await fetchPrimaryJson<TunnelStatusPayload>("/api/tunnel/status").then(
      (next) => ({ ok: true as const, next }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    setLoading(false);
    if (!result.ok) {
      setError(
        result.err instanceof Error ? result.err.message : gt`Could not load tunnel status.`,
      );
      return null;
    }
    setStatus(result.next);
    setError(null);
    return result.next;
  };

  const mintPairingQr = async (publicUrl: string, e2eeFingerprint?: string | null) => {
    setMintingPair(true);
    setError(null);
    const result = await fetchPrimaryJson<IssuedPairingLinkPayload>("/api/auth/pairing-token", {
      method: "POST",
      body: JSON.stringify({ label: gt`Remote access QR` }),
    }).then(
      (issued) => ({ ok: true as const, issued }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    setMintingPair(false);
    if (!result.ok) {
      setError(
        result.err instanceof Error ? result.err.message : gt`Could not create a pairing QR code.`,
      );
      return;
    }
    setPairingLink({
      url: buildTunnelPairingUrl(publicUrl, result.issued.credential, e2eeFingerprint),
      code: result.issued.credential,
      expiresAt: result.issued.expiresAt,
    });
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads and polls the local server's external tunnel status while mounted.
  useEffect(() => {
    let cancelled = false;
    const poll = () => {
      void fetchPrimaryJson<TunnelStatusPayload>("/api/tunnel/status")
        .then((next) => {
          if (cancelled) return;
          setStatus(next);
          setError(null);
          setLoading(false);
        })
        .catch((err: unknown) => {
          if (cancelled) return;
          setError(err instanceof Error ? err.message : gt`Could not load tunnel status.`);
          setLoading(false);
        });
    };
    poll();
    const timer = window.setInterval(poll, 3000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [gt]);

  const handleEnable = async () => {
    const trimmedCode = inviteCode.trim();
    const inviteRequired = status?.policy ? status.policy.inviteRequired : true;
    if (inviteRequired && trimmedCode.length === 0) {
      setError(gt`Enter a beta invite code to enable remote access.`);
      return;
    }
    setBusy(true);
    setError(null);
    const result = await fetchPrimaryJson<TunnelStatusPayload>("/api/tunnel/enable", {
      method: "POST",
      body: JSON.stringify(trimmedCode.length > 0 ? { joinCode: trimmedCode } : {}),
    }).then(
      (enabled) => ({ ok: true as const, enabled }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    if (!result.ok) {
      setBusy(false);
      setError(
        result.err instanceof Error ? result.err.message : gt`Could not enable remote access.`,
      );
      return;
    }
    setInviteCode("");
    const refreshed = await refreshStatus();
    onChanged?.();
    if (result.enabled.publicUrl) {
      await mintPairingQr(
        result.enabled.publicUrl,
        refreshed?.e2eeFingerprint ?? result.enabled.e2eeFingerprint,
      );
    }
    setBusy(false);
  };

  const handleDisable = async () => {
    setBusy(true);
    setError(null);
    const result = await fetchPrimaryJson("/api/tunnel/disable", { method: "POST" }).then(
      () => ({ ok: true as const }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    if (!result.ok) {
      setBusy(false);
      setError(
        result.err instanceof Error ? result.err.message : gt`Could not disable remote access.`,
      );
      return;
    }
    setPairingLink(null);
    await refreshStatus();
    onChanged?.();
    setBusy(false);
  };

  const handleToggleStrictE2ee = async (strictE2eeOnly: boolean) => {
    setUpdatingStrictE2ee(true);
    setError(null);
    const result = await fetchPrimaryJson<Partial<TunnelStatusPayload>>("/api/tunnel/e2ee/policy", {
      method: "POST",
      body: JSON.stringify({ strictE2eeOnly }),
    }).then(
      (updated) => ({ ok: true as const, updated }),
      (err: unknown) => ({ ok: false as const, err }),
    );
    if (!result.ok) {
      setUpdatingStrictE2ee(false);
      setError(
        result.err instanceof Error ? result.err.message : gt`Could not update strict E2EE policy.`,
      );
      return;
    }
    setStatus((current) =>
      current
        ? {
            ...current,
            ...result.updated,
            strictE2eeOnly: result.updated.strictE2eeOnly ?? strictE2eeOnly,
          }
        : current,
    );
    await refreshStatus();
    onChanged?.();
    setUpdatingStrictE2ee(false);
  };

  const handleCopyPairingLink = () => {
    if (!pairingLink) return;
    void navigator.clipboard.writeText(pairingLink.url);
    setCopiedLink(true);
    window.setTimeout(() => setCopiedLink(false), 1500);
  };

  const handleCopyFingerprint = (fingerprint: string) => {
    void navigator.clipboard.writeText(fingerprint);
    setCopiedFingerprint(true);
    window.setTimeout(() => setCopiedFingerprint(false), 1500);
  };

  const openBeta = status?.policy?.openBeta === true;

  if (loading) {
    return (
      <SettingsRow
        title={gt`Remote access`}
        description={gt`Checking Backchat Tunnel status...`}
        control={<Spinner size="sm" />}
      />
    );
  }

  if (status?.configured && status.publicUrl) {
    const activePublicUrl = status.publicUrl;
    const activeFingerprint = status.e2eeFingerprint?.trim() || null;
    return (
      <>
        <SettingsRow
          title={
            <span className="inline-flex items-center gap-2">
              <span>{gt`Remote access`}</span>
              <Badge variant={status.connected ? "success" : "secondary"} size="sm">
                {status.connected ? <T>Connected</T> : <T>Connecting...</T>}
              </Badge>
            </span>
          }
          description={<span className="font-mono text-xs break-all">{activePublicUrl}</span>}
          status={error ? <span className="block text-destructive">{error}</span> : null}
          control={
            <div className="flex items-center gap-2">
              {canWrite ? (
                <Button
                  type="button"
                  size="sm"
                  variant={pairingLink ? "outline" : "default"}
                  disabled={mintingPair || busy}
                  onClick={() => {
                    if (pairingLink) {
                      setPairingLink(null);
                      return;
                    }
                    void mintPairingQr(activePublicUrl, activeFingerprint);
                  }}
                >
                  {mintingPair ? (
                    <Spinner size="sm" />
                  ) : (
                    <>
                      <QrCodeIcon className="size-3.5" aria-hidden />
                      {pairingLink ? <T>Hide QR</T> : <T>Pair device</T>}
                    </>
                  )}
                </Button>
              ) : null}
              {canWrite ? (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => void handleDisable()}
                >
                  {busy ? <Spinner size="sm" /> : <T>Turn off</T>}
                </Button>
              ) : null}
            </div>
          }
        />
        {pairingLink ? (
          <div className="flex flex-wrap items-center gap-4 border-t border-border/60 bg-muted/20 px-4 py-4">
            <div className="shrink-0 rounded-lg border border-border bg-white p-2 shadow-xs">
              <QRCodeSvg
                value={pairingLink.url}
                size={148}
                marginSize={2}
                title={gt`Remote access pairing QR code`}
              />
            </div>
            <div className="min-w-0 flex-1 space-y-2">
              <p className="text-sm font-medium text-foreground">
                <T>Scan with Backchat on iPhone</T>
              </p>
              <p className="text-xs text-muted-foreground">
                <T>
                  Or copy this one-time pairing link to paste directly into Backchat on another Mac
                  or phone.
                </T>
              </p>
              <div className="flex flex-wrap items-center gap-2 pt-1">
                <Button type="button" size="sm" onClick={handleCopyPairingLink}>
                  {copiedLink ? <T>Copied pairing link</T> : <T>Copy pairing link</T>}
                </Button>
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  disabled={mintingPair}
                  onClick={() => void mintPairingQr(activePublicUrl, activeFingerprint)}
                >
                  {mintingPair ? <Spinner size="sm" /> : <T>New code</T>}
                </Button>
              </div>
            </div>
          </div>
        ) : null}
        {activeFingerprint ? (
          <SettingsRow
            title={gt`E2EE fingerprint`}
            description={
              <span className="font-mono text-xs break-all">
                {formatE2eeFingerprint(activeFingerprint)}
              </span>
            }
            className="bg-muted/20 pl-7 sm:pl-8"
            control={
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => handleCopyFingerprint(activeFingerprint)}
              >
                {copiedFingerprint ? <T>Copied fingerprint</T> : <T>Copy fingerprint</T>}
              </Button>
            }
          />
        ) : null}
        <SettingsRow
          title={gt`Strict Zero-Knowledge E2EE`}
          description={gt`Block plaintext HTTP and non-E2EE WebSocket traffic through Backchat Relay. Turn this on after your paired devices are updated.`}
          className="bg-muted/20 pl-7 sm:pl-8"
          control={
            <Switch
              checked={status.strictE2eeOnly === true}
              disabled={!canWrite || updatingStrictE2ee || busy}
              onCheckedChange={(checked) => void handleToggleStrictE2ee(checked)}
              aria-label={gt`Strict Zero-Knowledge E2EE`}
            />
          }
        />
      </>
    );
  }

  return (
    <SettingsRow
      title={
        <span className="inline-flex items-center gap-2">
          <span>{gt`Remote access`}</span>
          <Badge variant="success" size="sm">
            <T>Recommended</T>
          </Badge>
        </span>
      }
      description={
        openBeta
          ? gt`Connect your phone or another Mac from anywhere over HTTPS. Open beta is active; invite code is optional.`
          : gt`Connect your phone or another Mac from anywhere over HTTPS. Enter your beta invite code once to enable.`
      }
      status={error ? <span className="block text-destructive">{error}</span> : null}
      control={
        canWrite ? (
          <div className="flex flex-wrap items-center justify-end gap-2">
            <Input
              size="sm"
              value={inviteCode}
              onChange={(event) => setInviteCode(event.target.value)}
              placeholder={openBeta ? gt`Invite code (optional)` : gt`Beta invite code`}
              className="w-44"
              disabled={busy}
              onKeyDown={(event) => {
                if (event.key === "Enter") {
                  event.preventDefault();
                  void handleEnable();
                }
              }}
            />
            <Button type="button" size="sm" disabled={busy} onClick={() => void handleEnable()}>
              {busy ? (
                <>
                  <Spinner size="sm" />
                  <T>Enabling...</T>
                </>
              ) : (
                <T>Turn on</T>
              )}
            </Button>
          </div>
        ) : null
      }
    />
  );
}
