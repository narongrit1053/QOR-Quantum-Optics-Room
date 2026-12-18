// Story canvas: a grey outline bench that the camera lifts to a top view,
// where a second plane, the 2D diagram drawn with LabSetup's own symbols, settles over it.
import { SYM } from "./story-data.js";

const W = 600, D = 450, T = 12.7, HB = 85, ZS = [190, 120];
const PAGE = [-20, -20, 640, 490];
const RAD = Math.PI / 180;
// kind, optical port (page mm, y down), beam direction (deg, page), tag
const PARTS = [
  ["laser", 130, 345, 0, "Laser", [95, 312]],
  ["mirror", 225, 345, 45, "M1", [256, 380]],
  ["mirror", 225, 100, 225, "M2", [258, 134]],
  ["lens-plano-convex", 320, 100, 0, "L1", [320, 66]],
  ["plate-wave", 380, 100, 0, "HWP", [380, 66]],
  ["cube-pbs", 480, 100, 90, "PBS", [480, 66]],
  ["detector-pd", 550, 100, 0, "D1", [562, 60]],
  ["detector-pd", 480, 232, 90, "D2", [534, 246]],
];
const BEAM = [[130, 345, 225, 345], [225, 345, 225, 100], [225, 100, 550, 100], [480, 100, 480, 232]];
const BEAM_RED = "#a30000";

const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const sm = (a, b, x) => { const t = clamp((x - a) / (b - a)); return t * t * (3 - 2 * t); };

// bench geometry (world mm: x right, y up, z up)
const seg = [], edge = [], beam3 = [];
const L = (a, b, to = seg) => to.push(a[0], a[1], a[2], b[0], b[1], b[2]);
const ring = (pt, n = 18) => { for (let i = 0; i < n; i++) L(pt(i / n * 6.2832), pt((i + 1) / n * 6.2832)); };
const frame = (px, py, a) => { const r = a * RAD, ux = Math.cos(r), uy = -Math.sin(r); return { x: px, y: D - py, ux, uy }; };
const at = (f, u, v, z) => [f.x + f.ux * u - f.uy * v, f.y + f.uy * u + f.ux * v, z];
const box = (f, u0, u1, v0, v1, z0, z1) => {
  const c = [[u0, v0], [u1, v0], [u1, v1], [u0, v1]];
  c.forEach((q, i) => { const n = c[(i + 1) % 4];
    L(at(f, q[0], q[1], z0), at(f, n[0], n[1], z0)); L(at(f, q[0], q[1], z1), at(f, n[0], n[1], z1)); L(at(f, q[0], q[1], z0), at(f, q[0], q[1], z1)); });
};
const cylZ = (x, y, r, z0, z1) => {
  for (const z of [z0, z1]) ring(t => [x + r * Math.cos(t), y + r * Math.sin(t), z]);
  for (let i = 0; i < 6; i++) { const t = i * 1.0472; L([x + r * Math.cos(t), y + r * Math.sin(t), z0], [x + r * Math.cos(t), y + r * Math.sin(t), z1]); }
};
const cylU = (f, u0, u1, r, zc, vc = 0) => {
  const pt = u => t => at(f, u, vc + r * Math.cos(t), zc + r * Math.sin(t));
  ring(pt(u0)); ring(pt(u1));
  for (let i = 0; i < 6; i++) { const t = i * 1.0472; L(pt(u0)(t), pt(u1)(t)); }
};
const stack = (x, y, top) => { cylZ(x, y, 11, 0, 40); cylZ(x, y, 6.35, 40, top); };

