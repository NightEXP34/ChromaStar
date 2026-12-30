'use strict';
// Unified MonoStar (default) + ChromaStar v5 client for chromastar-svc.
// Live mode talks to the real HTTP JSON API on /api/* with the X-ChromaStar header.
// ?demo=1 keeps the original local simulator for offline demos.

const $ = (s) => document.querySelector(s);
const DEMO_MODE = new URLSearchParams(location.search).get('demo') === '1';

const hx = (r, o = 0) => Array.from({ length: 6 }, (_, i) => { const a = (i * 60 - 90 + o) * Math.PI / 180; return (r * Math.cos(a)).toFixed(1) + ' ' + (r * Math.sin(a)).toFixed(1); }).join('L');
const st = (R, n) => Array.from({ length: 10 }, (_, i) => { const a = (i * 36 - 90) * Math.PI / 180, r = i % 2 ? n : R; return (r * Math.cos(a)).toFixed(1) + ' ' + (r * Math.sin(a)).toFixed(1); }).join('L');

/* ---------- config ---------- */
const VIEWS = ['Home', 'Performance', 'Cooling', 'Keyboard', 'Power & Display', 'Graphics', 'Snapshots & Log'];
const PROFILES = [
  { id: 'silent', n: 'Silent', hot: 90, w: '15/30 W', c: '#6fb6ff' },
  { id: 'powersave', n: 'Powersave', hot: 85, w: '15/30 W', c: '#5fe0b4' },
  { id: 'balanced', n: 'Balanced', hot: 87, w: '45/115 W', c: '#b39bff' },
  { id: 'performance', n: 'Performance', hot: 98, w: '90/115 W + GPU 100 W', c: '#ff8a5c' }];
const FANS = ['auto', 'max', 'silent', 'maxq', 'custom'];
const EFFECTS = ['breath', 'cycle', 'wave', 'dance', 'tempo', 'flash', 'random'];
const TURBO = ['Disabled', 'Enabled', 'Aggressive', 'Efficient enabled', 'Efficient enabled aggressive'];
const SIMS = { unknown: 'Profile unknown', gated: 'Board belum verified', offline: 'Service mati', oem: 'Konflik OEM', handoff: 'Thermal handoff', lowbat: 'Baterai 7%', fail: 'Write error' };

/* ---------- state ---------- */
const sim = {};
const S = {
  v: 0,
  skin: (window.localStorage && localStorage.getItem('chromastar-skin')) || 'monostar',
  theme: (window.localStorage && localStorage.getItem('chromastar-theme')) || 'dark',
  profile: 'balanced', fan: 'auto', offset: 0, turbo: 1, epp: 50,
  cpu: 62, gpu: 51, cd: 42, gd: 34, cr: 2900, gr: 2400, hist: [],
  curve: { cpu: [[30, 25], [50, 30], [65, 45], [80, 70], [92, 100]], gpu: [[30, 25], [55, 30], [70, 50], [82, 75], [90, 100]] },
  ct: 'cpu', hys: 3, poll: 2, curveOn: false, curveName: '',
  rgb: '#3b82f6', bright: 80, effect: 'breath', sleep: 180, fnlock: false, winoff: false, swap: false,
  chg: true, start: 60, stop: 80, hz: 144, dpi: 125, mux: 'mshybrid', pending: null,
  bat: 74, antidust: false,
  custom: [{ name: 'Kuliah', ec_profile: 'powersave', turbo_mode: 0, epp: 80, fan_mode: 'auto' }],
  snaps: ['Default', 'Gaming malam'],
  savedCurves: [],
  log: [], seq: 0,
};
for (let i = 0; i < 60; i++) S.hist.push([58 + Math.sin(i / 6) * 6, 49 + Math.sin(i / 9) * 4]);

/* ---------- one door to the service: every write goes through here ---------- */
function api(method, path, body, apply) {
  if (DEMO_MODE) {
    const code = sim.offline ? 'unreachable' : sim.gated ? 403 : sim.fail ? 500 : 200;
    S.log.unshift({ seq: ++S.seq, a: method + ' ' + path, s: code === 200 ? 'OK' : code, d: body ? JSON.stringify(body) : '' });
    if (code !== 200) { toast(sim.offline ? 'Service tidak bisa dihubungi' : `HTTP ${code}: ${sim.gated ? 'board is read-only gated' : 'EC write failed'}`, true, () => api(method, path, body, apply)); render(); return false; }
    apply && apply(); toast('Applied: ' + path); render(); return true;
  }
  return apiFetch(method, path, body).then((res) => {
    S.log.unshift({ seq: ++S.seq, a: method + ' ' + path, s: 'OK', d: body ? JSON.stringify(body) : '' });
    apply && apply(res);
    toast('Applied: ' + path);
    render();
    return true;
  }).catch((err) => {
    S.log.unshift({ seq: ++S.seq, a: method + ' ' + path, s: 'ERR', d: (body ? JSON.stringify(body) : '') + ' -> ' + err.message });
    toast(err.message, true, () => api(method, path, body, apply));
    render();
    return false;
  });
}

let tt;
function toast(m, bad, retry) {
  const t = $('#toast'); t.hidden = false; t.className = bad ? 'bad' : ''; t.textContent = m;
  if (retry) { const b = document.createElement('button'); b.textContent = 'Retry'; b.onclick = retry; t.append(b); }
  clearTimeout(tt); tt = setTimeout(() => t.hidden = true, bad ? 7000 : 2200);
}
const locked = () => sim.gated || sim.offline;
const dis = () => locked() ? 'disabled title="' + (sim.offline ? 'Service offline' : 'Board read-only: belum terverifikasi') + '"' : '';
const profile = () => sim.unknown ? null : PROFILES.find((p) => p.id === S.profile);

/* ---------- live API helpers ---------- */
async function apiFetch(method, path, body) {
  const headers = { 'X-ChromaStar': '1', ...(body !== undefined ? { 'Content-Type': 'application/json' } : {}) };
  let res;
  try {
    res = await fetch(path, { method, headers, body: body !== undefined ? JSON.stringify(body) : undefined });
  } catch (err) {
    sim.offline = true;
    throw new Error('Service chromastar-svc mati atau tidak bisa dihubungi (' + method + ' ' + path + ')');
  }
  let data = null;
  try { data = await res.json(); } catch (_) { data = null; }
  if (!res.ok) {
    const e = new Error((data && data.error) || ('HTTP ' + res.status + ' on ' + method + ' ' + path));
    e.status = res.status;
    throw e;
  }
  return data;
}

