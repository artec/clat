/* 右侧工作区 3D 变形粒子球（128 粒子 2D Canvas）：支持 10 种阶段态丝滑插值、悬停 3D 倾斜、减弱动态静态降级与后台自动休眠。 */
const WORK_ORB_SEARCH_RE = /search|read|view|grep|find|list|glob|browse|inspect|resource|fetch|web|doc|wiki|drive|outline|symbol|lookup|query/i;
const WORK_ORB_CONNECT_RE = /subagent|swarm|agent|message|mcp_|plugin_|connect|sync|remote|ssh|quota|account|auth|login|delegate|acp/i;

function resolveWorkOrbMode({ status = 'idle', phase = '', phaseDetail = '', toolName = '' } = {}) {
  if (status === 'error') return 'error';
  if (status === 'complete') return 'complete';
  if (status === 'stopped') return 'stopped';
  if (status !== 'running') return 'idle';
  if (phase === 'waiting') return 'breathing';
  if (phase === 'retrying' || phase === 'waiting_model') return 'connecting';
  if (phase === 'streaming') return 'composing';
  if (phase === 'tool') {
    const hint = `${toolName || ''} ${phaseDetail || ''}`;
    if (WORK_ORB_CONNECT_RE.test(hint)) return 'connecting';
    if (WORK_ORB_SEARCH_RE.test(hint)) return 'searching';
    return 'working';
  }
  return 'solving';
}

const WORK_ORB_N = 128;
const WORK_ORB_SEEDS = (() => {
  const out = [];
  const golden = Math.PI * (3 - Math.sqrt(5));
  const rings = 8, perRing = 16;
  for (let i = 0; i < WORK_ORB_N; i++) {
    // 1. Fibonacci 均匀球面（searching / 波动基底）
    const fy = 1 - ((i + 0.5) / WORK_ORB_N) * 2;
    const fr = Math.sqrt(Math.max(0, 1 - fy * fy));
    const fth = golden * i;
    // 2. 经纬点阵球面（solving）
    const row = Math.floor(i / perRing);
    const col = i % perRing;
    const latPhi = ((row + 0.8) / (rings + 0.6)) * Math.PI;
    const latTh = (col / perRing) * Math.PI * 2;
    // 3. 谐波涡旋与星图节点参数（working / connecting）
    const h1 = ((i * 37 + 13) % 97) / 97;
    const h2 = ((i * 53 + 29) % 89) / 89;
    const h3 = ((i * 71 + 7) % 83) / 83;
    out.push({
      fx: Math.cos(fth) * fr, fy, fz: Math.sin(fth) * fr, fth,
      row, col, latPhi, latTh, h1, h2, h3,
      nodePhi: Math.acos(1 - (2 * ((i % 26) + 0.5)) / 26),
      nodeTh: Math.PI * (1 + Math.sqrt(5)) * (i % 26),
    });
  }
  return out;
})();

function workOrbRot3(x, y, z, ax, ay) {
  const ca = Math.cos(ay), sa = Math.sin(ay);
  const x1 = x * ca + z * sa, z1 = -x * sa + z * ca;
  const cb = Math.cos(ax), sb = Math.sin(ax);
  return [x1, y * cb - z1 * sb, y * sb + z1 * cb];
}

