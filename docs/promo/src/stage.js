// The stage: a three.js world (file cloud, floor, 3D icon, props) with the real launcher
// placed in it as CSS 3D panels, all driven by one camera. render(t) draws second t.
import * as THREE from 'three';
import { CSS3DRenderer, CSS3DObject } from './vendor/CSS3DRenderer.js';
import { RoomEnvironment } from './vendor/RoomEnvironment.js';

const T = await (await fetch('timeline.json')).json();
const $ = (id) => document.getElementById(id);
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x));
const lin = (t, a, b) => clamp((t - a) / (b - a));
const out3 = (x) => 1 - Math.pow(1 - x, 3);
const inOut = (x) => x < .5 ? 4 * x * x * x : 1 - Math.pow(-2 * x + 2, 3) / 2;
const back = (x) => { const c = 1.7; return 1 + (c + 1) * Math.pow(x - 1, 3) + c * Math.pow(x - 1, 2); };
const mix = (a, b, p) => a + (b - a) * p;
const RAD = Math.PI / 180;
// A value that is 1 between a and b, with eased edges.
const win = (t, a, b, e = .35) => inOut(lin(t, a, a + e)) * (1 - inOut(lin(t, b - e, b)));
let seed = 7; const rnd = () => (seed = (seed * 16807) % 2147483647) / 2147483647;

const W = 1080, H = 1920, FOV = 30;
const Z = (zoom) => H / (zoom * 2 * Math.tan(FOV * RAD / 2));   // camera distance for a zoom at FOV
const HUD_Z = Z(1);                                              // at this distance 1 unit is 1 px

// ───────── renderers ─────────
const mk = (canvas) => { const r = new THREE.WebGLRenderer({ canvas, alpha: true, antialias: true, preserveDrawingBuffer: true });
  r.setSize(W, H, false); r.setPixelRatio(1); r.toneMapping = THREE.ACESFilmicToneMapping; r.toneMappingExposure = 1.15; return r; };
const back3 = mk($('gl')), front3 = mk($('glf'));
const css3 = new CSS3DRenderer({ element: $('css') }); css3.setSize(W, H);
const scene = new THREE.Scene(), sceneF = new THREE.Scene(), sceneC = new THREE.Scene();
const camera = new THREE.PerspectiveCamera(FOV, W / H, 20, 40000);
const env = new THREE.PMREMGenerator(back3).fromScene(new RoomEnvironment(), .04).texture;
const envF = new THREE.PMREMGenerator(front3).fromScene(new RoomEnvironment(), .04).texture;
scene.environment = env; sceneF.environment = envF;
for (const s of [scene, sceneF]) { const l = new THREE.DirectionalLight(0xfff1d6, 2.2); l.position.set(-600, 900, 1200); s.add(l); }

const gold = () => new THREE.MeshStandardMaterial({ color: 0xf0b04a, metalness: 1, roughness: .24 });

// ───────── launcher panels ─────────
const panel = (id) => { const o = new CSS3DObject($(id)); sceneC.add(o); return o; };
const pMain = panel('main'), pSide1 = panel('side1'), pSide2 = panel('side2'), pSet = panel('set');
const SET = new THREE.Vector3(2700, 0, -300), SET_YAW = -22;
pSet.position.copy(SET); pSet.rotation.y = SET_YAW * RAD;