// Lowercase the PascalCase Rust enum strings the service returns.
function norm(s) {
  if (typeof s !== 'string') return s;
  const map = { Balanced: 'balanced', PowerSaving: 'powersave', Silent: 'silent', Performance: 'performance', Auto: 'auto', Max: 'max', MaxQ: 'maxq', Custom: 'custom', DgpuOnly: 'dgpu', MsHybrid: 'mshybrid' };
  return map[s] || s.toLowerCase();
}

function toRustEcProfile(id) {
  return { silent: 'Silent', powersave: 'PowerSaving', balanced: 'Balanced', performance: 'Performance' }[id] || 'Balanced';
}

async function hydrateAll() {
  const results = await Promise.allSettled([
    apiFetch('GET', '/api/settings'),
    apiFetch('GET', '/api/board'),
    apiFetch('GET', '/api/status'),
    apiFetch('GET', '/api/telemetry'),
    apiFetch('GET', '/api/state'),
    apiFetch('GET', '/api/gpu'),
    apiFetch('GET', '/api/mux/status'),
    apiFetch('GET', '/api/snapshots'),
    apiFetch('GET', '/api/profiles/custom'),
    apiFetch('GET', '/api/fancurves'),
    apiFetch('GET', '/api/log'),
  ]);
  const [settings, board, status, telemetry, state, gpu, mux, snaps, custom, curves, log] = results.map(r => r.status === 'fulfilled' ? r.value : null);
  const statusFailed = results[2].status === 'rejected';
  const telemetryFailed = results[3].status === 'rejected';
  sim.offline = statusFailed || telemetryFailed;
  if (settings) {
    if (settings.skin === 'monostar' || settings.skin === 'chromastar') { S.skin = settings.skin; localStorage.setItem('chromastar-skin', S.skin); }
    if (settings.theme === 'dark' || settings.theme === 'light') { S.theme = settings.theme; localStorage.setItem('chromastar-theme', S.theme); }
  }
  if (board) S.board = board;
  if (status) {
    if (status.power_profile) { S.profile = norm(status.power_profile); delete sim.unknown; }
    if (status.fan_mode) S.fan = norm(status.fan_mode);
    sim.gated = status.gate !== 'Verified';
    sim.unknown = !status.power_profile;
    sim.handoff = !!status.thermal_handoff;
    if (typeof status.offset === 'number') S.offset = status.offset > 127 ? status.offset - 256 : status.offset;
  }
  if (telemetry) applyTelemetry(telemetry);
  if (state) {
    if (typeof state.battery_percent === 'number') S.bat = state.battery_percent;
    if (state.charger) { S.chg = !!state.charger.enabled; if (state.charger.start != null) S.start = state.charger.start; if (state.charger.stop != null) S.stop = state.charger.stop; }
  }
  if (gpu) applyGpu(gpu);
  if (mux) {
    if (typeof mux.battery_percent === 'number') S.bat = mux.battery_percent;
    sim.lowbat = typeof mux.battery_percent === 'number' && mux.battery_percent < 10;
    if (mux.mode) S.mux = norm(mux.mode);
    if (mux.pending) S.pending = norm(mux.pending);
  }
  if (Array.isArray(snaps)) S.snaps = snaps;
  if (Array.isArray(custom)) S.custom = custom;
  if (Array.isArray(curves)) S.savedCurves = curves;
  if (Array.isArray(log)) S.log = log.map((l, i) => ({ seq: l.seq != null ? l.seq : log.length - i, a: l.action || l.request || '', s: l.ok === false ? 'ERR' : 'OK', d: l.detail || '' }));
  render();
}

function applyTelemetry(t) {
  if (t.cpu) { S.cpu = Math.round(t.cpu.temp_c); S.cd = t.cpu.duty_percent; S.cr = t.cpu.rpm; }
  if (t.gpu1) { S.gpu = Math.round(t.gpu1.temp_c); S.gd = t.gpu1.duty_percent; S.gr = t.gpu1.rpm; }
  S.hist.push([S.cpu, S.gpu]);
  if (S.hist.length > 60) S.hist.shift();
}

function applyGpu(g) {
  if (!g) return;
  if (typeof g.temp_c === 'number') S.gpu = Math.round(g.temp_c);
  if (typeof g.utilization === 'number') S.gpuUtil = g.utilization;
  if (typeof g.power_w === 'number') S.gpuPower = g.power_w;
  S.d3cold = !!g.d3cold;
}

function pollLive() {
  if (DEMO_MODE || document.hidden || sim.offline) return;
  Promise.allSettled([apiFetch('GET', '/api/status'), apiFetch('GET', '/api/telemetry'), apiFetch('GET', '/api/gpu')])
    .then(results => {
      const [status, telemetry, gpu] = results.map(r => r.status === 'fulfilled' ? r.value : null);
      sim.offline = results[0].status === 'rejected' || results[1].status === 'rejected';
      if (status) {
        if (status.power_profile) { S.profile = norm(status.power_profile); delete sim.unknown; }
        if (status.fan_mode) S.fan = norm(status.fan_mode);
        sim.gated = status.gate !== 'Verified';
        sim.handoff = !!status.thermal_handoff;
      }
      if (telemetry) applyTelemetry(telemetry);
      if (gpu) applyGpu(gpu);
      render();
    });
}

