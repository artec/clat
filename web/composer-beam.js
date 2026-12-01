/* 输入框旋转流光边框：WebGL 1 圆角贴边柔光主路径 + SVG 自动降级，运行态点亮并尊重减弱动态偏好。 */
const COMPOSER_BEAM_PALETTE = [
  [0.26, 0.52, 0.96, 1],
  [0.61, 0.45, 0.80, 1],
  [0.92, 0.26, 0.21, 1],
  [0.98, 0.55, 0.20, 1],
  [0.98, 0.74, 0.02, 1],
  [0.20, 0.66, 0.33, 1],
];

const COMPOSER_BEAM_VERT = 'attribute vec2 a_pos;void main(){gl_Position=vec4(a_pos,0.0,1.0);}';

const COMPOSER_BEAM_FRAG = `
  precision highp float;
  const float PI = 3.14159265359;
  uniform vec2 u_res;
  uniform float u_dpr;
  uniform vec2 u_size;
  uniform float u_pad;
  uniform float u_radius;
  uniform float u_phase;
  uniform float u_arc;
  uniform float u_glow;
  uniform float u_intensity;
  uniform float u_fade;
  uniform float u_dark;
  uniform vec4 u_colors[6];

  float sdRoundedBox(vec2 p, vec2 hs, float r) {
    vec2 q = abs(p) - (hs - r);
    return length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
  }

  float perimeterParam(vec2 p, vec2 hs, float r) {
    vec2 ih = max(hs - r, vec2(0.0));
    float q = PI * r * 0.5;
    float L = 4.0 * ih.x + 4.0 * ih.y + 4.0 * q;
    float baseBL = ih.y + q + 2.0 * ih.x;
    float baseL = baseBL + q;
    float baseTL = baseL + 2.0 * ih.y;
    float baseTR = baseTL + q + 2.0 * ih.x;
    vec2 ap = abs(p);
    float s;
    if (ap.x > ih.x && ap.y > ih.y) {
      vec2 v = ap - ih;
      float ang = atan(v.y, v.x);
      if (p.x >= 0.0 && p.y >= 0.0) s = ih.y + r * ang;
      else if (p.x < 0.0 && p.y >= 0.0) s = baseBL + r * (PI * 0.5 - ang);
      else if (p.x < 0.0) s = baseTL + r * ang;
      else s = baseTR + r * (PI * 0.5 - ang);
    } else if ((hs.x - ap.x) < (hs.y - ap.y)) {
      if (p.x >= 0.0) s = p.y >= 0.0 ? p.y : L + p.y;
      else s = baseL + (ih.y - p.y);
    } else {
      if (p.y >= 0.0) s = ih.y + q + (ih.x - p.x);
      else s = baseTL + q + (p.x + ih.x);
    }
    return fract(s / max(L, 0.001));
  }

  vec4 getColor(int idx) {
    if (idx <= 0) return u_colors[0];
    if (idx == 1) return u_colors[1];
    if (idx == 2) return u_colors[2];
    if (idx == 3) return u_colors[3];
    if (idx == 4) return u_colors[4];
    return u_colors[5];
  }

  vec4 samplePalette(float t) {
    float x = clamp(t, 0.0, 1.0) * 5.0;
    int i = int(floor(x));
    if (i > 4) i = 4;
    float f = x - float(i);
    return mix(getColor(i), getColor(i + 1), f);
  }

  vec2 boundaryPoint(float s, vec2 hs, float r) {
    vec2 ih = max(hs - r, vec2(0.0));
    float q = PI * r * 0.5;
    float L = 4.0 * ih.x + 4.0 * ih.y + 4.0 * q;
    float rr = max(r, 0.001);
    s = s - L * floor(s / max(L, 0.001));
    float l = ih.y;
    if (s < l) return vec2(hs.x, s); s -= l;
    l = q; if (s < l) { float a = s / rr; return vec2(ih.x, ih.y) + r * vec2(cos(a), sin(a)); } s -= l;
    l = 2.0 * ih.x; if (s < l) return vec2(ih.x - s, hs.y); s -= l;
    l = q; if (s < l) { float a = PI * 0.5 + s / rr; return vec2(-ih.x, ih.y) + r * vec2(cos(a), sin(a)); } s -= l;
    l = 2.0 * ih.y; if (s < l) return vec2(-hs.x, ih.y - s); s -= l;
    l = q; if (s < l) { float a = PI + s / rr; return vec2(-ih.x, -ih.y) + r * vec2(cos(a), sin(a)); } s -= l;
    l = 2.0 * ih.x; if (s < l) return vec2(-ih.x + s, -hs.y); s -= l;
    l = q; if (s < l) { float a = PI * 1.5 + s / rr; return vec2(ih.x, -ih.y) + r * vec2(cos(a), sin(a)); } s -= l;
    return vec2(hs.x, -ih.y + s);
  }

  vec4 orbitGlowBlobs(vec2 p, float distIn, vec2 hs, float r, float sigmaBase) {
    vec2 ih = max(hs - r, vec2(0.0));
    float q = PI * r * 0.5;
    float L = 4.0 * ih.x + 4.0 * ih.y + 4.0 * q;
    float delta = u_arc * L / 40.0;
    float sigma = max(sigmaBase, 0.72 * delta);
    if (distIn > 3.0 * sigma) return vec4(0.0);
    float inv2s2 = 0.5 / (sigma * sigma);
    float norm = delta / (sigma * 2.50663);
    float start = 1.0 - u_arc;
    vec4 acc = vec4(0.0);
    for (int k = 0; k < 40; k++) {
      float t = (float(k) + 0.5) / 40.0;
      float sp = fract(start + t * u_arc + u_phase);
      vec2 pt = boundaryPoint(sp * L, hs, r);
      vec2 dv = p - pt;
      float g = exp(-dot(dv, dv) * inv2s2);
      if (g < 0.003) continue;
      float bell = pow(sin(PI * t), 1.6);
      vec4 c4 = samplePalette(t);
      float v = g * norm * bell * clamp(c4.a, 0.0, 1.0);
      acc += vec4(c4.rgb * v, v);
    }
    return acc;
  }

  void main() {
    if (u_fade <= 0.001) { gl_FragColor = vec4(0.0); return; }
    vec2 pos = vec2(gl_FragCoord.x, u_res.y - gl_FragCoord.y) / u_dpr;
    vec2 hs = u_size * 0.5;
    float r = min(u_radius, min(hs.x, hs.y));
    vec2 p = pos - (vec2(u_pad) + hs);
    float sd = sdRoundedBox(p, hs, r);
    if (sd > u_pad) { gl_FragColor = vec4(0.0); return; }
    float distIn = max(0.0, -sd);
    float outsideMask = 1.0 - smoothstep(0.0, 2.8, max(0.0, sd));
    float insideMask = smoothstep(2.0, -0.35, sd);
    vec4 acc = vec4(0.0);
    float aParam = perimeterParam(p, hs, r);
    float tt = (fract(aParam - u_phase) - (1.0 - u_arc)) / u_arc;
    if (tt >= 0.0) {
      float profile = pow(sin(PI * clamp(tt, 0.0, 1.0)), 1.25);
      float crispBoost = mix(1.10, 1.0, u_dark);
      float crisp = crispBoost * (1.0 - smoothstep(0.35, 1.45, abs(sd))) * smoothstep(1.6, -0.2, sd);
      float haloWt = mix(0.22, 0.34, u_dark);
      float halo = haloWt * exp(-distIn / max(u_glow * 0.12, 0.55)) * outsideMask;
      vec4 c4 = samplePalette(tt);
      float w = (crisp + halo) * profile * clamp(c4.a, 0.0, 1.0);
      acc += vec4(c4.rgb * w, w);
    }
    vec4 blobs = orbitGlowBlobs(p, distIn, hs, r, max(u_glow, 0.001) * 0.48);
    float blobGain = mix(0.12, 0.22, u_dark) * max(insideMask, 0.20 * outsideMask);
    acc += blobGain * blobs;
    float total = acc.a;
    if (total <= 0.0001) { gl_FragColor = vec4(0.0); return; }
    vec3 rgb = acc.rgb / total;
    float alpha = clamp(total * u_intensity * u_fade, 0.0, 1.0);
    gl_FragColor = vec4(rgb * alpha, alpha);
  }
`;