// plate: 600 x 450 x 12.7 with the top at z = 0
for (const [a, b] of [[[0, 0], [W, 0]], [[W, 0], [W, D]], [[W, D], [0, D]], [[0, D], [0, 0]]]) {
  L([...a, 0], [...b, 0], edge); L([...a, -T], [...b, -T], edge); L([...a, 0], [...a, -T], edge);
}
for (const [k, X, Y, a] of PARTS) {
  const f = frame(X, Y, a);
  if (k === "laser") { const q = at(f, -38, 0, 0); stack(q[0], q[1], 60); box(f, -70, -6, -15, 15, HB - 25, HB + 25); box(f, -6, 0, -7, 7, HB - 7, HB + 7); }
  else if (k === "lens-plano-convex") { stack(f.x, f.y, HB - 19); cylU(f, -5, 5, 19, HB); cylU(f, -1.5, 1.5, 12.7, HB); }
  else if (k === "plate-wave") { stack(f.x, f.y, HB - 25); cylU(f, -7.5, 7.5, 25, HB); cylU(f, -1.6, 1.6, 12.7, HB); }
  else if (k === "cube-pbs") { stack(f.x, f.y, HB - 16); box(f, -16, 16, -16, 16, HB - 16, HB - 13); box(f, -12.7, 12.7, -12.7, 12.7, HB - 12.7, HB + 12.7);
    L(at(f, -12.7, 12.7, HB + 12.7), at(f, 12.7, -12.7, HB + 12.7)); L(at(f, -12.7, 12.7, HB - 12.7), at(f, 12.7, -12.7, HB - 12.7)); }
  else if (k === "detector-pd") { { const q = at(f, 14, 0, 0); stack(q[0], q[1], HB - 20); } box(f, 0, 3, -9, 9, HB - 9, HB + 9); box(f, 3, 25, -29, 29, HB - 20, HB + 20); }
  else if (k === "mirror") {
    // generic kinematic mount (u: behind the mirror, v: across, z: up): 1" optic in a front plate,
    // an L-shaped back plate on the post, a pivot ball and two adjuster knobs at the corners
    const b = at(f, 9, 0, 0); stack(b[0], b[1], HB - 26);
    cylU(f, -2, 3, 12.7, HB);
    box(f, 0, 6, -19, 19, HB - 19, HB + 19); cylU(f, 0, 0, 15, HB);
    box(f, 10, 16, -19, 19, HB - 21, HB + 19); box(f, -2, 16, -19, 19, HB - 26, HB - 21);
    cylU(f, 6, 10, 2.5, HB + 14, -14);
    for (const [v, z] of [[14, 14], [-14, -14]]) { cylU(f, 6, 16, 1.6, HB + z, v); cylU(f, 16, 27, 4.5, HB + z, v); }
  }
}
for (const [x0, y0, x1, y1] of BEAM) L([x0, D - y0, HB], [x1, D - y1, HB], beam3);
const SEG = new Float32Array(seg), EDGE = new Float32Array(edge), BEAMS = new Float32Array(beam3);

// symbols
const hex = (h, o) => `rgba(${parseInt(h.slice(1, 3), 16)},${parseInt(h.slice(3, 5), 16)},${parseInt(h.slice(5, 7), 16)},${o})`;
const SYMBOLS = {};
for (const k in SYM) SYMBOLS[k] = SYM[k].map(([d, fill, fo, st]) => [new Path2D(d), fill === 0 ? null : fill === 1 ? `rgba(51,51,51,${fo})` : hex(fill, fo), st]);