/* ---------- drawing ---------- */
const ICONS = { silent: 'M4 9h4l5-4v14l-5-4H4zM17 9l4 6M21 9l-4 6', powersave: 'M5 19C5 9 11 5 20 5c0 9-4 15-13 12M5 19l8-8', balanced: 'M12 4v16M6 20h12M5 7h14M5 7l-3 7h6zM19 7l-3 7h6z', performance: 'M13 2L4 14h7l-1 8 9-12h-7z' };
const MC = { silent: '#a795ff', powersave: '#45d6a4', balanced: '#55b4ff', performance: '#ff8257' };
const pol = (r, a) => [(130 + r * Math.cos(a * Math.PI / 180)).toFixed(1), (122 + r * Math.sin(a * Math.PI / 180)).toFixed(1)];
const BLADE = 'M0 0C-2-6 1-11 6-10 8-6 6-2 0 0Z';
function gauge(name, part, temp, duty, rpm, col) {
  const off = sim.offline, f = off ? 0 : Math.max(0, Math.min(1, (temp - 30) / 70)), c = temp >= 90 ? 'var(--bad)' : temp >= 75 ? 'var(--warn)' : col;
  let ticks = ''; for (let i = 0; i <= 54; i++) { const a = 135 + i * 5, on = !off && i / 54 <= f; ticks += `<line x1="${pol(104, a)[0]}" y1="${pol(104, a)[1]}" x2="${pol(on ? 118 : 111, a)[0]}" y2="${pol(on ? 118 : 111, a)[1]}" stroke="${on ? c : 'var(--line)'}" stroke-width="3.5"/>` }
  const arc = (v) => `M${pol(92, 135)}A92 92 0 ${v * 270 > 180 ? 1 : 0} 1 ${pol(92, 135 + Math.max(v, .01) * 270)}`;
  const dur = off || !rpm ? 0 : 2400 / rpm, fan = `<g transform="translate(130 172)"><g class="${dur ? 'spin' : ''}" style="animation-duration:${dur}s;animation-delay:-${dur ? (performance.now() / 1000 % dur).toFixed(2) : 0}s">${[0, 72, 144, 216, 288].map((a) => `<path d="${BLADE}" transform="rotate(${a})" fill="${col}"/>`).join('')}<circle r="2.5" fill="var(--text)"/></g></g>`;
  return `<svg class="gauge" viewBox="0 0 260 226" role="img" aria-label="${name} ${temp} derajat, fan ${duty} persen">${ticks}
 <path d="${arc(1)}" fill="none" stroke="var(--s2)" stroke-width="8"/><path d="${arc(off ? 0 : duty / 100)}" fill="none" stroke="${col}" stroke-width="8"/>
 <text x="130" y="76" style="font-size:16px;font-weight:700">${name}</text><text x="130" y="90" class="m">${part}</text>
 <text x="130" y="137" style="font-size:52px;font-weight:700">${off ? '--' : temp + '\u00b0'}</text><text x="130" y="154" class="m">${off ? 'no data' : rpm + ' RPM'}
 <text x="130" y="214" style="font-size:13px">Fan ${off ? '--' : duty + '%'}</text></svg>`;
}
function history() {
  const line = c => sim.offline ? '' : S.hist.map((h, i) => (i ? 'L' : 'M') + (40 + i * (690 / 59)) + ' ' + (100 - (h[c] - 30) * 1.3)).join('');
  return `<div class="card c8"><div class="row between"><h2>Temperature history</h2><span class="small"><span style="color:var(--acc)">\u2501</span> CPU &nbsp; <span style="color:var(--gpu)">\u2501</span> GPU</span></div>
 <svg viewBox="0 0 740 110" style="width:100%">${[40, 60, 80, 100].map(t => `<line x1="40" x2="730" y1="${100 - (t - 30) * 1.3}" y2="${100 - (t - 30) * 1.3}" stroke="var(--line)"/><text x="30" y="${104 - (t - 30) * 1.3}" font-size="11" text-anchor="end" fill="var(--mute)">${t}\u00b0</text>`).join('')}
 <path d="${line(0)}" fill="none" stroke="var(--acc)" stroke-width="2"/><path d="${line(1)}" fill="none" stroke="var(--gpu)" stroke-width="2"/></svg></div>`;
}
const battery = () => { const b = sim.lowbat ? 7 : S.bat; return `<div class="card c4"><div class="row between"><h2>Battery</h2><button data-do="view:4">Settings</button></div>
 <div class="big">${b}<span style="font-size:22px">%</span></div><div class="meter">${Array.from({ length: 20 }, (_, i) => `<i class="${i < b / 5 ? 'on' : ''} ${b < 10 ? 'hot' : ''}"></i>`).join('')}</div>
 <div class="kv"><span>Charge limit</span><b>${S.chg ? S.start + ' \u2013 ' + S.stop + '%' : 'Off'}</b></div><div class="kv"><span>GPU MUX switch</span><b>${b < 10 ? 'Terkunci (min 10%)' : 'Tersedia'}</b></div></div>` };
const quick = (cmd, label, val, on, off) => `<button data-do="${cmd}" aria-pressed="${!!on}" ${off === undefined ? dis() : off ? 'disabled' : ''}><span>${label}</span><b>${val}</b></button>`;
const gate = () => `<div class="gate">${PROFILES.map((p, i) => `<button data-do="profile:${p.id}" style="--m:${MC[p.id]}" aria-pressed="${profile() === p}" ${dis()}><svg viewBox="0 0 24 24"><path d="${ICONS[p.id]}"/></svg><b>${p.n}</b><span class="small mute">${p.w.replace(' + GPU 100 W', ' +100')}, ${p.hot} \u00b0C</span><i style="width:${25 * (i + 1)}%"></i></button>`).join('')}</div>${sim.unknown ? '<div class="small" style="color:var(--warn)">Profile aktif belum diketahui. Pilih satu untuk menerapkan.</div>' : ''}`;
const fanSeg = () => `<div class="seg">${FANS.map(f => `<button data-do="fan:${f}" aria-pressed="${S.fan === f}" ${dis()}>${{ auto: 'Auto', max: 'Max', silent: 'Silent', maxq: 'MaxQ', custom: 'Custom' }[f]}</button>`).join('')}</div>`;
const tgl = (k, t, sub, off) => `<div class="tgl"><span>${t}${sub ? `<br><span class="small mute">${sub}</span>` : ''}</span><button data-do="tgl:${k}" role="switch" aria-checked="${!!S[k]}" aria-pressed="${!!S[k]}" ${off ? 'disabled' : dis()}>${off ? 'N/A' : S[k] ? 'On' : 'Off'}</button></div>`;
const range = (k, t, min, max, unit, step = 1) => `<label>${t} <b data-out="${k}">${S[k]}${unit}</b><input type="range" data-k="${k}" data-unit="${unit}" min="${min}" max="${max}" step="${step}" value="${S[k]}" ${dis()}></label>`;

const FANTXT = { auto: ['Auto', 'Diatur firmware'], max: ['Max', 'Kipas penuh'], silent: ['Silent', 'Sepelan mungkin'], maxq: ['MaxQ', 'Profil tenang NVIDIA'], custom: ['Custom curve', 'Ikuti grafik'] };
const KEYS = ['Esc F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 PrtSc ^Home End PgUp PgDn',
  '` 1 2 3 4 5 6 7 8 9 0 - = Backspace:2 ^Num / * \u2212',
  'Tab:1.5 Q W E R T Y U I O P [ ] \\:1.5 ^7 8 9 +',
  'Caps:1.8 A S D F G H J K L ; \' Enter:2.2 ^4 5 6 Del',
  'Shift:2.3 Z X C V B N M , . / Shift:1.7 \u2191 ^1 2 3 Ins',
  'Ctrl:1.3 Fn Win Alt Space:5.2 AltGr Ctrl \u2190 \u2193 \u2192 ^0:2.1 . Enter'];
const keyboard = () => `<div class="kbd" style="--kc:${S.rgb};--ko:${S.bright ? 30 + S.bright * .7 : 0}%" aria-hidden="true">${KEYS.map(r => `<div>${r.split(' ').map(k => { let g = k[0] === '^'; if (g) k = k.slice(1); const m = k.match(/^(.+):([\d.]+)$/); return `<span class="${g ? 'g' : ''}" style="--w:${m ? m[2] : 1}">${m ? m[1] : k}</span>` }).join('')}</div>`).join('')}</div>`;

