# Backchat Control Hub

Swappable, vendor-neutral multi-node Control Plane + built-in **SuperAgent** for Backchat.

- **Zero tunnels / zero VPNs / zero inbound ports**: Backchat nodes connect outbound over standard WSS (`443`) using **Control Hub Wire Protocol v1**.
- **Clean host-enforced egress**: Every node defaults to `text-only` + automatic DLP secret/path redaction and hard-blocks terminal PTY, arbitrary file read/write, binary uploads, and preview proxying.
- **100% swappable**: Switch between Cloudflare Workers + SQLite Durable Objects and self-hosted Node/Docker simply by changing the `Hub URL` in Backchat **Settings → Sharing & access → Control Hub**.

## Option A: Deploy on Cloudflare Workers (Free Tier, SQLite DO + WS Hibernation)

```bash
cd infra/backchat-hub
npx wrangler secret put HUB_ADMIN_TOKEN
# Optional: enable LLM-powered SuperAgent (OpenAI or Anthropic compatible)
npx wrangler secret put HUB_LLM_API_KEY
npx wrangler deploy
```

Optional vars in `wrangler.jsonc` / dashboard:

- `HUB_NAME`: Display name in the console header.
- `HUB_NODE_TOKEN`: Separate token for Backchat nodes (defaults to `HUB_ADMIN_TOKEN`).
- `HUB_TRUST_CF_ACCESS=true`: Trust `Cf-Access-Authenticated-User-Email` behind Cloudflare Access SSO.
- `HUB_LLM_PROVIDER`: `openai` (default) or `anthropic`.
- `HUB_LLM_BASE_URL` / `HUB_LLM_MODEL`: Any OpenAI- or Anthropic-compatible gateway.

## Option B: Self-Host with Node.js / Docker (VPS or Corporate Intranet)

```bash
HUB_ADMIN_TOKEN="change-me" \
HUB_PORT=8787 \
node infra/backchat-hub/src/nodeServer.ts
```

Open `http://127.0.0.1:8787` for the mobile-friendly SuperAgent Control Console, and point any number of Backchat machines to `http://127.0.0.1:8787` (or `https://hub.yourdomain.com`) in **Settings → Sharing & access → Control Hub**.
