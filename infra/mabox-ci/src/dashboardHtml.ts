export function renderCiLoginHtml(errorMessage?: string): string {
  const errBlock = errorMessage ? `<div class="err">${escapeHtml(errorMessage)}</div>` : "";
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Mabox CI — Sign in</title>
<style>
  :root { color-scheme: dark; }
  body { margin:0; font-family:-apple-system,BlinkMacSystemFont,"Inter",sans-serif; background:#09090b; color:#fafafa; display:grid; place-items:center; min-height:100vh; }
  .card { width:min(380px,92vw); background:#111114; border:1px solid #27272a; border-radius:16px; padding:28px; box-sizing:border-box; }
  h1 { margin:0 0 6px; font-size:20px; font-weight:600; }
  p { margin:0 0 20px; font-size:13px; color:#a1a1aa; }
  label { display:block; font-size:12px; color:#d4d4d8; margin-bottom:6px; }
  input { width:100%; box-sizing:border-box; padding:10px 12px; border-radius:10px; border:1px solid #27272a; background:#09090b; color:#fafafa; font-size:14px; margin-bottom:14px; }
  button { width:100%; padding:10px 14px; border-radius:10px; border:0; background:#2563eb; color:#fff; font-weight:600; font-size:14px; cursor:pointer; }
  button:hover { background:#1d4ed8; }
  .err { background:#450a0a; border:1px solid #7f1d1d; color:#fecaca; padding:10px 12px; border-radius:10px; font-size:13px; margin-bottom:14px; }
</style>
</head>
<body>
  <form class="card" method="POST" action="/admin/login">
    <h1>Mabox CI</h1>
    <p>Self-hosted Apple Silicon &amp; Mabox build coordinator</p>
    ${errBlock}
    <label for="u">Username</label>
    <input id="u" name="username" value="admin" autocomplete="username" required />
    <label for="p">Password</label>
    <input id="p" name="password" type="password" autocomplete="current-password" required autofocus />
    <button type="submit">Sign in</button>
  </form>
</body>
</html>`;
}

export function renderCiDashboardHtml(): string {
  return `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Mabox CI — Dashboard</title>
<style>
  :root { color-scheme: dark; }
  * { box-sizing:border-box; }
  body { margin:0; font-family:-apple-system,BlinkMacSystemFont,"Inter",sans-serif; background:#09090b; color:#fafafa; }
  header { display:flex; align-items:center; justify-content:space-between; padding:16px 24px; border-bottom:1px solid #27272a; background:#0c0c0f; }
  .brand { font-size:16px; font-weight:600; display:flex; align-items:center; gap:10px; }
  .dot { width:8px; height:8px; border-radius:50%; background:#22c55e; display:inline-block; }
  main { max-width:1180px; margin:0 auto; padding:24px; display:grid; gap:20px; }
  .grid { display:grid; grid-template-columns:repeat(auto-fit,minmax(260px,1fr)); gap:14px; }
  .card { background:#111114; border:1px solid #27272a; border-radius:14px; padding:18px; }
  .card h2 { margin:0 0 12px; font-size:14px; font-weight:600; color:#e4e4e7; display:flex; align-items:center; justify-content:space-between; }
  .muted { color:#a1a1aa; font-size:12px; }
  .mono { font-family:ui-monospace,SFMono-Regular,Menlo,monospace; }
  .row { display:flex; gap:10px; flex-wrap:wrap; align-items:center; }
  input, select { background:#09090b; border:1px solid #27272a; color:#fafafa; padding:8px 10px; border-radius:8px; font-size:13px; }
  button { background:#18181b; border:1px solid #3f3f46; color:#fafafa; padding:8px 12px; border-radius:8px; font-size:13px; font-weight:500; cursor:pointer; }
  button.primary { background:#2563eb; border-color:#2563eb; }
  button.primary:hover { background:#1d4ed8; }
  button.danger { background:#450a0a; border-color:#7f1d1d; color:#fecaca; }
  button:disabled { opacity:0.5; cursor:not-allowed; }
  .badge { display:inline-block; padding:2px 8px; border-radius:999px; font-size:11px; font-weight:600; }
  .b-green { background:#052e16; color:#86efac; }
  .b-blue { background:#172554; color:#93c5fd; }
  .b-amber { background:#451a03; color:#fcd34d; }
  .b-red { background:#450a0a; color:#fca5a5; }
  .b-gray { background:#27272a; color:#d4d4d8; }
  table { width:100%; border-collapse:collapse; font-size:13px; }
  th, td { text-align:left; padding:10px 8px; border-bottom:1px solid #1f1f24; }
  th { color:#a1a1aa; font-weight:500; font-size:12px; }
  tr.clickable { cursor:pointer; }
  tr.clickable:hover { background:#18181c; }
  pre { margin:0; background:#050507; border:1px solid #27272a; border-radius:10px; padding:14px; font-size:12px; line-height:1.45; max-height:420px; overflow:auto; white-space:pre-wrap; word-break:break-word; }
</style>
</head>
<body>
<header>
  <div class="brand"><span class="dot"></span> Mabox CI <span class="muted mono">ci.openma.ai</span></div>
  <form method="POST" action="/admin/logout"><button type="submit">Sign out</button></form>
</header>
<main>
  <section class="card">
    <h2>Quick Trigger <span class="muted">Dispatches immediately to online warm workers</span></h2>
    <div class="row">
      <input id="refInput" value="feat/backchat-v2" placeholder="git ref (branch/sha)" style="width:190px" />
      <button class="primary" onclick="triggerJob('backchat-macos-dmg')">Build macOS DMG</button>
      <button class="primary" onclick="triggerJob('backchat-ios-testflight')">Build iOS TestFlight</button>
      <button onclick="triggerJob('backchat-check')">Run Backchat Checks</button>
      <button onclick="triggerJob('mabox-rust-check')">Run Mabox Rust Tests</button>
    </div>
  </section>

  <section class="card">
    <h2>Workers <span id="workerCount" class="muted">0 online</span></h2>
    <div id="workers" class="grid"></div>
  </section>

  <section class="card">
    <h2>Recent Jobs <button onclick="refreshAll()" style="padding:4px 10px;font-size:12px">Refresh</button></h2>
    <table>
      <thead><tr><th>ID</th><th>Pipeline</th><th>Ref</th><th>Status</th><th>Worker</th><th>Duration</th><th>Actions</th></tr></thead>
      <tbody id="jobsBody"></tbody>
    </table>
  </section>

  <section class="card" id="logCard" style="display:none">
    <h2>Logs <span id="logTitle" class="mono muted"></span></h2>
    <pre id="logPre" class="mono"></pre>
  </section>
</main>
<script>
let selectedJobId = null;

function badge(status) {
  const cls = status === 'succeeded' ? 'b-green' : status === 'running' ? 'b-blue' : status === 'queued' ? 'b-amber' : status === 'failed' ? 'b-red' : 'b-gray';
  return '<span class="badge ' + cls + '">' + status + '</span>';
}

function fmtDur(ms) {
  if (!ms || ms < 0) return '-';
  const s = Math.round(ms / 1000);
  return s < 60 ? s + 's' : Math.floor(s / 60) + 'm ' + (s % 60) + 's';
}

async function triggerJob(pipeline) {
  const ref = document.getElementById('refInput').value.trim() || 'feat/backchat-v2';
  const res = await fetch('/v1/jobs', {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ pipeline, ref })
  });
  const data = await res.json();
  if (data.job) {
    selectedJobId = data.job.id;
  }
  await refreshAll();
}

async function cancelJob(id, ev) {
  ev.stopPropagation();
  await fetch('/v1/jobs/' + encodeURIComponent(id) + '/cancel', { method: 'POST' });
  await refreshAll();
}

async function selectJob(id) {
  selectedJobId = id;
  await refreshLogs();
}

async function refreshLogs() {
  if (!selectedJobId) return;
  const card = document.getElementById('logCard');
  card.style.display = 'block';
  document.getElementById('logTitle').textContent = selectedJobId;
  const res = await fetch('/v1/jobs/' + encodeURIComponent(selectedJobId) + '/logs');
  if (!res.ok) return;
  const data = await res.json();
  const pre = document.getElementById('logPre');
  pre.textContent = data.logs || '(waiting for output...)';
  pre.scrollTop = pre.scrollHeight;
}

async function refreshAll() {
  const [wRes, jRes] = await Promise.all([fetch('/v1/workers'), fetch('/v1/jobs')]);
  if (wRes.status === 401 || jRes.status === 401) {
    location.href = '/admin/login';
    return;
  }
  const wData = await wRes.json();
  const jData = await jRes.json();
  const workers = wData.workers || [];
  const online = workers.filter(w => w.online).length;
  document.getElementById('workerCount').textContent = online + ' online / ' + workers.length + ' total';
  document.getElementById('workers').innerHTML = workers.length === 0
    ? '<div class="muted">No workers connected yet. Run mabox-ci worker on your Mac or Linux box.</div>'
    : workers.map(w =>
      '<div class="card" style="padding:14px">' +
        '<div class="row" style="justify-content:space-between"><strong>' + w.hostname + '</strong>' +
          '<span class="badge ' + (w.online ? 'b-green' : 'b-gray') + '">' + (w.online ? (w.busyJobId ? 'busy' : 'online') : 'offline') + '</span></div>' +
        '<div class="muted mono" style="margin-top:6px">' + w.os + '/' + w.arch + ' · ' + w.cpuCores + ' cores · ' + w.diskFreeGb + ' GB free</div>' +
        '<div class="muted mono" style="margin-top:4px">' + (w.ciHome || '') + '</div>' +
        '<div class="row" style="margin-top:8px">' + (w.capabilities || []).map(c => '<span class="badge b-gray">' + c + '</span>').join('') + '</div>' +
      '</div>'
    ).join('');

  const jobs = jData.jobs || [];
  document.getElementById('jobsBody').innerHTML = jobs.length === 0
    ? '<tr><td colspan="7" class="muted">No jobs yet.</td></tr>'
    : jobs.map(j => {
        const dur = j.finishedAt && j.startedAt ? (Date.parse(j.finishedAt) - Date.parse(j.startedAt)) : j.startedAt ? (Date.now() - Date.parse(j.startedAt)) : 0;
        const canCancel = j.status === 'queued' || j.status === 'running';
        return '<tr class="clickable" onclick="selectJob(\\'' + j.id + '\\')">' +
          '<td class="mono">' + j.id + '</td>' +
          '<td class="mono">' + j.pipeline + '</td>' +
          '<td class="mono">' + j.ref + '</td>' +
          '<td>' + badge(j.status) + '</td>' +
          '<td class="mono muted">' + (j.workerId || '-') + '</td>' +
          '<td class="mono muted">' + fmtDur(dur) + '</td>' +
          '<td>' + (canCancel ? '<button class="danger" onclick="cancelJob(\\'' + j.id + '\\', event)">Cancel</button>' : (j.artifactUrl ? '<a href="' + j.artifactUrl + '" target="_blank" style="color:#60a5fa">Artifact</a>' : '<span class="muted">' + (j.summary || '') + '</span>')) + '</td>' +
        '</tr>';
      }).join('');

  if (selectedJobId) await refreshLogs();
}

refreshAll();
setInterval(refreshAll, 3000);
</script>
</body>
</html>`;
}

function escapeHtml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;");
}