function stat(name, part, temp, duty, rpm, extra) {
  const off = sim.offline, gpu = name === 'GPU', c = temp >= 90 ? 'var(--bad)' : gpu ? 'var(--gpu)' : 'var(--acc)', h = S.hist.map(x => x[gpu ? 1 : 0]);
  const v = x => off ? '--' : x, pts = h.map((t, i) => (i * 200 / 59).toFixed(1) + ' ' + (48 - (Math.max(30, Math.min(100, t)) - 30) * .66).toFixed(1)).join('L');
  const load = gpu ? 37 : Math.max(5, Math.min(99, Math.round((temp - 35) * 1.4)));
  const cell = (k, val, u) => `<div><span>${k}</span><b>${v(val)}<small>${off ? '' : u}</small></b></div>`;
  const bar = (k, pc, txt) => `<div class="lbar"><span>${k}</span><i><em style="width:${off ? 0 : pc}%"></em></i><b>${v(txt)}</b></div>`;
  const extraViz = gpu ? `<div class="sub">Memory & power</div>${bar('VRAM', 39, '3.1 / 8 GB')}${bar('Power', 42, '42 / 100 W')}${bar('Load', 37, '37%')}`
    : `<div class="sub">Core load (6P + 4E)</div><div class="cores">${Array.from({ length: 10 }, (_, i) => `<i class="${i > 5 ? 'e' : ''}"><em style="height:${off ? 0 : Math.max(6, Math.min(100, Math.round(load + Math.sin(i * 2.3 + temp) * 24)))}%"></em></i>`).join('')}</div>`;
  return `<div class="card c3 tele" style="--c:${c}"><div class="row between"><h2><span class="mk"></span> ${name}</h2><span class="small mute">${part}</span></div>
 <div class="row between"><div class="big">${v(temp + '\u00b0')}</div><div class="rng small mute">min ${v(Math.round(Math.min(...h)) + '\u00b0')}<br>maks ${v(Math.round(Math.max(...h)) + '\u00b0')}</div></div>
 <svg viewBox="0 0 200 50" preserveAspectRatio="none" style="width:100%;height:50px" aria-hidden="true">${[2, 25, 48].map(y => `<line x1="0" x2="200" y1="${y}" y2="${y}" stroke="var(--line)" stroke-width=".6"/>`).join('')}${off ? '' : `<path d="M${pts}L200 50L0 50Z" fill="${c}" opacity=".1"/><path d="M${pts}" fill="none" stroke="${c}" stroke-width="1.5" vector-effect="non-scaling-stroke"/>`}</svg>
 <div class="cells">${cell('Clock', gpu ? 2115 : (2.4 + load * .023).toFixed(1), gpu ? ' MHz' : ' GHz')}${cell('Load', load, '%')}${cell('Fan', rpm, ' RPM')}${cell('Duty', duty, '%')}</div>
 ${extraViz}${extra}</div>`;
}
function starCore() {
  const pos = { performance: ['t', 0], balanced: ['r', 90], powersave: ['b', 180], silent: ['l', 270] }, cur = profile();
  const [pl1, pl2] = cur ? cur.w.split(' ')[0].split('/') : ['--', '--'];
  const corner = (area, k, v, u) => `<div class="spec" style="grid-area:${area}"><span>${k}</span><b>${v}<small>${u}</small></b></div>`;
  return `<div class="card c6 hub"><div class="core">${corner('a', 'PL1', pl1, ' W')}${corner('c', 'PL2', pl2, ' W')}${corner('d', 'Batas suhu', cur ? cur.hot : '--', ' \u00b0C')}${corner('e', 'Kipas', S.fan.toUpperCase(), '')}${PROFILES.map(p => `<button data-do="profile:${p.id}" style="grid-area:${pos[p.id][0]};--m:${MC[p.id]}" aria-pressed="${cur === p}" ${dis()}><b>${p.n}</b><span>${p.w.replace(' + GPU 100 W', ' +100 W')}</span></button>`).join('')}
 <svg viewBox="-150 -150 300 300" aria-hidden="true" style="--m:${cur ? MC[cur.id] : 'var(--mute)'}">
 <path d="M${hx(132)}Z" fill="none" stroke="var(--line)"/>
 <path d="M${hx(116)}ZM${hx(102)}Z" fill="url(#spec)" fill-rule="evenodd"/>
 <path d="M${hx(94)}Z" fill="color-mix(in srgb,var(--m) 12%,var(--s1))"/>
 <path d="M${st(86, 39)}Z" fill="var(--m)"/>
 <path d="M${hx(36)}Z" fill="var(--win)"/>
 <text text-anchor="middle" y="6" font-size="24" font-weight="700" fill="var(--text)">${sim.offline ? '--' : Math.max(S.cpu, S.gpu) + '\u00b0'}</text><text text-anchor="middle" y="20" font-size="9" fill="var(--mute)">terpanas</text></svg></div></div>`;
}

/* ---------- shared page helpers ---------- */
function esc(s) { return String(s).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", "\"": "&quot;" }[c])); }
function curveSvg() {
  const x = (t) => 44 + (t - 30) * (800 / 70), y = (d) => 300 - d * 2.8;
  const live = S.ct === 'cpu' ? [S.cpu, S.cd] : [S.gpu, S.gd], other = S.ct === 'cpu' ? 'gpu' : 'cpu';
  const path = (p) => p.map((q, i) => (i ? 'L' : 'M') + x(q[0]) + ' ' + y(q[1])).join(''), p = S.curve[S.ct];
  return `<svg id="curve" viewBox="0 0 870 326" style="width:100%;touch-action:none">
 <rect x="${x(95)}" y="${y(100)}" width="${x(100) - x(95)}" height="${y(0) - y(100)}" fill="var(--bad)" opacity=".12"/>
 ${[0, 25, 50, 75, 100].map((d) => `<line x1="44" x2="844" y1="${y(d)}" y2="${y(d)}" stroke="var(--line)"/><text x="36" y="${y(d) + 4}" font-size="11" text-anchor="end" fill="var(--mute)">${d}%</text>`).join('')}
 ${[30, 40, 50, 60, 70, 80, 90, 100].map((t) => `<line x1="${x(t)}" x2="${x(t)}" y1="${y(100)}" y2="${y(0)}" stroke="var(--line)"/><text x="${x(t)}" y="318" font-size="11" text-anchor="middle" fill="var(--mute)">${t}\u00b0C</text>`).join('')}
 <line x1="${x(95)}" x2="${x(95)}" y1="${y(100)}" y2="${y(0)}" stroke="var(--bad)"/><text x="${x(95) - 6}" y="${y(0) - 8}" font-size="11" text-anchor="end" fill="var(--bad)">EC AUTO di atas 95 \u00b0C</text>
 <path d="${path(S.curve[other])}" fill="none" stroke="var(--mute)" stroke-width="1.5" stroke-dasharray="5 4"/>
 <path d="${path(p)} L${x(p[p.length - 1][0])} ${y(0)} L${x(p[0][0])} ${y(0)}Z" fill="var(--acc)" opacity=".08"/><path d="${path(p)}" fill="none" stroke="var(--acc)" stroke-width="2"/>
 ${sim.offline ? '' : `<line x1="${x(live[0])}" x2="${x(live[0])}" y1="${y(100)}" y2="${y(0)}" stroke="var(--text)" stroke-dasharray="2 3"/><text x="${x(live[0]) + 6}" y="${y(100) + 12}" font-size="11" fill="var(--text)">${live[0]}\u00b0C, ${live[1]}%</text>`}
 ${p.map((q, i) => `<rect data-pt="${i}" x="${x(q[0]) - 6}" y="${y(q[1]) - 6}" width="12" height="12" fill="var(--s1)" stroke="var(--acc)" stroke-width="2" style="cursor:grab"/>`).join('')}</svg>`;
}