// ───────── file cloud ─────────
await Promise.all(['700 30px "JetBrains Mono"', '700 30px "Space Grotesk"'].map((f) => document.fonts.load(f)));
const TILES = [['PDF', '#e2574c'], ['DOCX', '#4a86e8'], ['XLSX', '#3fa66b'], ['PPTX', '#e98a3c'], ['PNG', '#a070d8'], ['ZIP', '#8d8d96'], ['CS', '#3ab0b8'], ['', '#f2b35a']];
const atlas = (() => {
  const c = document.createElement('canvas'); c.width = 128 * TILES.length; c.height = 160; const g = c.getContext('2d');
  TILES.forEach(([ext, col], i) => { g.save(); g.translate(i * 128, 0);
    if (!ext) { // folder
      g.fillStyle = '#c98f3c'; g.beginPath(); g.roundRect(8, 30, 60, 30, 10); g.fill();
      g.fillStyle = col; g.beginPath(); g.roundRect(8, 44, 112, 90, 12); g.fill();
    } else {
      g.fillStyle = '#efe9dc'; g.beginPath(); g.roundRect(8, 6, 112, 148, 12); g.fill();
      g.fillStyle = col; g.beginPath(); g.roundRect(8, 6, 112, 44, [12, 12, 0, 0]); g.fill();
      g.fillStyle = '#fff'; g.font = '700 26px "JetBrains Mono"'; g.textAlign = 'center'; g.fillText(ext, 64, 38);
      g.fillStyle = '#b9b2a2'; for (let k = 0; k < 5; k++) g.fillRect(22, 68 + k * 16, k === 4 ? 50 : 84, 6);
    }
    g.restore(); });
  const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; t.anisotropy = 8; return t;
})();
const N = 1500;
const cloudGeo = new THREE.PlaneGeometry(100, 125);
const aTile = new THREE.InstancedBufferAttribute(new Float32Array(N), 1), aGlow = new THREE.InstancedBufferAttribute(new Float32Array(N), 1);
cloudGeo.setAttribute('aTile', aTile); cloudGeo.setAttribute('aGlow', aGlow);
const cloud = new THREE.InstancedMesh(cloudGeo, new THREE.ShaderMaterial({
  uniforms: { map: { value: atlas }, tiles: { value: TILES.length } },
  transparent: true, depthWrite: false, side: THREE.DoubleSide,
  vertexShader: `attribute float aTile, aGlow; varying vec2 vUv; varying float vFade, vGlow; uniform float tiles;
    void main(){ vUv = vec2((uv.x + aTile) / tiles, uv.y); vGlow = aGlow;
      vec4 mv = modelViewMatrix * instanceMatrix * vec4(position, 1.0); float d = -mv.z;
      vFade = smoothstep(120.0, 500.0, d) * (1.0 - smoothstep(2500.0, 11000.0, d) * .9);
      gl_Position = projectionMatrix * mv; }`,
  fragmentShader: `uniform sampler2D map; varying vec2 vUv; varying float vFade, vGlow;
    void main(){ vec4 c = texture2D(map, vUv); if (c.a < .05) discard;
      float g = max(vGlow, 0.0); vec3 col = mix(c.rgb * .8, vec3(1.0, .72, .36), g * .55) * (1.0 + g * .35);
      gl_FragColor = vec4(col, c.a * mix(vFade * .9, 1.0, g) * (1.0 + min(vGlow, 0.0) * .75)); }`,
}), N);
cloud.frustumCulled = false; scene.add(cloud);
const MATCH = 60, RING = 300;
const P = []; for (let i = 0; i < N; i++) {
  // chaos: the volume the camera flies through at the start
  let cx, cy; do { cx = (rnd() - .5) * 4200; cy = (rnd() - .5) * 5200; } while (Math.hypot(cx, cy) < 260);
  // galaxy: a wide wall of files behind and around the launcher
  const th = (rnd() - .5) * 250 * RAD, r = 2300 + rnd() * 5200;
  // ring: the orbit around the icon on the end card
  const ra = rnd() * 6.283, rr = 480 + Math.pow(rnd(), 1.4) * 620;
  P.push({ tile: i % 9 === 0 ? 7 : Math.floor(rnd() * 7), ph: rnd() * 6.283, sp: .3 + rnd() * .9, st: rnd(),
    c: new THREE.Vector3(cx, cy, -1500 + rnd() * 11500), cr: new THREE.Euler(rnd() * 6, rnd() * 6, rnd() * 6),
    g: new THREE.Vector3(Math.sin(th) * r, -1500 + rnd() * 4300, -Math.cos(th) * r), ra, rr, ry: (rnd() - .5) * 90 });
}
// the matches: files that sit above or below the launcher on screen, so their flight into it shows
P.map((p, i) => [Math.abs(Math.atan2(p.g.x, -p.g.z)), i]).sort((a, b) => a[0] - b[0]).slice(0, MATCH).forEach(([, i], k) => { P[i].match = k; });
const dummy = new THREE.Object3D(), v = new THREE.Vector3(), order = P.map((_, i) => i), depth = new Float32Array(N);
function drawCloud(t) {
  const endP = lin(t, T.end - .2, T.end + 1.6);
  P.forEach((p, i) => {
    const e = inOut(lin(t, T.logo - .5 + p.st * .7, T.logo + .9 + p.st * .7));        // chaos → galaxy
    dummy.position.lerpVectors(p.c, p.g, e);
    const sw = (1 - e) * e * 4 * 1.2; dummy.position.applyAxisAngle(THREE.Object3D.DEFAULT_UP, sw);
    dummy.position.y += Math.sin(t * .5 * p.sp + p.ph) * 40;
    dummy.rotation.set(p.cr.x * (1 - e) + t * p.sp * (1 - e) + Math.sin(t * .6 + p.ph) * .12, p.cr.y * (1 - e) + t * .7 * p.sp * (1 - e) + Math.sin(t * .4 + p.ph) * .25 * e, p.cr.z * (1 - e) + Math.sin(t * .3 + p.ph) * .08);
    let s = 1, glow = 0;
    if (p.match !== undefined) { // the matches light up and fly into the launcher
      const k = p.match, t0 = T.type + .75 + (k % 3) * .2 + k * .016, m = inOut(lin(t, t0 + .25, t0 + 1.0));
      glow = lin(t, t0, t0 + .2) * (1 - lin(t, T.end, T.end + .4));
      v.set(-150 + (k % 5 - 2) * 40, 40 - (k % 7) * 30, -60); dummy.position.lerp(v, m); s = (1 + glow * 1.4) * (1 - m * .9);
      if (m >= 1 && t < T.end) s = 0;
    }
    if (i < RING && endP > 0) { // gather in an orbit around the icon
      const q = inOut(clamp(endP * 1.6 - p.st * .6)), a = p.ra + t * (.5 + 200 / p.rr);
      v.set(Math.cos(a) * p.rr, p.ry * .6, Math.sin(a) * p.rr).applyAxisAngle(new THREE.Vector3(1, 0, 0), 15 * RAD).applyAxisAngle(new THREE.Vector3(0, 0, 1), -14 * RAD);
      dummy.position.lerp(v, q); s = mix(s || 1, .55, q); glow = Math.max(glow * (1 - q), 0);
      dummy.rotation.y += a * q; }
    else if (endP > 0) glow = -endP;                                                  // the rest dims behind the end card
    dummy.scale.setScalar(s); dummy.updateMatrix(); p.m = p.m || new THREE.Matrix4(); p.m.copy(dummy.matrix); p.glow = glow;
    depth[i] = v.copy(dummy.position).applyMatrix4(camera.matrixWorldInverse).z;
  });
  order.sort((a, b) => depth[a] - depth[b]);                                             // far to near
  order.forEach((i, k) => { cloud.setMatrixAt(k, P[i].m); aTile.array[k] = P[i].tile; aGlow.array[k] = P[i].glow; });
  cloud.instanceMatrix.needsUpdate = aTile.needsUpdate = aGlow.needsUpdate = true;
}

