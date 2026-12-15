const PREFLIGHT_CHECKS = {
  clean: [
    { name: 'Blocked beams', detail: '0 obstructions along 6 segments', status: 'ok', label: 'Pass' },
    { name: 'Clear aperture fill (>70%)', detail: 'Max fill 38% at Lens 1', status: 'ok', label: 'Pass' },
    { name: 'Overlapping parts', detail: 'Min post clearance 42.0 mm', status: 'ok', label: 'Pass' },
    { name: 'Beams leaving table', detail: 'All rays terminated on optics', status: 'ok', label: 'Pass' },
    { name: 'Back-reflections into laser', detail: '0 normal-incidence returns', status: 'ok', label: 'Pass' },
    { name: 'Beam-height changes (>1 mm)', detail: 'Flat 75.0 mm plane', status: 'ok', label: 'Pass' },
  ],
  fault: [
    { name: 'Blocked beams', detail: 'Post 3 clips M1 -> BS1 ray', status: 'fail', label: 'Blocked' },
    { name: 'Clear aperture fill (>70%)', detail: '84% fill at Output Collimator', status: 'warn', label: '84% Fill' },
    { name: 'Overlapping parts', detail: 'HWP base overlaps BS mount', status: 'fail', label: 'Clash' },
    { name: 'Beams leaving table', detail: 'BS1 leak exits +Z edge', status: 'warn', label: 'Exits edge' },
    { name: 'Back-reflections into laser', detail: 'Flat window returns 4% to diode', status: 'fail', label: 'Return' },
    { name: 'Beam-height changes (>1 mm)', detail: 'M2 pitch shifts +2.4 mm', status: 'warn', label: '+2.4 mm' },
  ],
};

const CODING_AGENTS = [
  { id: 'claude-code', label: 'Claude Code' },
  { id: 'claude-desktop', label: 'Claude desktop app' },
  { id: 'codex-cli', label: 'Codex CLI' },
  { id: 'gemini-cli', label: 'Gemini CLI' },
  { id: 'antigravity', label: 'Antigravity' },
  { id: 'cursor', label: 'Cursor' },
  { id: 'copilot-cli', label: 'GitHub Copilot CLI' },
  { id: 'windsurf', label: 'Windsurf' },
  { id: 'devin-cli', label: 'Devin CLI' },
  { id: 'vscode', label: 'VS Code' },
  { id: 'trae', label: 'Trae' },
  { id: 'opencode', label: 'opencode' },
  { id: 'hermes-agent', label: 'Hermes Agent' },
];

function setTabPair(activeBtn, inactiveBtn, showEl, hideEl) {
  activeBtn.setAttribute('aria-pressed', 'true');
  inactiveBtn.setAttribute('aria-pressed', 'false');
  showEl.hidden = false;
  hideEl.hidden = true;
}

function renderPreflight(listEl, mode) {
  listEl.replaceChildren();
  const items = PREFLIGHT_CHECKS[mode] || PREFLIGHT_CHECKS.clean;

  for (const item of items) {
    const li = document.createElement('li');
    li.className = 'check-item';

    const left = document.createElement('span');
    const title = document.createElement('strong');
    title.textContent = item.name;
    const sep = document.createTextNode(' — ' + item.detail);
    left.append(title, sep);

    const pill = document.createElement('span');
    pill.className = `status-pill status-${item.status}`;
    pill.textContent = item.label;

    li.append(left, pill);
    listEl.append(li);
  }
}

function initCopyButtons() {
  document.addEventListener('click', async (event) => {
    const btn = event.target.closest('.copy-btn');
    if (!btn) return;

    const text = btn.getAttribute('data-copy') || '';
    if (!text) return;

    let copied = false;
    if (navigator.clipboard && typeof navigator.clipboard.writeText === 'function') {
      try {
        await navigator.clipboard.writeText(text);
        copied = true;
      } catch {
        copied = false;
      }
    }

    if (!copied) {
      const area = document.createElement('textarea');
      area.value = text;
      area.setAttribute('readonly', '');
      area.className = 'sr-only';
      document.body.append(area);
      area.select();
      try {
        copied = document.execCommand('copy');
      } catch {
        copied = false;
      }
      area.remove();
    }

    const original = btn.textContent;
    btn.textContent = copied ? 'Copied' : 'Select';
    btn.classList.toggle('is-copied', copied);
    window.setTimeout(() => {
      btn.textContent = original;
      btn.classList.remove('is-copied');
    }, 1600);
  });
}

function initBeamTools() {
  const lens = document.getElementById('tool-lens');
  const bs = document.getElementById('tool-bs');
  const lensVal = document.getElementById('tool-lens-val');
  const bsVal = document.getElementById('tool-bs-val');
  const path = document.getElementById('beam-envelope-path');
  const label = document.getElementById('beam-profile-label');
  if (!lens || !bs || !path || !label) return;

  const halfIn = 26;
  const yCenter = 70;
  const radiusAt = (focalMm, distMm) => {
    if (Math.abs(focalMm) < 5) return halfIn;
    if (focalMm > 0) {
      const ratio = Math.abs(1 - distMm / focalMm);
      return Math.min(34, Math.max(5, halfIn * Math.max(0.24, ratio)));
    }
    const ratio = 1 + distMm / Math.abs(focalMm);
    return Math.min(38, Math.max(halfIn, halfIn * ratio * 0.55));
  };

  const update = () => {
    const focalMm = Number(lens.value);
    const reflectPct = Number(bs.value);
    const focusMatch = focalMm > 0 ? Math.exp(-Math.pow((focalMm - 150) / 140, 2)) : 0.25;
    const coupling = (reflectPct * 0.99 * focusMatch).toFixed(1);
    const rM2 = radiusAt(focalMm, 325);
    const rFiber = radiusAt(focalMm, 650);

    path.setAttribute('d', [
      `M24 ${yCenter - halfIn}`,
      `L60 ${yCenter - halfIn}`,
      `L250 ${(yCenter - rM2).toFixed(1)}`,
      `L420 ${(yCenter - rFiber).toFixed(1)}`,
      `L420 ${(yCenter + rFiber).toFixed(1)}`,
      `L250 ${(yCenter + rM2).toFixed(1)}`,
      `L60 ${yCenter + halfIn}`,
      `L24 ${yCenter + halfIn} Z`,
    ].join(' '));
    label.textContent = `f = ${focalMm} mm · Modeled coupling ${coupling}%`;
    if (lensVal) lensVal.textContent = `${focalMm} mm`;
    if (bsVal) bsVal.textContent = `${reflectPct}%`;
  };

  lens.addEventListener('input', update);
  bs.addEventListener('input', update);
  update();
}

