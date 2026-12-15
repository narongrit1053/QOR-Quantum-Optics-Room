import * as THREE from './vendor/three.module.min.js';
import { OrbitControls } from './vendor/OrbitControls.js';

const MM_TO_WORLD = 0.01;
const WAVELENGTH_NM = 780;
const TABLE_WIDTH_MM = 1500;
const TABLE_DEPTH_MM = 900;
const TABLE_THICKNESS_MM = 60;
const HOLE_SPACING_MM = 25;

const clamp = (v, min, max) => Math.min(max, Math.max(min, v));

function createBreadboardTexture() {
  const cols = TABLE_WIDTH_MM / HOLE_SPACING_MM;
  const rows = TABLE_DEPTH_MM / HOLE_SPACING_MM;
  const pxPerCell = 24;
  const canvas = document.createElement('canvas');
  canvas.width = cols * pxPerCell;
  canvas.height = rows * pxPerCell;
  const ctx = canvas.getContext('2d');

  ctx.fillStyle = '#141923';
  ctx.fillRect(0, 0, canvas.width, canvas.height);

  ctx.strokeStyle = 'rgba(255, 255, 255, 0.015)';
  ctx.lineWidth = 1;
  for (let y = 0; y < canvas.height; y += 3) {
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(canvas.width, y);
    ctx.stroke();
  }

  ctx.strokeStyle = 'rgba(130, 160, 210, 0.06)';
  ctx.lineWidth = 1;
  for (let c = 1; c < cols; c++) {
    const x = c * pxPerCell;
    ctx.beginPath();
    ctx.moveTo(x, 0);
    ctx.lineTo(x, canvas.height);
    ctx.stroke();
  }
  for (let r = 1; r < rows; r++) {
    const y = r * pxPerCell;
    ctx.beginPath();
    ctx.moveTo(0, y);
    ctx.lineTo(canvas.width, y);
    ctx.stroke();
  }

  for (let c = 1; c < cols; c++) {
    for (let r = 1; r < rows; r++) {
      const cx = c * pxPerCell;
      const cy = r * pxPerCell;
      ctx.fillStyle = '#252d3d';
      ctx.beginPath();
      ctx.arc(cx, cy, 4.2, 0, Math.PI * 2);
      ctx.fill();

      ctx.fillStyle = '#07090d';
      ctx.beginPath();
      ctx.arc(cx, cy, 2.7, 0, Math.PI * 2);
      ctx.fill();
    }
  }

  const texture = new THREE.CanvasTexture(canvas);
  texture.colorSpace = THREE.SRGBColorSpace;
  texture.wrapS = THREE.ClampToEdgeWrapping;
  texture.wrapT = THREE.ClampToEdgeWrapping;
  return texture;
}

function createBeamGlowTexture() {
  const size = 64;
  const canvas = document.createElement('canvas');
  canvas.width = size;
  canvas.height = size;
  const ctx = canvas.getContext('2d');
  const grad = ctx.createRadialGradient(size / 2, size / 2, 0, size / 2, size / 2, size / 2);
  grad.addColorStop(0, 'rgba(255, 70, 95, 0.95)');
  grad.addColorStop(0.35, 'rgba(255, 35, 65, 0.45)');
  grad.addColorStop(1, 'rgba(255, 20, 50, 0.0)');
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, size, size);
  const tex = new THREE.CanvasTexture(canvas);
  tex.colorSpace = THREE.SRGBColorSpace;
  return tex;
}

function buildPostAssembly(heightMm, mats) {
  const group = new THREE.Group();
  const h = heightMm * MM_TO_WORLD;

  const base = new THREE.Mesh(new THREE.CylinderGeometry(0.24, 0.26, 0.08, 24), mats.darkAnodized);
  base.position.y = 0.04;
  group.add(base);

  const holderH = Math.max(0.2, h * 0.42);
  const holder = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.11, holderH, 20), mats.darkAnodized);
  holder.position.y = 0.08 + holderH / 2;
  group.add(holder);

  const screw = new THREE.Mesh(new THREE.CylinderGeometry(0.035, 0.035, 0.1, 12), mats.brass);
  screw.rotation.z = Math.PI / 2;
  screw.position.set(0.12, 0.08 + holderH * 0.72, 0);
  group.add(screw);

  const postH = Math.max(0.16, h - 0.12);
  const post = new THREE.Mesh(new THREE.CylinderGeometry(0.062, 0.062, postH, 20), mats.steel);
  post.position.y = 0.08 + postH / 2;
  group.add(post);

  return group;
}

function buildLaserAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  const y = beamHeightMm * MM_TO_WORLD;

  const base = new THREE.Mesh(new THREE.BoxGeometry(1.3, 0.14, 0.68), mats.darkAnodized);
  base.position.y = 0.07;
  group.add(base);

  const pedH = Math.max(0.2, y - 0.34);
  const pedestal = new THREE.Mesh(new THREE.BoxGeometry(1.05, pedH, 0.52), mats.darkAnodized);
  pedestal.position.y = 0.14 + pedH / 2;
  group.add(pedestal);

  const head = new THREE.Mesh(new THREE.BoxGeometry(1.16, 0.44, 0.48), mats.slateAnodized);
  head.position.y = y;
  group.add(head);

  for (let i = -3; i <= 3; i++) {
    const fin = new THREE.Mesh(new THREE.BoxGeometry(0.04, 0.48, 0.52), mats.darkAnodized);
    fin.position.set(i * 0.14, y, 0);
    group.add(fin);
  }

  const barrel = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.12, 0.24, 24), mats.brass);
  barrel.rotation.z = Math.PI / 2;
  barrel.position.set(0.68, y, 0);
  group.add(barrel);

  const emitter = new THREE.Mesh(
    new THREE.CylinderGeometry(0.045, 0.045, 0.02, 16),
    new THREE.MeshBasicMaterial({ color: 0xff3355 })
  );
  emitter.rotation.z = Math.PI / 2;
  emitter.position.set(0.805, y, 0);
  group.add(emitter);

  return { group };
}

function buildKinematicMirrorAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  group.add(buildPostAssembly(beamHeightMm - 18, mats));

  const pivot = new THREE.Group();
  pivot.position.y = beamHeightMm * MM_TO_WORLD;
  group.add(pivot);

  const backPlate = new THREE.Mesh(new THREE.BoxGeometry(0.38, 0.38, 0.06), mats.darkAnodized);
  backPlate.position.z = -0.09;
  pivot.add(backPlate);

  const screwA = new THREE.Mesh(new THREE.CylinderGeometry(0.032, 0.032, 0.14, 12), mats.brass);
  screwA.rotation.x = Math.PI / 2;
  screwA.position.set(0.12, 0.12, -0.14);
  pivot.add(screwA);

  const screwB = new THREE.Mesh(new THREE.CylinderGeometry(0.032, 0.032, 0.14, 12), mats.brass);
  screwB.rotation.x = Math.PI / 2;
  screwB.position.set(-0.12, -0.12, -0.14);
  pivot.add(screwB);

  const mirrorCell = new THREE.Group();
  pivot.add(mirrorCell);

  const ring = new THREE.Mesh(new THREE.CylinderGeometry(0.18, 0.18, 0.06, 28), mats.slateAnodized);
  ring.rotation.x = Math.PI / 2;
  mirrorCell.add(ring);

  const optic = new THREE.Mesh(new THREE.CylinderGeometry(0.145, 0.145, 0.065, 28), mats.mirrorSurface);
  optic.rotation.x = Math.PI / 2;
  optic.position.z = 0.005;
  mirrorCell.add(optic);

  return { group, mirrorCell };
}

function buildBeamSplitterAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  group.add(buildPostAssembly(beamHeightMm - 20, mats));

  const platform = new THREE.Mesh(new THREE.BoxGeometry(0.38, 0.06, 0.38), mats.darkAnodized);
  platform.position.y = beamHeightMm * MM_TO_WORLD - 0.18;
  group.add(platform);

  const cubeGroup = new THREE.Group();
  cubeGroup.position.y = beamHeightMm * MM_TO_WORLD;
  cubeGroup.rotation.y = Math.PI / 4;
  group.add(cubeGroup);

  cubeGroup.add(new THREE.Mesh(new THREE.BoxGeometry(0.28, 0.28, 0.28), mats.glassOptic));

  const diag = new THREE.Mesh(new THREE.PlaneGeometry(0.38, 0.27), mats.splitterCoating);
  diag.rotation.y = Math.PI / 2;
  cubeGroup.add(diag);

  const cap = new THREE.Mesh(new THREE.BoxGeometry(0.31, 0.04, 0.31), mats.darkAnodized);
  cap.position.y = 0.16;
  cubeGroup.add(cap);

  return { group };
}

function buildRotationStageAssembly(beamHeightMm, mats, axis = 'z') {
  const group = new THREE.Group();
  group.add(buildPostAssembly(beamHeightMm - 20, mats));

  const holder = new THREE.Group();
  holder.position.y = beamHeightMm * MM_TO_WORLD;
  if (axis === 'x') holder.rotation.y = Math.PI / 2;
  group.add(holder);

  const outerRing = new THREE.Mesh(new THREE.TorusGeometry(0.2, 0.036, 16, 32), mats.darkAnodized);
  holder.add(outerRing);

  const rotor = new THREE.Group();
  holder.add(rotor);

  const innerRing = new THREE.Mesh(new THREE.TorusGeometry(0.155, 0.018, 12, 28), mats.brass);
  rotor.add(innerRing);

  const tab = new THREE.Mesh(new THREE.BoxGeometry(0.035, 0.07, 0.04), mats.brass);
  tab.position.y = 0.21;
  rotor.add(tab);

  const glass = new THREE.Mesh(new THREE.CylinderGeometry(0.15, 0.15, 0.04, 28), mats.glassOptic);
  glass.rotation.x = Math.PI / 2;
  rotor.add(glass);

  return { group, rotor };
}

function buildLensAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  group.add(buildPostAssembly(beamHeightMm - 20, mats));

  const holder = new THREE.Group();
  holder.position.y = beamHeightMm * MM_TO_WORLD;
  holder.rotation.y = Math.PI / 2;
  group.add(holder);

  holder.add(new THREE.Mesh(new THREE.TorusGeometry(0.18, 0.032, 16, 32), mats.darkAnodized));

  const glass = new THREE.Mesh(new THREE.CylinderGeometry(0.16, 0.16, 0.05, 28), mats.glassOptic);
  glass.rotation.x = Math.PI / 2;
  holder.add(glass);

  return { group };
}

function buildFiberCouplerAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  const y = beamHeightMm * MM_TO_WORLD;
  group.add(buildPostAssembly(beamHeightMm - 18, mats));

  const head = new THREE.Group();
  head.position.y = y;
  group.add(head);

  head.add(new THREE.Mesh(new THREE.BoxGeometry(0.34, 0.34, 0.22), mats.darkAnodized));

  const barrel = new THREE.Mesh(new THREE.CylinderGeometry(0.09, 0.105, 0.26, 24), mats.steel);
  barrel.rotation.x = Math.PI / 2;
  barrel.position.z = 0.18;
  head.add(barrel);

  const ferrule = new THREE.Mesh(new THREE.CylinderGeometry(0.045, 0.045, 0.14, 16), mats.brass);
  ferrule.rotation.x = Math.PI / 2;
  ferrule.position.z = -0.16;
  head.add(ferrule);

  const curve = new THREE.CatmullRomCurve3([
    new THREE.Vector3(0, y, -0.22),
    new THREE.Vector3(0.08, y - 0.16, -0.58),
    new THREE.Vector3(0.35, 0.14, -0.85),
    new THREE.Vector3(0.9, 0.04, -1.05),
  ]);
  group.add(new THREE.Mesh(new THREE.TubeGeometry(curve, 24, 0.02, 8, false), mats.fiberJacket));

  return { group };
}

function buildPhotodiodeAssembly(beamHeightMm, mats) {
  const group = new THREE.Group();
  group.add(buildPostAssembly(beamHeightMm - 18, mats));

  const head = new THREE.Group();
  head.position.y = beamHeightMm * MM_TO_WORLD;
  group.add(head);

  const body = new THREE.Mesh(new THREE.CylinderGeometry(0.17, 0.17, 0.24, 24), mats.slateAnodized);
  body.rotation.x = Math.PI / 2;
  head.add(body);

  const sensor = new THREE.Mesh(new THREE.CylinderGeometry(0.11, 0.11, 0.03, 20), mats.sensorSurface);
  sensor.rotation.x = Math.PI / 2;
  sensor.position.z = -0.125;
  head.add(sensor);

  return { group };
}

function tagOpticHitMeshes(root, opticId, hitTargets) {
  root.traverse((obj) => {
    if (obj.isMesh) {
      obj.userData.opticId = opticId;
      hitTargets.push(obj);
    }
  });
}