// ───────── floor and dust ─────────
const floor = new THREE.Mesh(new THREE.PlaneGeometry(60000, 60000), new THREE.ShaderMaterial({
  transparent: true, depthWrite: false, uniforms: { cam: { value: new THREE.Vector3() }, shift: { value: 0 } },
  vertexShader: `varying vec3 w; void main(){ vec4 p = modelMatrix * vec4(position, 1.0); w = p.xyz; gl_Position = projectionMatrix * viewMatrix * p; }`,
  fragmentShader: `varying vec3 w; uniform vec3 cam; uniform float shift;
    void main(){ vec2 g = vec2(w.x, w.z + shift) / 320.0; vec2 f = abs(fract(g - .5) - .5) / fwidth(g);
      float line = 1.0 - min(min(f.x, f.y), 1.0); float d = distance(w.xz, cam.xz);
      gl_FragColor = vec4(.95, .70, .35, line * .6 * (1.0 - smoothstep(1500.0, 9000.0, d))); }`,
}));
floor.rotation.x = -90 * RAD; floor.position.y = -1250; scene.add(floor);
const DN = 500, dustPos = new Float32Array(DN * 3), D = [];
for (let i = 0; i < DN; i++) D.push([(rnd() - .5) * 7000, rnd() * 5000 - 1200, -4000 + rnd() * 13000, .3 + rnd(), rnd() * 6.283]);
const dustGeo = new THREE.BufferGeometry(); dustGeo.setAttribute('position', new THREE.BufferAttribute(dustPos, 3));
const dust = new THREE.Points(dustGeo, new THREE.PointsMaterial({ color: 0xf2c27a, size: 16, transparent: true, opacity: .6, depthWrite: false, blending: THREE.AdditiveBlending,
  map: (() => { const c = document.createElement('canvas'); c.width = c.height = 32; const g = c.getContext('2d'), gr = g.createRadialGradient(16, 16, 0, 16, 16, 16);
    gr.addColorStop(0, '#fff'); gr.addColorStop(1, 'rgba(255,255,255,0)'); g.fillStyle = gr; g.fillRect(0, 0, 32, 32); return new THREE.CanvasTexture(c); })() }));
dust.frustumCulled = false; scene.add(dust);