export function initFeatureShowcases() {
  initCopyButtons();

  // 1. Setup Preflight
  const preflightList = document.getElementById('preflight-list');
  const cleanBtn = document.getElementById('preflight-clean-btn');
  const faultBtn = document.getElementById('preflight-fault-btn');
  if (preflightList && cleanBtn && faultBtn) {
    renderPreflight(preflightList, 'clean');
    cleanBtn.addEventListener('click', () => {
      cleanBtn.setAttribute('aria-pressed', 'true');
      faultBtn.setAttribute('aria-pressed', 'false');
      renderPreflight(preflightList, 'clean');
    });
    faultBtn.addEventListener('click', () => {
      faultBtn.setAttribute('aria-pressed', 'true');
      cleanBtn.setAttribute('aria-pressed', 'false');
      renderPreflight(preflightList, 'fault');
    });
  }

  // 2. Beam tools: editable lens focal length and beamsplitter reflect ratio
  initBeamTools();

  // 3. Top-View SVG Export toggles and part readout
  const bindToggle = (btnId, targetId) => {
    const btn = document.getElementById(btnId);
    const target = document.getElementById(targetId);
    if (!btn || !target) return;
    btn.addEventListener('click', () => {
      const next = btn.getAttribute('aria-pressed') !== 'true';
      btn.setAttribute('aria-pressed', String(next));
      target.setAttribute('opacity', next ? '1' : '0');
    });
  };
  bindToggle('svg-toggle-dims', 'topview-dims-group');
  bindToggle('svg-toggle-grid', 'topview-grid-rect');
  bindToggle('svg-toggle-beam', 'topview-beam-group');

  const readout = document.getElementById('topview-readout');
  const idle = readout ? readout.textContent : '';
  for (const part of document.querySelectorAll('#topview-svg .tv-part')) {
    const show = () => {
      if (readout) readout.textContent = part.getAttribute('data-info') || idle;
      part.classList.add('is-active');
    };
    const hide = () => {
      if (readout) readout.textContent = idle;
      part.classList.remove('is-active');
    };
    part.addEventListener('pointerenter', show);
    part.addEventListener('pointerleave', hide);
    part.addEventListener('focus', show);
    part.addEventListener('blur', hide);
  }

  // 4. BOM Table / Safe CSV toggle
  const bomTableBtn = document.getElementById('bom-table-btn');
  const bomCsvBtn = document.getElementById('bom-csv-btn');
  const bomTableWrap = document.getElementById('bom-table-wrap');
  const bomCsvPre = document.getElementById('bom-csv-pre');
  if (bomTableBtn && bomCsvBtn && bomTableWrap && bomCsvPre) {
    bomTableBtn.addEventListener('click', () => setTabPair(bomTableBtn, bomCsvBtn, bomTableWrap, bomCsvPre));
    bomCsvBtn.addEventListener('click', () => setTabPair(bomCsvBtn, bomTableBtn, bomCsvPre, bomTableWrap));
  }

  // 7. Quantum Modes JSON / QuTiP toggle
  const modesJsonBtn = document.getElementById('modes-json-btn');
  const modesPyBtn = document.getElementById('modes-py-btn');
  const modesJsonPre = document.getElementById('modes-json-pre');
  const modesPyPre = document.getElementById('modes-py-pre');
  if (modesJsonBtn && modesPyBtn && modesJsonPre && modesPyPre) {
    modesJsonBtn.addEventListener('click', () => setTabPair(modesJsonBtn, modesPyBtn, modesJsonPre, modesPyPre));
    modesPyBtn.addEventListener('click', () => setTabPair(modesPyBtn, modesJsonBtn, modesPyPre, modesJsonPre));
  }

  // 8. AI Agent MCP Bridge (13 agents)
  const chipsContainer = document.getElementById('agent-chips');
  const agentCliCode = document.getElementById('agent-cli-code');
  const agentCopyBtn = document.getElementById('agent-copy-btn');
  if (chipsContainer && agentCliCode && agentCopyBtn) {
    CODING_AGENTS.forEach((agent, idx) => {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'agent-chip';
      btn.textContent = agent.label;
      btn.setAttribute('aria-pressed', idx === 0 ? 'true' : 'false');
      btn.addEventListener('click', () => {
        for (const sibling of chipsContainer.querySelectorAll('.agent-chip')) {
          sibling.setAttribute('aria-pressed', sibling === btn ? 'true' : 'false');
        }
        const cmd = `labsetup-cli agents install --target ${agent.id}`;
        agentCliCode.textContent = cmd;
        agentCopyBtn.setAttribute('data-copy', cmd);
      });
      chipsContainer.append(btn);
    });
  }
}
