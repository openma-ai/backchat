# Backchat L7 Tunnel Relay (`infra/backchat-tunnel`)

Self-hosted transparent HTTP + WebSocket reverse tunnel relay on Cloudflare Workers + SQLite Durable Objects.

- **Control Plane**: `https://api.backchat.openma.dev`
- **Data Plane**: `https://bc-<slug>.openma.dev` (first-level subdomain under `openma.dev`, covered by Cloudflare's free SSL)
- **Zero third-party tunnel binaries**: `apps/server` embeds an outbound TLS 443 WebSocket tunnel client (`apps/server/src/tunnel/BackchatTunnelClient.ts`) that forwards strictly to local loopback (`127.0.0.1:<port>` / `[::1]:<port>`).
- **End-to-end Backchat auth preserved**: `Host`, `X-Forwarded-Proto: https`, `Authorization`, `DPoP`, `Cookie`, `Set-Cookie`, `Origin`, and `Sec-WebSocket-Protocol` pass through transparently so main `apps/mobile` and computer-to-computer `apps/desktop` work natively with ES256 DPoP sessions, pairing links, diff review, terminals, uploads, and previews.

## Access Control (Fail-Closed)

1. `POST /api/admin/join-codes`, `GET /api/admin/nodes`, and `DELETE /api/admin/nodes/:slug` require `Authorization: Bearer <RELAY_ADMIN_SECRET>` (constant-time SHA-256 verification). If `RELAY_ADMIN_SECRET` is unset, admin routes return `503`.
2. Join codes are 96-bit single-use tokens (`bcj_...`, default TTL 120s) stored only as SHA-256 hashes in `TunnelRegistryDO`.
3. `POST /api/nodes/register` exchanges a valid join code for a 103-bit unenumerable `slug` (`bc-<20 chars>`) and a 256-bit revocable `nodeToken` (`bcn_...`) bound to the machine's `environmentId`.
4. `DELETE /api/admin/nodes/:slug` revokes the node in `TunnelRegistryDO`, immediately closes the host tunnel socket (close code `4003`, preventing reconnect), terminates all active client WebSockets, and returns `404` on future requests.

## Deploy

```bash
cd infra/backchat-tunnel
wrangler deploy
wrangler secret put RELAY_ADMIN_SECRET
```

Optional: set a Cloudflare API token with **Workers Scripts: Edit** permission to auto-bind per-node Custom Domains (`bc-<slug>.openma.dev`) on registration and remove them on revocation:

```bash
wrangler secret put CF_API_TOKEN
```

## Connect a Machine

1. Mint a one-time join code (120s TTL):

```bash
curl -sS -X POST https://api.backchat.openma.dev/api/admin/join-codes \
  -H "Authorization: Bearer $(cat ~/.backchat/tunnel-admin-secret)" \
  -H "Content-Type: application/json" \
  -d '{"label":"my-mac"}'
```

2. Register the machine (no server restart needed):

```bash
t3 tunnel join <joinCode>
```

3. Pair mobile (`apps/mobile`) or another desktop (`apps/desktop`):

```bash
t3 pair
```

Or open **Settings -> Sharing & access** in the Backchat desktop app to scan the `https://bc-<slug>.openma.dev` QR code directly.