/* ---------- Home pages ---------- */
function homeMono() {
  const cur = profile(), lv = cur ? PROFILES.indexOf(cur) + 1 : 0, off = sim.offline, v = (x) => off ? '--' : x;
  const rings = [28, 58, 88, 118].map((r, i) => `<path d="M${st(r, r * .44)}Z" fill="none" stroke="var(--text)" stroke-opacity="${i < lv ? 1 - i * .18 : .1}" stroke-width="${i === lv - 1 ? 1.6 : .8}"/>`).join('');
  const col = (n, val, sub) => `<div><span>${n}</span><b>${val}</b><small>${sub}</small></div>`;
  return `<div class="mono"><svg viewBox="-125 -125 250 230" aria-hidden="true">${rings}</svg>
 <div class="modes4">${PROFILES.map((p) => `<button data-do="profile:${p.id}" aria-pressed="${cur === p}" ${dis()}>${p.n}</button>`).join('')}</div>
 <div class="trio">${col('CPU', v(S.cpu + '\u00b0'), v(S.cd + '% \u00b7 ' + S.cr + ' RPM'))}${col('GPU', v(S.gpu + '\u00b0'), v(S.gd + '% \u00b7 ' + S.gr + ' RPM'))}${col('Baterai', (sim.lowbat ? 7 : S.bat) + '%', S.chg ? 'batas ' + S.stop + '%' : 'tanpa batas')}</div>
 <div class="seg">${FANS.map((f) => `<button data-do="fan:${f}" aria-pressed="${S.fan === f}" ${dis()}>${FANTXT[f][0]}</button>`).join('')}</div></div>`;
}
function homeChroma() {
  return `<div class="grid">${stat('CPU', 'i7-13620H', S.cpu, S.cd, S.cr, `<div class="kv"><span>Turbo / EPP</span><b>${S.turbo ? 'On' : 'Off'} / ${S.epp}</b></div>`)}${starCore()}${stat('GPU', 'RTX 4060', S.gpu, S.gd, S.gr, '')}</div>
 <div class="card"><div class="row between"><h2>Quick controls</h2><button data-do="view:2">Edit fan curve</button></div>${fanSeg()}
 <div class="quick" style="grid-template-columns:repeat(auto-fit,minmax(130px,1fr))">${quick('turbo', 'CPU Turbo', S.turbo ? 'On' : 'Off', S.turbo)}${quick('view:5', 'GPU MUX', S.mux === 'dgpu' ? 'dGPU' : 'Hybrid', 0, false)}${quick('hz:' + (S.hz === 144 ? 60 : 144), 'Refresh rate', S.hz + ' Hz', S.hz === 144, false)}${quick('view:3', 'Keyboard light', S.bright + '%', S.bright, false)}${quick('tgl:fnlock', 'Fn Lock', S.fnlock ? 'On' : 'Off', S.fnlock)}${quick('tgl:winoff', 'Win key', S.winoff ? 'Disabled' : 'Enabled', !S.winoff)}</div></div>
 <div class="grid">${history()}${battery()}</div>`;
}