function composerBeamIsDark() {
  const theme = document.documentElement?.dataset?.theme || 'system';
  if (theme === 'dark') return true;
  if (theme === 'light') return false;
  return typeof matchMedia === 'function' ? matchMedia('(prefers-color-scheme: dark)').matches : true;
}

function composerBeamReducedMotion() {
  return typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;
}

function initComposerBeamGl(canvas) {
  const opts = { alpha: true, antialias: false, premultipliedAlpha: true, depth: false, stencil: false, preserveDrawingBuffer: false };
  const gl = canvas.getContext?.('webgl', opts) || canvas.getContext?.('experimental-webgl', opts);
  if (!gl) return null;
  const compile = (type, src) => {
    const shader = gl.createShader(type);
    gl.shaderSource(shader, src);
    gl.compileShader(shader);
    if (!gl.getShaderParameter(shader, gl.COMPILE_STATUS)) { gl.deleteShader(shader); return null; }
    return shader;
  };
  const vs = compile(gl.VERTEX_SHADER, COMPOSER_BEAM_VERT);
  const fs = compile(gl.FRAGMENT_SHADER, COMPOSER_BEAM_FRAG);
  if (!vs || !fs) { if (vs) gl.deleteShader(vs); if (fs) gl.deleteShader(fs); return null; }
  const prog = gl.createProgram();
  gl.attachShader(prog, vs);
  gl.attachShader(prog, fs);
  gl.linkProgram(prog);
  gl.deleteShader(vs);
  gl.deleteShader(fs);
  if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) { gl.deleteProgram(prog); return null; }
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 1, -1, -1, 1, 1, 1]), gl.STATIC_DRAW);
  const posLoc = gl.getAttribLocation(prog, 'a_pos');
  gl.enableVertexAttribArray(posLoc);
  gl.vertexAttribPointer(posLoc, 2, gl.FLOAT, false, 0, 0);
  gl.useProgram(prog);
  const u = name => gl.getUniformLocation(prog, name);
  return {
    gl, prog, buf,
    loc: {
      res: u('u_res'), dpr: u('u_dpr'), size: u('u_size'), pad: u('u_pad'), radius: u('u_radius'),
      phase: u('u_phase'), arc: u('u_arc'), glow: u('u_glow'), intensity: u('u_intensity'),
      fade: u('u_fade'), dark: u('u_dark'), colors: u('u_colors[0]'),
    },
  };
}