function workOrbParticleTarget(mode, i, t) {
  const s = WORK_ORB_SEEDS[i];
  if (mode === 'complete' || mode === 'stopped' || mode === 'error') {
    const ang = (i / WORK_ORB_N) * Math.PI * 2 - Math.PI / 2;
    const jitter = mode === 'error' ? (((i * 3) % 5) - 2) * 0.045 : 0;
    const visible = i % 3 === 0;
    const rad = 1.02 + jitter;
    const [x, y, z] = workOrbRot3(Math.cos(ang) * rad, Math.sin(ang) * rad, 0, 0.12, -0.08);
    return { x, y, z, a: visible ? (mode === 'stopped' ? 0.52 : 0.80) : 0, r: visible ? 0.78 : 0.4 };
  }
  if (mode === 'idle') {
    const ang = (i / WORK_ORB_N) * Math.PI * 2;
    const visible = i % 4 === 0;
    return { x: Math.cos(ang) * 0.94, y: Math.sin(ang) * 0.94, z: 0, a: visible ? 0.42 : 0, r: 0.72 };
  }
  if (mode === 'breathing') {
    const b = Math.sin(t * 1.9);
    const outer = i < 84;
    const idx = outer ? i : i - 84;
    const cnt = outer ? 84 : 44;
    const ang = (idx / cnt) * Math.PI * 2 + (outer ? t * 0.22 : -t * 0.3);
    const rad = outer ? 0.98 + b * 0.07 : 0.66 - b * 0.05;
    const visible = idx % 2 === 0;
    const [x, y, z] = workOrbRot3(Math.cos(ang) * rad, Math.sin(ang) * rad, Math.sin(ang * 2) * 0.06, 0.12, Math.sin(t * 0.5) * 0.12);
    return { x, y, z, a: visible ? (outer ? 0.82 : 0.42) : 0, r: outer ? 0.74 : 0.6 };
  }
  if (mode === 'solving') {
    const lock = Math.sin(t * 0.85);
    const rowDir = s.row % 2 === 0 ? 1 : -1;
    const twist = Math.max(0, lock) * 0.55 * rowDir;
    const th = s.latTh + t * 0.42 * rowDir + twist;
    const sp = Math.sin(s.latPhi), cp = Math.cos(s.latPhi);
    const [x, y, z] = workOrbRot3(sp * Math.cos(th), cp, sp * Math.sin(th), 0.32, t * 0.38);
    return { x, y, z, a: 0.84, r: 0.72 };
  }
  if (mode === 'searching') {
    const [x, y, z] = workOrbRot3(s.fx, s.fy, s.fz, 0.26, t * 0.52);
    const scan = (t * 2.1) % (Math.PI * 2);
    const ang = (Math.atan2(x, z) + Math.PI * 2) % (Math.PI * 2);
    let diff = Math.abs(ang - scan);
    if (diff > Math.PI) diff = Math.PI * 2 - diff;
    const beam = Math.max(0, 1 - diff / 0.52);
    return { x, y, z, a: 0.36 + beam * 0.64, r: 0.62 + beam * 0.44 };
  }
  if (mode === 'composing') {
    const col = i % 16, row = Math.floor(i / 16);
    const u = (col / 16) * Math.PI * 2 + t * 0.42;
    const v = ((row + 0.6) / 8.2) * Math.PI;
    const sp = Math.sin(v), cp = Math.cos(v);
    const ripple = Math.sin(u * 2 - t * 2.8 + row * 0.65) * 0.11 * sp;
    const rad = 0.98 + ripple;
    const [x, y, z] = workOrbRot3(sp * Math.cos(u) * rad, cp * rad, sp * Math.sin(u) * rad, 0.26, t * 0.32);
    const crest = 0.5 + 0.5 * Math.sin(u * 2 - t * 2.8 + row * 0.65);
    return { x, y, z, a: 0.32 + crest * 0.66, r: 0.62 + crest * 0.3 };
  }
  if (mode === 'working') {
    const phi0 = Math.acos(Math.max(-1, Math.min(1, s.fy)));
    const flow = t * (0.9 + 0.55 * Math.sin(phi0 * 2 - t * 1.2));
    const th = s.fth + flow;
    const phi = Math.max(0.14, Math.min(Math.PI - 0.14, phi0 + Math.sin(t * 1.7 + s.h1 * 6.283) * 0.16));
    const sp = Math.sin(phi), cp = Math.cos(phi);
    const rad = 0.96 + 0.06 * Math.sin(t * 2.4 + s.h2 * 6.283);
    const [x, y, z] = workOrbRot3(sp * Math.cos(th) * rad, cp * rad, sp * Math.sin(th) * rad, 0.24, t * 0.45);
    const pulse = 0.5 + 0.5 * Math.sin(t * 3.2 + s.h3 * 6.283);
    return { x, y, z, a: 0.34 + pulse * 0.62, r: 0.6 + pulse * 0.34 };
  }
  // connecting：26 颗球面星图节点 + 微弱大气尘埃粒子
  if (i < 26) {
    const phi = s.nodePhi + Math.sin(t * (0.24 + s.h1 * 0.3) + s.h2 * 6.283) * 0.22;
    const th = s.nodeTh + t * (0.28 + s.h3 * 0.26);
    const [x, y, z] = workOrbRot3(Math.sin(phi) * Math.cos(th), Math.cos(phi), Math.sin(phi) * Math.sin(th), 0.22, t * 0.22);
    return { x, y, z, a: 0.94, r: 0.86 };
  }
  const [x, y, z] = workOrbRot3(s.fx * 0.96, s.fy * 0.96, s.fz * 0.96, 0.22, t * 0.26);
  return { x, y, z, a: 0.2, r: 0.52 };
}

