import { renderCiDashboardHtml, renderCiLoginHtml } from "./dashboardHtml.ts";

export interface Env {
  readonly CI_COORDINATOR: DurableObjectNamespace;
  readonly CI_ADMIN_SECRET: string;
  readonly CI_WORKER_TOKEN: string;
  readonly ADMIN_USERNAME?: string;
  readonly CONTROL_HOST?: string;
}

type JobStatus = "queued" | "running" | "succeeded" | "failed" | "cancelled";

interface WorkerRecord {
  readonly workerId: string;
  readonly hostname: string;
  readonly os: string;
  readonly arch: string;
  readonly cpuCores: number;
  readonly diskFreeGb: number;
  readonly ciHome: string;
  readonly capabilities: readonly string[];
  readonly lastSeenAt: string;
  readonly online: boolean;
  readonly busyJobId: string | null;
}

interface JobRecord {
  readonly id: string;
  readonly pipeline: string;
  readonly repo: string;
  readonly ref: string;
  readonly command: string | null;
  readonly requiredCapability: string;
  readonly status: JobStatus;
  readonly workerId: string | null;
  readonly createdAt: string;
  readonly startedAt: string | null;
  readonly finishedAt: string | null;
  readonly exitCode: number | null;
  readonly summary: string | null;
  readonly artifactUrl: string | null;
}

const SESSION_COOKIE_NAME = "mabox_ci_session";
const MAX_LOG_CHARS_PER_JOB = 250_000;

const NO_STORE = { "cache-control": "no-store" } as const;

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8", ...NO_STORE },
  });
}

function html(body: string, status = 200, extraHeaders?: Record<string, string>): Response {
  return new Response(body, {
    status,
    headers: {
      "content-type": "text/html; charset=utf-8",
      "x-frame-options": "DENY",
      ...NO_STORE,
      ...extraHeaders,
    },
  });
}

function timingSafeEqual(a: string, b: string): boolean {
  const enc = new TextEncoder();
  const ab = enc.encode(a);
  const bb = enc.encode(b);
  if (ab.byteLength !== bb.byteLength) return false;
  let diff = 0;
  for (let i = 0; i < ab.byteLength; i++) {
    diff |= ab[i]! ^ bb[i]!;
  }
  return diff === 0;
}

