export function renderAdminHtml(tunnelDomain: string, subdomainPrefix: string): string {
  const safeDomain = tunnelDomain.replace(/[<>&"']/g, "");
  const safePrefix = subdomainPrefix.replace(/[<>&"']/g, "");
  return `<!doctype html>
<html lang="zh-CN">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Backchat Relay Admin</title>
  <style>
    :root {
      color-scheme: dark;
      --bg: #0b0d12;
      --card: #131722;
      --border: #252b3b;
      --text: #eef2ff;
      --muted: #8b95ad;
      --accent: #3b82f6;
      --accent-hover: #2563eb;
      --green: #22c55e;
      --amber: #f59e0b;
      --red: #ef4444;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
      background: var(--bg);
      color: var(--text);
      line-height: 1.5;
    }
    .wrap { max-width: 960px; margin: 0 auto; padding: 24px 16px 64px; }
    header { display: flex; align-items: center; justify-content: space-between; gap: 12px; margin-bottom: 24px; }
    h1 { margin: 0; font-size: 20px; font-weight: 600; }
    h2 { margin: 0 0 12px; font-size: 15px; font-weight: 600; }
    .sub { color: var(--muted); font-size: 13px; }
    .card {
      background: var(--card);
      border: 1px solid var(--border);
      border-radius: 12px;
      padding: 18px;
      margin-bottom: 16px;
    }
    .row { display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }
    .grid { display: grid; grid-template-columns: repeat(auto-fit, minmax(180px, 1fr)); gap: 12px; margin-bottom: 16px; }
    .stat { background: #0f131d; border: 1px solid var(--border); border-radius: 10px; padding: 14px; }
    .stat-label { font-size: 12px; color: var(--muted); }
    .stat-value { font-size: 22px; font-weight: 700; margin-top: 4px; }
    label { display: flex; flex-direction: column; gap: 5px; font-size: 12px; color: var(--muted); flex: 1; min-width: 140px; }
    input, select {
      background: #0b0e17;
      border: 1px solid var(--border);
      border-radius: 8px;
      color: var(--text);
      padding: 9px 11px;
      font-size: 14px;
      outline: none;
    }
    input:focus, select:focus { border-color: var(--accent); }
    button {
      background: var(--accent);
      color: #fff;
      border: 0;
      border-radius: 8px;
      padding: 9px 14px;
      font-size: 13px;
      font-weight: 600;
      cursor: pointer;
    }
    button:hover { background: var(--accent-hover); }
    button.secondary { background: #1e2436; color: var(--text); border: 1px solid var(--border); }
    button.secondary:hover { background: #272f46; }
    button.danger { background: rgba(239, 68, 68, 0.16); color: #fca5a5; border: 1px solid rgba(239, 68, 68, 0.35); }
    button.danger:hover { background: rgba(239, 68, 68, 0.28); }
    .badge {
      display: inline-flex;
      align-items: center;
      gap: 6px;
      padding: 3px 9px;
      border-radius: 999px;
      font-size: 12px;
      font-weight: 600;
    }
    .badge.green { background: rgba(34, 197, 94, 0.15); color: #86efac; }
    .badge.amber { background: rgba(245, 158, 11, 0.15); color: #fcd34d; }
    .badge.gray { background: rgba(139, 149, 173, 0.15); color: #cbd5e1; }
    .badge.red { background: rgba(239, 68, 68, 0.15); color: #fca5a5; }
    .dot { width: 7px; height: 7px; border-radius: 50%; display: inline-block; }
    .dot.green { background: var(--green); }
    .dot.gray { background: var(--muted); }
    .code-box {
      margin-top: 12px;
      background: #09140e;
      border: 1px solid rgba(34, 197, 94, 0.4);
      border-radius: 10px;
      padding: 12px 14px;
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 12px;
      flex-wrap: wrap;
    }
    .code-val { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 16px; font-weight: 700; color: #86efac; word-break: break-all; }
    table { width: 100%; border-collapse: collapse; font-size: 13px; }
    th, td { text-align: left; padding: 10px 8px; border-bottom: 1px solid var(--border); vertical-align: middle; }
    th { color: var(--muted); font-weight: 500; font-size: 12px; }
    .mono { font-family: ui-monospace, SFMono-Regular, Menlo, monospace; font-size: 12px; }
    .hidden { display: none !important; }
    .err { color: #fca5a5; font-size: 13px; margin-top: 8px; }
    .login-card { max-width: 380px; margin: 72px auto; }
    a { color: #93c5fd; text-decoration: none; }
    a:hover { text-decoration: underline; }
    @media (max-width: 640px) {
      table { display: block; overflow-x: auto; }
    }
  </style>
</head>
<body>
  <div class="wrap">
    <div id="loginView" class="card login-card">
      <h1 style="margin-bottom:6px">Backchat Relay 管理后台</h1>
      <div class="sub" style="margin-bottom:16px">隧道域：${safePrefix}&lt;slug&gt;.${safeDomain}</div>
      <form id="loginForm" style="display:flex;flex-direction:column;gap:12px">
        <label>
          管理员账号
          <input id="username" type="text" value="admin" autocomplete="username" required />
        </label>
        <label>
          管理密码（RELAY_ADMIN_SECRET）
          <input id="password" type="password" autocomplete="current-password" required />
        </label>
        <button type="submit">登录</button>
        <div id="loginError" class="err hidden"></div>
      </form>
    </div>

    <div id="appView" class="hidden">
      <header>
        <div>
          <h1>Backchat Relay 管理后台</h1>
          <div class="sub">域名模式：<code>https://${safePrefix}&lt;slug&gt;.${safeDomain}</code></div>
        </div>
        <div class="row">
          <button class="secondary" id="refreshBtn" type="button">刷新</button>
          <button class="secondary" id="logoutBtn" type="button">退出</button>
        </div>
      </header>

      <div class="grid">
        <div class="stat">
          <div class="stat-label">当前准入模式</div>
          <div class="stat-value" id="statMode">-</div>
        </div>
        <div class="stat">
          <div class="stat-label">在线机器</div>
          <div class="stat-value" id="statOnline">-</div>
        </div>
        <div class="stat">
          <div class="stat-label">活跃节点 / 上限</div>
          <div class="stat-value" id="statNodes">-</div>
        </div>
        <div class="stat">
          <div class="stat-label">有效内测码</div>
          <div class="stat-value" id="statCodes">-</div>
        </div>
        <div class="stat">
          <div class="stat-label">APNs 推送 / 灵动岛</div>
          <div class="stat-value" id="statPush">-</div>
        </div>
        <div class="stat">
          <div class="stat-label">活跃 OTA 版本</div>
          <div class="stat-value" id="statOta">-</div>
        </div>
      </div>

      <div class="card">
        <h2>准入模式切换（B 极简公测 / C 内测邀请码）</h2>
        <div class="row" style="justify-content:space-between">
          <div class="sub" id="modeDesc">加载中...</div>
          <div class="row">
            <button id="modeBetaBtn" type="button" class="secondary">开启 B 极简公测（免码）</button>
            <button id="modeInviteBtn" type="button" class="secondary">切回 C 仅邀请码</button>
          </div>
        </div>
      </div>

      <div class="card">
        <h2>下发内测邀请码</h2>
        <form id="mintForm" class="row" style="align-items:flex-end">
          <label>
            备注标签
            <input id="mintLabel" type="text" placeholder="如：微信内测群 / 张三的Mac" />
          </label>
          <label>
            可用次数
            <select id="mintMaxUses">
              <option value="1">1 次（单人一次性）</option>
              <option value="5">5 次（小范围）</option>
              <option value="20" selected>20 次（内测批次）</option>
              <option value="100">100 次（社群公测）</option>
            </select>
          </label>
          <label>
            有效期
            <select id="mintTtl">
              <option value="86400">24 小时</option>
              <option value="604800" selected>7 天</option>
              <option value="2592000">30 天</option>
            </select>
          </label>
          <label>
            自定义码（可选）
            <input id="mintCustom" type="text" placeholder="留空自动随机生成" />
          </label>
          <button type="submit">生成内测码</button>
        </form>
        <div id="mintError" class="err hidden"></div>
        <div id="mintResult" class="code-box hidden">
          <div>
            <div class="sub">新生成的内测码（发给用户直接贴进桌面端 Settings → Sharing &amp; access）：</div>
            <div class="code-val" id="mintCodeVal"></div>
          </div>
          <button type="button" id="copyCodeBtn">复制内测码</button>
        </div>
      </div>

      <div class="card">
        <h2>已下发的内测码</h2>
        <table>
          <thead>
            <tr>
              <th>码提示</th>
              <th>备注</th>
              <th>已用 / 上限</th>
              <th>过期时间</th>
              <th>状态</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody id="codesTbody"></tbody>
        </table>
      </div>

      <div class="card">
        <h2>已接入机器</h2>
        <table>
          <thead>
            <tr>
              <th>状态</th>
              <th>备注</th>
              <th>公网地址</th>
              <th>区域 / 边缘</th>
              <th>RTT / 流量 / 推送</th>
              <th>最近上线</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody id="nodesTbody"></tbody>
        </table>
      </div>

      <div class="card">
        <div class="row" style="justify-content:space-between;margin-bottom:10px">
          <h2 style="margin:0">iOS / Android 自建 OTA 热更新</h2>
          <div class="sub mono">Manifest: /api/ota/manifest</div>
        </div>
        <table>
          <thead>
            <tr>
              <th>通道 / 平台</th>
              <th>Runtime</th>
              <th>说明 / Commit</th>
              <th>发布时间</th>
              <th>状态</th>
              <th>操作</th>
            </tr>
          </thead>
          <tbody id="otaTbody"></tbody>
        </table>
      </div>
    </div>
  </div>

  <script>
    const loginView = document.getElementById("loginView");
    const appView = document.getElementById("appView");
    const loginError = document.getElementById("loginError");
    const mintError = document.getElementById("mintError");
    const mintResult = document.getElementById("mintResult");
    const mintCodeVal = document.getElementById("mintCodeVal");

    function esc(v) {
      return String(v ?? "").replace(/[&<>"']/g, (c) => ({ "&":"&amp;","<":"&lt;",">":"&gt;",'"':"&quot;","'":"&#39;" }[c]));
    }
    function fmtTime(iso) {
      if (!iso) return "-";
      try { return new Date(iso).toLocaleString(); } catch { return iso; }
    }
    function fmtBytes(n) {
      const v = Number(n || 0);
      if (v < 1024) return v + " B";
      if (v < 1024 * 1024) return (v / 1024).toFixed(1) + " KB";
      if (v < 1024 * 1024 * 1024) return (v / (1024 * 1024)).toFixed(1) + " MB";
      return (v / (1024 * 1024 * 1024)).toFixed(2) + " GB";
    }

    async function api(path, opts = {}) {
      const res = await fetch(path, { credentials: "same-origin", ...opts });
      if (res.status === 401) {
        loginView.classList.remove("hidden");
        appView.classList.add("hidden");
        throw new Error("unauthorized");
      }
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.message || data.error || ("HTTP " + res.status));
      return data;
    }

    async function loadAll() {
      const [policy, codesData, nodesData, otaData] = await Promise.all([
        api("/api/admin/policy"),
        api("/api/admin/join-codes"),
        api("/api/admin/nodes"),
        api("/api/admin/ota/releases").catch(() => ({ releases: [] })),
      ]);
      loginView.classList.add("hidden");
      appView.classList.remove("hidden");

      const onlineCount = (nodesData.nodes || []).filter((n) => n.online).length;
      const activeCodes = (codesData.codes || []).filter((c) => c.active).length;
      const pushInfo = nodesData.push || { apnsConfigured: false, totalDevices: 0, totalLiveActivities: 0 };
      const otaReleases = otaData.releases || [];
      const activeOtaCount = otaReleases.filter((r) => r.active && !r.rolledBack).length;

      document.getElementById("statMode").innerHTML = policy.openBeta
        ? '<span class="badge green">B 极简公测</span>'
        : '<span class="badge amber">C 仅邀请码</span>';
      document.getElementById("statOnline").textContent = String(onlineCount);
      document.getElementById("statNodes").textContent = policy.activeNodes + " / " + policy.maxActiveNodes;
      document.getElementById("statCodes").textContent = String(activeCodes);
      document.getElementById("statPush").innerHTML = pushInfo.apnsConfigured
        ? '<span class="badge green">' + pushInfo.totalDevices + ' 设备 / ' + pushInfo.totalLiveActivities + ' 灵动岛</span>'
        : '<span class="badge gray">未配 APNs Key</span>';
      document.getElementById("statOta").textContent = String(activeOtaCount);
      document.getElementById("modeDesc").textContent = policy.openBeta
        ? "当前为 B 极简公测：新用户在桌面端点一下「开启远程访问」即可免码直通（单 IP 每小时限 " + policy.openBetaPerIpPerHour + " 次）。"
        : "当前为 C 仅邀请码模式：新用户必须输入下方任意有效内测码才能开通公网隧道。";

      const codesTbody = document.getElementById("codesTbody");
      codesTbody.innerHTML = (codesData.codes || []).map((c) => {
        const badge = c.active
          ? '<span class="badge green">有效</span>'
          : c.revokedAt
            ? '<span class="badge red">已吊销</span>'
            : '<span class="badge gray">已用完/过期</span>';
        const btn = c.active
          ? '<button class="danger" data-revoke-code="' + esc(c.codeHash) + '">吊销</button>'
          : "";
        return "<tr>"
          + '<td class="mono">' + esc(c.codeHint) + "</td>"
          + "<td>" + esc(c.label || "-") + "</td>"
          + "<td>" + c.usedCount + " / " + c.maxUses + "</td>"
          + "<td>" + esc(fmtTime(c.expiresAt)) + "</td>"
          + "<td>" + badge + "</td>"
          + "<td>" + btn + "</td>"
          + "</tr>";
      }).join("") || '<tr><td colspan="6" class="sub">暂无内测码</td></tr>';

      const nodesTbody = document.getElementById("nodesTbody");
      nodesTbody.innerHTML = (nodesData.nodes || []).map((n) => {
        const lanes = Array.isArray(n.lanes) ? n.lanes : [];
        const laneBadge = n.online
          ? (lanes.length >= 2
              ? ' <span class="badge green" title="' + esc(lanes.join(" + ")) + '">双通道</span>'
              : lanes.length === 1
                ? ' <span class="badge gray" title="lanes: ' + esc(lanes[0]) + '">' + esc(lanes[0]) + '</span>'
                : "")
          : "";
        const statusBadge = !n.active
          ? '<span class="badge red">已吊销</span>'
          : n.online
            ? '<span class="badge green"><span class="dot green"></span>在线</span>' + laneBadge
            : '<span class="badge gray"><span class="dot gray"></span>离线</span>';
        const regionText = [n.locationHint || "-", n.colo || ""].filter(Boolean).join(" / ");
        const rttText = typeof n.rttMs === "number" ? (n.rttMs + "ms") : "-";
        const trafficText = fmtBytes((n.bytesIn || 0) + (n.bytesOut || 0));
        const rawBytes = (n.rawBytesIn || 0) + (n.rawBytesOut || 0);
        const savedBytes = n.savedBytes || 0;
        const savedPct = rawBytes > 0 && savedBytes > 0 ? Math.round((savedBytes / rawBytes) * 100) : 0;
        const savingsText = savedPct > 0 ? (" · 省流 " + savedPct + "%") : "";
        const metricsLine = "RTT " + rttText + " · " + trafficText + savingsText
          + (n.activeWebSockets ? (" · " + n.activeWebSockets + " WS") : "")
          + (n.resumableSessions ? (" · " + n.resumableSessions + " 可续传WS") : "")
          + (n.heldWebhooks ? (" · " + n.heldWebhooks + " 暂存Hook") : "")
          + (n.pushDevices ? (" · " + n.pushDevices + " 推送") : "");
        const btn = n.active
          ? '<button class="danger" data-revoke-node="' + esc(n.slug) + '">踢下线并吊销</button>'
          : "";
        return "<tr>"
          + "<td>" + statusBadge + "</td>"
          + "<td>" + esc(n.label || "-") + "</td>"
          + '<td class="mono"><a href="' + esc(n.publicUrl) + '" target="_blank" rel="noreferrer">' + esc(n.publicUrl) + "</a></td>"
          + '<td class="mono">' + esc(regionText) + "</td>"
          + '<td class="mono sub">' + esc(metricsLine) + "</td>"
          + "<td>" + esc(fmtTime(n.lastConnectedAt || n.createdAt)) + "</td>"
          + "<td>" + btn + "</td>"
          + "</tr>";
      }).join("") || '<tr><td colspan="7" class="sub">暂无机器接入</td></tr>';

      const otaTbody = document.getElementById("otaTbody");
      otaTbody.innerHTML = otaReleases.map((r) => {
        const badge = r.active && !r.rolledBack
          ? '<span class="badge green">生效中</span>'
          : r.rolledBack
            ? '<span class="badge amber">已回滚</span>'
            : '<span class="badge gray">已停用</span>';
        const actions = (r.active && !r.rolledBack)
          ? '<button class="danger" data-ota-rollback="' + esc(r.channel + "|" + r.platform + "|" + r.runtimeVersion) + '">回滚上一版</button>'
          : '<button class="secondary" data-ota-promote="' + esc(r.channel + "|" + r.platform + "|" + r.runtimeVersion + "|" + r.id) + '">恢复此版</button>';
        return "<tr>"
          + '<td class="mono">' + esc(r.channel + " / " + r.platform) + "</td>"
          + '<td class="mono">' + esc(r.runtimeVersion) + "</td>"
          + "<td>" + esc(r.message || r.gitSha || r.id.slice(0, 8)) + ' <span class="sub">(' + (r.assetCount || 0) + " 资源)</span></td>"
          + "<td>" + esc(fmtTime(r.createdAt)) + "</td>"
          + "<td>" + badge + "</td>"
          + "<td>" + actions + "</td>"
          + "</tr>";
      }).join("") || '<tr><td colspan="6" class="sub">暂无 OTA 发布记录（可用 scripts/publish-mobile-ota.ts 发布）</td></tr>';
    }

    document.getElementById("loginForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      loginError.classList.add("hidden");
      try {
        const res = await fetch("/api/admin/login", {
          method: "POST",
          credentials: "same-origin",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            username: document.getElementById("username").value.trim(),
            password: document.getElementById("password").value.trim(),
          }),
        });
        const data = await res.json().catch(() => ({}));
        if (!res.ok) throw new Error(data.message || data.error || "登录失败");
        document.getElementById("password").value = "";
        await loadAll();
      } catch (err) {
        loginError.textContent = err.message;
        loginError.classList.remove("hidden");
      }
    });

    document.getElementById("logoutBtn").addEventListener("click", async () => {
      await fetch("/api/admin/logout", { method: "POST", credentials: "same-origin" });
      loginView.classList.remove("hidden");
      appView.classList.add("hidden");
    });

    document.getElementById("refreshBtn").addEventListener("click", () => { void loadAll(); });

    document.getElementById("modeBetaBtn").addEventListener("click", async () => {
      await api("/api/admin/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: true }),
      });
      await loadAll();
    });

    document.getElementById("modeInviteBtn").addEventListener("click", async () => {
      await api("/api/admin/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: false }),
      });
      await loadAll();
    });

    document.getElementById("mintForm").addEventListener("submit", async (e) => {
      e.preventDefault();
      mintError.classList.add("hidden");
      try {
        const data = await api("/api/admin/join-codes", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            label: document.getElementById("mintLabel").value.trim() || undefined,
            maxUses: Number(document.getElementById("mintMaxUses").value),
            ttlSeconds: Number(document.getElementById("mintTtl").value),
            customCode: document.getElementById("mintCustom").value.trim() || undefined,
          }),
        });
        mintCodeVal.textContent = data.joinCode;
        mintResult.classList.remove("hidden");
        document.getElementById("mintCustom").value = "";
        await loadAll();
      } catch (err) {
        mintError.textContent = err.message;
        mintError.classList.remove("hidden");
      }
    });

    document.getElementById("copyCodeBtn").addEventListener("click", async () => {
      const val = mintCodeVal.textContent || "";
      await navigator.clipboard.writeText(val);
      const btn = document.getElementById("copyCodeBtn");
      btn.textContent = "已复制";
      setTimeout(() => { btn.textContent = "复制内测码"; }, 1500);
    });

    document.addEventListener("click", async (e) => {
      const target = e.target;
      if (!(target instanceof HTMLElement)) return;
      const codeHash = target.getAttribute("data-revoke-code");
      if (codeHash) {
        await api("/api/admin/join-codes/" + encodeURIComponent(codeHash), { method: "DELETE" });
        await loadAll();
        return;
      }
      const slug = target.getAttribute("data-revoke-node");
      if (slug) {
        await api("/api/admin/nodes/" + encodeURIComponent(slug), { method: "DELETE" });
        await loadAll();
        return;
      }
      const rollbackSpec = target.getAttribute("data-ota-rollback");
      if (rollbackSpec) {
        const [channel, platform, runtimeVersion] = rollbackSpec.split("|");
        await api("/api/admin/ota/rollback", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ channel, platform, runtimeVersion }),
        });
        await loadAll();
        return;
      }
      const promoteSpec = target.getAttribute("data-ota-promote");
      if (promoteSpec) {
        const [channel, platform, runtimeVersion, targetReleaseId] = promoteSpec.split("|");
        await api("/api/admin/ota/rollback", {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ channel, platform, runtimeVersion, targetReleaseId }),
        });
        await loadAll();
      }
    });

    loadAll().catch(() => {});
  </script>
</body>
</html>`;
}