// ───────── the app icon, in 3D (same curves as crates/seek-app/icons/icon.svg) ─────────
const icon = new THREE.Group(); scene.add(icon);
{ const sv = (x, y, z = 0) => new THREE.Vector3(x - 548, 466 - y, z), g = gold();
  const tube = (pts, r, mat = g) => { const path = new THREE.CurvePath();
    for (let i = 0; i + 3 < pts.length; i += 3) path.add(new THREE.CubicBezierCurve3(...pts.slice(i, i + 4)));
    const m = new THREE.Mesh(new THREE.TubeGeometry(path, 80, r, 20), mat); icon.add(m);
    for (const e of [pts[0], pts[pts.length - 1]]) { const s = new THREE.Mesh(new THREE.SphereGeometry(r, 20, 14), mat); s.position.copy(e); icon.add(s); } };
  const stick = (a, b, r) => { const m = new THREE.Mesh(new THREE.CapsuleGeometry(r, a.distanceTo(b), 10, 20), g);
    m.position.lerpVectors(a, b, .5); m.quaternion.setFromUnitVectors(THREE.Object3D.DEFAULT_UP, b.clone().sub(a).normalize()); icon.add(m); };
  icon.add(new THREE.Mesh(new THREE.TorusGeometry(170, 19, 28, 120), g));
  tube([sv(452, 432, 24), sv(432, 500, 24), sv(500, 525, 24), sv(590, 540, 24), sv(680, 556, 24), sv(722, 590, 24), sv(708, 645, 24)], 19);
  tube([sv(708, 640, 24), sv(700, 700, 20), sv(610, 728, 10), sv(540, 718, 0), sv(500, 712, -8), sv(470, 700, -14), sv(455, 690, -18)], 15, new THREE.MeshStandardMaterial({ color: 0xb87a2a, metalness: 1, roughness: .4 }));
  stick(sv(420, 594), sv(378, 636), 10.5); stick(sv(380, 634), sv(306, 708), 27.5);
  const glass = new THREE.Mesh(new THREE.CircleGeometry(152, 64), new THREE.MeshPhysicalMaterial({ color: 0x8a6c3c, metalness: .2, roughness: .05, transparent: true, opacity: .34, side: THREE.DoubleSide }));
  glass.position.z = -4; icon.add(glass);
  const hl = new THREE.Mesh(new THREE.TorusGeometry(100, 7, 10, 30, 1.1), new THREE.MeshBasicMaterial({ color: 0xf0ddb8, transparent: true, opacity: .8 })); hl.rotation.z = .25; hl.position.set(9, 33, 6); icon.add(hl);
}

// ───────── props: small 3D objects pinned to the screen, in front of the launcher ─────────
const hud = new THREE.Group(); sceneF.add(hud);
const std = (color, metalness = .1, roughness = .5) => new THREE.MeshStandardMaterial({ color, metalness, roughness });
const prop = (build) => { const g = new THREE.Group(); build(g); g.visible = false; hud.add(g); return g; };
// pop a prop in at screen (sx, sy) between t0 and t1
let viewShift = 0;
const show = (g, t, t0, t1, sx, sy, s = 1) => { const a = back(lin(t, t0, t0 + .45)), b = inOut(lin(t, t1 - .3, t1));
  g.visible = t > t0 && t < t1; g.position.set(sx - W / 2, H / 2 - sy + viewShift, -HUD_Z); g.scale.setScalar(Math.max(.001, s * a * (1 - b))); return a; };
const docTex = (() => { const c = document.createElement('canvas'); c.width = 128; c.height = 160; c.getContext('2d').drawImage(atlas.image, 0, 0); const t = new THREE.CanvasTexture(c); t.colorSpace = THREE.SRGBColorSpace; return t; })();
const pDups = prop((g) => { for (let i = 0; i < 3; i++) g.add(new THREE.Mesh(new THREE.PlaneGeometry(128, 160), new THREE.MeshBasicMaterial({ map: docTex, transparent: true, side: THREE.DoubleSide }))); });
const pFloppy = prop((g) => { const b = new THREE.Mesh(new THREE.BoxGeometry(170, 176, 12), std(0x2f55a4, .1, .45)); g.add(b);
  const sh = new THREE.Mesh(new THREE.BoxGeometry(84, 58, 15), std(0xc9ccd2, 1, .3)); sh.position.set(12, 59, 0); g.add(sh);
  const hole = new THREE.Mesh(new THREE.BoxGeometry(20, 40, 16), std(0x1b2f5e)); hole.position.set(28, 59, 0); g.add(hole);
  const lb = new THREE.Mesh(new THREE.BoxGeometry(128, 86, 14), std(0xefe9dc, 0, .9)); lb.position.set(0, -40, 0); g.add(lb); });
