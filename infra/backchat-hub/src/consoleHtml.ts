export function renderHubConsoleHtml(hubName: string): string {
  const safeTitle = hubName.replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover" />
  <title>${safeTitle}</title>
  <style>
    :root {
      color-scheme: dark light;
      --bg: #0c0d10;
      --card: #14161b;
      --border: #242832;
      --text: #eceef2;
      --muted: #8c93a3;
      --accent: #3b82f6;
      --ok: #22c55e;
      --warn: #f59e0b;
      --err: #ef4444;
    }
    @media (prefers-color-scheme: light) {
      :root {
        --bg: #f6f7f9;
        --card: #ffffff;
        --border: #e2e5ec;
        --text: #111318;
        --muted: #636b7b;
      }
    }
    * { box-sizing: border-box; }
    body {
      margin: 0; font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
      background: var(--bg); color: var(--text); min-height: 100vh; display: flex; flex-direction: column;
    }
    header {
      position: sticky; top: 0; z-index: 10; background: var(--card); border-bottom: 1px solid var(--border);
      padding: 12px 16px; display: flex; align-items: center; justify-content: space-between; gap: 12px;
    }
    header h1 { font-size: 15px; margin: 0; font-weight: 600; display: flex; align-items: center; gap: 8px; }
    .dot { width: 8px; height: 8px; border-radius: 50%; background: var(--ok); display: inline-block; }
    .dot.off { background: var(--warn); }
    .tabs { display: flex; gap: 6px; padding: 8px 12px; border-bottom: 1px solid var(--border); background: var(--card); }
    .tab {
      border: 1px solid var(--border); background: transparent; color: var(--muted);
      padding: 6px 12px; border-radius: 8px; font-size: 13px; cursor: pointer; font-weight: 500;
    }
    .tab.active { background: var(--accent); border-color: var(--accent); color: #fff; }
    main { flex: 1; max-width: 880px; width: 100%; margin: 0 auto; padding: 14px; display: flex; flex-direction: column; gap: 12px; }
    .card { background: var(--card); border: 1px solid var(--border); border-radius: 12px; padding: 12px; }
    .row { display: flex; align-items: center; justify-content: space-between; gap: 8px; flex-wrap: wrap; }
    .badge {
      font-size: 11px; padding: 2px 7px; border-radius: 999px; border: 1px solid var(--border);
      color: var(--muted); font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    }
    .badge.ok { border-color: rgba(34,197,94,.4); color: var(--ok); }
    .badge.warn { border-color: rgba(245,158,11,.4); color: var(--warn); }
    .muted { color: var(--muted); font-size: 12px; }
    input, textarea, select {
      background: var(--bg); color: var(--text); border: 1px solid var(--border);
      border-radius: 8px; padding: 8px 10px; font-size: 14px; font-family: inherit;
    }
    button {
      background: var(--accent); color: #fff; border: none; border-radius: 8px;
      padding: 8px 12px; font-size: 13px; font-weight: 500; cursor: pointer;
    }
    button.ghost { background: transparent; color: var(--text); border: 1px solid var(--border); }
    button.danger { background: var(--err); }
    button:disabled { opacity: 0.5; cursor: not-allowed; }
    .chat-list { display: flex; flex-direction: column; gap: 10px; min-height: 260px; max-height: 58vh; overflow-y: auto; }
    .msg { padding: 10px 12px; border-radius: 10px; font-size: 14px; line-height: 1.5; white-space: pre-wrap; word-break: break-word; }
    .msg.user { background: rgba(59,130,246,.16); align-self: flex-end; max-width: 85%; }
    .msg.assistant { background: var(--bg); border: 1px solid var(--border); align-self: flex-start; max-width: 95%; }
    .tools { display: flex; flex-wrap: wrap; gap: 4px; margin-bottom: 6px; }
    .composer { display: flex; gap: 8px; }
    .composer input { flex: 1; }
    .hidden { display: none !important; }
    pre { margin: 0; white-space: pre-wrap; word-break: break-word; font-size: 12px; font-family: ui-monospace, SFMono-Regular, Menlo, monospace; }
  </style>
</head>
<body>
  <header>
    <h1><span id="connDot" class="dot off"></span>${safeTitle}</h1>
    <div class="row">
      <span id="nodeCount" class="badge">0 nodes</span>
      <button id="tokenBtn" class="ghost" type="button">Auth Token</button>
    </div>
  </header>

  <nav class="tabs">
    <button class="tab active" data-tab="superagent" type="button">SuperAgent</button>
    <button class="tab" data-tab="nodes" type="button">Nodes &amp; Threads</button>
    <button class="tab" data-tab="approvals" type="button">Approvals <span id="approvalBadge"></span></button>
  </nav>

  <main>
    <section id="authCard" class="card hidden">
      <div class="row" style="margin-bottom:8px;">
        <strong>Control Hub Access Token</strong>
        <span class="muted">Stored locally in this browser only</span>
      </div>
      <div class="composer">
        <input id="tokenInput" type="password" placeholder="Enter Hub admin token (if configured)" />
        <button id="saveTokenBtn" type="button">Save &amp; Connect</button>
      </div>
    </section>

    <section id="tab-superagent" class="card" style="display:flex;flex-direction:column;gap:12px;">
      <div class="row">
        <div>
          <strong>SuperAgent Control Plane</strong>
          <div class="muted">Clean text-only multi-node orchestration · zero terminal/file/proxy exposure</div>
        </div>
        <button id="quickStatusBtn" class="ghost" type="button">Status overview</button>
      </div>
      <div id="chatList" class="chat-list"></div>
      <form id="chatForm" class="composer">
        <input id="chatInput" placeholder="Ask SuperAgent (e.g. 'status', 'send <node> <thread> ...')…" autocomplete="off" />
        <button id="chatSendBtn" type="submit">Send</button>
      </form>
    </section>

    <section id="tab-nodes" class="hidden" style="display:flex;flex-direction:column;gap:12px;">
      <div class="card" style="display:flex;flex-direction:column;gap:10px;">
        <div class="row">
          <div>
            <strong>Pair a Backchat Node</strong>
            <div class="muted">Single-use 96-bit pairing code (120s TTL, max 5 attempts). Issues a revocable per-node token; never shares Admin Token.</div>
          </div>
          <div class="row">
            <button id="createPairBtn" type="button">Generate Pairing Code</button>
            <button id="cancelPairBtn" class="ghost hidden" type="button">Cancel</button>
          </div>
        </div>
        <div id="pairCodeBox" class="hidden" style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;padding:10px 12px;border-radius:10px;border:1px solid var(--border);background:var(--bg);">
          <div>
            <div class="muted">Paste into Backchat → Settings → Sharing &amp; access → Control Hub:</div>
            <div id="pairCodeValue" style="font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:15px;font-weight:700;letter-spacing:0.03em;margin-top:4px;word-break:break-all;"></div>
            <div id="pairCodeMeta" class="muted" style="margin-top:2px;"></div>
          </div>
          <button id="copyPairBtn" class="ghost" type="button">Copy Code</button>
        </div>
      </div>
      <div id="nodesList" style="display:flex;flex-direction:column;gap:10px;"></div>
      <div id="pairedNodesCard" class="card" style="display:flex;flex-direction:column;gap:8px;">
        <div class="row">
          <strong>Paired Nodes</strong>
          <span class="muted">Per-node credentials (30d TTL, revocable anytime)</span>
        </div>
        <div id="pairedNodesList" style="display:flex;flex-direction:column;gap:6px;"></div>
      </div>
      <div id="threadDrawer" class="card hidden" style="display:flex;flex-direction:column;gap:10px;">
        <div class="row">
          <strong id="threadDrawerTitle">Thread</strong>
          <div class="row">
            <button id="threadStopBtn" class="danger" type="button">Stop</button>
            <button id="threadCloseBtn" class="ghost" type="button">Close</button>
          </div>
        </div>
        <div id="threadMessages" class="chat-list" style="max-height:42vh;"></div>
        <form id="threadSendForm" class="composer">
          <input id="threadSendInput" placeholder="Send plain-text message to thread…" autocomplete="off" />
          <button type="submit">Send</button>
        </form>
      </div>
    </section>

    <section id="tab-approvals" class="hidden" style="display:flex;flex-direction:column;gap:10px;">
      <div id="approvalsList" style="display:flex;flex-direction:column;gap:10px;"></div>
    </section>
  </main>

  <script>
    const state = {
      token: localStorage.getItem("backchat_hub_token") || "",
      nodes: [],
      pairedNodes: [],
      pairingCodes: [],
      lastGeneratedCode: null,
      approvals: [],
      history: [],
      activeThread: null,
      ws: null,
    };

    const $ = (id) => document.getElementById(id);
    const headers = () => {
      const h = { "content-type": "application/json" };
      if (state.token) h["authorization"] = "Bearer " + state.token;
      return h;
    };

    async function api(path, options = {}) {
      const res = await fetch(path, { ...options, headers: { ...headers(), ...(options.headers || {}) } });
      if (res.status === 401) {
        $("authCard").classList.remove("hidden");
        throw new Error("Unauthorized — set Hub token above");
      }
      const data = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(data.error || ("HTTP " + res.status));
      return data;
    }

    function renderChat() {
      const el = $("chatList");
      el.innerHTML = "";
      if (!state.history.length) {
        el.innerHTML = '<div class="muted">No SuperAgent messages yet. Click "Status overview" or ask anything below.</div>';
        return;
      }
      for (const item of state.history) {
        const div = document.createElement("div");
        div.className = "msg " + item.role;
        if (item.toolCalls && item.toolCalls.length) {
          const tWrap = document.createElement("div");
          tWrap.className = "tools";
          for (const tc of item.toolCalls) {
            const b = document.createElement("span");
            b.className = "badge";
            b.textContent = tc.name + ": " + tc.summary;
            tWrap.appendChild(b);
          }
          div.appendChild(tWrap);
        }
        const p = document.createElement("div");
        p.textContent = item.text;
        div.appendChild(p);
        el.appendChild(div);
      }
      el.scrollTop = el.scrollHeight;
    }

    function renderNodes() {
      $("nodeCount").textContent = state.nodes.length + " node" + (state.nodes.length === 1 ? "" : "s");
      const wrap = $("nodesList");
      wrap.innerHTML = "";
      if (!state.nodes.length) {
        wrap.innerHTML = '<div class="card muted">No Backchat nodes connected yet. Enable Control Hub in Backchat Settings → Sharing &amp; access.</div>';
        return;
      }
      for (const node of state.nodes) {
        const card = document.createElement("div");
        card.className = "card";
        card.innerHTML = '<div class="row"><div><strong></strong> <span class="muted"></span></div><div class="row"></div></div><div class="node-threads muted" style="margin-top:10px;">Loading threads…</div>';
        card.querySelector("strong").textContent = node.label;
        card.querySelector(".muted").textContent = "(" + node.nodeId + ")";
        const badges = card.querySelectorAll(".row")[1];
        for (const [text, cls] of [
          [node.egressLevel, "ok"],
          [node.accessMode, node.accessMode === "read-only" ? "warn" : ""],
          ...(node.maboxAvailable ? [["Mabox VM", "ok"]] : []),
        ]) {
          const b = document.createElement("span");
          b.className = "badge " + cls;
          b.textContent = text;
          badges.appendChild(b);
        }
        const kickBtn = document.createElement("button");
        kickBtn.className = "ghost";
        kickBtn.textContent = "Disconnect";
        kickBtn.onclick = async () => {
          await api("/api/nodes/" + encodeURIComponent(node.nodeId) + "/kick", { method: "POST", body: JSON.stringify({ reason: "Disconnected from Console" }) });
          await refreshSnapshot();
        };
        badges.appendChild(kickBtn);
        wrap.appendChild(card);

        const threadsBox = card.querySelector(".node-threads");
        api("/api/nodes/" + encodeURIComponent(node.nodeId) + "/rpc", {
          method: "POST",
          body: JSON.stringify({ method: "threads.list", params: { limit: 10 } }),
        }).then((res) => {
          const threads = (res.result && res.result.threads) || [];
          threadsBox.innerHTML = "";
          if (!threads.length) {
            threadsBox.textContent = "No active threads.";
            return;
          }
          for (const t of threads) {
            const row = document.createElement("div");
            row.className = "row";
            row.style.padding = "6px 0";
            row.style.borderTop = "1px solid var(--border)";
            const left = document.createElement("div");
            left.innerHTML = "<strong></strong> <span class='badge'></span>";
            left.querySelector("strong").textContent = t.title || t.id;
            left.querySelector(".badge").textContent = t.status;
            const openBtn = document.createElement("button");
            openBtn.className = "ghost";
            openBtn.textContent = "Open";
            openBtn.onclick = () => openThread(node.nodeId, t.id, t.title || t.id);
            row.append(left, openBtn);
            threadsBox.appendChild(row);
          }
        }).catch((err) => { threadsBox.textContent = "Error: " + err.message; });
      }
    }

    async function openThread(nodeId, threadId, title) {
      state.activeThread = { nodeId, threadId, title };
      $("threadDrawer").classList.remove("hidden");
      $("threadDrawerTitle").textContent = title + " (" + nodeId + ")";
      $("threadMessages").innerHTML = '<div class="muted">Loading sanitized transcript…</div>';
      try {
        const res = await api("/api/nodes/" + encodeURIComponent(nodeId) + "/rpc", {
          method: "POST",
          body: JSON.stringify({ method: "threads.read", params: { threadId, limit: 20 } }),
        });
        const msgs = (res.result && res.result.messages) || [];
        const box = $("threadMessages");
        box.innerHTML = "";
        for (const m of msgs) {
          const d = document.createElement("div");
          d.className = "msg " + (m.role === "user" ? "user" : "assistant");
          d.textContent = "[" + m.role + "] " + m.text;
          box.appendChild(d);
        }
        box.scrollTop = box.scrollHeight;
      } catch (err) {
        $("threadMessages").textContent = "Error: " + err.message;
      }
    }

    function renderApprovals() {
      $("approvalBadge").textContent = state.approvals.length ? "(" + state.approvals.length + ")" : "";
      const wrap = $("approvalsList");
      wrap.innerHTML = "";
      if (!state.approvals.length) {
        wrap.innerHTML = '<div class="card muted">No pending approvals across connected nodes.</div>';
        return;
      }
      for (const item of state.approvals) {
        const card = document.createElement("div");
        card.className = "card";
        card.style.display = "flex";
        card.style.flexDirection = "column";
        card.style.gap = "8px";
        const head = document.createElement("div");
        head.className = "row";
        head.innerHTML = "<strong></strong><span class='badge warn'></span>";
        head.querySelector("strong").textContent = item.threadTitle;
        head.querySelector(".badge").textContent = item.nodeLabel;
        const body = document.createElement("div");
        body.textContent = item.summary;
        const form = document.createElement("div");
        form.className = "composer";
        const input = document.createElement("input");
        input.placeholder = "Type reply or click an option…";
        const btn = document.createElement("button");
        btn.textContent = "Reply";
        const sendAnswer = async (answer) => {
          btn.disabled = true;
          try {
            await api("/api/nodes/" + encodeURIComponent(item.nodeId) + "/rpc", {
              method: "POST",
              body: JSON.stringify({
                method: "pendingRequests.respond",
                params: { threadId: item.threadId, requestId: item.requestId, answer },
              }),
            });
            await refreshSnapshot();
          } catch (err) {
            alert(err.message);
            btn.disabled = false;
          }
        };
        btn.onclick = () => sendAnswer(input.value.trim() || "Approved");
        form.append(input, btn);
        card.append(head, body);
        if (item.options && item.options.length) {
          const opts = document.createElement("div");
          opts.className = "row";
          for (const opt of item.options) {
            const ob = document.createElement("button");
            ob.className = "ghost";
            ob.textContent = opt;
            ob.onclick = () => sendAnswer(opt);
            opts.appendChild(ob);
          }
          card.appendChild(opts);
        }
        card.appendChild(form);
        wrap.appendChild(card);
      }
    }

    function renderPairedNodes() {
      const wrap = $("pairedNodesList");
      if (!wrap) return;
      wrap.innerHTML = "";
      if (!state.pairedNodes.length) {
        wrap.innerHTML = '<div class="muted">No paired nodes yet. Click "Generate Pairing Code" above to pair a Backchat instance.</div>';
        return;
      }
      for (const pn of state.pairedNodes) {
        const row = document.createElement("div");
        row.className = "row";
        row.style.padding = "6px 0";
        row.style.borderTop = "1px solid var(--border)";
        const left = document.createElement("div");
        left.innerHTML = "<strong></strong> <span class='muted'></span> <span class='badge'></span>";
        left.querySelector("strong").textContent = pn.label;
        left.querySelector(".muted").textContent = "(" + pn.nodeId + " · " + pn.platform + ")";
        const badge = left.querySelector(".badge");
        badge.className = "badge " + (pn.online ? "ok" : "");
        badge.textContent = pn.online ? "online" : "offline";
        const revokeBtn = document.createElement("button");
        revokeBtn.className = "danger";
        revokeBtn.textContent = "Revoke";
        revokeBtn.onclick = async () => {
          await api("/api/nodes/" + encodeURIComponent(pn.nodeId) + "/revoke", {
            method: "POST",
            body: JSON.stringify({ reason: "Revoked from Console" }),
          }).catch((e) => alert(e.message));
          await refreshSnapshot();
        };
        row.append(left, revokeBtn);
        wrap.appendChild(row);
      }
      $("cancelPairBtn").classList.toggle("hidden", !state.pairingCodes.length && !state.lastGeneratedCode);
    }

    async function refreshSnapshot() {
      const data = await api("/api/status");
      state.nodes = data.nodes || [];
      state.pairedNodes = data.pairedNodes || [];
      state.pairingCodes = data.pairingCodes || [];
      state.approvals = data.approvals || [];
      state.history = data.history || [];
      $("connDot").classList.remove("off");
      renderChat();
      renderNodes();
      renderPairedNodes();
      renderApprovals();
    }

    function connectConsoleWs() {
      if (state.ws) try { state.ws.close(); } catch {}
      const proto = location.protocol === "https:" ? "wss:" : "ws:";
      const qs = state.token ? "?token=" + encodeURIComponent(state.token) : "";
      const ws = new WebSocket(proto + "//" + location.host + "/v1/console" + qs);
      state.ws = ws;
      ws.onopen = () => $("connDot").classList.remove("off");
      ws.onclose = () => {
        $("connDot").classList.add("off");
        setTimeout(connectConsoleWs, 3000);
      };
      ws.onmessage = (ev) => {
        try {
          const msg = JSON.parse(ev.data);
          if (msg.type === "snapshot") {
            state.nodes = msg.nodes || [];
            state.pairedNodes = msg.pairedNodes || [];
            state.pairingCodes = msg.pairingCodes || [];
            state.approvals = msg.approvals || [];
            state.history = msg.history || [];
            renderChat(); renderNodes(); renderPairedNodes(); renderApprovals();
          } else if (msg.type === "nodes.updated") {
            state.nodes = msg.nodes || [];
            if (msg.pairedNodes) state.pairedNodes = msg.pairedNodes;
            renderNodes();
            renderPairedNodes();
          } else if (msg.type === "pairing.updated") {
            state.pairingCodes = msg.pairingCodes || [];
            state.pairedNodes = msg.pairedNodes || [];
            if (!state.pairingCodes.length) {
              state.lastGeneratedCode = null;
              $("pairCodeBox").classList.add("hidden");
            }
            renderPairedNodes();
          } else if (msg.type === "approvals.updated") {
            state.approvals = msg.approvals || [];
            renderApprovals();
          } else if (msg.type === "superagent.message") {
            state.history.push(msg.entry);
            renderChat();
          }
        } catch {}
      };
    }

    async function sendSuperAgent(text) {
      if (!text.trim()) return;
      $("chatSendBtn").disabled = true;
      try {
        await api("/api/superagent/chat", { method: "POST", body: JSON.stringify({ prompt: text.trim() }) });
        await refreshSnapshot();
      } catch (err) {
        alert(err.message);
      } finally {
        $("chatSendBtn").disabled = false;
      }
    }

    $("chatForm").onsubmit = (e) => {
      e.preventDefault();
      const val = $("chatInput").value;
      $("chatInput").value = "";
      void sendSuperAgent(val);
    };
    $("createPairBtn").onclick = async () => {
      try {
        const res = await api("/api/pair/create", { method: "POST", body: JSON.stringify({ ttlSeconds: 120 }) });
        state.lastGeneratedCode = res;
        $("pairCodeValue").textContent = res.code;
        const secs = Math.max(1, Math.round((res.expiresAtMs - Date.now()) / 1000));
        $("pairCodeMeta").textContent = "Hub URL: " + location.origin + " · Single-use · Expires in ~" + secs + "s";
        $("pairCodeBox").classList.remove("hidden");
        $("cancelPairBtn").classList.remove("hidden");
        await refreshSnapshot();
      } catch (err) {
        alert(err.message);
      }
    };
    $("cancelPairBtn").onclick = async () => {
      await api("/api/pair/cancel", { method: "POST", body: JSON.stringify({}) }).catch((e) => alert(e.message));
      state.lastGeneratedCode = null;
      $("pairCodeBox").classList.add("hidden");
      $("cancelPairBtn").classList.add("hidden");
      await refreshSnapshot();
    };
    $("copyPairBtn").onclick = async () => {
      if (!state.lastGeneratedCode) return;
      try {
        await navigator.clipboard.writeText(state.lastGeneratedCode.code);
        $("copyPairBtn").textContent = "Copied!";
        setTimeout(() => { $("copyPairBtn").textContent = "Copy Code"; }, 1500);
      } catch {}
    };
    $("quickStatusBtn").onclick = () => void sendSuperAgent("status");
    $("tokenBtn").onclick = () => $("authCard").classList.toggle("hidden");
    $("saveTokenBtn").onclick = async () => {
      state.token = $("tokenInput").value.trim();
      localStorage.setItem("backchat_hub_token", state.token);
      $("authCard").classList.add("hidden");
      await refreshSnapshot().catch((e) => alert(e.message));
      connectConsoleWs();
    };
    $("threadCloseBtn").onclick = () => {
      state.activeThread = null;
      $("threadDrawer").classList.add("hidden");
    };
    $("threadStopBtn").onclick = async () => {
      if (!state.activeThread) return;
      await api("/api/nodes/" + encodeURIComponent(state.activeThread.nodeId) + "/rpc", {
        method: "POST",
        body: JSON.stringify({ method: "threads.interrupt", params: { threadId: state.activeThread.threadId } }),
      }).catch((e) => alert(e.message));
    };
    $("threadSendForm").onsubmit = async (e) => {
      e.preventDefault();
      if (!state.activeThread) return;
      const msg = $("threadSendInput").value.trim();
      if (!msg) return;
      $("threadSendInput").value = "";
      try {
        await api("/api/nodes/" + encodeURIComponent(state.activeThread.nodeId) + "/rpc", {
          method: "POST",
          body: JSON.stringify({ method: "threads.send", params: { threadId: state.activeThread.threadId, message: msg } }),
        });
        await openThread(state.activeThread.nodeId, state.activeThread.threadId, state.activeThread.title);
      } catch (err) {
        alert(err.message);
      }
    };

    for (const tabBtn of document.querySelectorAll(".tab")) {
      tabBtn.onclick = () => {
        for (const b of document.querySelectorAll(".tab")) b.classList.remove("active");
        tabBtn.classList.add("active");
        const target = tabBtn.dataset.tab;
        for (const sec of ["superagent", "nodes", "approvals"]) {
          $("tab-" + sec).classList.toggle("hidden", sec !== target);
        }
      };
    }

    $("tokenInput").value = state.token;
    refreshSnapshot().then(connectConsoleWs).catch(() => $("authCard").classList.remove("hidden"));
  </script>
</body>
</html>`;
}
