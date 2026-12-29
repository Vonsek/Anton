'use strict';
// What Anton does, as small moving pictures: the same ones as in the window (scene.rs). A picture is
// drawn from the kind of step alone. Its lines stand for text and are never the text itself.
// The page has <canvas class="scene" data-scene="read" data-key="…"> where a picture belongs.
(() => {
const TAU = Math.PI * 2, STILL = 2.2, SETTLED = 60;
const KINDS = {
  think:['think','starting','thinking'], write:['write','writing'], read:['read','notes'], search:['search','status'], web:['web','page'],
  edit:['edit'], plan:['plan'], test:['test'], build:['build'], git:['git'], run:['run','tool'],
  send:['send','thread','team','message','helper'], wait:['wait','waiting'], rest:['rest'], done:['done'], fault:['fault'],
};
const NAMES = Object.fromEntries(Object.entries(KINDS).flatMap(([name, kinds]) => kinds.map(kind => [kind, name])));
const TONES = {think:'violet',search:'violet',plan:'violet',read:'blue',web:'blue',send:'blue',edit:'accent-ink',write:'accent-ink',
  test:'green',run:'green',done:'green',build:'ochre',git:'ochre',wait:'ochre',fault:'red',rest:'ink3'};
const WIDTHS = [.82,.55,.7,.38,.9,.62,.48,.76,.3,.66,.85,.5,.72,.42,.6,.8], INDENT = [0,1,2,2,1,0,1,2,1,0,0,1,1,2,1,0];
const HAND = 'M8 12V6a1.6 1.6 0 0 1 3.2 0V4.6a1.6 1.6 0 0 1 3.2 0V6a1.6 1.6 0 0 1 3.2 0v8c0 4-2.5 7-6.2 7-2.8 0-4.2-1.2-5.6-3.6L3.6 14a1.7 1.7 0 0 1 2.9-1.7L8 14M11.2 6v5.5M14.4 5v6.5';
const PLANE = 'M21 3L3 10l7 3 3 7zM10 13l5-5';

let D = null, g = null;
const still = matchMedia('(prefers-reduced-motion: reduce)'), dark = matchMedia('(prefers-color-scheme: dark)');
function colors() {
  const style = getComputedStyle(document.documentElement);
  const read = name => { const hex = style.getPropertyValue('--' + name).trim().replace('#', ''), full = hex.length === 3 ? hex.replace(/./g, '$&$&') : hex; return [0, 2, 4].map(i => parseInt(full.slice(i, i + 2), 16) || 0); };
  D = Object.fromEntries(['raised','sunken','border','ink','ink2','ink3','red','blue','green','ochre','accent-ink','violet'].map(name => [name, read(name)]));
}
const clamp = (v, a = 0, b = 1) => Math.min(b, Math.max(a, v)), lerp = (a, b, t) => a + (b - a) * t;
const part = (t, a, b) => clamp((t - a) / (b - a)), out = t => 1 - (1 - clamp(t)) ** 3;
const io = t => (t = clamp(t)) < .5 ? 4 * t * t * t : 1 - (2 - 2 * t) ** 3 / 2;
const back = t => { t = clamp(t); return 1 + 2.4 * (t - 1) ** 3 + 1.4 * (t - 1) ** 2; };
const mix = (a, b, t) => a.map((v, i) => v + (b[i] - v) * t), col = (c, a = 1) => `rgba(${c[0] | 0},${c[1] | 0},${c[2] | 0},${a})`;
function shape(x, y, w, h, r) {
  g.beginPath(); r = Math.min(r, w / 2, h / 2);
  g.moveTo(x + r, y); g.arcTo(x + w, y, x + w, y + h, r); g.arcTo(x + w, y + h, x, y + h, r); g.arcTo(x, y + h, x, y, r); g.arcTo(x, y, x + w, y, r); g.closePath();
}
function box(x, y, w, h, r, fill, edge, width = 1) {
  if (w <= 0 || h <= 0) return;
  if (fill) { shape(x, y, w, h, r); g.fillStyle = fill; g.fill(); }
  if (edge) { shape(x + width / 2, y + width / 2, w - width, h - width, r); g.strokeStyle = edge; g.lineWidth = width; g.stroke(); }
}
const sheet = (x, y, w, h, r) => box(x, y, w, h, r, col(mix(D.sunken, D.ink, .06)), col(D.border, .55));
function dot(x, y, r, c) { if (r <= 0) return; g.beginPath(); g.arc(x, y, r, 0, TAU); g.fillStyle = c; g.fill(); }
function ring(x, y, r, c, w, from = 0, to = TAU) { g.beginPath(); g.arc(x, y, r, from, to); g.strokeStyle = c; g.lineWidth = w; g.lineCap = 'round'; g.stroke(); }
function line(points, c, w) { g.beginPath(); points.forEach((p, i) => i ? g.lineTo(p[0], p[1]) : g.moveTo(p[0], p[1])); g.strokeStyle = c; g.lineWidth = w; g.lineCap = g.lineJoin = 'round'; g.stroke(); }
const at = (x, y, k, f) => { g.save(); g.translate(x, y); g.scale(k, k); f(); g.restore(); };
const faded = (a, f) => { if (a <= .003) return; g.save(); g.globalAlpha *= a; f(); g.restore(); };
const inside = (x, y, w, h, r, f) => { g.save(); shape(x, y, w, h, r); g.clip(); f(); g.restore(); };
const sign = (path, x, y, size, c, w) => at(x, y, size / 24, () => { g.translate(-12, -12); g.strokeStyle = c; g.lineWidth = w * 24 / size; g.lineCap = g.lineJoin = 'round'; g.stroke(new Path2D(path)); });
function glow(r, c, a) { const q = g.createRadialGradient(0, 0, 0, 0, 0, r); q.addColorStop(0, col(c, a)); q.addColorStop(.5, col(c, a * .36)); q.addColorStop(1, col(c, 0)); g.fillStyle = q; g.fillRect(-r, -r, 2 * r, 2 * r); }

const ART = {
  // Light that falls round a dark middle, like Glöd.
  think(t, c) {
    glow(52, c, .3); g.save(); g.rotate(-.32);
    const grain = front => { for (let i = 0; i < 64; i++) {
      const lane = (i * 7 % 16) / 15, a = i * 2.4 + t * lerp(2.1, 1, lane), y = Math.sin(a);
      if (front !== (y > 0)) continue;
      dot(Math.cos(a) * lerp(27, 50, lane), y * lerp(6, 13, lane), lerp(1.9, 1, lane), col(mix(c, [255, 255, 255], .5 * (1 - lane)), .3 + .55 * (1 - lane)));
    } };
    grain(false); dot(0, 0, 20, col(dark.matches ? [6, 6, 12] : [26, 22, 48])); ring(0, 0, 20.5, col(mix(c, [255, 255, 255], .45)), 1.8); ring(0, 0, 23, col(c, .4), 2.4); grain(true); g.restore();
  },
  write(t, c) {
    const w = 104, h = 78, x = -52, y = -42, now = t / .7, n = Math.floor(now), u = now - n, scroll = Math.max(0, now - 3.9);
    sheet(x, y, w, h, 14); line([[x + 20, y + h], [x + 20, y + h + 8], [x + 30, y + h]], col(D.border, .8), 1.6);
    inside(x + 1, y + 6, w - 2, h - 12, 0, () => { for (let i = Math.max(0, Math.floor(scroll) - 2); i <= n; i++) {
      const top = y + 17 + (i - scroll) * 14, long = (w - 34) * (.45 + .55 * WIDTHS[i % 16]) * (i === n ? io(u) : 1);
      box(x + 14, top - 2.5, long, 5, 2.5, i === n ? col(c) : col(D.ink2, .6)); if (i === n) box(x + 17 + long, top - 6, 2, 12, 1, col(D.ink));
    } });
  },
  read(t, c) {
    const w = 74, h = 92, x = -37, y = -46, n = Math.floor(t / 1.9), u = t / 1.9 - n, turn = io(part(u, .82, 1)), scan = lerp(-6, h + 4, part(u, 0, .84));
    box(x + 7, y - 5, w, h, 7, col(D.sunken, .7)); sheet(x, y, w, h, 7);
    inside(x + 1, y + 1, w - 2, h - 2, 6, () => {
      for (let p = 0; p < 2; p++) for (let i = 0; i < 8; i++) {
        const top = y + 12 + i * 10 + (p - turn) * h, near = p ? 0 : clamp(1 - Math.abs(top - y - scan) / 13), seen = !p && top - y < scan;
        box(x + 10, top - 2, (w - 20) * WIDTHS[(i + (n + p) * 5) % 16], 4, 2, col(mix(D.ink3, c, Math.max(near, seen ? .65 : 0)), Math.max(near, seen ? .5 : .24)));
      }
      if (turn >= .02) return;
      const q = g.createLinearGradient(0, y + scan - 22, 0, y + scan + 1); q.addColorStop(0, col(c, 0)); q.addColorStop(1, col(c, .26));
      g.fillStyle = q; g.fillRect(x, y + scan - 22, w, 23); g.fillStyle = col(c); g.fillRect(x, y + scan + 1, w, 1.4);
    });
  },
  search(t, c) {
    const lx = Math.sin(t * 1.35) * 34, ly = Math.sin(t * 2.2 + 1) * 17;
    for (let i = 0; i < 8; i++) {
      const cx = -45 + i % 4 * 30, cy = i < 4 ? -23 : 23, near = clamp(1.25 - Math.hypot(cx - lx, cy - ly) / 26);
      at(cx, cy, 1 + near * .16, () => {
        box(-11, -15, 22, 30, 4, col(mix(mix(D.sunken, D.ink, .05), c, near * .3)), col(mix(D.border, c, near), .4 + near * .6));
        for (let k = 0; k < 4; k++) box(-7, -9 + k * 5.5, 14 * WIDTHS[(i * 3 + k) % 16], 2.2, 1, col(mix(D.ink3, c, near), .35 + near * .65));
      });
    }
    dot(lx, ly, 15, col(c, .14)); ring(lx, ly, 15, col(D.ink), 2.6); line([[lx + 11, ly + 11], [lx + 20, ly + 20]], col(D.ink), 4);
  },
  web(t, c) {
    dot(0, 0, 38, col(c, .09));
    for (let k = 0; k < 4; k++) { const a = (t * .35 + k / 4) % 1 * Math.PI, half = Math.cos(a) * 38; line(Array.from({length:21}, (_, i) => { const v = -Math.PI / 2 + Math.PI * i / 20; return [Math.cos(v) * half, Math.sin(v) * 38]; }), col(c, .25 + .35 * Math.sin(a)), 1.3); }
    for (const y of [-18, 0, 18]) { const x = Math.sqrt(38 * 38 - y * y); line([[-x, y], [x, y]], col(c, .32), 1.2); }
    ring(0, 0, 38, col(c), 1.8); dot(Math.cos(t * 1.7) * 50, Math.sin(t * 1.7) * 17, 3.6, col(D.ink));
  },
  edit(t) {
    const w = 116, h = 92, x = -58, y = -46, now = t / .52, n = Math.floor(now), u = now - n, scroll = Math.max(0, now - 5.2);
    sheet(x, y, w, h, 8);
    inside(x + 1, y + 1, w - 2, h - 2, 7, () => { for (let i = Math.max(0, Math.floor(scroll) - 2); i <= n; i++) {
      const top = y + 14 + (i - scroll) * 12, gone = i % 7 === 2 || i % 7 === 3, c = gone ? D.red : D.green, grow = i === n ? out(u * 1.15) : 1;
      const left = x + 20 + INDENT[i % 16] * 9, long = (w - 38 - INDENT[i % 16] * 9) * WIDTHS[i % 16] * grow;
      g.fillStyle = col(c, .12 * grow); g.fillRect(x, top - 6, w, 12); box(x + 6, top - .7, 6, 1.4, 0, col(c)); if (!gone) box(x + 8.3, top - 3, 1.4, 6, 0, col(c));
      box(left, top - 2, long, 4, 2, col(c, gone ? .55 : .95)); if (i === n && !gone) box(left + 2 + long, top - 5, 2, 10, 1, col(D.ink));
    } });
  },
  plan(t, c) {
    const w = 96, h = 88, x = -48, y = -44, u = t % 4.4, away = 1 - part(u, 4, 4.3);
    sheet(x, y, w, h, 9);
    for (let i = 0; i < 4; i++) {
      const top = y + 16 + i * 18.5, on = part(u, .5 + i * .8, .85 + i * .8) * away;
      box(x + 11, top - 6, 12, 12, 4, null, col(D.border, .8), 1.4);
      if (on > 0) at(x + 17, top, back(on), () => { box(-6, -6, 12, 12, 4, col(c)); line([[-3, .2], [-.8, 2.4], [3.2, -2.2]], col(D.raised), 1.6); });
      box(x + 32, top - 2.2, (w - 46) * (.4 + .6 * WIDTHS[i * 3]), 4.4, 2.2, col(mix(D.ink2, c, on), .75 - .35 * on));
    }
  },
  test(t, c) {
    for (let r = 0; r < 6; r++) for (let k = 0; k < 9; k++) {
      const wave = Math.max(0, Math.sin(t * 3.4 - k * .55 - r * .38)) ** 2;
      at((k - 4) * 13.2, (r - 2.5) * 13.2, .8 + wave * .26, () => box(-5, -5, 10, 10, 3, col(mix(mix(D.sunken, D.ink, .1), c, .12 + wave * .88))));
    }
  },
  build(t, c) {
    const u = t % 3.6, wall = 1 - part(u, 3.25, 3.55);
    for (let i = 0; i < 12; i++) {
      const f = part(u, i * .24, i * .24 + .34); if (!f) continue;
      const x = -51 + i % 4 * 26, place = 23 - Math.floor(i / 4) * 21, y = place - (1 - out(f)) * Math.min(46, place + 48);
      faded(wall * Math.min(1, f * 3), () => box(x, y, 24, 19, 4, col(mix(c, D['accent-ink'], i % 5 / 5), .3 + .1 * (i * 7 % 5)), col(c, .8)));
    }
    line([[-54, 44], [54, 44]], col(D.border, .6), 1.5);
  },
  git(t, c) {
    const u = t % 4, go = io(part(u, .2, 2.8)), way = s => [lerp(-32, 34, s), 20 - 40 * (io(part(s, 0, .28)) - io(part(s, .72, 1)))], n = Math.floor(go * 40);
    faded(1 - part(u, 3.6, 3.95), () => {
      line([[-52, 20], [52, 20]], col(D.ink3, .5), 2.4); if (n) line(Array.from({length:n + 1}, (_, i) => way(i / 40)), col(c), 2.4);
      for (const [x, from] of [[-50, 0], [-32, 0], [34, 2.7]]) dot(x, 20, 5 * back(part(u, from, from + .3)), col(D.ink3));
      for (const s of [.36, .64]) { const [x, y] = way(s), on = back(part(go, s - .02, s + .14)); dot(x, y, 6.5 * on, col(c)); dot(x, y, 2.6 * on, col(D.raised)); }
    });
  },
  run(t, c) {
    const w = 112, h = 84, x = -56, y = -42, round = Math.floor(t / 3.2), u = t % 3.2, typed = 58 * Math.max(.55, WIDTHS[round * 4 % 16]) * part(u, .15, 1);
    sheet(x, y, w, h, 9); for (let i = 0; i < 3; i++) dot(x + 11 + i * 8, y + 10, 2.3, col(D.border, .8));
    line([[x, y + 19], [x + w, y + 19]], col(D.border, .35), 1); line([[x + 11, y + 28], [x + 15, y + 32], [x + 11, y + 36]], col(c), 1.8);
    box(x + 23, y + 29.8, typed, 4.4, 2.2, col(D.ink2)); if (u < 1.1 || Math.floor(t * 2) % 2 === 0) box(x + 26 + typed, y + 26.5, 2, 11, 1, col(D.ink));
    for (let i = 0; i < 3; i++) box(x + 11, y + 44 + i * 12, (w - 30) * WIDTHS[(round * 3 + i) % 16], 4.4, 2.2, col(mix(D.ink3, c, .4), .7 * part(u, 1.25 + i * .3, 1.45 + i * .3) * (1 - part(u, 3, 3.2))));
  },
  send(t, c) {
    const way = u => [lerp(-48, 44, u), 18 - Math.sin(u * Math.PI) * 36], u = io(Math.min(1, t * .62 % 1 / .86));
    for (let i = 0; i < 12; i++) dot(...way((i + .5) / 12), 1.3, col(D.border, .7));
    for (let i = 1; i < 8; i++) dot(...way(Math.max(0, u - i * .022)), 5 - i * .55, col(c, .32 - i * .04));
    sign(PLANE, ...way(u), 27, col(c), 2.2);
  },
  wait(t, c) {
    if (!still.matches) for (let k = 0; k < 2; k++) { const u = (t * .55 + k / 2) % 1; ring(0, 0, 26 + u * 20, col(c, (1 - u) * .55), 2); }
    dot(0, 0, 26, col(c, .16)); ring(0, 0, 26, col(c), 2); sign(HAND, 0, 0, 29, col(c), 2.2);
  },
  rest() { ring(0, 0, 24, col(D.border, .55), 2); for (const x of [-10, 0, 10]) dot(x, 0, 3, col(D.border, .8)); },
  done(t, c) {
    dot(0, 0, 30 * back(t * 2.6), col(c, .16)); ring(0, 0, 30, col(c), 3.4, -Math.PI / 2, -Math.PI / 2 + TAU * io(t * 1.9));
    const a = [-12, 1], b = [-3, 10], e = [14, -9], u = out(part(t, .3, .62)), to = (p, q, v) => [lerp(p[0], q[0], v), lerp(p[1], q[1], v)];
    if (u) line(u < .4 ? [a, to(a, b, u / .4)] : [a, b, to(b, e, (u - .4) / .6)], col(c), 4.4);
  },
  fault(t, c) { const r = 9.5 * out(t * 3); dot(0, 0, 30, col(c, .16)); ring(0, 0, 30, col(c), 3.4); line([[-r, -r], [r, r]], col(c), 4.4); line([[-r, r], [r, -r]], col(c), 4.4); },
};
const RESTS = {rest:1, done:1, fault:1};

// Which picture each place shows, since when, and the one before it. The page is written anew
// all the time, so this cannot be kept in the page itself.
const shown = new Map(), known = new Set();
let running = 0, last = 0, visible = [];
const seed = key => Array.from(key).reduce((sum, c) => (sum * 31 + c.charCodeAt(0)) >>> 0, 0) % 700 / 100;
function paint(canvas, now) {
  const name = NAMES[canvas.dataset.scene] || 'think', key = canvas.dataset.key;
  let s = shown.get(key);
  if (!s || s.name !== name) shown.set(key, s = {name, since:now, old:s && {name:s.name, since:s.since}});
  const ratio = Math.min(3, devicePixelRatio || 1), w = Math.round(canvas.clientWidth * ratio), h = Math.round(canvas.clientHeight * ratio);
  if (!w || !h) return false;
  if (canvas.width !== w || canvas.height !== h) { canvas.width = w; canvas.height = h; }
  g = canvas.getContext('2d'); if (!g) return false;
  g.setTransform(1, 0, 0, 1, 0, 0); g.clearRect(0, 0, w, h); g.translate(w / 2, h / 2); g.scale(Math.min(w / 120, h / 104), Math.min(w / 120, h / 104));
  // Thinking takes long, and nothing is heard meanwhile. It only grows weaker.
  const held = canvas.dataset.still !== undefined && name !== 'think';
  const time = (what, since) => still.matches || held ? RESTS[what] ? SETTLED : STILL : RESTS[what] && !s.old ? SETTLED : (now - since) / 1000 + (RESTS[what] ? 0 : seed(key));
  const draw = (what, since) => ART[what](time(what, since), D[TONES[what]]);
  const swap = still.matches || !s.old ? 1 : clamp((now - s.since) / 420);
  if (swap < 1) faded(1 - io(swap), () => at(0, 0, lerp(1, .8, io(swap)), () => draw(s.old.name, s.old.since)));
  faded(out(swap), () => at(0, 0, lerp(.84, 1, out(swap)), () => draw(name, s.since)));
  return !still.matches && (swap < 1 || !RESTS[name] && !held || now - s.since < 1200);
}
// Kept together from left to right, also in the middle of Arabic and Urdu.
const span = ms => { const s = Math.max(0, Math.floor(ms / 1000)), m = Math.floor(s / 60); return '\u2066' + (s < 60 ? s + ' s' : m < 60 ? m + ' min' : Math.floor(m / 60) + ' h' + (m % 60 ? ' ' + m % 60 + ' min' : '')) + '\u2069'; };
// The clocks of the phone and the computer can differ. The times come from the computer.
let skew = 0;
const sinceNow = at => Date.now() - skew - Number(at);
const clocks = () => document.querySelectorAll('[data-since]').forEach(el => { const text = span(sinceNow(el.dataset.since)); if (el.textContent !== text) el.textContent = text; });
function frame(now) {
  running = 0;
  if (document.hidden) return;
  if (now - last < 31) return again();
  last = now;
  let moving = false;
  for (const canvas of visible) if (canvas.isConnected && onScreen(canvas)) moving = paint(canvas, now) || moving;
  if (moving) again();
}
const again = () => { if (!running) running = requestAnimationFrame(frame); };
const onScreen = el => { const r = el.getBoundingClientRect(); return r.bottom > 0 && r.top < innerHeight && r.right > 0 && r.left < innerWidth; };
/** Called each time the page has been written. */
window.drawScenes = () => {
  visible = Array.from(document.querySelectorAll('canvas.scene'));
  clocks();
  if (visible.length) { if (!D) colors(); const now = performance.now(); for (const canvas of visible) paint(canvas, now); again(); }
  // A step that is new to the page pops into its place in the row.
  for (const el of document.querySelectorAll('[data-sign]')) {
    if (known.has(el.dataset.sign)) continue;
    known.add(el.dataset.sign);
    if (!still.matches && el.animate) el.animate([{transform:'scale(0)'}, {transform:'scale(1.12)', offset:.7}, {transform:'none'}], {duration:360, easing:'ease-out'});
  }
  if (known.size > 2000) known.clear();
  const keys = new Set(visible.map(canvas => canvas.dataset.key));
  if (shown.size > 200) for (const key of shown.keys()) if (!keys.has(key)) shown.delete(key);
};
window.sceneName = kind => NAMES[kind] || 'think';
window.sceneTone = kind => TONES[NAMES[kind] || 'think'];
window.workSpan = span;
window.workSince = sinceNow;
window.syncWork = now => { if (now > 0) skew = Date.now() - now; };
setInterval(() => { if (!document.hidden) clocks(); }, 1000);
document.addEventListener('visibilitychange', again);
document.addEventListener('scroll', again, {capture:true, passive:true});
dark.addEventListener?.('change', () => { colors(); window.drawScenes(); });
still.addEventListener?.('change', () => window.drawScenes());
})();
