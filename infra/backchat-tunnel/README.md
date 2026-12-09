# Backchat L7 Tunnel Relay (`infra/backchat-tunnel`)

Self-hosted transparent HTTP + WebSocket reverse tunnel relay on Cloudflare Workers + SQLite Durable Objects.

- **Control Plane & Web Admin**: `https://api.backchat.openma.ai/admin` (aliases: `https://relay.backchat.openma.ai/admin`, `https://api.backchat.openma.dev/admin`)
- **Data Plane**: `https://bc-<slug>.openma.ai` (first-level wildcard under `openma.ai`, covered by Cloudflare's free SSL)
- **Zero third-party tunnel binaries**: `apps/server` embeds an outbound TLS 443 WebSocket tunnel client (`apps/server/src/tunnel/BackchatTunnelClient.ts`) forwarding strictly to local loopback (`127.0.0.1:<port>` / `[::1]:<port>`).
- **Non-tunnel `*.openma.ai` traffic untouched**: Any non-`bc-*` hostname on `openma.ai` (e.g. `backchat.openma.ai`, `app.openma.ai`, `www.openma.ai`, `docs.openma.ai`) passes straight through via `fetch(request)`.

## One-Time DNS Setup on `openma.ai`

Add a single proxied wildcard DNS record in Cloudflare DNS for `openma.ai`:

- **Type**: `AAAA`
- **Name**: `*`
- **Content**: `100::`
- **Proxy status**: `Proxied` (orange cloud)

Once added, every new machine gets an instant `https://bc-<slug>.openma.ai` HTTPS endpoint in 0ms with zero API tokens and zero per-node DNS calls.

## Modes (B + C) & Admin Console

Open `https://api.backchat.openma.ai/admin` and sign in with:

- **Username**: `admin`
- **Password**: your `RELAY_ADMIN_SECRET` (saved locally at `~/.backchat/tunnel-admin-secret` on deploy)

From the web admin dashboard (desktop or mobile browser), you can:

1. Switch between **Mode B (Open Beta)** (no invite code required, IP rate-limited + capacity-capped) and **Mode C (Invite Code Only)** with 1 click.
2. Mint single-use or multi-use beta invite codes (with custom or random codes, expiry, and usage limits) and copy in 1 click.
3. View all online/offline machines and revoke any invite code or machine immediately.

## End-User Flow (Zero Terminal Needed)

1. Open Backchat Desktop -> **Settings -> Sharing & access**.
2. In **Remote access**, click **Turn on** (in Mode C, paste the beta invite code once).
3. Scan the QR code with Backchat iOS (`apps/mobile`) or paste the pairing link on another Mac.

CLI alternative:

```bash
backchat tunnel join [invite-code]
backchat pair
```