// scene
export function initStory(canvas, getP) {
  const ctx = canvas.getContext("2d");
  let cw = 0, ch = 0, dpr = 1, last = -1;

  function size() {
    dpr = Math.min(2, devicePixelRatio || 1);
    const r = canvas.getBoundingClientRect();
    cw = Math.max(1, Math.round(r.width * dpr)); ch = Math.max(1, Math.round(r.height * dpr));
    if (canvas.width !== cw || canvas.height !== ch) { canvas.width = cw; canvas.height = ch; }
    last = -1;
  }

  function holes() {
    ctx.beginPath();
    for (let i = 0; i < 24; i++) for (let j = 0; j < 18; j++) { const X = 12.5 + 25 * i, Y = 12.5 + 25 * j; ctx.moveTo(X + 3.2, Y); ctx.arc(X, Y, 3.2, 0, 6.2832); }
  }

  function draw(p) {
    last = p;
    const k = sm(0.12, 0.7, p), el = (30 + 60 * k) * RAD, az = -36 * (1 - k) * RAD;
    const c = Math.cos(az), s = Math.sin(az), ce = Math.cos(el), se = Math.sin(el);
    const aS = sm(0.22, 0.34, p), fillA = 0.4 + 0.6 * sm(0.55, 0.76, p), zS = ZS[0] + (ZS[1] - ZS[0]) * sm(0.22, 0.7, p);
    const aBench = 1 - 0.9 * sm(0.6, 0.9, p), aSym = sm(0.3, 0.44, p), aBeam = sm(0.28, 0.42, p);
    const px = (x, y, z) => { const x1 = x * c - y * s, y1 = x * s + y * c; return [x1, z * ce + y1 * se, y1 * ce - z * se]; };
    // fit the bench, and the sheet at its current height as it fades in, into the canvas
    const bb = () => [1e9, 1e9, -1e9, -1e9];
    const grow = (b, X, Y, Z) => { const q = px(X, Y, Z); b[0] = Math.min(b[0], q[0]); b[2] = Math.max(b[2], q[0]); b[1] = Math.min(b[1], q[1]); b[3] = Math.max(b[3], q[1]); };
    const bench = bb(), sheet = bb();
    for (const [X, Y] of [[0, 0], [W, 0], [W, D], [0, D]]) grow(bench, X, Y, -T);
    for (let i = 0; i < SEG.length; i += 3) grow(bench, SEG[i], SEG[i + 1], SEG[i + 2]);
    for (const [X, Y] of [[PAGE[0], D - PAGE[1]], [PAGE[0] + PAGE[2], D - PAGE[1]], [PAGE[0], D - PAGE[1] - PAGE[3]], [PAGE[0] + PAGE[2], D - PAGE[1] - PAGE[3]]]) grow(sheet, X, Y, zS);
    const [x0, y0, x1, y1] = bench.map((v, i) => v + Math.min(1, aS * 4) * ((i < 2 ? Math.min : Math.max)(v, sheet[i]) - v));
    const m = 14 * dpr, S = Math.min((cw - 2 * m) / (x1 - x0), (ch - 2 * m) / (y1 - y0));
    const ox = cw / 2 - S * (x0 + x1) / 2, oy = ch / 2 + S * (y0 + y1) / 2;
    const scr = (q) => [ox + S * q[0], oy - S * q[1]];

    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, cw, ch);
    ctx.lineJoin = ctx.lineCap = "round";

    // bench
    if (aBench > 0.01) {
      ctx.globalAlpha = aBench;
      const dep = [px(0, 0, 0)[2], px(W, 0, 0)[2], px(W, D, 0)[2], px(0, D, 0)[2]], d0 = Math.min(...dep) - 60, d1 = Math.max(...dep) + 60;
      const plane = (z) => [S * c, -S * s * se, S * s, S * c * se, ox - S * D * s, oy - S * (D * c * se + z * ce)];
      // holes on a 25 mm pitch
      ctx.setTransform(...plane(0));
      holes();
      ctx.strokeStyle = "rgba(120,130,145,.45)"; ctx.lineWidth = 0.7; ctx.stroke();
      ctx.setTransform(1, 0, 0, 1, 0, 0);
      const strokeSegs = (A, col, lw, bins) => {
        const buckets = Array.from({ length: bins }, () => []);
        for (let i = 0; i < A.length; i += 6) {
          const a = px(A[i], A[i + 1], A[i + 2]), b = px(A[i + 3], A[i + 4], A[i + 5]);
          const t = clamp(((a[2] + b[2]) / 2 - d0) / (d1 - d0));
          buckets[Math.min(bins - 1, (t * bins) | 0)].push(scr(a), scr(b));
        }
        buckets.forEach((q, n) => {
          ctx.beginPath(); for (let i = 0; i < q.length; i += 2) { ctx.moveTo(q[i][0], q[i][1]); ctx.lineTo(q[i + 1][0], q[i + 1][1]); }
          ctx.globalAlpha = aBench * (0.95 - 0.6 * (n + 0.5) / bins); ctx.strokeStyle = col; ctx.lineWidth = lw; ctx.stroke();
        });
      };
      strokeSegs(EDGE, "#5b6678", 1.4 * dpr, 3);
      strokeSegs(SEG, "#6b7686", 1 * dpr, 4);
      ctx.globalAlpha = aBench; ctx.strokeStyle = BEAM_RED; ctx.lineWidth = 2.2 * dpr; ctx.beginPath();
      for (let i = 0; i < BEAMS.length; i += 6) { const a = scr(px(BEAMS[i], BEAMS[i + 1], BEAMS[i + 2])), b = scr(px(BEAMS[i + 3], BEAMS[i + 4], BEAMS[i + 5])); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); }
      ctx.stroke();
    }

    // the 2D plane
    if (aS > 0.01) {
      const mat = [S * c, -S * s * se, S * s, S * c * se, ox - S * D * s, oy - S * (D * c * se + zS * ce)];
      // projection lines from each symbol down to its part
      const link = aS * (1 - sm(0.5, 0.74, p)) * 0.6;
      if (link > 0.01) {
        ctx.globalAlpha = link; ctx.strokeStyle = "#5b6678"; ctx.lineWidth = dpr; ctx.setLineDash([3 * dpr, 4 * dpr]); ctx.beginPath();
        for (const [, X, Y] of PARTS) { const a = scr(px(X, D - Y, zS)), b = scr(px(X, D - Y, HB)); ctx.moveTo(a[0], a[1]); ctx.lineTo(b[0], b[1]); }
        ctx.stroke(); ctx.setLineDash([]);
      }
      ctx.setTransform(...mat);
      const px1 = 1 / Math.max(S * Math.sqrt(se), 0.01);
      ctx.globalAlpha = aS * fillA;
      ctx.shadowColor = "rgba(20,35,59,.22)"; ctx.shadowBlur = 22 * dpr * (1 - k * 0.6); ctx.shadowOffsetY = 10 * dpr * (1 - k);
      ctx.fillStyle = "#fff"; ctx.fillRect(...PAGE);
      ctx.shadowColor = "transparent"; ctx.shadowBlur = ctx.shadowOffsetY = 0;
      ctx.fillStyle = "#f3f3f3"; ctx.fillRect(0, 0, W, D);
      ctx.globalAlpha = aS; ctx.strokeStyle = "#c4cedb"; ctx.lineWidth = px1; ctx.strokeRect(...PAGE);
      ctx.strokeStyle = "#333"; ctx.lineWidth = Math.max(1.3, 1.2 * px1); ctx.strokeRect(0, 0, W, D);
      holes();
      ctx.strokeStyle = "#bbb"; ctx.lineWidth = Math.max(0.6, px1 * 0.8); ctx.stroke();

      ctx.globalAlpha = aS * aSym;
      for (const [kind, X, Y, a] of PARTS) {
        ctx.save(); ctx.translate(X, Y); ctx.rotate(a * RAD);
        ctx.lineWidth = Math.max(0.8, px1 * 1.1);
        for (const [path, fill, st] of SYMBOLS[kind]) {
          if (fill) { ctx.fillStyle = fill; ctx.fill(path); }
          if (st) { ctx.strokeStyle = "rgba(51,51,51,.85)"; ctx.stroke(path); }
        }
        ctx.restore();
      }
      ctx.globalAlpha = aS * aBeam; ctx.strokeStyle = BEAM_RED; ctx.lineWidth = Math.max(1.6, 1.4 * dpr * px1);
      ctx.beginPath(); for (const [a, b, e, f] of BEAM) { ctx.moveTo(a, b); ctx.lineTo(e, f); } ctx.stroke();

      ctx.globalAlpha = aS * aSym;
      const fs = Math.max(12, 10.5 * dpr * px1);
      ctx.font = `600 ${fs}px "Atkinson Hyperlegible Next", sans-serif`; ctx.textAlign = "center"; ctx.textBaseline = "middle";
      ctx.lineWidth = fs * 0.28; ctx.strokeStyle = "#fff"; ctx.fillStyle = "#111";
      for (const part of PARTS) { const [tx, ty] = part[5]; ctx.strokeText(part[4], tx, ty); ctx.fillText(part[4], tx, ty); }
      // legend and scale bar, as in the app's export
      ctx.textAlign = "left"; ctx.lineWidth = fs * 0.1;
      ctx.font = `700 ${fs * 1.35}px "Atkinson Hyperlegible Next", sans-serif`; ctx.fillText("Demo table", 22, 30);
      ctx.font = `400 ${fs}px "Atkinson Hyperlegible Next", sans-serif`; ctx.fillText("780 nm", 62, 54);
      ctx.strokeStyle = BEAM_RED; ctx.lineWidth = Math.max(3, 3.2 * px1); ctx.beginPath(); ctx.moveTo(22, 54); ctx.lineTo(54, 54); ctx.stroke();
      ctx.strokeStyle = "#111"; ctx.lineWidth = Math.max(1.3, 1.2 * px1); ctx.beginPath();
      ctx.moveTo(430, 424); ctx.lineTo(530, 424); ctx.moveTo(430, 417); ctx.lineTo(430, 431); ctx.moveTo(530, 417); ctx.lineTo(530, 431); ctx.stroke();
      ctx.fillText("100 mm", 540, 424);
    }
    ctx.setTransform(1, 0, 0, 1, 0, 0); ctx.globalAlpha = 1;
  }

  size();
  const render = () => { const p = getP(); if (p !== last) draw(p); };
  new ResizeObserver(() => { size(); render(); }).observe(canvas);
  document.fonts?.load('600 12px "Atkinson Hyperlegible Next"').then(() => { last = -1; render(); });
  return render;
}