function workOrbIsDark() {
  const theme = document.documentElement?.dataset?.theme || 'system';
  if (theme === 'dark') return true;
  if (theme === 'light') return false;
  return typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)').matches : true;
}

function workOrbReducedMotion() {
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

function workOrbIsAnimatedMode(mode) {
  return mode === 'solving' || mode === 'searching' || mode === 'working'
    || mode === 'composing' || mode === 'connecting' || mode === 'breathing';
}

function drawWorkMorphOrb(ctx, size, particles, channels, t, isDark, tiltX = 0, tiltY = 0) {
  const cx = size / 2, cy = size / 2, R = size * 0.39, fov = 3.4, unit = size / 44;
  const mono = isDark ? [244, 244, 246] : [24, 24, 27];
  const rgba = a => `rgba(${mono[0]},${mono[1]},${mono[2]},${Math.max(0, Math.min(1, a)).toFixed(3)})`;
  ctx.clearRect(0, 0, size, size);

  const proj = (x, y, z) => {
    const [rx, ry, rz] = (tiltX || tiltY) ? workOrbRot3(x, y, z, tiltX, tiltY) : [x, y, z];
    const scale = fov / (fov - rz);
    return { sx: cx + rx * R * scale, sy: cy + ry * R * scale, z: rz, s: scale, d: (rz + 1) * 0.5 };
  };
  const projected = new Array(particles.length);
  for (let i = 0; i < particles.length; i++) {
    const p = particles[i];
    projected[i] = { ...proj(p.x, p.y, p.z), a: p.a, r: p.r };
  }

  // connecting 模式下渲染稀疏星图连线与脉冲光点
  if (channels.edge > 0.01) {
    ctx.lineWidth = Math.max(0.55, unit * 0.6);
    const nodeCount = Math.min(26, particles.length);
    const activeEdges = [];
    for (let i = 0; i < nodeCount; i++) {
      const a0 = particles[i], pa = projected[i];
      for (let j = i + 1; j < nodeCount; j++) {
        const b0 = particles[j];
        const dist = Math.hypot(a0.x - b0.x, a0.y - b0.y, a0.z - b0.z);
        if (dist < 0.95) {
          const pb = projected[j];
          const fade = (1 - dist / 0.95) * (0.2 + 0.8 * ((pa.d + pb.d) * 0.5)) * channels.edge;
          ctx.strokeStyle = rgba(fade * (isDark ? 0.46 : 0.36));
          ctx.beginPath();
          ctx.moveTo(pa.sx, pa.sy);
          ctx.lineTo(pb.sx, pb.sy);
          ctx.stroke();
          if (activeEdges.length < 4 && fade > 0.22) activeEdges.push([pa, pb]);
        }
      }
    }
    for (let k = 0; k < activeEdges.length; k++) {
      const [pa, pb] = activeEdges[k], u = (t * 0.85 + k * 0.33) % 1;
      ctx.fillStyle = rgba(0.9 * channels.edge);
      ctx.beginPath();
      ctx.arc(pa.sx + (pb.sx - pa.sx) * u, pa.sy + (pb.sy - pa.sy) * u, Math.max(0.75, unit * 0.95), 0, Math.PI * 2);
      ctx.fill();
    }
  }

  // 按 z 深度从后往前绘制粒子以获得清晰纵深感
  projected.sort((a, b) => a.z - b.z);
  for (const p of projected) {
    if (p.a < 0.015) continue;
    const depthAlpha = p.a * (0.16 + 0.84 * Math.pow(p.d, 1.15));
    ctx.fillStyle = rgba(depthAlpha * (isDark ? 0.96 : 0.88));
    ctx.beginPath();
    ctx.arc(p.sx, p.sy, Math.max(0.45, p.r * unit * p.s), 0, Math.PI * 2);
    ctx.fill();
  }

  // 终态中心符号丝滑淡入（✓ / ■ / !）
  if (channels.check > 0.02 || channels.stop > 0.02 || channels.err > 0.02) {
    ctx.save();
    ctx.lineCap = 'round';
    ctx.lineJoin = 'round';
    ctx.lineWidth = Math.max(1.65, size * 0.042);
    if (channels.check > 0.02) {
      ctx.strokeStyle = rgba(0.88 * channels.check);
      ctx.beginPath();
      ctx.moveTo(cx - size * 0.12, cy + size * 0.01);
      ctx.lineTo(cx - size * 0.03, cy + size * 0.1);
      ctx.lineTo(cx + size * 0.13, cy - size * 0.09);
      ctx.stroke();
    }
    if (channels.stop > 0.02) {
      ctx.fillStyle = rgba(0.68 * channels.stop);
      const sq = size * 0.15;
      ctx.beginPath();
      if (ctx.roundRect) ctx.roundRect(cx - sq / 2, cy - sq / 2, sq, sq, size * 0.032);
      else ctx.rect(cx - sq / 2, cy - sq / 2, sq, sq);
      ctx.fill();
    }
    if (channels.err > 0.02) {
      ctx.strokeStyle = rgba(0.88 * channels.err);
      ctx.fillStyle = rgba(0.88 * channels.err);
      ctx.beginPath();
      ctx.moveTo(cx, cy - size * 0.12);
      ctx.lineTo(cx, cy + size * 0.03);
      ctx.stroke();
      ctx.beginPath();
      ctx.arc(cx, cy + size * 0.11, Math.max(1.1, size * 0.026), 0, Math.PI * 2);
      ctx.fill();
    }
    ctx.restore();
  }
}

function createWorkProgressOrb(size = 40) {
  const wrap = el('div', 'work-progress-orb');
  wrap.style.width = `${size}px`;
  wrap.style.height = `${size}px`;
  wrap.dataset.orbMode = 'idle';

  const canvas = document.createElement('canvas');
  canvas.setAttribute('aria-hidden', 'true');
  wrap.append(canvas);

  const initialT = 1.2;
  const st = {
    mode: 'idle',
    isAnimated: false,
    visible: true,
    destroyed: false,
    t: initialT,
    tiltX: 0,
    tiltY: 0,
    targetX: 0,
    targetY: 0,
    rafId: 0,
    lastMs: 0,
    particles: Array.from({ length: WORK_ORB_N }, (_, i) => workOrbParticleTarget('idle', i, initialT)),
    channels: { edge: 0, check: 0, stop: 0, err: 0 },
  };

  let ctx = null;
  let dpr = 2;
  function ensureContext() {
    if (ctx) return ctx;
    if (typeof canvas.getContext !== 'function') return null;
    ctx = canvas.getContext('2d');
    if (!ctx) return null;
    dpr = Math.min(3, Math.max(2, Number(globalThis.devicePixelRatio) || 2));
    const px = Math.round(size * dpr);
    canvas.width = px;
    canvas.height = px;
    return ctx;
  }

  function inForeground() {
    return st.visible && !document.hidden && (typeof document.hasFocus !== 'function' || document.hasFocus() !== false);
  }

  function drawNow() {
    const context2d = ensureContext();
    if (!context2d) return;
    context2d.save();
    context2d.setTransform(dpr, 0, 0, dpr, 0, 0);
    drawWorkMorphOrb(context2d, size, st.particles, st.channels, st.t, workOrbIsDark(), st.tiltX, st.tiltY);
    context2d.restore();
  }

  function snapToTarget() {
    for (let i = 0; i < WORK_ORB_N; i++) st.particles[i] = workOrbParticleTarget(st.mode, i, st.t);
    st.channels.edge = st.mode === 'connecting' ? 1 : 0;
    st.channels.check = st.mode === 'complete' ? 1 : 0;
    st.channels.stop = st.mode === 'stopped' ? 1 : 0;
    st.channels.err = st.mode === 'error' ? 1 : 0;
    st.tiltX = st.tiltY = st.targetX = st.targetY = 0;
    drawNow();
  }

  function pause() {
    if (st.rafId && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(st.rafId);
    st.rafId = 0;
    st.lastMs = 0;
  }

  function step(now) {
    st.rafId = 0;
    if (st.destroyed || !inForeground() || workOrbReducedMotion()) {
      pause();
      if (workOrbReducedMotion()) snapToTarget();
      return;
    }
    const dt = st.lastMs ? Math.min(0.05, Math.max(0.001, (now - st.lastMs) / 1000)) : 0.016;
    st.lastMs = now;
    if (st.isAnimated) st.t += dt;
    const k = 1 - Math.exp(-dt * 6.2);
    st.tiltX += (st.targetX - st.tiltX) * Math.min(1, dt * 10);
    st.tiltY += (st.targetY - st.tiltY) * Math.min(1, dt * 10);

    let maxDelta = 0;
    for (let i = 0; i < WORK_ORB_N; i++) {
      const p = st.particles[i];
      const tg = workOrbParticleTarget(st.mode, i, st.t);
      const dx = tg.x - p.x, dy = tg.y - p.y, dz = tg.z - p.z, da = tg.a - p.a, dr = tg.r - p.r;
      p.x += dx * k; p.y += dy * k; p.z += dz * k; p.a += da * k; p.r += dr * k;
      const d = Math.abs(dx) + Math.abs(dy) + Math.abs(dz) + Math.abs(da);
      if (d > maxDelta) maxDelta = d;
    }
    const chTargets = {
      edge: st.mode === 'connecting' ? 1 : 0,
      check: st.mode === 'complete' ? 1 : 0,
      stop: st.mode === 'stopped' ? 1 : 0,
      err: st.mode === 'error' ? 1 : 0,
    };
    for (const key of ['edge', 'check', 'stop', 'err']) {
      const diff = chTargets[key] - st.channels[key];
      st.channels[key] += diff * k;
      if (Math.abs(diff) > maxDelta) maxDelta = Math.abs(diff);
    }
    drawNow();

    if (!st.isAnimated && maxDelta < 0.004 && Math.abs(st.tiltX) < 0.002 && Math.abs(st.tiltY) < 0.002) {
      snapToTarget();
      st.lastMs = 0;
      return;
    }
    st.rafId = requestAnimationFrame(step);
  }

  function wake() {
    if (st.destroyed) return;
    if (!inForeground()) { pause(); return; }
    if (workOrbReducedMotion() || typeof requestAnimationFrame !== 'function') {
      pause();
      snapToTarget();
      return;
    }
    if (!st.rafId) st.rafId = requestAnimationFrame(step);
  }

  wrap.addEventListener('pointermove', event => {
    if (!st.isAnimated || workOrbReducedMotion()) return;
    const rect = wrap.getBoundingClientRect?.();
    if (!rect || !rect.width || !rect.height) return;
    const nx = ((event.clientX - rect.left) / rect.width) * 2 - 1;
    const ny = ((event.clientY - rect.top) / rect.height) * 2 - 1;
    st.targetY = nx * 0.28;
    st.targetX = -ny * 0.28;
  });
  wrap.addEventListener('pointerleave', () => {
    st.targetX = 0;
    st.targetY = 0;
  });

  document.addEventListener?.('visibilitychange', wake);
  window.addEventListener?.('focus', wake);
  window.addEventListener?.('blur', wake);
  snapToTarget();

  return {
    element: wrap,
    update({ mode = 'idle', percent = null, ariaLabel = '' } = {}) {
      const prevMode = st.mode;
      st.mode = mode;
      st.isAnimated = workOrbIsAnimatedMode(mode);
      wrap.dataset.orbMode = mode;
      if (percent == null) {
        wrap.setAttribute('role', 'img');
        wrap.removeAttribute('aria-valuenow');
        wrap.removeAttribute('aria-valuemin');
        wrap.removeAttribute('aria-valuemax');
      } else {
        wrap.setAttribute('role', 'progressbar');
        wrap.setAttribute('aria-valuenow', String(percent));
        wrap.setAttribute('aria-valuemin', '0');
        wrap.setAttribute('aria-valuemax', '100');
      }
      if (ariaLabel) wrap.setAttribute('aria-label', ariaLabel);
      if (prevMode !== mode || st.isAnimated) wake();
      else drawNow();
    },
    setVisible(flag) {
      const next = Boolean(flag);
      if (st.visible === next) return;
      st.visible = next;
      if (next) wake();
      else pause();
    },
    redrawTheme() {
      drawNow();
    },
    destroy() {
      st.destroyed = true;
      pause();
      document.removeEventListener?.('visibilitychange', wake);
      window.removeEventListener?.('focus', wake);
      window.removeEventListener?.('blur', wake);
    },
  };
}
