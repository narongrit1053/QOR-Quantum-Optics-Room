// Hero bench (top view): a laser hits a kinematic mirror that turns so the reflected beam points at the pointer.
// The mirror normal bisects the reversed incoming beam and the wanted outgoing direction, so the
// reflection angle is always physically correct. Only transforms change per frame.

const M = { x: 500, y: 460 };          // mirror pivot (SVG units)
const VIEW = { w: 800, h: 600 };
const DET = { x0: 638, y0: 118, x1: 682, y1: 162 };
const MIN = -172, MAX = -8;            // outgoing angle range, degrees (up is negative)
const DETECTOR_ANGLE = Math.atan2(140 - M.y, 660 - M.x) * 180 / Math.PI;

const clamp = (v, a, b) => Math.min(b, Math.max(a, v));
const rad = (d) => d * Math.PI / 180;

/** Distance from the mirror to where the outgoing ray leaves `box` (slab method), or null. */
function hitBox(dx, dy, box) {
  let t0 = 0, t1 = Infinity;
  for (const [o, d, lo, hi] of [[M.x, dx, box.x0, box.x1], [M.y, dy, box.y0, box.y1]]) {
    if (Math.abs(d) < 1e-9) { if (o < lo || o > hi) return null; continue; }
    let a = (lo - o) / d, b = (hi - o) / d;
    if (a > b) [a, b] = [b, a];
    t0 = Math.max(t0, a); t1 = Math.min(t1, b);
    if (t0 > t1) return null;
  }
  return t0;
}

/** Distance to the edge of the bench. */
function toEdge(dx, dy) {
  const tx = dx > 0 ? (VIEW.w - M.x) / dx : dx < 0 ? -M.x / dx : Infinity;
  const ty = dy > 0 ? (VIEW.h - M.y) / dy : dy < 0 ? -M.y / dy : Infinity;
  return Math.min(tx, ty);
}

export function initHero() {
  const svg = document.getElementById("bench");
  if (!svg) return;
  const mirror = document.getElementById("mirror");
  const beam = document.getElementById("beam-out");
  const lines = [document.getElementById("beam-halo"), document.getElementById("beam-core")];
  const detector = document.getElementById("detector");
  const rAoi = document.getElementById("r-aoi"), rOut = document.getElementById("r-out"), rPd = document.getElementById("r-pd");
  const hint = document.getElementById("hint");
  const reduced = matchMedia("(prefers-reduced-motion: reduce)").matches;

  let angle = DETECTOR_ANGLE + 34, target = angle;
  let lastHit = null, lastText = "";

  function draw(a) {
    const dx = Math.cos(rad(a)), dy = Math.sin(rad(a));
    const tHit = hitBox(dx, dy, DET);
    const len = tHit ?? toEdge(dx, dy);
    beam.setAttribute("transform", `rotate(${a.toFixed(2)})`);
    for (const l of lines) l.setAttribute("x2", len.toFixed(1));
    // Mirror normal (pointing back at the light) = normalise(out - in), in = (1, 0).
    const normal = Math.atan2(dy, dx - 1) * 180 / Math.PI;
    mirror.setAttribute("transform", `rotate(${(normal - 180).toFixed(2)})`);
    const hit = tHit !== null;
    if (hit !== lastHit) { detector.classList.toggle("hit", hit); rPd.textContent = hit ? "lit" : "dark"; lastHit = hit; }
    // Half the angle between the reversed incoming beam (180°) and the outgoing beam.
    let between = (((180 - a) % 360) + 360) % 360;
    if (between > 180) between = 360 - between;
    const aoi = `${(between / 2).toFixed(1)}°`, out = `${Math.abs(a).toFixed(1)}°`;
    if (aoi + out !== lastText) { rAoi.textContent = aoi; rOut.textContent = out; lastText = aoi + out; }
  }

  if (reduced) {
    hint.lastChild.textContent = " M6 holes, 25 mm pitch. The beam is aimed at the photodiode.";
    draw(DETECTOR_ANGLE);
    return;
  }

  /** Pointer position in SVG units → wanted outgoing angle. */
  function aimAt(clientX, clientY) {
    const ctm = svg.getScreenCTM();
    if (!ctm) return;
    const p = new DOMPoint(clientX, clientY).matrixTransform(ctm.inverse());
    target = clamp(Math.atan2(p.y - M.y, p.x - M.x) * 180 / Math.PI, MIN, MAX);
    if (p.y > M.y) target = p.x > M.x ? MAX : MIN; // below the beam: lie flat on that side
  }

  let visible = true, running = false, sweeping = true, idleTimer = 0, t0 = performance.now();

  function frame(now) {
    if (!visible || document.hidden) { running = false; return; }
    if (sweeping) target = -90 + 62 * Math.sin((now - t0) / 2600);
    angle += (target - angle) * 0.14;
    draw(angle);
    if (sweeping || Math.abs(target - angle) > 0.02) requestAnimationFrame(frame);
    else running = false;
  }
  function wake() {
    if (!running && visible && !document.hidden) { running = true; requestAnimationFrame(frame); }
  }
  function steer(e) {
    sweeping = false;
    aimAt(e.clientX, e.clientY);
    wake();
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => { sweeping = true; t0 = performance.now() - 2600 * Math.asin(clamp((angle + 90) / 62, -1, 1)); wake(); }, 5000);
  }

  // Mouse and pen steer anywhere over the hero; touch steers by dragging on the bench.
  const hero = svg.closest(".hero");
  hero.addEventListener("pointermove", (e) => { if (e.pointerType !== "touch") steer(e); });
  svg.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "touch") { svg.setPointerCapture(e.pointerId); steer(e); }
  });
  svg.addEventListener("pointermove", (e) => { if (e.pointerType === "touch" && svg.hasPointerCapture(e.pointerId)) steer(e); });
  if (matchMedia("(hover: none)").matches) hint.lastChild.textContent = " M6 holes, 25 mm pitch. Drag on the drawing to steer the beam onto the photodiode.";

  new IntersectionObserver(([entry]) => { visible = entry.isIntersecting; wake(); }).observe(svg);
  document.addEventListener("visibilitychange", wake);
  draw(angle);
  wake();
}