/* ---------- the 7 pages ---------- */
const PAGES = [
  () => S.skin === 'monostar' ? homeMono() : homeChroma(),

  () => `<div class="card"><h2>EC power profile</h2>${gate()}</div>
 <div class="grid"><div class="card c5"><h2>CPU boost</h2><label>Turbo mode<br><select data-k="turbo" ${dis()}>${TURBO.map((t, i) => `<option value="${i}" ${i === S.turbo ? 'selected' : ''}>${t}</option>`).join('')}</select></label>${range('epp', 'EPP (0 performa, 100 hemat)', 0, 100, '')}</div>
 <div class="card c7"><h2>Custom profiles</h2><table>${S.custom.map((c, i) => `<tr><td><b>${esc(c.name)}</b></td><td class="mute">${c.ec_profile}, turbo ${c.turbo_mode}, EPP ${c.epp}, fan ${c.fan_mode}</td><td><button data-do="capply:${i}" ${dis()}>Apply</button> <button data-do="cdel:${i}" ${dis()}>Delete</button></td></tr>`).join('') || '<tr><td class="mute">Belum ada. Simpan setelan sekarang di bawah.</td></tr>'}</table>
 <div class="row"><input type="text" id="cname" placeholder="Nama profile" aria-label="Nama profile"><button class="pri" data-do="csave" ${locked() || sim.unknown ? 'disabled' : ''}>Save current settings</button></div></div></div>`,

  () => `<div class="grid"><div class="card c3"><h2>Fan mode</h2><div class="list">${FANS.map((f) => `<button data-do="fan:${f}" aria-pressed="${S.fan === f}" ${dis()}><b>${FANTXT[f][0]}</b></button>`).join('')}</div>
 ${range('offset', 'Offset', -20, 20, '%')}</div>
 <div class="card c9"><div class="row between"><h2>Fan curve</h2><div class="row"><span class="seg">${['cpu', 'gpu'].map((k) => `<button data-do="ct:${k}" aria-pressed="${S.ct === k}">${k.toUpperCase()}</button>`).join('')}</span><select aria-label="Saved curves">${S.savedCurves.length ? S.savedCurves.map((c) => `<option>${esc(typeof c === 'string' ? c : c.name)}</option>`).join('') : '<option>Silent night</option><option>Render</option>'}</select></div></div>${curveSvg()}
 <table class="pts"><tr><th>Titik</th>${S.curve[S.ct].map((q, i) => `<th>${i + 1}</th>`).join('')}</tr>${['Suhu \u00b0C', 'Duty %'].map((n, j) => `<tr><th class="mute">${n}</th>${S.curve[S.ct].map((q, i) => `<td><input type="number" value="${q[j]}" data-cv="${i}:${j}" aria-label="${n} titik ${i + 1}"></td>`).join('')}</tr>`).join('')}</table>
 <div class="row between"><div class="row small"><label>Hysteresis <input type="number" min="1" max="10" value="${S.hys}" data-k="hys"> \u00b0C</label><label>Poll <input type="number" min="1" max="10" value="${S.poll}" data-k="poll"> s</label></div>
 <div class="row"><button data-do="clear" ${dis()}>Clear</button><button class="pri" data-do="apply" ${dis()}>Apply curve</button></div></div></div></div>`,

  () => `<div class="card"><div class="row between"><h2>Keyboard backlight</h2></div>${keyboard()}</div>
 <div class="grid"><div class="card c4"><h2>Color</h2><div class="row">${[['#4682b4', 'Steel blue'], ['#10b981', 'Emerald'], ['#f59e0b', 'Amber'], ['#dc143c', 'Crimson'], ['#ffffff', 'White']].map(([c, n]) => `<button class="sw" data-do="rgb:${c}" style="background:${c}" aria-label="${n}" title="${n}" ${dis()}></button>`).join('')}<input type="color" data-k="rgb" value="${S.rgb}" aria-label="Custom color" ${dis()}></div>${range('bright', 'Brightness', 0, 100, '%')}${range('sleep', 'Sleep timer', 0, 255, ' s', 5)}</div>
 <div class="card c5"><h2>Effect</h2><div class="gate">${EFFECTS.map((e) => `<button data-do="fx:${e}" aria-pressed="${S.effect === e}" ${dis()}>${e[0].toUpperCase() + e.slice(1)}</button>`).join('')}</div></div>
 <div class="card c3"><h2>Keys</h2>${tgl('fnlock', 'Fn Lock')}${tgl('winoff', 'Disable Win key')}${tgl('swap', 'Swap Win and Fn')}</div></div>`,

  () => `<div class="grid"><div class="card c6"><h2>FlexiCharger</h2>${tgl('chg', 'Batas pengisian', '')}${range('start', 'Mulai charge di bawah', 40, 90, '%')}${range('stop', 'Berhenti di', 70, 100, '%')}</div>
 <div class="card c6"><h2>Display</h2><span class="small mute">Refresh rate</span><div class="seg">${[60, 144].map((h) => `<button data-do="hz:${h}" aria-pressed="${S.hz === h}">${h} Hz</button>`).join('')}</div><span class="small mute">Scaling</span><div class="seg">${[100, 125, 150].map((d) => `<button data-do="dpi:${d}" aria-pressed="${S.dpi === d}">${d}%</button>`).join('')}</div></div>
 <div class="card"><h2>Privacy</h2>${tgl('cam', 'Webcam', '', true)}${tgl('mic', 'Microphone', '', true)}</div></div>`,

  () => { const bat = sim.lowbat ? 7 : S.bat, d3 = !sim.offline && S.gpu < 50, na = sim.offline || d3; return `<div class="grid"><div class="card c5"><div class="row between"><h2>RTX 4060 Mobile</h2><span class="chip ${d3 ? '' : 'ok'}">${sim.offline ? 'No data' : d3 ? 'D3cold (tidur)' : 'Active'}</span></div>
 <table><tr><td>Temperature</td><td>${na ? '--' : S.gpu + ' \u00b0C'}</td></tr><tr><td>Utilization</td><td>${na ? '--' : '37%'}</td></tr><tr><td>Power</td><td>${na ? '--' : '42 W'}</td></tr></table></div>
 <div class="card c7"><h2>GPU MUX switch</h2><div class="gate" style="grid-template-columns:1fr 1fr">${[['mshybrid', 'MSHybrid', 'iGPU + dGPU, hemat daya'], ['dgpu', 'dGPU only', 'Latency rendah, boros daya']].map(([id, n, s]) => `<button data-do="mux:${id}" aria-pressed="${S.mux === id}" ${locked() || bat < 10 ? 'disabled' : ''}><i></i><b>${n}</b></button>`).join('')}</div>
 <div class="row"><span class="chip ${bat < 10 ? 'bad' : 'ok'}">Baterai ${bat}% ${bat < 10 ? '(butuh minimal 10%)' : ''}</span>${S.pending ? `<span class="chip warn">Pending: ${S.pending}, aktif setelah reboot</span>` : ''}</div></div></div>`; },

  () => `<div class="card"><h2>Snapshots</h2><div class="row"><input type="text" id="sname" placeholder="Nama snapshot" aria-label="Nama snapshot"><button class="pri" data-do="ssave" ${dis()}>Save snapshot</button></div><table>${S.snaps.map((n, i) => `<tr><td><b>${esc(n)}</b></td><td style="text-align:right"><button data-do="sapply:${i}" ${dis()}>Apply</button> <button data-do="sdel:${i}" ${dis()}>Delete</button></td></tr>`).join('')}</table></div>
 <div class="card"><div class="row between"><h2>Action log</h2><button data-do="refresh">Refresh log</button></div><div class="scroll"><table><tr><th>Seq</th><th>Request</th><th>Status</th><th>Detail</th></tr>${S.log.map((l) => `<tr><td>${l.seq}</td><td>${l.a}</td><td style="color:var(--${l.s === 'OK' ? 'ok' : 'bad'})">${l.s}</td><td class="mute">${esc(l.d)}</td></tr>`).join('') || '<tr><td colspan="4" class="mute">Belum ada request. Ubah salah satu setelan.</td></tr>'}</table></div></div>`];