async function hmacHex(secret: string, message: string): Promise<string> {
  const key = await crypto.subtle.importKey(
    "raw",
    new TextEncoder().encode(secret),
    { name: "HMAC", hash: "SHA-256" },
    false,
    ["sign"],
  );
  const sig = await crypto.subtle.sign("HMAC", key, new TextEncoder().encode(message));
  return [...new Uint8Array(sig)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

async function signAdminCookie(secret: string, username: string): Promise<string> {
  const exp = Date.now() + 7 * 24 * 60 * 60 * 1000;
  const payload = `${username}.${exp}`;
  const sig = await hmacHex(secret, payload);
  return `${payload}.${sig}`;
}

async function verifyAdminCookie(request: Request, secret: string): Promise<boolean> {
  const cookieHeader = request.headers.get("cookie") ?? "";
  for (const part of cookieHeader.split(";")) {
    const [rawKey, ...rest] = part.trim().split("=");
    if (rawKey !== SESSION_COOKIE_NAME) continue;
    const val = rest.join("=");
    const pieces = val.split(".");
    if (pieces.length !== 3) return false;
    const [username, expStr, sig] = pieces as [string, string, string];
    const exp = Number(expStr);
    if (!Number.isFinite(exp) || exp < Date.now()) return false;
    const expected = await hmacHex(secret, `${username}.${expStr}`);
    return timingSafeEqual(sig, expected);
  }
  return false;
}

function verifyBearer(request: Request, allowedSecrets: readonly string[]): boolean {
  const auth = request.headers.get("authorization") ?? "";
  if (!auth.toLowerCase().startsWith("bearer ")) return false;
  const token = auth.slice(7).trim();
  if (!token) return false;
  return allowedSecrets.some((secret) => secret.length > 0 && timingSafeEqual(token, secret));
}

function defaultCapabilityForPipeline(pipeline: string): string {
  switch (pipeline) {
    case "backchat-ios-testflight":
      return "ios-xcode";
    case "backchat-macos-dmg":
      return "macos-dmg";
    case "mabox-rust-check":
      return "rust";
    case "backchat-check":
      return "web";
    default:
      return "any";
  }
}

function randomJobId(): string {
  const bytes = new Uint8Array(5);
  crypto.getRandomValues(bytes);
  const hex = [...bytes].map((b) => b.toString(16).padStart(2, "0")).join("");
  return `job_${hex}`;
}

export class CiCoordinatorDO implements DurableObject {
  private readonly sql: SqlStorage;
  private readonly state: DurableObjectState;
  private readonly env: Env;
  private readonly workerSockets = new Map<string, WebSocket>();
  private readonly busyByWorker = new Map<string, string>();

  constructor(state: DurableObjectState, env: Env) {
    this.state = state;
    this.env = env;
    this.sql = state.storage.sql;
    this.initSchema();
  }

  private initSchema(): void {
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS workers (
        worker_id TEXT PRIMARY KEY,
        hostname TEXT NOT NULL,
        os TEXT NOT NULL,
        arch TEXT NOT NULL,
        cpu_cores INTEGER NOT NULL,
        disk_free_gb INTEGER NOT NULL,
        ci_home TEXT NOT NULL,
        capabilities_json TEXT NOT NULL,
        last_seen_at TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS jobs (
        id TEXT PRIMARY KEY,
        pipeline TEXT NOT NULL,
        repo TEXT NOT NULL,
        ref TEXT NOT NULL,
        command TEXT,
        required_capability TEXT NOT NULL,
        status TEXT NOT NULL,
        worker_id TEXT,
        created_at TEXT NOT NULL,
        started_at TEXT,
        finished_at TEXT,
        exit_code INTEGER,
        summary TEXT,
        artifact_url TEXT
      );
      CREATE TABLE IF NOT EXISTS job_logs (
        job_id TEXT PRIMARY KEY,
        content TEXT NOT NULL
      );
    `);
  }

  private listWorkers(): WorkerRecord[] {
    const rows = this.sql
      .exec<{
        worker_id: string;
        hostname: string;
        os: string;
        arch: string;
        cpu_cores: number;
        disk_free_gb: number;
        ci_home: string;
        capabilities_json: string;
        last_seen_at: string;
      }>("SELECT * FROM workers ORDER BY last_seen_at DESC LIMIT 50")
      .toArray();
    return rows.map((row) => ({
      workerId: row.worker_id,
      hostname: row.hostname,
      os: row.os,
      arch: row.arch,
      cpuCores: row.cpu_cores,
      diskFreeGb: row.disk_free_gb,
      ciHome: row.ci_home,
      capabilities: JSON.parse(row.capabilities_json) as string[],
      lastSeenAt: row.last_seen_at,
      online: this.workerSockets.has(row.worker_id),
      busyJobId: this.busyByWorker.get(row.worker_id) ?? null,
    }));
  }

  private listJobs(): JobRecord[] {
    const rows = this.sql
      .exec<{
        id: string;
        pipeline: string;
        repo: string;
        ref: string;
        command: string | null;
        required_capability: string;
        status: JobStatus;
        worker_id: string | null;
        created_at: string;
        started_at: string | null;
        finished_at: string | null;
        exit_code: number | null;
        summary: string | null;
        artifact_url: string | null;
      }>("SELECT * FROM jobs ORDER BY created_at DESC LIMIT 50")
      .toArray();
    return rows.map(this.mapJobRow);
  }

  private getJob(id: string): JobRecord | null {
    const row = this.sql
      .exec<{
        id: string;
        pipeline: string;
        repo: string;
        ref: string;
        command: string | null;
        required_capability: string;
        status: JobStatus;
        worker_id: string | null;
        created_at: string;
        started_at: string | null;
        finished_at: string | null;
        exit_code: number | null;
        summary: string | null;
        artifact_url: string | null;
      }>("SELECT * FROM jobs WHERE id = ?", id)
      .toArray()[0];
    return row ? this.mapJobRow(row) : null;
  }

  private mapJobRow(row: {
    id: string;
    pipeline: string;
    repo: string;
    ref: string;
    command: string | null;
    required_capability: string;
    status: JobStatus;
    worker_id: string | null;
    created_at: string;
    started_at: string | null;
    finished_at: string | null;
    exit_code: number | null;
    summary: string | null;
    artifact_url: string | null;
  }): JobRecord {
    return {
      id: row.id,
      pipeline: row.pipeline,
      repo: row.repo,
      ref: row.ref,
      command: row.command,
      requiredCapability: row.required_capability,
      status: row.status,
      workerId: row.worker_id,
      createdAt: row.created_at,
      startedAt: row.started_at,
      finishedAt: row.finished_at,
      exitCode: row.exit_code,
      summary: row.summary,
      artifactUrl: row.artifact_url,
    };
  }

  private appendLog(jobId: string, chunk: string): void {
    const existing =
      this.sql
        .exec<{ content: string }>("SELECT content FROM job_logs WHERE job_id = ?", jobId)
        .toArray()[0]?.content ?? "";
    let next = existing + chunk;
    if (next.length > MAX_LOG_CHARS_PER_JOB) {
      next = next.slice(next.length - MAX_LOG_CHARS_PER_JOB);
    }
    this.sql.exec(
      "INSERT INTO job_logs (job_id, content) VALUES (?, ?) ON CONFLICT(job_id) DO UPDATE SET content = excluded.content",
      jobId,
      next,
    );
  }

  private tryDispatchQueuedJobs(): void {
    const queued = this.sql
      .exec<{
        id: string;
        pipeline: string;
        repo: string;
        ref: string;
        command: string | null;
        required_capability: string;
      }>(
        "SELECT id, pipeline, repo, ref, command, required_capability FROM jobs WHERE status = 'queued' ORDER BY created_at ASC LIMIT 20",
      )
      .toArray();
    if (queued.length === 0) return;

    const workers = this.listWorkers().filter((w) => w.online && w.busyJobId === null);
    for (const job of queued) {
      const match = workers.find(
        (w) =>
          !this.busyByWorker.has(w.workerId) &&
          (job.required_capability === "any" || w.capabilities.includes(job.required_capability)),
      );
      if (!match) continue;
      const ws = this.workerSockets.get(match.workerId);
      if (!ws) continue;

      const now = new Date().toISOString();
      this.busyByWorker.set(match.workerId, job.id);
      this.sql.exec(
        "UPDATE jobs SET status = 'running', worker_id = ?, started_at = ? WHERE id = ?",
        match.workerId,
        now,
        job.id,
      );
      this.appendLog(
        job.id,
        `[mabox-ci] Dispatched ${job.pipeline} (ref=${job.ref}) to worker ${match.hostname} (${match.workerId})\n`,
      );
      ws.send(
        JSON.stringify({
          type: "dispatch",
          job: {
            id: job.id,
            pipeline: job.pipeline,
            repo: job.repo,
            ref: job.ref,
            command: job.command,
          },
        }),
      );
    }
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/v1/worker/connect") {
      if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return json({ error: "upgrade_required" }, 426);
      }
      const pair = new WebSocketPair();
      const [client, server] = [pair[0], pair[1]];
      server.accept();

      let boundWorkerId: string | null = null;

      server.addEventListener("message", (event) => {
        if (typeof event.data !== "string") return;
        let msg: Record<string, unknown>;
        try {
          msg = JSON.parse(event.data) as Record<string, unknown>;
        } catch {
          return;
        }
        const type = msg.type;
        const now = new Date().toISOString();

        if (type === "hello") {
          const workerId = String(msg.workerId ?? "").trim();
          if (!workerId) return;
          boundWorkerId = workerId;
          const prev = this.workerSockets.get(workerId);
          if (prev && prev !== server) {
            try {
              prev.close(1012, "superseded");
            } catch {}
          }
          this.workerSockets.set(workerId, server);
          this.sql.exec(
            `INSERT INTO workers (worker_id, hostname, os, arch, cpu_cores, disk_free_gb, ci_home, capabilities_json, last_seen_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
             ON CONFLICT(worker_id) DO UPDATE SET
               hostname = excluded.hostname,
               os = excluded.os,
               arch = excluded.arch,
               cpu_cores = excluded.cpu_cores,
               disk_free_gb = excluded.disk_free_gb,
               ci_home = excluded.ci_home,
               capabilities_json = excluded.capabilities_json,
               last_seen_at = excluded.last_seen_at`,
            workerId,
            String(msg.hostname ?? workerId),
            String(msg.os ?? "unknown"),
            String(msg.arch ?? "unknown"),
            Number(msg.cpuCores ?? 0),
            Number(msg.diskFreeGb ?? 0),
            String(msg.ciHome ?? ""),
            JSON.stringify(Array.isArray(msg.capabilities) ? msg.capabilities : []),
            now,
          );
          server.send(JSON.stringify({ type: "welcome", workerId, serverTime: now }));
          this.tryDispatchQueuedJobs();
          return;
        }

        if (type === "heartbeat" && boundWorkerId) {
          this.sql.exec(
            "UPDATE workers SET disk_free_gb = ?, last_seen_at = ? WHERE worker_id = ?",
            Number(msg.diskFreeGb ?? 0),
            now,
            boundWorkerId,
          );
          server.send(JSON.stringify({ type: "pong", serverTime: now }));
          this.tryDispatchQueuedJobs();
          return;
        }

        if (type === "log" && typeof msg.jobId === "string" && typeof msg.chunk === "string") {
          this.appendLog(msg.jobId, msg.chunk);
          return;
        }

        if (type === "complete" && typeof msg.jobId === "string") {
          const jobId = msg.jobId;
          const exitCode = typeof msg.exitCode === "number" ? msg.exitCode : 1;
          const cancelled = msg.cancelled === true;
          const finalStatus: JobStatus = cancelled
            ? "cancelled"
            : exitCode === 0
              ? "succeeded"
              : "failed";
          const summary = typeof msg.summary === "string" ? msg.summary : null;
          const artifactUrl = typeof msg.artifactUrl === "string" ? msg.artifactUrl : null;
          this.sql.exec(
            "UPDATE jobs SET status = ?, finished_at = ?, exit_code = ?, summary = ?, artifact_url = ? WHERE id = ?",
            finalStatus,
            now,
            exitCode,
            summary,
            artifactUrl,
            jobId,
          );
          if (boundWorkerId && this.busyByWorker.get(boundWorkerId) === jobId) {
            this.busyByWorker.delete(boundWorkerId);
          }
          this.tryDispatchQueuedJobs();
        }
      });

      const onDisconnect = () => {
        if (!boundWorkerId) return;
        if (this.workerSockets.get(boundWorkerId) === server) {
          this.workerSockets.delete(boundWorkerId);
        }
        const activeJobId = this.busyByWorker.get(boundWorkerId);
        if (activeJobId) {
          this.busyByWorker.delete(boundWorkerId);
          this.appendLog(
            activeJobId,
            `\n[mabox-ci] Worker ${boundWorkerId} disconnected unexpectedly.\n`,
          );
          this.sql.exec(
            "UPDATE jobs SET status = 'failed', finished_at = ?, summary = 'worker disconnected' WHERE id = ? AND status = 'running'",
            new Date().toISOString(),
            activeJobId,
          );
        }
      };

      server.addEventListener("close", onDisconnect);
      server.addEventListener("error", onDisconnect);

      return new Response(null, { status: 101, webSocket: client });
    }

    if (request.method === "GET" && url.pathname === "/v1/workers") {
      return json({ workers: this.listWorkers() });
    }

    if (request.method === "GET" && url.pathname === "/v1/jobs") {
      return json({ jobs: this.listJobs() });
    }

    if (request.method === "POST" && url.pathname === "/v1/jobs") {
      const body = (await request.json().catch(() => ({}))) as Record<string, unknown>;
      const pipeline = String(body.pipeline ?? "backchat-check").trim();
      const repo = String(body.repo ?? "openma-ai/backchat").trim();
      const ref = String(body.ref ?? "feat/backchat-v2").trim();
      const command =
        typeof body.command === "string" && body.command.trim() ? body.command.trim() : null;
      const requiredCapability =
        typeof body.requiredCapability === "string" && body.requiredCapability.trim()
          ? body.requiredCapability.trim()
          : defaultCapabilityForPipeline(pipeline);
      const id = randomJobId();
      const now = new Date().toISOString();
      this.sql.exec(
        `INSERT INTO jobs (id, pipeline, repo, ref, command, required_capability, status, created_at)
         VALUES (?, ?, ?, ?, ?, ?, 'queued', ?)`,
        id,
        pipeline,
        repo,
        ref,
        command,
        requiredCapability,
        now,
      );
      this.appendLog(
        id,
        `[mabox-ci] Queued ${pipeline} (repo=${repo}, ref=${ref}, cap=${requiredCapability})\n`,
      );
      this.tryDispatchQueuedJobs();
      return json({ job: this.getJob(id) }, 201);
    }

    const jobLogsMatch = /^\/v1\/jobs\/([^/]+)\/logs$/.exec(url.pathname);
    if (request.method === "GET" && jobLogsMatch) {
      const id = decodeURIComponent(jobLogsMatch[1]!);
      const job = this.getJob(id);
      if (!job) return json({ error: "not_found" }, 404);
      const content =
        this.sql
          .exec<{ content: string }>("SELECT content FROM job_logs WHERE job_id = ?", id)
          .toArray()[0]?.content ?? "";
      return json({ id, status: job.status, logs: content });
    }

    const jobCancelMatch = /^\/v1\/jobs\/([^/]+)\/cancel$/.exec(url.pathname);
    if (request.method === "POST" && jobCancelMatch) {
      const id = decodeURIComponent(jobCancelMatch[1]!);
      const job = this.getJob(id);
      if (!job) return json({ error: "not_found" }, 404);
      if (job.status === "queued") {
        this.sql.exec(
          "UPDATE jobs SET status = 'cancelled', finished_at = ?, summary = 'cancelled before start' WHERE id = ?",
          new Date().toISOString(),
          id,
        );
        return json({ ok: true, job: this.getJob(id) });
      }
      if (job.status === "running" && job.workerId) {
        const ws = this.workerSockets.get(job.workerId);
        if (ws) {
          ws.send(JSON.stringify({ type: "cancel", jobId: id }));
        }
        this.appendLog(id, "\n[mabox-ci] Cancellation requested...\n");
        return json({ ok: true, cancelling: true, job });
      }
      return json({ ok: true, job });
    }

    const jobGetMatch = /^\/v1\/jobs\/([^/]+)$/.exec(url.pathname);
    if (request.method === "GET" && jobGetMatch) {
      const id = decodeURIComponent(jobGetMatch[1]!);
      const job = this.getJob(id);
      if (!job) return json({ error: "not_found" }, 404);
      return json({ job });
    }

    return json({ error: "not_found" }, 404);
  }
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const url = new URL(request.url);
    const adminSecret = env.CI_ADMIN_SECRET ?? "";
    const workerToken = env.CI_WORKER_TOKEN ?? "";
    const adminUsername = env.ADMIN_USERNAME ?? "admin";

    if (url.pathname === "/health") {
      return json({ ok: true, service: "mabox-ci", host: env.CONTROL_HOST ?? url.host });
    }

    if (url.pathname === "/admin/login" && request.method === "GET") {
      return html(renderCiLoginHtml());
    }

    if (url.pathname === "/admin/login" && request.method === "POST") {
      const form = await request.formData();
      const username = String(form.get("username") ?? "").trim();
      const password = String(form.get("password") ?? "");
      if (
        adminSecret.length > 0 &&
        timingSafeEqual(username, adminUsername) &&
        timingSafeEqual(password, adminSecret)
      ) {
        const cookieVal = await signAdminCookie(adminSecret, username);
        return new Response(null, {
          status: 302,
          headers: {
            location: "/",
            "set-cookie": `${SESSION_COOKIE_NAME}=${cookieVal}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=604800`,
            ...NO_STORE,
          },
        });
      }
      return html(renderCiLoginHtml("Invalid username or password."), 401);
    }

    if (url.pathname === "/admin/logout" && request.method === "POST") {
      return new Response(null, {
        status: 302,
        headers: {
          location: "/admin/login",
          "set-cookie": `${SESSION_COOKIE_NAME}=; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age=0`,
          ...NO_STORE,
        },
      });
    }

    const isAuthedCookie =
      adminSecret.length > 0 && (await verifyAdminCookie(request, adminSecret));
    const isAuthedBearer = verifyBearer(request, [adminSecret, workerToken]);

    if (url.pathname === "/" && request.method === "GET") {
      if (!isAuthedCookie) {
        return new Response(null, {
          status: 302,
          headers: { location: "/admin/login", ...NO_STORE },
        });
      }
      return html(renderCiDashboardHtml());
    }

    if (url.pathname.startsWith("/v1/")) {
      if (url.pathname === "/v1/worker/connect") {
        if (!verifyBearer(request, [workerToken, adminSecret])) {
          return json({ error: "unauthorized" }, 401);
        }
      } else if (!isAuthedCookie && !isAuthedBearer) {
        return json({ error: "unauthorized" }, 401);
      }

      const id = env.CI_COORDINATOR.idFromName("global");
      const stub = env.CI_COORDINATOR.get(id);
      return stub.fetch(request);
    }

    return json({ error: "not_found" }, 404);
  },
};