const pStar = prop((g) => { for (let i = 0; i < 3; i++) { const m = new THREE.Mesh(new THREE.CapsuleGeometry(17, 130, 8, 20), gold()); m.rotation.z = i * 60 * RAD; g.add(m); } });
const GIT = { main: [], side: [] };
const pGit = prop((g) => { const node = (x, y, mat, list) => { const m = new THREE.Mesh(new THREE.SphereGeometry(17, 24, 16), mat); m.position.set(x, y, 0); g.add(m); list.push(m); };
  const link = (a, b, mat, list) => { const m = new THREE.Mesh(new THREE.CylinderGeometry(6, 6, 1, 12), mat); m.userData = { a: new THREE.Vector3(...a, 0), b: new THREE.Vector3(...b, 0) }; g.add(m); list.push(m); };
  const gm = gold(), bm = std(0x8fc3ff, .6, .3);
  for (let i = 0; i < 7; i++) { if (i) link([-270 + (i - 1) * 90, -35], [-270 + i * 90, -35], gm, GIT.main); node(-270 + i * 90, -35, gm, GIT.main); }
  link([-180, -35], [-90, 45], bm, GIT.side); node(-90, 45, bm, GIT.side); link([-90, 45], [0, 45], bm, GIT.side); node(0, 45, bm, GIT.side);
  link([0, 45], [90, 45], bm, GIT.side); node(90, 45, bm, GIT.side); link([90, 45], [180, -35], bm, GIT.side); });
const grow = (list, p) => list.forEach((m, i) => { const q = lin(p * list.length, i, i + 1);
  if (m.userData.a) { const { a, b } = m.userData, e = a.clone().lerp(b, q); m.position.lerpVectors(a, e, .5); m.scale.set(1, Math.max(.001, a.distanceTo(e)), 1);
    m.quaternion.setFromUnitVectors(THREE.Object3D.DEFAULT_UP, b.clone().sub(a).normalize()); m.visible = q > 0; } else m.scale.setScalar(Math.max(.001, back(q))); });
let shackle;
const pLock = prop((g) => { g.add(new THREE.Mesh(new THREE.BoxGeometry(150, 118, 46), gold()));
  shackle = new THREE.Mesh(new THREE.TorusGeometry(46, 12, 16, 40, Math.PI), std(0xd9dce2, 1, .22)); g.add(shackle);
  const k = new THREE.Mesh(new THREE.CylinderGeometry(13, 13, 48, 20), std(0x1b1710)); k.rotation.x = 90 * RAD; k.position.y = 6; g.add(k);
  const k2 = new THREE.Mesh(new THREE.BoxGeometry(12, 34, 48), std(0x1b1710)); k2.position.y = -14; g.add(k2); });

function drawProps(t, rt) {
  { const s = T.dups, a = show(pDups, t, s + .15, s + 2.25, 540, 1560), m = inOut(lin(t, s + .75, s + 1.35));
    pDups.children.forEach((c, i) => { c.position.set((i - 1) * 190 * (1 - m), (i - 1) * -7 * m, i * 6); c.rotation.set(0, (i - 1) * -.5 * (1 - m) + (1 - a) * 2, (i - 1) * -.06 * m); });
    pDups.rotation.y = Math.sin(rt * 1.4) * .22; }
  { const s = T.old, a = show(pFloppy, t, s + .35, s + 2.1, 540, 1530, 1.25); pFloppy.rotation.set(-.25, (1 - a) * 4 + Math.sin(rt * 1.6) * .45 - .2, .08); }
  { const s = T.wild; show(pStar, t, s + .35, s + 2.7, 540, 1540); pStar.rotation.set(.35, Math.sin(rt * 1.2) * .7, rt * 1.6); }
  { const s = T.git; show(pGit, t, s + 1.5, s + 4.1, 540, 1570); pGit.rotation.set(-.2, Math.sin(rt * 1.1) * .4, 0);
    grow(GIT.main, lin(t, s + 1.6, s + 3.0)); grow(GIT.side, lin(t, s + 2.1, s + 3.3)); }
  { const s = T.run, a = show(pLock, t, s + 2.45, s + 4.2, 540, 1530); pLock.rotation.set(-.15, (1 - a) * 3 + Math.sin(rt * 1.5) * .4, 0);
    shackle.position.y = 59 + 34 * (1 - back(lin(t, s + 2.95, s + 3.25))); }
}