const starMono = `<svg width="22" height="22" viewBox="-50 -50 100 100"><path d="M${st(46, 18)}Z"/></svg>`;
const starChroma = `<svg width="22" height="22" viewBox="-50 -50 100 100"><path fill-rule="evenodd" d="M${hx(50)}ZM${hx(40)}Z"/><path d="M${st(35, 15)}Z"/></svg>`;
const MC_CHROMA = { silent: '#a795ff', powersave: '#45d6a4', balanced: '#55b4ff', performance: '#ff8257' };
const NI = [
  'M3 11l9-7 9 7v9h-6v-6H9v6H3z',
  'M13 2L4 14h7l-1 8 9-12h-7z',
  'M12 12c-1-5 1-8 4-8 3 3 1 7-4 8zm0 0c5-1 8 1 8 4-3 3-7 1-8-4zm0 0c1 5-1 8-4 8-3-3-1-7 4-8zm0 0c-5 1-8-1-8-4 3-3 7-1 8 4z',
  'M3 6h18v12H3zM7 10h.1M11 10h.1M15 10h.1M8 14h8',
  'M3 8h15v8H3zM21 11v2M7 11v2M10 11v2',
  'M5 5h14v14H5zM9 9h6v6H9zM9 2v3M15 2v3M9 19v3M15 19v3M2 9h3M2 15h3M19 9h3M19 15h3',
  'M4 12a8 8 0 1 0 3-6M4 4v4h4M12 8v5l3 2'
];
const icon = (d) => `<svg viewBox="0 0 24 24"><path d="${d}"/></svg>`;

function render() {
  document.documentElement.dataset.skin = S.skin;
  document.documentElement.dataset.t = S.theme;
  document.documentElement.dataset.mode = profile()?.id || 'balanced';
  if (S.skin === 'monostar') { for (const k in MC) MC[k] = 'var(--text)'; } else { Object.assign(MC, MC_CHROMA); }
  $('#brand').innerHTML = (S.skin === 'monostar' ? starMono + 'MonoStar' : starChroma + 'ChromaStar');
  $('#vname').textContent = VIEWS[S.v];
  $('#nav').innerHTML = VIEWS.map((v, i) => `<button data-do="view:${i}" ${i === S.v ? 'aria-current="page"' : ''}>${icon(NI[i])}${v}</button>`).join('') + `<span class="sp"></span><button data-do="tray">Panel tray</button><button data-do="palette">Commands (Ctrl+K)</button><button data-do="skin">${S.skin === 'monostar' ? 'ChromaStar theme' : 'MonoStar theme'}</button><button data-do="theme">${S.theme === 'dark' ? 'Light theme' : 'Dark theme'}</button>`;
  const p = profile();
  $('#chips').innerHTML =
    `<span class="pill ${sim.offline ? 'bad' : 'ok'}">Service ${sim.offline ? 'offline' : 'online'}</span>` +
    `<span class="pill ${sim.gated ? 'warn' : 'ok'}">Evol P15 ${sim.gated ? 'belum verified' : 'verified'}</span>` +
    `<span class="pill ${p ? 'ok' : 'warn'}">${p ? 'Profile ' + p.n : 'Profile unknown'}</span>` +
    `<span class="pill ${sim.handoff ? 'bad' : ''}">${sim.handoff ? 'Thermal handoff' : 'Fan mode ' + S.fan}</span>`;
  let b = '';
  if (sim.offline) b += `<div class="banner bad">Service mati. <button data-do="retry">Coba lagi</button></div>`;
  if (sim.oem) b += `<div class="banner warn">Konflik OEM: software bawaan juga menulis EC.</div>`;
  if (sim.gated) b += `<div class="banner warn">Board belum verified: write di-gate 403.</div>`;
  if (sim.unknown) b += `<div class="banner warn">Profile unknown: pilih ulang profil.</div>`;
  if (sim.handoff) b += `<div class="banner bad">Thermal handoff aktif: fan diambil alih EC.</div>`;
  $('#banners').innerHTML = b;
  const sc = $('#view').scrollTop;
  $('#view').innerHTML = PAGES[S.v]();
  $('#view').scrollTop = sc;
  if (!$('#tray').hidden) {
    $('#tray').innerHTML = `<div class="trayhead"><b>${S.skin === 'monostar' ? 'MonoStar' : 'ChromaStar'} tray</b><button data-do="trayclose">×</button></div>` +
      stat('CPU', 'cpu', S.cpu, S.cd, S.cr, '') + stat('GPU', 'gpu', S.gpu, S.gd, S.gr, '') +
      `<div class="row">Fan: ${S.fan}</div>` +
      `<div class="seg">${PROFILES.map(pr => `<button data-do="profile:${pr.id}" aria-pressed="${S.profile === pr.id}" ${dis()}>${pr.n}</button>`).join('')}</div>` +
      fanSeg() + `<button data-do="trayfull">Buka window penuh</button>`;
  }
}

function confirmDlg(title, body, okLabel, onOk) {
  const d = document.createElement('dialog');
  d.innerHTML = `<h3>${title}</h3><p>${body}</p><div class="row"><button data-x="no">Batal</button><button data-x="ok">${okLabel}</button></div>`;
  d.addEventListener('click', (e) => {
    const x = e.target.closest('[data-x]');
    if (!x) return;
    d.close();
    if (x.dataset.x === 'ok') onOk();
  });
  document.body.append(d);
  d.showModal();
}

function palette() {
  const cmds = [
    ...VIEWS.map((v, i) => ['Buka ' + v, 'view:' + i]),
    ['Ganti skin', 'skin'], ['Ganti tema', 'theme'], ['Panel tray', 'tray'],
    ['Fan auto', 'fan:auto'], ['Fan max', 'fan:max'], ['Fan silent', 'fan:silent'],
    ['Terapkan kurva', 'apply'], ['Hapus kurva', 'clear'],
    ['Turbo toggle', 'turbo'], ['MUX hybrid', 'mux:mshybrid'], ['MUX dGPU', 'mux:dgpu'],
    ['Refresh log', 'refresh'],
  ];
  const d = document.createElement('dialog');
  d.id = 'dlg'; d.className = 'pal';
  d.innerHTML = `<input placeholder="Ketik perintah..." list="palist"><datalist id="palist">${cmds.map(c => `<option value="${c[0]}">`).join('')}</datalist><div class="palist">${cmds.map(c => `<button data-do="${c[1]}">${c[0]}</button>`).join('')}</div>`;
  d.addEventListener('click', (e) => { const b = e.target.closest('[data-do]'); if (b) { d.close(); run(b.dataset.do); } });
  document.body.append(d);
  d.showModal();
  d.querySelector('input').focus();
}

