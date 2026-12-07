#!/usr/bin/env node
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

const RELAY_URL = (
  process.env.BACKCHAT_TUNNEL_RELAY_URL ?? "https://api.backchat.openma.dev"
).replace(/\/+$/u, "");
const ACCOUNT_ID = process.env.CF_ACCOUNT_ID ?? "44af79e51582ca20c9003eb926540242";
const ZONE_ID = process.env.CF_ZONE_ID ?? "e580bc46de7e1c6e3f9eefc4802b4482";
const TUNNEL_DOMAIN = process.env.TUNNEL_DOMAIN ?? "openma.dev";
const SUBDOMAIN_PREFIX = process.env.TUNNEL_SUBDOMAIN_PREFIX ?? "bc-";
const WORKER_SERVICE = process.env.CF_WORKER_SERVICE ?? "backchat-tunnel";

function readAdminSecret() {
  const fromEnv = process.env.RELAY_ADMIN_SECRET?.trim();
  if (fromEnv) return fromEnv;
  const secretPath = NodePath.join(NodeOS.homedir(), ".backchat", "tunnel-admin-secret");
  return NodeFS.readFileSync(secretPath, "utf8").trim();
}

function readCloudflareToken() {
  const fromEnv = process.env.CF_API_TOKEN?.trim();
  if (fromEnv) return fromEnv;
  const candidates = [
    NodePath.join(NodeOS.homedir(), "Library/Preferences/.wrangler/config/default.toml"),
    NodePath.join(NodeOS.homedir(), ".config/.wrangler/config/default.toml"),
    NodePath.join(NodeOS.homedir(), ".wrangler/config/default.toml"),
  ];
  for (const candidate of candidates) {
    if (!NodeFS.existsSync(candidate)) continue;
    const raw = NodeFS.readFileSync(candidate, "utf8");
    const match = /oauth_token\s*=\s*"([^"]+)"/.exec(raw);
    if (match?.[1]) return match[1];
  }
  throw new Error("Set CF_API_TOKEN or log in with `wrangler login`.");
}

const [cmd, arg1, arg2] = process.argv.slice(2);

if (cmd === "mint") {
  const label = arg1 ?? NodeOS.hostname();
  const ttlSeconds = arg2 ? Number.parseInt(arg2, 10) : 120;
  const res = await fetch(`${RELAY_URL}/api/admin/join-codes`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${readAdminSecret()}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({ label, ttlSeconds }),
  });
  console.log(JSON.stringify(await res.json(), null, 2));
  process.exit(res.ok ? 0 : 1);
}

if (cmd === "list") {
  const res = await fetch(`${RELAY_URL}/api/admin/nodes`, {
    headers: { authorization: `Bearer ${readAdminSecret()}` },
  });
  console.log(JSON.stringify(await res.json(), null, 2));
  process.exit(res.ok ? 0 : 1);
}

if (cmd === "attach-domain" && arg1) {
  const slug = arg1.trim().toLowerCase();
  const hostname = `${SUBDOMAIN_PREFIX}${slug}.${TUNNEL_DOMAIN}`;
  const res = await fetch(
    `https://api.cloudflare.com/client/v4/accounts/${ACCOUNT_ID}/workers/domains`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${readCloudflareToken()}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        environment: "production",
        hostname,
        service: WORKER_SERVICE,
        zone_id: ZONE_ID,
      }),
    },
  );
  console.log(JSON.stringify(await res.json(), null, 2));
  process.exit(res.ok ? 0 : 1);
}

if (cmd === "revoke" && arg1) {
  const slug = arg1.trim().toLowerCase();
  const res = await fetch(`${RELAY_URL}/api/admin/nodes/${slug}`, {
    method: "DELETE",
    headers: { authorization: `Bearer ${readAdminSecret()}` },
  });
  console.log("revoke:", res.status, await res.text());
  try {
    const hostname = `${SUBDOMAIN_PREFIX}${slug}.${TUNNEL_DOMAIN}`;
    const token = readCloudflareToken();
    const listRes = await fetch(
      `https://api.cloudflare.com/client/v4/accounts/${ACCOUNT_ID}/workers/domains?hostname=${encodeURIComponent(hostname)}`,
      { headers: { authorization: `Bearer ${token}` } },
    );
    const list = await listRes.json();
    for (const domain of list.result ?? []) {
      if (domain.id && domain.hostname?.toLowerCase() === hostname) {
        const del = await fetch(
          `https://api.cloudflare.com/client/v4/accounts/${ACCOUNT_ID}/workers/domains/${domain.id}`,
          { method: "DELETE", headers: { authorization: `Bearer ${token}` } },
        );
        console.log("detached custom domain:", hostname, del.status);
      }
    }
  } catch {}
  process.exit(res.ok ? 0 : 1);
}

console.error(
  "Usage: node infra/backchat-tunnel/scripts/admin.mjs <mint [label] [ttl]|list|attach-domain <slug>|revoke <slug>>",
);
process.exit(2);