// ───────── camera ─────────
// [arrive, seconds the move takes, {x, y, z: target · d: distance · yaw, pitch, roll: degrees · sy: where the target sits on screen · fov}, ease]
const base = { x: 0, y: 0, z: 0, d: Z(1.18), yaw: -4, pitch: 3, roll: 0, sy: 1010, fov: FOV };
const at = (px, py, zoom, o = {}) => ({ ...base, x: px - 450, y: 370 - py, d: Z(zoom), ...o });   // a point on the launcher, in its own pixels
const setAt = (lx, o = {}) => ({ ...base, x: SET.x + lx * Math.cos(SET_YAW * RAD), z: SET.z - lx * Math.sin(SET_YAW * RAD), ...o });
const KEYS = [
  [0, 0, { ...base, d: 10200, fov: 64, yaw: 14, pitch: 5, roll: -10, sy: 960 }],
  [T.logo + .5, T.logo + .5, { ...base, d: Z(.95), yaw: 0, pitch: 0, sy: 780 }, out3],
  [T.keys + .7, .7, { ...base, d: Z(.6), yaw: 6, pitch: 0, sy: 560 }],
  [T.type + .6, 1.0, { ...base, yaw: -8 }],
  [T.type + 2.2, .9, at(330, 330, 1.5, { yaw: 5 })],
  [T.dups + .6, .7, at(400, 330, 1.95, { yaw: -7, pitch: 5, sy: 900 })],
  [T.ql + .9, .8, { ...base, d: Z(1.2), yaw: 8, pitch: 2 }],
  [T.old + .8, .7, { ...base, d: Z(1.2), yaw: -9, pitch: 4 }],
  [T.scopes + .5, .6, at(240, 190, 1.9, { yaw: 4, sy: 900 })],
  [T.pills + .5, .6, at(300, 190, 1.7, { yaw: -6, pitch: 5, sy: 900 })],
  [T.regex + .5, .6, at(320, 260, 1.55, { yaw: 6, sy: 940 })],
  [T.wild + .5, .6, at(310, 240, 1.65, { yaw: -5, pitch: 5, sy: 920 })],
  [T.git + .5, .6, at(310, 330, 1.5, { yaw: 6 })],
  [T.git + 2.0, .7, at(385, 330, 1.5, { yaw: -7, pitch: 3, sy: 960 })],
  [T.page + .8, .8, at(730, 400, 2.1, { yaw: 7, pitch: 4, sy: 960 })],
  [T.hidden + .6, .6, at(310, 400, 1.65, { yaw: -6, pitch: 4, sy: 960 })],
  [T.run + 1.3, .7, at(450, 380, 1.7, { yaw: 7, pitch: 4, sy: 900 })],
  [T.settings + .9, 1.0, setAt(-300, { d: Z(1.5), yaw: SET_YAW + 6, pitch: 2, sy: 1040 })],
  [T.settings + 3.7, 2.8, setAt(300, { d: Z(1.5), yaw: SET_YAW - 6, pitch: 2, sy: 1040 })],
  [T.index + .8, 1.0, at(700, 100, 1.95, { yaw: -7, pitch: 4, sy: 800 })],
  [T.themes + .9, .9, { ...base, d: Z(.68), yaw: 12, pitch: 0, sy: 1090 }],
  [T.themes + 3.4, 2.5, { ...base, d: Z(.68), yaw: -12, pitch: 0, sy: 1090 }],
  [T.end + 1.2, 1.3, { ...base, d: Z(.8), yaw: 0, pitch: 4, sy: 640 }],
];
function shot(t) {
  const c = { ...KEYS[0][2] };
  for (let i = 1; i < KEYS.length; i++) { const [t1, dur, s, ease = inOut] = KEYS[i], p = ease(lin(t, t1 - dur, t1)); if (p <= 0) break; for (const k in c) c[k] = mix(c[k], s[k], p); }
  return c;
}
function setCamera(t) {
  const c = shot(t), yaw = (c.yaw + Math.sin(t * .62) * 2.2) * RAD, pitch = (c.pitch + Math.sin(t * .41 + 1) * 1.1) * RAD;
  camera.fov = c.fov; camera.setViewOffset(W, H, 0, H / 2 - c.sy, W, H); camera.updateProjectionMatrix();
  camera.position.set(c.x + c.d * Math.sin(yaw) * Math.cos(pitch), c.y + c.d * Math.sin(pitch), c.z + c.d * Math.cos(yaw) * Math.cos(pitch));
  camera.up.set(Math.sin(c.roll * RAD), Math.cos(c.roll * RAD), 0); camera.lookAt(c.x, c.y, c.z); camera.updateMatrixWorld();
  viewShift = c.sy - H / 2;
}

