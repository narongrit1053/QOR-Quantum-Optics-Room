import { mountHeroBench } from './hero-bench.js';
import { initFeatureShowcases } from './features.js';

const BEAM_HEIGHT_MM = 75;
const M2_YAW0_DEG = 0.55;
const M2_PITCH0_DEG = -0.32;
const M2_TO_TARGET_MM = 325;

const clamp = (v, lo, hi) => Math.min(hi, Math.max(lo, v));
const rad = (deg) => (deg * Math.PI) / 180;

function initMobileNav() {
  const toggle = document.getElementById('nav-toggle');
  const nav = document.getElementById('primary-nav');
  if (!toggle || !nav) return;

  const setOpen = (open) => {
    toggle.setAttribute('aria-expanded', String(open));
    nav.classList.toggle('is-open', open);
  };

  toggle.addEventListener('click', () => {
    setOpen(toggle.getAttribute('aria-expanded') !== 'true');
  });

  nav.addEventListener('click', (event) => {
    if (event.target.closest('a')) setOpen(false);
  });

  document.addEventListener('keydown', (event) => {
    if (event.key === 'Escape' && toggle.getAttribute('aria-expanded') === 'true') {
      setOpen(false);
      toggle.focus();
    }
  });
}

// Mirrors the bench's own coupling model so the readout stays live while sliders move.
function modelCouplingPct(hwpDeg, splitPct, aimed) {
  const split = clamp(splitPct / 100, 0.1, 0.9);
  const hwpMod = Math.cos(rad(hwpDeg * 2)) ** 2;
  const reflected = clamp(split * (0.25 + 0.75 * hwpMod), 0.05, 0.95);
  const lateralMm = aimed
    ? 0
    : Math.hypot(Math.tan(rad(M2_YAW0_DEG)) * M2_TO_TARGET_MM, Math.tan(rad(M2_PITCH0_DEG)) * M2_TO_TARGET_MM);
  const align = Math.exp(-((lateralMm / 3.2) ** 2));
  return reflected * 100 * 0.99 * align;
}

function initHero() {
  const stage = document.getElementById('hero-bench-stage');
  if (!stage) return;

  const hwp = document.getElementById('hud-hwp');
  const hwpVal = document.getElementById('hud-hwp-val');
  const pbs = document.getElementById('hud-pbs');
  const pbsVal = document.getElementById('hud-pbs-val');
  const aimBtn = document.getElementById('hud-aim');
  const resetBtn = document.getElementById('hud-reset');
  const heightEl = document.getElementById('hud-beam-height');
  const couplingEl = document.getElementById('hud-coupling');
  const selectionEl = document.getElementById('hud-selection');
  const idleText = selectionEl ? selectionEl.textContent : '';
  const heightText = `${BEAM_HEIGHT_MM.toFixed(1)} mm`;

  let aimed = false;
  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;

  let bench = null;
  try {
    bench = mountHeroBench(stage, {
      reducedMotion,
      onSelectOptic(info) {
        if (!selectionEl || !info) return;
        selectionEl.textContent = `${info.name} · ${info.beamHeightMm.toFixed(1)} mm`;
        if (info.id === 'collimator1' && typeof info.params?.couplingPct === 'number' && couplingEl) {
          couplingEl.textContent = `${info.params.couplingPct.toFixed(1)}%`;
        }
      },
      onBeamHover(info) {
        if (heightEl) heightEl.textContent = info ? `${info.beamHeightMm.toFixed(1)} mm` : heightText;
        if (selectionEl) {
          selectionEl.textContent = info
            ? `${info.segmentId} · ${Math.round(info.powerRatio * 100)}% power`
            : idleText;
        }
      },
    });
  } catch {
    bench = null;
  }

  if (bench) {
    const fallback = stage.querySelector('.hero-fallback');
    if (fallback) fallback.classList.add('is-hidden');
  }

  const sync = () => {
    const angle = Number(hwp ? hwp.value : 22.5);
    const split = Number(pbs ? pbs.value : 50);
    if (hwpVal) hwpVal.textContent = `${angle}°`;
    if (pbsVal) pbsVal.textContent = `${split}%`;
    if (couplingEl) couplingEl.textContent = `${modelCouplingPct(angle, split, aimed).toFixed(1)}%`;
  };

  if (hwp) {
    hwp.addEventListener('input', () => {
      if (bench) bench.setOpticParam('hwp1', 'angleDeg', Number(hwp.value));
      sync();
    });
  }

  if (pbs) {
    pbs.addEventListener('input', () => {
      if (bench) bench.setOpticParam('pbs1', 'reflectance', Number(pbs.value) / 100);
      sync();
    });
  }

  if (aimBtn) {
    aimBtn.addEventListener('click', () => {
      aimed = true;
      const result = bench ? bench.aimMirror('collimator1') : null;
      sync();
      if (result && typeof result.couplingPct === 'number' && couplingEl) {
        couplingEl.textContent = `${result.couplingPct.toFixed(1)}%`;
      }
      if (selectionEl) selectionEl.textContent = 'Mirror 2 aimed to 0.01 mm';
    });
  }

  if (resetBtn) {
    resetBtn.addEventListener('click', () => {
      if (bench) bench.resetView();
      if (selectionEl) selectionEl.textContent = idleText;
    });
  }

  sync();
}

initMobileNav();
initHero();
initFeatureShowcases();