function buildComposerBeamSvgPath(w, h, r, pad = 3) {
  const inset = 0.5;
  const radius = Math.max(4, Math.min(r, (w - inset * 2) / 2, (h - inset * 2) / 2));
  const left = pad + inset, top = pad + inset, right = pad + w - inset, bottom = pad + h - inset;
  return `M ${left + radius} ${top} H ${right - radius} A ${radius} ${radius} 0 0 1 ${right} ${top + radius} V ${bottom - radius} A ${radius} ${radius} 0 0 1 ${right - radius} ${bottom} H ${left + radius} A ${radius} ${radius} 0 0 1 ${left} ${bottom - radius} V ${top + radius} A ${radius} ${radius} 0 0 1 ${left + radius} ${top} Z`;
}

function installComposerBeam(shell) {
  if (!shell) return { setActive() {}, isActive: () => false, mode: () => 'none', destroy() {} };
  const pad = 4;
  const flatColors = new Float32Array(24);
  COMPOSER_BEAM_PALETTE.forEach((c, i) => flatColors.set(c, i * 4));

  const state = {
    active: false,
    phase: 0.62,
    fade: 0,
    lastTs: 0,
    raf: 0,
    mode: 'canvas',
    box: { w: 0, h: 0, r: 20 },
    glState: null,
    glFailed: false,
    destroyed: false,
  };

  let canvas = null;
  let fallbackSvg = null;
  let fallbackPath = null;
  let resizeObserver = null;

  function ensureSvgFallback() {
    if (fallbackSvg) return;
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    svg.setAttribute('class', 'composer-beam-fallback');
    svg.setAttribute('aria-hidden', 'true');
    svg.setAttribute('fill', 'none');
    svg.dataset.active = state.active ? 'true' : 'false';
    const defs = document.createElementNS(ns, 'defs');
    const grad = document.createElementNS(ns, 'linearGradient');
    const gradId = 'clat-beam-grad-' + Math.random().toString(36).slice(2, 8);
    grad.setAttribute('id', gradId);
    grad.setAttribute('x1', '0%'); grad.setAttribute('y1', '0%');
    grad.setAttribute('x2', '100%'); grad.setAttribute('y2', '100%');
    const stops = [
      ['0%', '#4285F4'], ['25%', '#9B72CB'], ['50%', '#EA4335'], ['75%', '#FBBC04'], ['100%', '#34A853'],
    ];
    for (const [offset, color] of stops) {
      const stop = document.createElementNS(ns, 'stop');
      stop.setAttribute('offset', offset);
      stop.setAttribute('stop-color', color);
      grad.appendChild(stop);
    }
    defs.appendChild(grad);
    const path = document.createElementNS(ns, 'path');
    path.setAttribute('class', 'composer-beam-fallback-arc');
    path.setAttribute('pathLength', '100');
    path.setAttribute('stroke', `url(#${gradId})`);
    path.setAttribute('stroke-width', '1.75');
    path.setAttribute('stroke-linecap', 'round');
    path.setAttribute('stroke-dasharray', '24 76');
    svg.appendChild(defs);
    svg.appendChild(path);
    fallbackSvg = svg;
    fallbackPath = path;
    state.mode = 'svg';
    shell.appendChild(svg);
    syncFallbackGeometry();
  }

  function syncFallbackGeometry() {
    if (!fallbackSvg || !fallbackPath || state.box.w < 20 || state.box.h < 20) return;
    const fbPad = 3;
    fallbackSvg.setAttribute('viewBox', `0 0 ${(state.box.w + fbPad * 2).toFixed(1)} ${(state.box.h + fbPad * 2).toFixed(1)}`);
    fallbackPath.setAttribute('d', buildComposerBeamSvgPath(state.box.w, state.box.h, state.box.r, fbPad));
    fallbackSvg.dataset.active = state.active && !composerBeamReducedMotion() ? 'true' : 'false';
  }

  function measure() {
    const rect = shell.getBoundingClientRect?.();
    if (!rect || rect.width < 20 || rect.height < 20) return;
    const radius = parseFloat(getComputedStyle?.(shell)?.borderRadius || '') || 20;
    state.box = { w: rect.width, h: rect.height, r: radius };
    syncFallbackGeometry();
  }

  function inForeground() {
    return !document.hidden && (typeof document.hasFocus !== 'function' || document.hasFocus() !== false);
  }

  function pause() {
    if (state.raf && typeof cancelAnimationFrame === 'function') cancelAnimationFrame(state.raf);
    state.raf = 0;
    state.lastTs = 0;
  }

  function clearCanvas() {
    if (!state.glState) return;
    const { gl } = state.glState;
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
  }

  function drawFrame(now) {
    state.raf = 0;
    if (state.destroyed || !inForeground() || composerBeamReducedMotion()) {
      state.lastTs = 0;
      if (composerBeamReducedMotion()) clearCanvas();
      return;
    }
    const dt = state.lastTs ? Math.min(0.05, Math.max(0, (now - state.lastTs) / 1000)) : 0.016;
    state.lastTs = now;
    if (state.active) state.fade = Math.min(1, state.fade + dt / 0.32);
    else state.fade = Math.max(0, state.fade - dt / 0.55);
    state.phase = (state.phase + dt / 2.8) % 1;

    const glState = state.glState;
    if (!glState || !canvas) return;
    const { gl, loc } = glState;
    const dpr = Math.min(2, Math.max(1, globalThis.devicePixelRatio || 1));
    const cssW = state.box.w + pad * 2, cssH = state.box.h + pad * 2;
    const pxW = Math.max(1, Math.round(cssW * dpr)), pxH = Math.max(1, Math.round(cssH * dpr));
    if (canvas.width !== pxW || canvas.height !== pxH) {
      canvas.width = pxW;
      canvas.height = pxH;
      gl.viewport(0, 0, pxW, pxH);
    }
    if (state.fade <= 0.001) {
      clearCanvas();
      state.lastTs = 0;
      return;
    }
    const dark = composerBeamIsDark();
    const easedFade = state.fade * state.fade * (3 - 2 * state.fade);
    gl.useProgram(glState.prog);
    gl.uniform2f(loc.res, pxW, pxH);
    gl.uniform1f(loc.dpr, dpr);
    gl.uniform2f(loc.size, state.box.w, state.box.h);
    gl.uniform1f(loc.pad, pad);
    gl.uniform1f(loc.radius, Math.max(4, Math.min(state.box.r, state.box.w / 2, state.box.h / 2)));
    gl.uniform1f(loc.phase, state.phase);
    gl.uniform1f(loc.arc, 0.24);
    gl.uniform1f(loc.glow, dark ? 5.0 : 3.8);
    gl.uniform1f(loc.intensity, dark ? 0.90 : 0.82);
    gl.uniform1f(loc.fade, easedFade);
    gl.uniform1f(loc.dark, dark ? 1.0 : 0.0);
    gl.uniform4fv(loc.colors, flatColors);
    gl.clearColor(0, 0, 0, 0);
    gl.clear(gl.COLOR_BUFFER_BIT);
    gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);

    if (state.active || state.fade > 0.001) {
      state.raf = requestAnimationFrame(drawFrame);
    } else {
      state.lastTs = 0;
    }
  }

  function wake() {
    if (state.destroyed) return;
    measure();
    const reduced = composerBeamReducedMotion();
    shell.dataset.beamActive = state.active ? 'true' : 'false';
    if (reduced) {
      pause();
      clearCanvas();
      if (fallbackSvg) fallbackSvg.dataset.active = 'false';
      return;
    }
    if (state.glFailed) {
      ensureSvgFallback();
      syncFallbackGeometry();
      return;
    }
    const shouldRun = state.active || state.fade > 0.001;
    if (!shouldRun || !inForeground() || state.box.w < 20 || state.box.h < 20) {
      if (!inForeground()) pause();
      return;
    }
    if (!canvas) {
      canvas = document.createElement('canvas');
      canvas.className = 'composer-beam-canvas';
      canvas.setAttribute('aria-hidden', 'true');
      shell.appendChild(canvas);
    }
    if (!state.glState) {
      state.glState = initComposerBeamGl(canvas);
      if (!state.glState) {
        state.glFailed = true;
        canvas.remove();
        canvas = null;
        ensureSvgFallback();
        return;
      }
    }
    if (!state.raf && typeof requestAnimationFrame === 'function') {
      state.raf = requestAnimationFrame(drawFrame);
    }
  }

  measure();
  if (typeof ResizeObserver === 'function') {
    resizeObserver = new ResizeObserver(() => { measure(); if (state.active) wake(); });
    resizeObserver.observe(shell);
  }
  document.addEventListener?.('visibilitychange', wake);
  window.addEventListener?.('focus', wake);
  window.addEventListener?.('blur', wake);

  return {
    setActive(next) {
      const flag = Boolean(next);
      if (state.active === flag && (!flag || state.raf || state.glFailed || composerBeamReducedMotion())) return;
      state.active = flag;
      wake();
    },
    isActive: () => state.active,
    mode: () => (composerBeamReducedMotion() ? 'reduced' : state.mode),
    destroy() {
      state.destroyed = true;
      pause();
      resizeObserver?.disconnect();
      document.removeEventListener?.('visibilitychange', wake);
      window.removeEventListener?.('focus', wake);
      window.removeEventListener?.('blur', wake);
      if (state.glState) {
        try {
          const { gl, prog, buf } = state.glState;
          gl.deleteBuffer(buf);
          gl.deleteProgram(prog);
          gl.getExtension?.('WEBGL_lose_context')?.loseContext?.();
        } catch (_) {}
        state.glState = null;
      }
      canvas?.remove();
      fallbackSvg?.remove();
      delete shell.dataset.beamActive;
    },
  };
}
