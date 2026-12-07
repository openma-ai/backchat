import { T, useGT } from "gt-react";
import { useEffect, useState } from "react";

import { readDesktopPrimaryBearerToken } from "~/environments/primary/desktopAuth";
import { resolvePrimaryEnvironmentHttpUrl } from "~/environments/primary/target";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Spinner } from "../ui/spinner";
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
}

async function fetchPrimaryTunnelJson<T>(path: string, init: RequestInit = {}): Promise<T> {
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
  const [inviteCode, setInviteCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);

  const refreshStatus = async () => {
    try {
      const next = await fetchPrimaryTunnelJson<TunnelStatusPayload>("/api/tunnel/status");
      setStatus(next);
      setError(null);
    } catch (err) {
      setError(err instanceof Error ? err.message : gt`Could not load tunnel status.`);
    } finally {
      setLoading(false);
    }
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads and polls the local server's external tunnel status while mounted.
  useEffect(() => {
    let cancelled = false;
    const poll = () => {
      void fetchPrimaryTunnelJson<TunnelStatusPayload>("/api/tunnel/status")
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
    try {
      await fetchPrimaryTunnelJson<TunnelStatusPayload>("/api/tunnel/enable", {
        method: "POST",
        body: JSON.stringify(trimmedCode.length > 0 ? { joinCode: trimmedCode } : {}),
      });
      setInviteCode("");
      await refreshStatus();
      onChanged?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : gt`Could not enable remote access.`);
    } finally {
      setBusy(false);
    }
  };

  const handleDisable = async () => {
    setBusy(true);
    setError(null);
    try {
      await fetchPrimaryTunnelJson("/api/tunnel/disable", { method: "POST" });
      await refreshStatus();
      onChanged?.();
    } catch (err) {
      setError(err instanceof Error ? err.message : gt`Could not disable remote access.`);
    } finally {
      setBusy(false);
    }
  };

  const handleCopyUrl = () => {
    if (!status?.publicUrl) return;
    void navigator.clipboard.writeText(status.publicUrl);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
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
    return (
      <SettingsRow
        title={gt`Remote access`}
        description={
          <span className="flex flex-wrap items-center gap-2">
            <Badge variant={status.connected ? "success" : "secondary"}>
              {status.connected ? <T>Connected</T> : <T>Connecting...</T>}
            </Badge>
            <span className="font-mono text-xs break-all">{status.publicUrl}</span>
          </span>
        }
        status={error ? <span className="block text-destructive">{error}</span> : null}
        control={
          <div className="flex items-center gap-2">
            <Button type="button" size="sm" variant="outline" onClick={handleCopyUrl}>
              {copied ? <T>Copied</T> : <T>Copy URL</T>}
            </Button>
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
    );
  }

  return (
    <SettingsRow
      title={gt`Remote access`}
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