// ───────── overlay: captions, chips, progress bar ─────────
window.TL = { caps: [] };
function renderCaps(t) {
  const c = TL.caps.find(([a, b]) => t >= a - .01 && t < b + .4), el = $('cap');
  if (!c) { el.innerHTML = ''; el.dataset.k = ''; return; }
  if (el.dataset.k !== c[2]) { el.dataset.k = c[2];
    el.innerHTML = c[2].split(' ').map((w) => w === '|' ? '<br>' : `<span class="w${w.startsWith('*') ? ' a' : ''}">${w.replace(/\*/g, '')}</span>`).join(' '); }
  const outP = lin(t, c[1], c[1] + .3);
  [...el.querySelectorAll('.w')].forEach((w, i) => { const p = back(lin(t, c[0] + i * .06, c[0] + i * .06 + .4)), q = out3(lin(t, c[0] + i * .06, c[0] + i * .06 + .28));
    w.style.opacity = q * (1 - outP); w.style.transform = `translateY(${(1 - p) * 60 - outP * 30}px) rotateX(${(1 - p) * 70}deg) scale(${mix(.9, 1, p)})`; w.style.filter = `blur(${(1 - q) * 8 + outP * 6}px)`; });
}
const FEATURES = ['type', 'dups', 'ql', 'old', 'scopes', 'pills', 'regex', 'wild', 'git', 'page', 'hidden', 'run', 'settings', 'index', 'themes'];
$('bar').innerHTML = FEATURES.map(() => '<i><b></b></i>').join('');
const CHIPS = [['c-type', T.type + 2.0, T.type + 4.1], ['c-dups', T.dups + .9, T.dups + 2.2], ['c-ql', T.ql + 1.4, T.ql + 3.2], ['c-old', T.old + .7, T.old + 2.1],
  ['c-scopes', T.scopes + .5, T.scopes + 1.7], ['c-pills', T.pills + 1.9, T.pills + 3.3], ['c-regex', T.regex + .7, T.regex + 1.8], ['c-wild', T.wild + .8, T.wild + 2.7],
  ['c-git', T.git + 1.8, T.git + 4.1], ['c-page', T.page + 1.0, T.page + 2.9], ['c-hidden', T.hidden + .6, T.hidden + 1.9], ['c-run', T.run + 1.3, T.run + 2.4],
  ['c-keys', T.run + 2.6, T.run + 4.2], ['c-it', T.settings + 2.0, T.settings + 3.8], ['c-update', T.index + 2.4, T.index + 3.8], ['c-themes', T.themes + 1.1, T.themes + 3.4]];