async function run(cmd) {
  const i = cmd.indexOf(':');
  const k = i < 0 ? cmd : cmd.slice(0, i);
  const v = i < 0 ? '' : cmd.slice(i + 1);
  if (k === 'view') { S.v = +v; render(); return; }
  if (k === 'ct') { S.ct = v; render(); return; }
  if (k === 'tray') { $('#tray').hidden = !$('#tray').hidden; render(); return; }
  if (k === 'trayclose') { $('#tray').hidden = true; render(); return; }
  if (k === 'trayfull') { $('#tray').hidden = true; render(); return; }
  if (k === 'palette') { palette(); return; }
  if (k === 'retry') { hydrateAll(); return; }
  if (k === 'skin') {
    S.skin = S.skin === 'monostar' ? 'chromastar' : 'monostar';
    localStorage.setItem('chromastar-skin', S.skin);
    apiFetch('POST', '/api/settings', { skin: S.skin }).catch(() => {});
    render(); return;
  }
  if (k === 'theme') {
    S.theme = S.theme === 'dark' ? 'light' : 'dark';
    localStorage.setItem('chromastar-theme', S.theme);
    apiFetch('POST', '/api/settings', { theme: S.theme }).catch(() => {});
    render(); return;
  }
  if (k === 'profile') { api('POST', '/api/profile', { profile: v }, (r) => { S.profile = v; sim.unknown = false; if (r && r.fan_auto_triggered) S.fan = 'auto'; }); return; }
  if (k === 'fan') {
    if (v === 'auto' && S.fan === 'custom') api('DELETE', '/api/fan/curve', undefined, () => { S.fan = 'auto'; S.curveOn = false; });
    else api('POST', '/api/fan/mode', { mode: v }, () => { S.fan = v; if (v !== 'custom') S.curveOn = false; });
    return;
  }
  if (k === 'apply') { api('POST', '/api/fan/curve', { name: 'custom', cpu_points: S.curve.cpu.map(([t, d]) => ({ temp_c: t, duty_percent: d })), gpu_points: S.curve.gpu.map(([t, d]) => ({ temp_c: t, duty_percent: d })), hysteresis_c: S.hys, poll_interval_ms: S.poll * 1000, min_write_interval_ms: 1500 }, () => { S.fan = 'custom'; S.curveOn = true; }); return; }
  if (k === 'clear') { api('DELETE', '/api/fan/curve', undefined, () => { S.fan = 'auto'; S.curveOn = false; }); return; }
  if (k === 'rgb') { const n = parseInt(v.slice(1), 16); api('POST', '/api/rgb/color', { r: (n >> 16) & 255, g: (n >> 8) & 255, b: n & 255 }, () => { S.rgb = v; }); return; }
  if (k === 'fx') { api('POST', '/api/rgb', { effect: v }, () => { S.effect = v; }); return; }
  if (k === 'tgl') {
    if (v === 'fnlock') S.fnlock = !S.fnlock;
    else if (v === 'winoff') S.winoff = !S.winoff;
    else if (v === 'swap') S.swap = !S.swap;
    else if (v === 'chg') { S.chg = !S.chg; api('POST', '/api/charger', { enable: S.chg, start: S.start, stop: S.stop }); render(); return; }
    api('POST', '/api/keyboard', { fn_lock: S.fnlock, win_key_disable: S.winoff, win_fn_swap: S.swap });
    return;
  }
  if (k === 'turbo') { S.turbo = S.turbo ? 0 : 1; api('POST', '/api/power/turbo', { ac: true, mode: S.turbo ? 2 : 0 }); return; }
  if (k === 'mux') {
    if (S.bat < 10) { toast('Baterai < 10%, tidak bisa ganti MUX', true); return; }
    confirmDlg('Ganti MUX', 'Pindah ke ' + v + '? Window akan restart.', 'Ya', () => api('POST', '/api/mux/nvram', { mode: v }, () => { S.mux = v; S.pending = v; }));
    return;
  }
  if (k === 'csave') { api('POST', '/api/profiles/custom', { name: S.curveName || 'Custom', ec_profile: S.profile, turbo_mode: S.turbo, epp: S.epp, fan_mode: S.fan }); return; }
  if (k === 'capply') { api('POST', '/api/profiles/custom/apply', { index: +v }, () => {}); return; }
  if (k === 'cdel') { api('DELETE', '/api/profiles/custom', { index: +v }, () => {}); return; }
  if (k === 'ssave') { api('POST', '/api/snapshots', { name: S.curveName || 'Snapshot' }); return; }
  if (k === 'sapply') { api('POST', '/api/snapshots/apply', { index: +v }, () => {}); return; }
  if (k === 'sdel') { api('DELETE', '/api/snapshots', { index: +v }, () => {}); return; }
  if (k === 'refresh') { apiFetch('GET', '/api/log').then((r) => { S.log = r || []; render(); }).catch(() => {}); return; }
  if (k === 'hz') { if (window.chromastarDisplay) window.chromastarDisplay.setHz(+v); else toast('Display switch tersedia lewat chromastar-ui di Windows'); S.hz = +v; render(); return; }
  if (k === 'dpi') { if (window.chromastarDisplay) window.chromastarDisplay.setDpi(+v); else toast('Display switch tersedia lewat chromastar-ui di Windows'); S.dpi = +v; render(); return; }
}

document.addEventListener('click', (e) => {
  const el = e.target.closest('[data-do]');
  if (el) run(el.dataset.do);
});
document.addEventListener('change', (e) => {
  const el = e.target.closest('[data-k]');
  if (!el) return;
  const k = el.dataset.k;
  if (el.type === 'checkbox') S[k] = el.checked;
  else if (el.type === 'number') S[k] = +el.value;
  else S[k] = el.value;
  render();
});
document.addEventListener('input', (e) => {
  const el = e.target.closest('[data-k]');
  if (!el || el.type === 'checkbox') return;
  const k = el.dataset.k;
  S[k] = el.type === 'number' ? +el.value : el.value;
});
document.addEventListener('input', (e) => {
  const el = e.target.closest('[data-cv]');
  if (!el) return;
  const [part, idx] = el.dataset.cv.split(':');
  S.curve[part][+idx] = [+el.value, S.curve[part][+idx][1]];
  render();
});
let drag = null;
document.addEventListener('pointerdown', (e) => {
  const pt = e.target.closest('#curve [data-pt]');
  if (!pt) return;
  drag = { part: pt.dataset.part, idx: +pt.dataset.idx };
  pt.setPointerCapture(e.pointerId);
});
document.addEventListener('pointermove', (e) => {
  if (!drag) return;
  const box = $('#curve').getBoundingClientRect();
  const t = Math.max(20, Math.min(100, Math.round((e.clientX - box.left) / box.width * 80) + 20));
  const d = Math.max(0, Math.min(100, Math.round((1 - (e.clientY - box.top) / box.height) * 100)));
  S.curve[drag.part][drag.idx] = [t, d];
  render();
});
document.addEventListener('pointerup', () => { drag = null; });
document.addEventListener('keydown', (e) => {
  if (e.ctrlKey && e.key.toLowerCase() === 'k') { e.preventDefault(); palette(); }
});

if (DEMO_MODE) { document.querySelector('.demo').hidden = false; render(); }
else { render(); hydrateAll(); setInterval(() => { if (!document.hidden) pollLive(); }, 2000); }