function createBenchInstance(container, options = {}, mode = 'polarization') {
  if (!container || typeof window === 'undefined') return null;

  let renderer;
  try {
    renderer = new THREE.WebGLRenderer({
      antialias: true,
      alpha: true,
      powerPreference: 'high-performance',
    });
  } catch {
    return null;
  }

  if (!renderer || !renderer.getContext()) {
    if (renderer) renderer.dispose();
    return null;
  }

  const beamHeightMm = mode === 'polarization' ? 75.0 : 100.0;
  const onSelectOptic = typeof options.onSelectOptic === 'function' ? options.onSelectOptic : null;
  const onBeamHover = typeof options.onBeamHover === 'function' ? options.onBeamHover : null;

  const mediaQuery = window.matchMedia ? window.matchMedia('(prefers-reduced-motion: reduce)') : null;
  let reducedMotion =
    typeof options.reducedMotion === 'boolean'
      ? options.reducedMotion
      : Boolean(mediaQuery && mediaQuery.matches);

  const width = Math.max(container.clientWidth || 800, 1);
  const height = Math.max(container.clientHeight || 500, 1);

  renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
  renderer.setSize(width, height, false);
  renderer.toneMapping = THREE.ACESFilmicToneMapping;
  renderer.toneMappingExposure = 1.12;
  renderer.domElement.style.display = 'block';
  renderer.domElement.style.width = '100%';
  renderer.domElement.style.height = '100%';
  container.appendChild(renderer.domElement);

  const scene = new THREE.Scene();

  const camera = new THREE.PerspectiveCamera(38, width / height, 0.1, 80);
  const defaultCameraPos = new THREE.Vector3(8.4, 7.2, 9.6);
  const defaultTarget = new THREE.Vector3(0.0, 0.65, 0.15);
  camera.position.copy(defaultCameraPos);

  const controls = new OrbitControls(camera, renderer.domElement);
  controls.target.copy(defaultTarget);
  controls.enableDamping = true;
  controls.dampingFactor = 0.07;
  controls.enableZoom = false;
  controls.minPolarAngle = 0.16;
  controls.maxPolarAngle = Math.PI * 0.45;
  controls.minDistance = 5.5;
  controls.maxDistance = 24;
  // OrbitControls forces touch-action:none; let vertical swipes scroll the page.
  renderer.domElement.style.touchAction = 'pan-y';
  controls.update();

  scene.add(new THREE.HemisphereLight(0xdbeafe, 0x0f172a, 1.05));

  const keyLight = new THREE.DirectionalLight(0xffffff, 1.85);
  keyLight.position.set(7, 12, 8);
  scene.add(keyLight);

  const rimLight = new THREE.DirectionalLight(0x60a5fa, 0.85);
  rimLight.position.set(-9, 6, -7);
  scene.add(rimLight);

  const fillLight = new THREE.DirectionalLight(0xfda4af, 0.35);
  fillLight.position.set(0, 4, -10);
  scene.add(fillLight);

  const breadboardTex = createBreadboardTexture();
  breadboardTex.anisotropy = Math.min(8, renderer.capabilities.getMaxAnisotropy());
  const beamGlowTex = createBeamGlowTexture();

  const mats = {
    darkAnodized: new THREE.MeshStandardMaterial({ color: 0x1e2430, metalness: 0.72, roughness: 0.38 }),
    slateAnodized: new THREE.MeshStandardMaterial({ color: 0x2c3547, metalness: 0.68, roughness: 0.34 }),
    steel: new THREE.MeshStandardMaterial({ color: 0xcbd5e1, metalness: 0.88, roughness: 0.22 }),
    brass: new THREE.MeshStandardMaterial({ color: 0xd4a448, metalness: 0.84, roughness: 0.28 }),
    mirrorSurface: new THREE.MeshStandardMaterial({ color: 0x93c5fd, metalness: 0.96, roughness: 0.06 }),
    glassOptic: new THREE.MeshPhysicalMaterial({
      color: 0xbae6fd,
      metalness: 0.05,
      roughness: 0.06,
      transparent: true,
      opacity: 0.42,
    }),
    splitterCoating: new THREE.MeshBasicMaterial({
      color: 0x38bdf8,
      transparent: true,
      opacity: 0.28,
      side: THREE.DoubleSide,
    }),
    fiberJacket: new THREE.MeshStandardMaterial({ color: 0xfacc15, metalness: 0.1, roughness: 0.5 }),
    sensorSurface: new THREE.MeshStandardMaterial({ color: 0x1d4ed8, metalness: 0.5, roughness: 0.18 }),
  };

  const tableW = TABLE_WIDTH_MM * MM_TO_WORLD;
  const tableD = TABLE_DEPTH_MM * MM_TO_WORLD;
  const tableH = TABLE_THICKNESS_MM * MM_TO_WORLD;
  const tableTopMat = new THREE.MeshStandardMaterial({
    map: breadboardTex,
    metalness: 0.55,
    roughness: 0.45,
  });
  const tableSideMat = new THREE.MeshStandardMaterial({
    color: 0x1a202c,
    metalness: 0.7,
    roughness: 0.35,
  });
  const breadboard = new THREE.Mesh(new THREE.BoxGeometry(tableW, tableH, tableD), [
    tableSideMat,
    tableSideMat,
    tableTopMat,
    tableSideMat,
    tableSideMat,
    tableSideMat,
  ]);
  breadboard.position.y = -tableH / 2;
  scene.add(breadboard);

  const rimFrame = new THREE.LineSegments(
    new THREE.EdgesGeometry(new THREE.BoxGeometry(tableW + 0.01, tableH + 0.01, tableD + 0.01)),
    new THREE.LineBasicMaterial({ color: 0x334155, transparent: true, opacity: 0.7 })
  );
  rimFrame.position.copy(breadboard.position);
  scene.add(rimFrame);

  const selectionRing = new THREE.Mesh(
    new THREE.RingGeometry(0.32, 0.38, 32),
    new THREE.MeshBasicMaterial({
      color: 0x38bdf8,
      transparent: true,
      opacity: 0.85,
      side: THREE.DoubleSide,
    })
  );
  selectionRing.rotation.x = -Math.PI / 2;
  selectionRing.position.y = 0.008;
  selectionRing.visible = false;
  scene.add(selectionRing);

  const opticHitTargets = [];
  const optics = {};

  function registerOptic(id, name, kind, xMm, zMm, assembly, params = {}) {
    assembly.group.position.set(xMm * MM_TO_WORLD, 0, zMm * MM_TO_WORLD);
    scene.add(assembly.group);
    tagOpticHitMeshes(assembly.group, id, opticHitTargets);
    optics[id] = {
      id,
      name,
      kind,
      xMm,
      zMm,
      beamHeightMm,
      params: { ...params },
      ...assembly,
    };
  }

  registerOptic('laser', '780 nm Diode Laser', 'source', -550, -200, buildLaserAssembly(beamHeightMm, mats), {
    wavelengthNm: WAVELENGTH_NM,
    powerMw: 50,
  });

  const m1Asm = buildKinematicMirrorAssembly(beamHeightMm, mats);
  m1Asm.group.rotation.y = -Math.PI / 4;
  registerOptic('m1', 'Kinematic Mirror 1', 'mirror', -150, -200, m1Asm, {
    yawOffsetDeg: 0,
    pitchOffsetDeg: 0,
  });

  const m2Asm = buildKinematicMirrorAssembly(beamHeightMm, mats);
  m2Asm.group.rotation.y = (-3 * Math.PI) / 4;
  registerOptic('m2', 'Kinematic Mirror 2', 'mirror', 450, 125, m2Asm, {
    yawOffsetDeg: 0.55,
    pitchOffsetDeg: -0.32,
  });

  if (mode === 'polarization') {
    registerOptic('hwp1', 'Half-Wave Plate', 'waveplate', -150, -25, buildRotationStageAssembly(beamHeightMm, mats, 'z'), {
      angleDeg: 22.5,
    });
    registerOptic('pbs1', 'Polarizing Beamsplitter', 'beamsplitter', -150, 125, buildBeamSplitterAssembly(beamHeightMm, mats), {
      reflectance: 0.5,
      splitRatio: 0.5,
    });
    registerOptic('collimator1', 'Output Fiber Collimator', 'collimator', 450, -200, buildFiberCouplerAssembly(beamHeightMm, mats), {
      couplingPct: 0,
      alignmentErrorMm: 0,
    });
  } else {
    registerOptic('bs1', '50:50 Beam Splitter', 'beamsplitter', -150, 125, buildBeamSplitterAssembly(beamHeightMm, mats), {
      reflectance: 0.5,
    });
    registerOptic('lens1', 'Plano-Convex Lens', 'lens', 125, 125, buildLensAssembly(beamHeightMm, mats), {
      focalLengthMm: 150,
    });
    registerOptic('fiber1', 'Output Fiber Coupler', 'fiber', 450, -200, buildFiberCouplerAssembly(beamHeightMm, mats), {
      couplingPct: 0,
      alignmentErrorMm: 0,
    });
    registerOptic('pd1', 'Photodiode', 'detector', -150, 325, buildPhotodiodeAssembly(beamHeightMm, mats), {
      powerRatio: 0.5,
    });
  }

  const beamGroup = new THREE.Group();
  scene.add(beamGroup);
  let beamHitTargets = [];
  let beamGlowMaterials = [];
  const beamCoreMatBase = new THREE.MeshBasicMaterial({ color: 0xffd5dc });

  function addBeamSegment(segmentId, startVec, endVec, rStart, rEnd, powerRatio) {
    const dir = new THREE.Vector3().subVectors(endVec, startVec);
    const len = dir.length();
    if (len < 0.001) return;

    const mid = new THREE.Vector3().addVectors(startVec, endVec).multiplyScalar(0.5);
    const quat = new THREE.Quaternion().setFromUnitVectors(
      new THREE.Vector3(0, 1, 0),
      dir.clone().normalize()
    );

    const coreMat = beamCoreMatBase.clone();
    coreMat.transparent = true;
    coreMat.opacity = clamp(0.45 + powerRatio * 0.55, 0.3, 1.0);

    const coreMesh = new THREE.Mesh(new THREE.CylinderGeometry(rEnd, rStart, len, 12, 1, true), coreMat);
    coreMesh.position.copy(mid);
    coreMesh.quaternion.copy(quat);
    beamGroup.add(coreMesh);

    const glowMat = new THREE.MeshBasicMaterial({
      color: 0xff2a55,
      map: beamGlowTex,
      transparent: true,
      opacity: clamp(0.22 + powerRatio * 0.45, 0.15, 0.7),
      blending: THREE.AdditiveBlending,
      depthWrite: false,
      side: THREE.DoubleSide,
    });
    const glowMesh = new THREE.Mesh(
      new THREE.CylinderGeometry(rEnd * 3.1, rStart * 3.1, len, 12, 1, true),
      glowMat
    );
    glowMesh.position.copy(mid);
    glowMesh.quaternion.copy(quat);
    beamGroup.add(glowMesh);
    beamGlowMaterials.push({ mat: glowMat, baseOpacity: glowMat.opacity });

    const hitMesh = new THREE.Mesh(
      new THREE.CylinderGeometry(0.11, 0.11, len, 8),
      new THREE.MeshBasicMaterial({ visible: false })
    );
    hitMesh.position.copy(mid);
    hitMesh.quaternion.copy(quat);
    hitMesh.userData.beamInfo = {
      segmentId,
      wavelengthNm: WAVELENGTH_NM,
      beamHeightMm,
      powerRatio: Number(powerRatio.toFixed(3)),
    };
    beamGroup.add(hitMesh);
    beamHitTargets.push(hitMesh);
  }

  function clearBeams() {
    while (beamGroup.children.length > 0) {
      const child = beamGroup.children[0];
      beamGroup.remove(child);
      if (child.geometry) child.geometry.dispose();
      if (child.material) child.material.dispose();
    }
    beamHitTargets = [];
    beamGlowMaterials = [];
  }

  function recomputeBeams() {
    clearBeams();

    const y = beamHeightMm * MM_TO_WORLD;
    const pLaser = new THREE.Vector3((-550 + 80) * MM_TO_WORLD, y, -200 * MM_TO_WORLD);
    const pM1 = new THREE.Vector3(-150 * MM_TO_WORLD, y, -200 * MM_TO_WORLD);
    const pM2 = new THREE.Vector3(450 * MM_TO_WORLD, y, 125 * MM_TO_WORLD);
    const pTarget = new THREE.Vector3(450 * MM_TO_WORLD, y, -200 * MM_TO_WORLD);

    const yawRad = THREE.MathUtils.degToRad(optics.m2.params.yawOffsetDeg || 0);
    const pitchRad = THREE.MathUtils.degToRad(optics.m2.params.pitchOffsetDeg || 0);
    if (optics.m2.mirrorCell) {
      optics.m2.mirrorCell.rotation.y = yawRad * 0.5;
      optics.m2.mirrorCell.rotation.x = pitchRad * 0.5;
    }

    const rCollimated = 0.016;
    const distM2ToTargetMm = 325;
    const offsetXMm = Math.tan(yawRad) * distM2ToTargetMm;
    const offsetYMm = Math.tan(pitchRad) * distM2ToTargetMm;
    const pHit = new THREE.Vector3(
      pTarget.x + offsetXMm * MM_TO_WORLD,
      pTarget.y + offsetYMm * MM_TO_WORLD,
      pTarget.z
    );
    const lateralErrMm = Math.hypot(offsetXMm, offsetYMm);
    const alignMatch = Math.exp(-Math.pow(lateralErrMm / 3.2, 2));

    addBeamSegment('laser-to-m1', pLaser, pM1, rCollimated, rCollimated, 1.0);

    if (mode === 'polarization') {
      const pHwp = new THREE.Vector3(-150 * MM_TO_WORLD, y, -25 * MM_TO_WORLD);
      const pPbs = new THREE.Vector3(-150 * MM_TO_WORLD, y, 125 * MM_TO_WORLD);
      const pTransmittedEnd = new THREE.Vector3(-150 * MM_TO_WORLD, y, 360 * MM_TO_WORLD);

      const angleDeg = clamp(optics.hwp1.params.angleDeg, 0, 90);
      if (optics.hwp1.rotor) {
        optics.hwp1.rotor.rotation.z = THREE.MathUtils.degToRad(angleDeg);
      }

      const splitRatio = clamp(optics.pbs1.params.reflectance, 0.1, 0.9);
      const hwpMod = Math.pow(Math.cos(THREE.MathUtils.degToRad(angleDeg * 2)), 2);
      const reflectedPower = clamp(splitRatio * (0.25 + 0.75 * hwpMod), 0.05, 0.95);
      const transmittedPower = clamp(1 - reflectedPower, 0.05, 0.95);

      addBeamSegment('m1-to-hwp1', pM1, pHwp, rCollimated, rCollimated, 1.0);
      addBeamSegment('hwp1-to-pbs1', pHwp, pPbs, rCollimated, rCollimated, 1.0);
      addBeamSegment('pbs1-transmitted', pPbs, pTransmittedEnd, rCollimated, rCollimated, transmittedPower);
      addBeamSegment('pbs1-to-m2', pPbs, pM2, rCollimated, rCollimated, reflectedPower);
      addBeamSegment('m2-to-collimator1', pM2, pHit, rCollimated, rCollimated, reflectedPower);

      optics.collimator1.params.couplingPct = Number((reflectedPower * 100 * 0.99 * alignMatch).toFixed(1));
      optics.collimator1.params.alignmentErrorMm = Number(lateralErrMm.toFixed(2));
    } else {
      const pBs1 = new THREE.Vector3(-150 * MM_TO_WORLD, y, 125 * MM_TO_WORLD);
      const pPd1 = new THREE.Vector3(-150 * MM_TO_WORLD, y, 325 * MM_TO_WORLD);
      const pLens1 = new THREE.Vector3(125 * MM_TO_WORLD, y, 125 * MM_TO_WORLD);

      const reflectance = clamp(optics.bs1.params.reflectance, 0.1, 0.9);
      const transmittance = 1 - reflectance;
      const focalMm = clamp(optics.lens1.params.focalLengthMm, -150, 250);

      const radiusAtDist = (dMm) => {
        if (Math.abs(focalMm) < 5) return rCollimated;
        if (focalMm > 0) {
          const ratio = Math.abs(1 - dMm / focalMm);
          return clamp(rCollimated * Math.max(0.28, ratio), 0.005, 0.048);
        }
        const ratio = 1 + dMm / Math.abs(focalMm);
        return clamp(rCollimated * ratio * 0.6, 0.016, 0.055);
      };

      const rAtM2 = radiusAtDist(325);
      const rAtFiber = radiusAtDist(650);

      addBeamSegment('m1-to-bs1', pM1, pBs1, rCollimated, rCollimated, 1.0);
      addBeamSegment('bs1-to-pd1', pBs1, pPd1, rCollimated, rCollimated, transmittance);
      addBeamSegment('bs1-to-lens1', pBs1, pLens1, rCollimated, rCollimated, reflectance);
      addBeamSegment('lens1-to-m2', pLens1, pM2, rCollimated, rAtM2, reflectance);
      addBeamSegment('m2-to-fiber1', pM2, pHit, rAtM2, rAtFiber, reflectance);

      const focusMatch = focalMm > 0 ? Math.exp(-Math.pow((focalMm - 150) / 140, 2)) : 0.25;
      optics.pd1.params.powerRatio = Number(transmittance.toFixed(3));
      optics.fiber1.params.couplingPct = Number((reflectance * 100 * 0.99 * focusMatch * alignMatch).toFixed(1));
      optics.fiber1.params.alignmentErrorMm = Number(lateralErrMm.toFixed(2));
    }
  }

  recomputeBeams();

  let needsRender = true;
  let isVisible = true;
  let rafId = null;
  let selectedId = null;
  let lastHoveredSegmentId = null;
  let ctrlPressed = false;
  const clock = new THREE.Clock();

  function renderFrame(elapsed = 0) {
    if (!reducedMotion && beamGlowMaterials.length > 0) {
      const pulse = 0.9 + 0.1 * Math.sin(elapsed * 2.6);
      for (const item of beamGlowMaterials) {
        item.mat.opacity = item.baseOpacity * pulse;
      }
    }
    controls.update();
    renderer.render(scene, camera);
  }

  function loop() {
    rafId = null;
    if (!isVisible) return;

    const elapsed = clock.getElapsedTime();
    if (!reducedMotion || needsRender) {
      renderFrame(elapsed);
      needsRender = false;
    }

    if (!reducedMotion) {
      rafId = requestAnimationFrame(loop);
    }
  }

  function requestRender() {
    needsRender = true;
    if (!rafId && isVisible) {
      rafId = requestAnimationFrame(loop);
    }
  }

  controls.addEventListener('change', requestRender);

  const raycaster = new THREE.Raycaster();
  const pointer = new THREE.Vector2();
  let pointerDownPos = null;

  function updatePointer(event) {
    const rect = renderer.domElement.getBoundingClientRect();
    pointer.x = ((event.clientX - rect.left) / rect.width) * 2 - 1;
    pointer.y = -((event.clientY - rect.top) / rect.height) * 2 + 1;
  }

  function onPointerDown(event) {
    pointerDownPos = { x: event.clientX, y: event.clientY };
  }

  function onPointerUp(event) {
    if (!pointerDownPos) return;
    const dist = Math.hypot(event.clientX - pointerDownPos.x, event.clientY - pointerDownPos.y);
    pointerDownPos = null;
    if (dist > 5) return;

    updatePointer(event);
    raycaster.setFromCamera(pointer, camera);
    const hits = raycaster.intersectObjects(opticHitTargets, false);
    if (hits.length > 0) {
      const id = hits[0].object.userData.opticId;
      const optic = optics[id];
      if (optic) {
        selectedId = id;
        selectionRing.position.set(optic.xMm * MM_TO_WORLD, 0.008, optic.zMm * MM_TO_WORLD);
        selectionRing.visible = true;
        requestRender();
        if (onSelectOptic) {
          onSelectOptic({
            id: optic.id,
            name: optic.name,
            kind: optic.kind,
            beamHeightMm: optic.beamHeightMm,
            params: { ...optic.params },
          });
        }
      }
    } else if (selectedId !== null) {
      selectedId = null;
      selectionRing.visible = false;
      requestRender();
    }
  }

  function onPointerMove(event) {
    updatePointer(event);
    raycaster.setFromCamera(pointer, camera);

    const beamHits = raycaster.intersectObjects(beamHitTargets, false);
    if (beamHits.length > 0) {
      const info = beamHits[0].object.userData.beamInfo;
      renderer.domElement.style.cursor = 'pointer';
      if (info && info.segmentId !== lastHoveredSegmentId) {
        lastHoveredSegmentId = info.segmentId;
        if (onBeamHover) onBeamHover({ ...info });
      }
      return;
    }

    const opticHits = raycaster.intersectObjects(opticHitTargets, false);
    renderer.domElement.style.cursor = opticHits.length > 0 ? 'pointer' : 'grab';

    if (lastHoveredSegmentId !== null) {
      lastHoveredSegmentId = null;
      if (onBeamHover) onBeamHover(null);
    }
  }

  function onPointerLeave() {
    renderer.domElement.style.cursor = '';
    if (lastHoveredSegmentId !== null) {
      lastHoveredSegmentId = null;
      if (onBeamHover) onBeamHover(null);
    }
  }

  function onKeyChange(event) {
    const nextCtrl = Boolean(event.ctrlKey || event.metaKey);
    if (nextCtrl !== ctrlPressed) {
      ctrlPressed = nextCtrl;
      controls.enableZoom = ctrlPressed;
    }
  }

  function onVisibilityChange() {
    isVisible = !document.hidden;
    if (isVisible) {
      requestRender();
    } else if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
  }

  function onReducedMotionChange(event) {
    if (typeof options.reducedMotion !== 'boolean') {
      reducedMotion = event.matches;
      requestRender();
    }
  }

  const resize = () => {
    const w = Math.max(container.clientWidth || 1, 1);
    const h = Math.max(container.clientHeight || 1, 1);
    camera.aspect = w / h;
    camera.updateProjectionMatrix();
    renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
    renderer.setSize(w, h, false);
    requestRender();
  };

  let resizeObserver = null;
  if (typeof ResizeObserver !== 'undefined') {
    resizeObserver = new ResizeObserver(resize);
    resizeObserver.observe(container);
  }

  let intersectionObserver = null;
  if (typeof IntersectionObserver !== 'undefined') {
    intersectionObserver = new IntersectionObserver(
      (entries) => {
        const entry = entries[0];
        isVisible = Boolean(entry && entry.isIntersecting) && !document.hidden;
        if (isVisible) {
          requestRender();
        } else if (rafId) {
          cancelAnimationFrame(rafId);
          rafId = null;
        }
      },
      { threshold: 0.05 }
    );
    intersectionObserver.observe(container);
  }

  renderer.domElement.addEventListener('pointerdown', onPointerDown);
  renderer.domElement.addEventListener('pointerup', onPointerUp);
  renderer.domElement.addEventListener('pointermove', onPointerMove);
  renderer.domElement.addEventListener('pointerleave', onPointerLeave);
  window.addEventListener('keydown', onKeyChange);
  window.addEventListener('keyup', onKeyChange);
  window.addEventListener('resize', resize);
  document.addEventListener('visibilitychange', onVisibilityChange);
  if (mediaQuery && mediaQuery.addEventListener) {
    mediaQuery.addEventListener('change', onReducedMotionChange);
  }

  requestRender();

  const setOpticParam = (id, param, value) => {
    const optic = optics[id];
    if (!optic) return;
    const num = Number(value);
    if (!Number.isFinite(num)) return;

    if (id === 'hwp1' && param === 'angleDeg') {
      optic.params.angleDeg = clamp(num, 0, 90);
    } else if ((id === 'pbs1' || id === 'bs1') && (param === 'reflectance' || param === 'splitRatio')) {
      const clamped = clamp(num, 0.1, 0.9);
      optic.params.reflectance = clamped;
      if (id === 'pbs1') optic.params.splitRatio = clamped;
    } else if (id === 'lens1' && param === 'focalLengthMm') {
      optic.params.focalLengthMm = clamp(num, -150, 250);
    } else if (id === 'm2' && (param === 'yawOffsetDeg' || param === 'pitchOffsetDeg')) {
      optic.params[param] = clamp(num, -5, 5);
    } else {
      optic.params[param] = num;
    }

    recomputeBeams();
    requestRender();
  };

  const aimMirror = (targetId) => {
    const expectedTarget = mode === 'polarization' ? 'collimator1' : 'fiber1';
    if (targetId && targetId !== expectedTarget) return null;
    optics.m2.params.yawOffsetDeg = 0;
    optics.m2.params.pitchOffsetDeg = 0;
    recomputeBeams();
    const detector = optics[expectedTarget];
    detector.params.alignmentErrorMm = 0.01;
    requestRender();
    return {
      targetId: expectedTarget,
      alignmentErrorMm: 0.01,
      couplingPct: detector.params.couplingPct,
    };
  };

  const resetView = () => {
    camera.position.copy(defaultCameraPos);
    controls.target.copy(defaultTarget);
    controls.update();
    requestRender();
  };

  const setPreset = (name) => {
    const key = String(name || '').toLowerCase();
    if (key === 'default' || key === 'hero' || key === 'balanced') {
      if (mode === 'polarization') {
        optics.hwp1.params.angleDeg = 22.5;
        optics.pbs1.params.reflectance = 0.5;
        optics.pbs1.params.splitRatio = 0.5;
      } else {
        optics.bs1.params.reflectance = 0.5;
        optics.lens1.params.focalLengthMm = 150;
      }
      optics.m2.params.yawOffsetDeg = 0.55;
      optics.m2.params.pitchOffsetDeg = -0.32;
      camera.position.copy(defaultCameraPos);
      controls.target.copy(defaultTarget);
    } else if (key === 'aligned' || key === 'max-coupling') {
      if (mode === 'polarization') {
        optics.hwp1.params.angleDeg = 0;
        optics.pbs1.params.reflectance = 0.9;
        optics.pbs1.params.splitRatio = 0.9;
      } else {
        optics.bs1.params.reflectance = 0.9;
        optics.lens1.params.focalLengthMm = 150;
      }
      optics.m2.params.yawOffsetDeg = 0;
      optics.m2.params.pitchOffsetDeg = 0;
    } else if (key === 'misaligned' || key === 'align-demo') {
      optics.m2.params.yawOffsetDeg = 1.4;
      optics.m2.params.pitchOffsetDeg = -0.8;
    } else if (key === 'top' || key === 'top-down') {
      camera.position.set(0, 14.5, 0.01);
      controls.target.set(0, 0, 0);
    } else if (key === 'low-power' || key === 'split-90-10') {
      if (mode === 'polarization') {
        optics.hwp1.params.angleDeg = 45;
        optics.pbs1.params.reflectance = 0.1;
        optics.pbs1.params.splitRatio = 0.1;
      } else {
        optics.bs1.params.reflectance = 0.1;
        optics.lens1.params.focalLengthMm = -100;
      }
    } else {
      return;
    }

    recomputeBeams();
    controls.update();
    requestRender();
  };

  const unmount = () => {
    if (rafId) {
      cancelAnimationFrame(rafId);
      rafId = null;
    }
    if (resizeObserver) resizeObserver.disconnect();
    if (intersectionObserver) intersectionObserver.disconnect();

    renderer.domElement.removeEventListener('pointerdown', onPointerDown);
    renderer.domElement.removeEventListener('pointerup', onPointerUp);
    renderer.domElement.removeEventListener('pointermove', onPointerMove);
    renderer.domElement.removeEventListener('pointerleave', onPointerLeave);
    window.removeEventListener('keydown', onKeyChange);
    window.removeEventListener('keyup', onKeyChange);
    window.removeEventListener('resize', resize);
    document.removeEventListener('visibilitychange', onVisibilityChange);
    if (mediaQuery && mediaQuery.removeEventListener) {
      mediaQuery.removeEventListener('change', onReducedMotionChange);
    }

    controls.dispose();
    clearBeams();

    scene.traverse((obj) => {
      if (obj.geometry) obj.geometry.dispose();
      if (obj.material) {
        const list = Array.isArray(obj.material) ? obj.material : [obj.material];
        for (const m of list) {
          if (m.map) m.map.dispose();
          m.dispose();
        }
      }
    });

    breadboardTex.dispose();
    beamGlowTex.dispose();
    beamCoreMatBase.dispose();
    renderer.dispose();

    if (renderer.domElement.parentNode) {
      renderer.domElement.parentNode.removeChild(renderer.domElement);
    }
  };

  return {
    setOpticParam,
    aimMirror,
    setPreset,
    resetView,
    resize,
    unmount,
    destroy: unmount,
  };
}

export function mountHeroBench(container, options = {}) {
  return createBenchInstance(container, options, 'polarization');
}

export function initHeroBench(container, options = {}) {
  return createBenchInstance(container, options, 'legacy');
}