window.T = T; window.CHIPS = CHIPS;
window.render = (t) => {
  setCamera(t);
  $('orbA').style.transform = `translate(${-300 + Math.sin(t * .35) * 220}px,${-200 + Math.cos(t * .27) * 260}px)`;
  $('orbB').style.transform = `translate(${200 + Math.cos(t * .3) * 240}px,${900 + Math.sin(t * .22) * 280}px)`;

  // launcher: flies in after the hotkey, leaves for the end card
  { const fly = out3(lin(t, T.type - .4, T.type + .6)), exit = inOut(lin(t, T.end - .1, T.end + .45)), pop = win(t, T.ql + .6, T.old + 2.2, .4) + win(t, T.git + 1.3, T.git + 4.1, .4);
    const el = $('main'); pMain.visible = t > T.type - .4 && exit < 1; el.style.opacity = fly * (1 - exit);
    pMain.position.set(0, -500 * (1 - fly) + Math.sin(t * 1.1) * 6, -2600 * (1 - fly) - exit * 3000 + pop * 110);
    pMain.rotation.set((-55 * (1 - fly) - exit * 40) * RAD, (1 - fly) * 40 * RAD, 0);
    const fan = out3(lin(t, T.themes + .2, T.themes + 1.1)) * (1 - exit);
    [[pSide1, 1], [pSide2, -1]].forEach(([p, k]) => { p.visible = fan > 0; p.element.style.opacity = fan;
      p.position.set(0, k * 780 * fan + Math.sin(t * 1.1 + k) * 6, -200 * fan - exit * 3000); p.rotation.set(k * 5 * RAD * fan, -k * 16 * RAD * fan, 0); });
    pSet.visible = t > T.settings - .2 && t < T.index + 1.2;
    $('shade').style.opacity = lin(t, T.type + 1.6, T.type + 2.4) * (1 - win(t, T.themes, T.end + 1, .5));
  }
  // ring around the detail the caption talks about (record.js places it)
  { const r = [[T.dups + .7, T.dups + 2.2], [T.scopes + .45, T.scopes + 1.7], [T.pills + 1.2, T.pills + 2.3], [T.page + .9, T.page + 2.8], [T.hidden + .7, T.hidden + 1.9]]
      .reduce((s, [a, b]) => s + lin(t, a, a + .25) * (1 - lin(t, b - .25, b)), 0);
    $('ring').style.opacity = r * (.75 + .25 * Math.sin(t * 9)); $('ring').style.transform = `scale(${1.03 + .03 * Math.sin(t * 9)})`; }

  // icon: spins in for the reveal, leaves when the launcher arrives, returns for the end card
  { const a = back(lin(t, T.logo - .1, T.logo + .8)), g = inOut(lin(t, T.type - .5, T.type + .1)), e = back(lin(t, T.end + .5, T.end + 1.5));
    const s = t < T.end ? a * (1 - g) : e; icon.visible = s > .001; icon.scale.setScalar(Math.max(.001, s) * 1.25);
    icon.position.set(0, t < T.end ? g * 500 : 0, t < T.end ? -g * 1500 : 0);
    icon.rotation.set(Math.sin(t * .9) * .1, (t < T.end ? (1 - a) * -5 + g * 3 : (1 - e) * 5) + Math.sin(t * .7) * .28, Math.sin(t * .5) * .04); }
  { const el = $('title'), gone = lin(t, T.type - .6, T.type - .2), up = inOut(lin(t, T.keys, T.keys + .7));
    el.style.display = t < T.logo + .3 || gone >= 1 ? 'none' : ''; el.style.opacity = 1 - gone; el.style.transform = `translateY(${-up * 330}px) scale(${1 - up * .4})`;
    [...el.children].forEach((s, i) => { const r = back(lin(t, T.logo + .45 + i * .07, T.logo + .95 + i * .07));
      s.style.transform = `translateY(${(1 - r) * 120}px) rotateX(${(1 - r) * 80}deg)`; s.style.opacity = out3(lin(t, T.logo + .45 + i * .07, T.logo + .8 + i * .07)); }); }
  { const el = $('keys'), s = T.keys, p = back(lin(t, s + .2, s + .7)), g = lin(t, T.type - .6, T.type - .2);
    el.style.display = t < s + .15 || g >= 1 ? 'none' : ''; el.style.opacity = out3(lin(t, s + .2, s + .5)) * (1 - g);
    el.style.transform = `translateY(${(1 - p) * 100 + g * 120}px) scale(${mix(.7, 1, p) - g * .2})`;
    const press = (t0) => (t >= t0 && t < s + 1.35) ? 3 : 14;
    $('k1').style.setProperty('--d', press(s + .8) + 'px'); $('k2').style.setProperty('--d', press(s + .95) + 'px'); }

  renderCaps(t);
  CHIPS.forEach(([id, t0, t1]) => { const el = $(id), p = back(lin(t, t0, t0 + .45)), g = inOut(lin(t, t1 - .3, t1));
    el.style.display = t < t0 || t > t1 ? 'none' : ''; el.style.opacity = out3(lin(t, t0, t0 + .25)) * (1 - g);
    el.style.transform = `translateX(-50%) translateY(${Math.sin(t * 2) * 6 + g * -40}px) rotateX(${(1 - p) * 90}deg) scale(${mix(.5, 1, p)})`; });
  [...$('bar').children].forEach((seg, i) => { const a = T[FEATURES[i]], b = i + 1 < FEATURES.length ? T[FEATURES[i + 1]] : T.end; seg.firstChild.style.transform = `scaleX(${lin(t, a, b)})`; });
  $('bar').style.opacity = lin(t, T.type - .2, T.type + .4) * (1 - lin(t, T.end, T.end + .4));

  { const el = $('end'), s = T.end + 1.1; el.style.display = t < s ? 'none' : '';
    [el.querySelector('.title'), el.querySelector('.sub'), ...el.querySelectorAll('.tag'), el.querySelector('.url')].forEach((it, i) => { const a = s + i * .14, r = back(lin(t, a, a + .5));
      it.style.opacity = out3(lin(t, a, a + .3)); it.style.transform = `translateY(${(1 - r) * 70}px) rotateX(${(1 - r) * 60}deg)`; }); }
  const th = T.themes;
  document.documentElement.style.setProperty('--acc', t < th + 1.0 ? '#f2b35a' : t < th + 2.4 ? '#8fc3ff' : t < T.end ? '#7fd6a8' : '#f2b35a');

  // 3D
  floor.material.uniforms.cam.value.copy(camera.position); floor.material.uniforms.shift.value = t * 260;
  D.forEach((d, i) => { dustPos[i * 3] = d[0] + Math.sin(t * .6 + d[4]) * 60; dustPos[i * 3 + 1] = ((d[1] + 1200 + t * 90 * d[3]) % 5000) - 1200; dustPos[i * 3 + 2] = d[2]; });
  dustGeo.attributes.position.needsUpdate = true;
  drawCloud(t);
  hud.position.copy(camera.position); hud.quaternion.copy(camera.quaternion); drawProps(t, t);
  back3.render(scene, camera); css3.render(sceneC, camera); front3.render(sceneF, camera);
};
// The first draw of a panel moves the launcher iframes into the 3D layer, which reloads them: do it before
// the recorder takes hold of them.
for (const p of [pMain, pSide1, pSide2, pSet]) p.visible = true;
css3.render(sceneC, camera); window.render(0); window.ready = true;
