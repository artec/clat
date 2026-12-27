/* 输出 Token 速率统计引擎、动态仪表盘图标（以本会话最大速率为 100%）与详情弹框。 */
function estimateDeltaTokens(text) {
  const source = String(text || '');
  if (!source) return 0;
  const cjk = (source.match(/[\u3400-\u9fff\uf900-\ufaff\u3040-\u30ff\uac00-\ud7af]/g) || []).length;
  const other = source.length - cjk;
  return Math.max(0.25, cjk * 0.72 + other * 0.26);
}

function roundTps(value) {
  if (!Number.isFinite(value) || value <= 0) return null;
  return value >= 100 ? Math.round(value) : Math.round(value * 10) / 10;
}

function formatTpsValue(value) {
  if (!Number.isFinite(value) || value <= 0) return '—';
  return value >= 100 ? String(Math.round(value)) : value.toFixed(1);
}

function formatDurationMs(ms) {
  if (!Number.isFinite(ms) || ms < 0) return '—';
  if (ms < 1000) return `${Math.round(ms)} ms`;
  return `${(ms / 1000).toFixed(ms >= 10000 ? 1 : 2)} s`;
}

function createOutputSpeedTracker() {
  const sessions = new Map();
  const FRESH_KEY = '__fresh__';
  const WINDOW_MS = 2000;
  const MAX_HISTORY = 30;

  function bucketKey(sessionId) {
    return sessionId || FRESH_KEY;
  }

  function ensureSession(sessionId) {
    const key = bucketKey(sessionId);
    if (!sessions.has(key)) {
      sessions.set(key, {
        active: null,
        requests: [],
        requestCount: 0,
        localPending: 0,
        settledPeakTps: 0,
        latestTps: null,
        latestEstimated: false,
        totalOutputTokens: 0,
        totalReasoningTokens: 0,
        totalGenMs: 0,
        ttftSumMs: 0,
        ttftCount: 0,
        lastTtftMs: null,
      });
    }
    return sessions.get(key);
  }

  function hydrate(sessionId, persisted) {
    if (!persisted || typeof persisted !== 'object') return false;
    const count = Math.max(0, Math.round(Number(persisted.request_count) || 0));
    if (count === 0) return false;
    const bucket = ensureSession(sessionId);
    if (count < bucket.requestCount && bucket.localPending > 0) return false;

    const mapped = Array.isArray(persisted.requests)
      ? persisted.requests.slice(-MAX_HISTORY).map((item, idx) => ({
        index: Number(item.index) || idx + 1,
        tps: roundTps(Number(item.tps)) || 0,
        outputTokens: Math.max(0, Math.round(Number(item.output_tokens) || 0)),
        reasoningTokens: Math.max(0, Math.round(Number(item.reasoning_tokens) || 0)),
        durationMs: Math.max(0, Math.round(Number(item.duration_ms) || 0)),
        ttftMs: item.ttft_ms == null ? null : Math.max(0, Math.round(Number(item.ttft_ms) || 0)),
        model: String(item.model || ''),
        timestampMs: Number(item.timestamp_ms) || 0,
        estimated: false,
      })).filter(item => item.tps > 0)
      : [];

    bucket.requests = mapped;
    bucket.requestCount = count;
    bucket.localPending = 0;
    bucket.settledPeakTps = roundTps(Number(persisted.peak_tps)) || 0;
    bucket.latestTps = roundTps(Number(persisted.latest_tps));
    bucket.latestEstimated = false;
    bucket.totalOutputTokens = Math.max(0, Math.round(Number(persisted.total_output_tokens) || 0));
    bucket.totalReasoningTokens = Math.max(0, Math.round(Number(persisted.total_reasoning_tokens) || 0));
    bucket.totalGenMs = Math.max(0, Math.round(Number(persisted.total_gen_ms) || 0));
    bucket.lastTtftMs = persisted.last_ttft_ms == null ? null : Math.max(0, Math.round(Number(persisted.last_ttft_ms)));
    const avgTtft = persisted.avg_ttft_ms == null ? null : Math.max(0, Math.round(Number(persisted.avg_ttft_ms)));
    const ttftCount = Math.max(0, Math.round(Number(persisted.ttft_count) || (avgTtft != null ? count : 0)));
    bucket.ttftCount = ttftCount;
    bucket.ttftSumMs = avgTtft != null && ttftCount > 0 ? avgTtft * ttftCount : 0;
    return true;
  }

  function materialize(newSessionId) {
    if (!newSessionId || !sessions.has(FRESH_KEY) || sessions.has(newSessionId)) return;
    sessions.set(newSessionId, sessions.get(FRESH_KEY));
    sessions.delete(FRESH_KEY);
  }

  function onModelRequested(sessionId, { model = '', now = performance.now() } = {}) {
    const bucket = ensureSession(sessionId);
    bucket.active = {
      model: String(model || ''),
      requestStartMs: now,
      firstTokenMs: null,
      estTokens: 0,
      samples: [],
      liveTps: null,
      usage: null,
    };
  }

  function onStreamDelta(sessionId, { text = '', now = performance.now() } = {}) {
    const tokens = estimateDeltaTokens(text);
    if (tokens <= 0) return;
    const bucket = ensureSession(sessionId);
    if (!bucket.active) {
      bucket.active = {
        model: '',
        requestStartMs: now,
        firstTokenMs: null,
        estTokens: 0,
        samples: [],
        liveTps: null,
        usage: null,
      };
    }
    const active = bucket.active;
    if (active.firstTokenMs === null) {
      active.firstTokenMs = now;
      const ttft = Math.max(0, now - active.requestStartMs);
      bucket.lastTtftMs = ttft;
    }
    active.estTokens += tokens;
    active.samples.push({ t: now, tokens });
    const cutoff = now - WINDOW_MS;
    while (active.samples.length > 1 && active.samples[0].t < cutoff) {
      active.samples.shift();
    }
    const oldest = active.samples[0]?.t ?? active.firstTokenMs;
    const spanMs = Math.max(now - oldest, now - active.firstTokenMs);
    if (spanMs >= 180) {
      const windowTokens = active.samples.reduce((sum, item) => sum + item.tokens, 0);
      const rawTps = windowTokens / (spanMs / 1000);
      const smoothed = active.liveTps == null ? rawTps : active.liveTps * 0.55 + rawTps * 0.45;
      active.liveTps = roundTps(smoothed);
    }
  }

  function onUsage(sessionId, usage) {
    if (!usage || typeof usage !== 'object') return;
    const bucket = ensureSession(sessionId);
    if (bucket.active) {
      bucket.active.usage = usage;
    }
  }

  function settleActive(sessionId, { usage = null, now = performance.now(), timestampMs = Date.now() } = {}) {
    const bucket = ensureSession(sessionId);
    const active = bucket.active;
    if (!active) return null;
    bucket.active = null;
    const resolvedUsage = active.usage || usage || null;
    const authOut = Number(resolvedUsage?.output_tokens);
    const hasAuth = Number.isFinite(authOut) && authOut > 0;
    const outputTokens = hasAuth ? authOut : Math.round(active.estTokens);
    const estimated = !hasAuth;
    if (!Number.isFinite(outputTokens) || outputTokens <= 0) return null;

    const reasoningTokens = Number.isFinite(Number(resolvedUsage?.reasoning_tokens))
      ? Number(resolvedUsage.reasoning_tokens) : 0;
    const durationMs = active.firstTokenMs != null
      ? Math.max(150, now - active.firstTokenMs)
      : Math.max(150, now - active.requestStartMs);
    const tps = roundTps(outputTokens / (durationMs / 1000));
    if (!tps) return null;

    const ttftMs = active.firstTokenMs != null ? Math.max(0, active.firstTokenMs - active.requestStartMs) : null;
    bucket.requestCount += 1;
    bucket.localPending += 1;
    const record = {
      index: bucket.requestCount,
      tps,
      outputTokens,
      reasoningTokens,
      durationMs: Math.round(durationMs),
      ttftMs: ttftMs == null ? null : Math.round(ttftMs),
      model: active.model,
      timestampMs,
      estimated,
    };
    bucket.requests.push(record);
    if (bucket.requests.length > MAX_HISTORY) {
      bucket.requests.splice(0, bucket.requests.length - MAX_HISTORY);
    }
    bucket.latestTps = tps;
    bucket.latestEstimated = estimated;
    bucket.settledPeakTps = Math.max(bucket.settledPeakTps, tps);
    bucket.totalOutputTokens += outputTokens;
    bucket.totalReasoningTokens += reasoningTokens;
    bucket.totalGenMs += durationMs;
    if (ttftMs != null) {
      bucket.lastTtftMs = ttftMs;
      bucket.ttftSumMs += ttftMs;
      bucket.ttftCount += 1;
    }
    return record;
  }

  function snapshot(sessionId) {
    const bucket = sessions.get(bucketKey(sessionId));
    if (!bucket) {
      return {
        streaming: false,
        displayTps: null,
        peakTps: null,
        gaugeRatio: null,
        latestTps: null,
        avgTps: null,
        lastTtftMs: null,
        avgTtftMs: null,
        requestCount: 0,
        totalOutputTokens: 0,
        totalReasoningTokens: 0,
        estimated: false,
        requests: [],
      };
    }
    const streaming = Boolean(bucket.active);
    const liveTps = streaming ? bucket.active.liveTps : null;
    const displayTps = liveTps ?? bucket.latestTps;
    const rawPeak = Math.max(bucket.settledPeakTps, liveTps || 0);
    const peakTps = rawPeak > 0 ? roundTps(rawPeak) : null;
    const gaugeRatio = peakTps && displayTps != null
      ? Math.max(0, Math.min(1, displayTps / peakTps))
      : null;
    const avgTps = bucket.totalGenMs > 0 && bucket.totalOutputTokens > 0
      ? roundTps(bucket.totalOutputTokens / (bucket.totalGenMs / 1000))
      : null;
    const avgTtftMs = bucket.ttftCount > 0 ? Math.round(bucket.ttftSumMs / bucket.ttftCount) : null;
    return {
      streaming,
      displayTps,
      peakTps,
      gaugeRatio,
      latestTps: bucket.latestTps,
      avgTps,
      lastTtftMs: bucket.lastTtftMs,
      avgTtftMs,
      requestCount: bucket.requestCount,
      totalOutputTokens: bucket.totalOutputTokens,
      totalReasoningTokens: bucket.totalReasoningTokens,
      estimated: liveTps != null ? true : bucket.latestEstimated,
      requests: bucket.requests.slice(),
    };
  }

  return {
    materialize,
    hydrate,
    onModelRequested,
    onStreamDelta,
    onUsage,
    onModelResponded: (sessionId, opts) => settleActive(sessionId, opts),
    onRunFinished: (sessionId, opts) => settleActive(sessionId, opts),
    snapshot,
  };
}

function outputSpeedTone(tps, streaming = false) {
  if (Number.isFinite(tps) && tps > 0) {
    if (tps >= 60) return 'fast';
    if (tps >= 25) return 'steady';
    return 'slow';
  }
  return streaming ? 'steady' : '';
}

const SPEED_GAUGE_START_DEG = -120;
const SPEED_GAUGE_SWEEP_DEG = 240;
// 240° 底部开口对称弧：圆心 (9, 10.5)、半径 8.0，0% 左下 (2.07, 14.50) 与 100% 右下 (15.93, 14.50) 左右绝对镜像对称。
const SPEED_GAUGE_ARC_D = 'M 2.07 14.50 A 8 8 0 1 1 15.93 14.50';

function speedGaugeAngle(ratio) {
  if (ratio === null || !Number.isFinite(ratio)) return SPEED_GAUGE_START_DEG;
  const clamped = Math.max(0, Math.min(1, ratio));
  return Math.round(SPEED_GAUGE_START_DEG + clamped * SPEED_GAUGE_SWEEP_DEG);
}

function createSpeedGaugeSvg() {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  // 与左侧上下文圆环共享 18x18 视口与 1.5px 描边粗细，底部留 120° 对称开口呈现标准汽车仪表盘轮廓。
  svg.setAttribute('viewBox', '0 0 18 18');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('stroke-linejoin', 'round');
  svg.setAttribute('aria-hidden', 'true');
  svg.setAttribute('class', 'speed-gauge');

  // 对称 240° 开口底轨（0% 在左下 -120°，50% 在正顶 0°，100% 在右下 +120°）。
  const track = document.createElementNS(ns, 'path');
  track.setAttribute('d', SPEED_GAUGE_ARC_D);
  track.setAttribute('stroke-width', '1.5');
  track.setAttribute('stroke-opacity', '0.28');
  track.setAttribute('class', 'speed-gauge-track');

  // 同源动态速率弧（与底轨逐像素重合，随当前相对峰值顺时针扫过）。
  const fill = document.createElementNS(ns, 'path');
  fill.setAttribute('d', SPEED_GAUGE_ARC_D);
  fill.setAttribute('pathLength', '100');
  fill.setAttribute('stroke-width', '1.5');
  fill.setAttribute('stroke-dasharray', '0 100');
  fill.setAttribute('class', 'speed-gauge-arc');

  // 指针与中心轮毂严格同心 (9, 10.5)，0% 指向左下端点、100% 指向右下端点。
  const needle = document.createElementNS(ns, 'line');
  needle.setAttribute('x1', '9');
  needle.setAttribute('y1', '10.5');
  needle.setAttribute('x2', '9');
  needle.setAttribute('y2', '5.3');
  needle.setAttribute('stroke-width', '1.45');
  needle.setAttribute('class', 'speed-gauge-needle');

  const hub = document.createElementNS(ns, 'circle');
  hub.setAttribute('cx', '9');
  hub.setAttribute('cy', '10.5');
  hub.setAttribute('r', '1.25');
  hub.setAttribute('fill', 'currentColor');
  hub.setAttribute('stroke', 'none');

  svg.append(track, fill, needle, hub);
  return { svg, track, fill, needle, hub };
}

function renderSpeedSparkline(requests, avgTps) {
  const series = requests.slice(-14);
  if (series.length < 2) return null;
  const ns = 'http://www.w3.org/2000/svg';
  const w = 280, h = 58, padTop = 8, padBot = 6;
  const vals = series.map(item => item.tps);
  const maxVal = Math.max(...vals, avgTps || 0, 1) * 1.08;
  const minVal = Math.max(0, Math.min(...vals, avgTps || vals[0]) * 0.72);
  const span = Math.max(maxVal - minVal, 1);
  const toY = v => h - padBot - ((v - minVal) / span) * (h - padTop - padBot);
  const coords = series.map((pt, i) => ({
    x: (i / (series.length - 1)) * w,
    y: toY(pt.tps),
    ...pt,
  }));
  let linePath = `M${coords[0].x.toFixed(1)},${coords[0].y.toFixed(1)}`;
  for (let i = 0; i < coords.length - 1; i++) {
    const p0 = coords[i], p1 = coords[i + 1], cx = (p0.x + p1.x) / 2;
    linePath += ` C${cx.toFixed(1)},${p0.y.toFixed(1)} ${cx.toFixed(1)},${p1.y.toFixed(1)} ${p1.x.toFixed(1)},${p1.y.toFixed(1)}`;
  }
  const areaPath = `${linePath} L${coords.at(-1).x.toFixed(1)},${h - 2} L${coords[0].x.toFixed(1)},${h - 2} Z`;
  const gradId = 'clat-speed-spark-' + Math.random().toString(36).slice(2, 8);

  const card = el('div', 'speed-spark-card');
  const head = el('div', 'speed-spark-head');
  const title = el('span', 'speed-spark-title', () => experienceText('speed_trend'));
  const meta = el('span', 'speed-spark-meta', () => experienceText('speed_trend_meta', {
    count: series.length,
    avg: formatTpsValue(avgTps),
  }));
  head.append(title, meta);

  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', `0 0 ${w} ${h}`);
  svg.setAttribute('preserveAspectRatio', 'none');
  svg.setAttribute('class', 'speed-spark-svg');
  svg.setAttribute('role', 'img');
  CLATI18n.attribute(svg, 'aria-label', () => experienceText('speed_trend_aria'));

  const defs = document.createElementNS(ns, 'defs');
  const grad = document.createElementNS(ns, 'linearGradient');
  grad.setAttribute('id', gradId);
  grad.setAttribute('x1', '0'); grad.setAttribute('y1', '0');
  grad.setAttribute('x2', '0'); grad.setAttribute('y2', '1');
  const s1 = document.createElementNS(ns, 'stop');
  s1.setAttribute('offset', '0%'); s1.setAttribute('stop-color', 'var(--accent)'); s1.setAttribute('stop-opacity', '0.26');
  const s2 = document.createElementNS(ns, 'stop');
  s2.setAttribute('offset', '100%'); s2.setAttribute('stop-color', 'var(--accent)'); s2.setAttribute('stop-opacity', '0');
  grad.append(s1, s2);
  defs.appendChild(grad);
  svg.appendChild(defs);

  if (avgTps != null) {
    const avgLine = document.createElementNS(ns, 'line');
    const y = toY(avgTps).toFixed(1);
    avgLine.setAttribute('x1', '0'); avgLine.setAttribute('y1', y);
    avgLine.setAttribute('x2', String(w)); avgLine.setAttribute('y2', y);
    avgLine.setAttribute('stroke', 'var(--text-muted)');
    avgLine.setAttribute('stroke-width', '1');
    avgLine.setAttribute('stroke-dasharray', '3 3');
    avgLine.setAttribute('opacity', '0.5');
    svg.appendChild(avgLine);
  }

  const area = document.createElementNS(ns, 'path');
  area.setAttribute('d', areaPath);
  area.setAttribute('stroke', 'none');
  area.setAttribute('fill', `url(#${gradId})`);
  const line = document.createElementNS(ns, 'path');
  line.setAttribute('d', linePath);
  line.setAttribute('fill', 'none');
  line.setAttribute('stroke', 'var(--accent)');
  line.setAttribute('stroke-width', '1.8');
  line.setAttribute('stroke-linecap', 'round');
  line.setAttribute('stroke-linejoin', 'round');

  const last = coords.at(-1);
  const pulse = document.createElementNS(ns, 'circle');
  pulse.setAttribute('cx', last.x.toFixed(1)); pulse.setAttribute('cy', last.y.toFixed(1));
  pulse.setAttribute('r', '4.5'); pulse.setAttribute('fill', 'var(--accent)'); pulse.setAttribute('opacity', '0.22');
  const dot = document.createElementNS(ns, 'circle');
  dot.setAttribute('cx', last.x.toFixed(1)); dot.setAttribute('cy', last.y.toFixed(1));
  dot.setAttribute('r', '2.5'); dot.setAttribute('fill', 'var(--accent)');

  const crosshair = document.createElementNS(ns, 'line');
  crosshair.setAttribute('y1', '2'); crosshair.setAttribute('y2', String(h - 2));
  crosshair.setAttribute('stroke', 'var(--text)'); crosshair.setAttribute('stroke-width', '1');
  crosshair.setAttribute('stroke-dasharray', '2 2'); crosshair.setAttribute('opacity', '0');
  const hoverDot = document.createElementNS(ns, 'circle');
  hoverDot.setAttribute('r', '3.5'); hoverDot.setAttribute('fill', 'var(--surface-raised)');
  hoverDot.setAttribute('stroke', 'var(--accent)'); hoverDot.setAttribute('stroke-width', '2');
  hoverDot.setAttribute('opacity', '0');

  svg.append(area, line, pulse, dot, crosshair, hoverDot);

  svg.addEventListener('pointermove', event => {
    const rect = svg.getBoundingClientRect();
    if (!rect.width) return;
    const relX = ((event.clientX - rect.left) / rect.width) * w;
    let best = coords[0], bestDist = Infinity;
    for (const pt of coords) {
      const d = Math.abs(pt.x - relX);
      if (d < bestDist) { bestDist = d; best = pt; }
    }
    crosshair.setAttribute('x1', best.x.toFixed(1));
    crosshair.setAttribute('x2', best.x.toFixed(1));
    crosshair.setAttribute('opacity', '0.35');
    hoverDot.setAttribute('cx', best.x.toFixed(1));
    hoverDot.setAttribute('cy', best.y.toFixed(1));
    hoverDot.setAttribute('opacity', '1');
    title.textContent = experienceText('speed_trend_point', { index: best.index, tps: formatTpsValue(best.tps) });
    meta.textContent = [best.model, formatDurationMs(best.durationMs)].filter(Boolean).join(' · ');
  });
  svg.addEventListener('pointerleave', () => {
    crosshair.setAttribute('opacity', '0');
    hoverDot.setAttribute('opacity', '0');
    CLATI18n.bind(title, 'textContent', () => experienceText('speed_trend'));
    CLATI18n.bind(meta, 'textContent', () => experienceText('speed_trend_meta', {
      count: series.length,
      avg: formatTpsValue(avgTps),
    }));
  });

  card.append(head, svg);
  return card;
}

function installOutputSpeedPopover(actions) {
  const tracker = createOutputSpeedTracker();
  const seat = el('div', 'speed-seat');
  const trigger = el('button', 'icon-button speed-trigger');
  trigger.type = 'button';
  trigger.id = 'output-speed';
  trigger.setAttribute('aria-expanded', 'false');
  trigger.setAttribute('aria-haspopup', 'dialog');

  const gauge = createSpeedGaugeSvg();
  trigger.append(gauge.svg);

  const popup = el('section', 'speed-popover hidden');
  popup.setAttribute('role', 'dialog');
  CLATI18n.attribute(popup, 'aria-label', () => experienceText('speed_title'));
  seat.append(trigger, popup);

  const usageSeat = actions.querySelector('.usage-seat');
  if (usageSeat) usageSeat.after(seat);
  else actions.prepend(seat);

  let throttleTimer = null;
  const currentSession = () => state.sessionId || null;

  function paintGauge(snap) {
    const ratio = snap.gaugeRatio;
    const hasData = ratio !== null;
    const clamped = hasData ? Math.max(0, Math.min(1, ratio)) : 0;
    // 以本会话最大速率作为 100% 满偏（对称 240°：左下 -120° 顺时针至右下 +120°）。
    const deg = speedGaugeAngle(hasData ? clamped : null);
    gauge.svg.classList.toggle('unknown', !hasData);
    gauge.svg.classList.toggle('is-streaming', snap.streaming);
    gauge.needle.style.transform = `rotate(${deg}deg)`;
    gauge.fill.style.opacity = hasData ? '1' : '0';
    gauge.fill.setAttribute('stroke-dasharray', `${(clamped * 100).toFixed(1)} 100`);
    trigger.dataset.ratio = hasData ? String(Math.round(clamped * 100)) : '';
    trigger.dataset.streaming = snap.streaming ? 'true' : 'false';
    const tone = outputSpeedTone(snap.displayTps, snap.streaming);
    if (tone) trigger.dataset.tone = tone;
    else delete trigger.dataset.tone;
    const pct = Math.round(clamped * 100);
    const tpsText = formatTpsValue(snap.displayTps);
    CLATI18n.attribute(trigger, 'aria-label', () => hasData
      ? experienceText('speed_aria_live', { tps: tpsText, percent: pct })
      : experienceText('speed_aria_idle'));
  }

  function renderPopover() {
    const snap = tracker.snapshot(currentSession());
    paintGauge(snap);
    popup.replaceChildren();

    const hero = el('div', 'speed-hero');
    const heroLeft = el('div', 'speed-hero-main');
    const valueLine = el('strong', 'speed-hero-value');
    valueLine.textContent = snap.displayTps != null ? `${formatTpsValue(snap.displayTps)} tok/s` : '—';
    if (snap.displayTps != null && snap.estimated) {
      valueLine.append(' ', el('span', 'speed-est-tag', () => experienceText('speed_estimated_badge')));
    }
    const sub = el('span', 'speed-hero-sub');
    if (snap.gaugeRatio != null) {
      const pct = Math.round(snap.gaugeRatio * 100);
      CLATI18n.bind(sub, 'textContent', () => experienceText('speed_peak_ratio', { percent: pct }));
    } else {
      CLATI18n.bind(sub, 'textContent', () => experienceText('speed_state_idle'));
    }
    heroLeft.append(valueLine, sub);
    const stateBadge = el('span', 'speed-state-badge', () => experienceText(
      snap.streaming ? 'speed_state_live' : snap.displayTps != null ? 'speed_state_latest' : 'speed_state_idle'
    ));
    if (snap.streaming) stateBadge.dataset.live = 'true';
    hero.append(heroLeft, stateBadge);
    popup.append(hero);

    const row = (labelKey, text) => {
      const node = el('div', 'usage-row');
      node.append(el('span', '', () => experienceText(labelKey)), el('span', '', text));
      popup.append(node);
    };
    row('speed_peak', snap.peakTps != null ? `${formatTpsValue(snap.peakTps)} tok/s` : '—');
    row('speed_avg', snap.avgTps != null ? `${formatTpsValue(snap.avgTps)} tok/s` : '—');
    if (snap.lastTtftMs != null) {
      const ttftText = snap.avgTtftMs != null && snap.requestCount > 1
        ? experienceText('speed_ttft_summary', {
          last: formatDurationMs(snap.lastTtftMs),
          avg: formatDurationMs(snap.avgTtftMs),
        })
        : formatDurationMs(snap.lastTtftMs);
      row('speed_ttft', ttftText);
    }
    if (snap.requestCount > 0) {
      row('speed_requests', String(snap.requestCount));
      row('speed_output_tokens', snap.totalOutputTokens.toLocaleString(CLATI18n.locale));
      if (snap.totalReasoningTokens > 0) {
        row('speed_reasoning_tokens', snap.totalReasoningTokens.toLocaleString(CLATI18n.locale));
      }
    }
    const spark = renderSpeedSparkline(snap.requests, snap.avgTps);
    if (spark) popup.append(spark);
  }

  function refreshNow() {
    clearTimeout(throttleTimer);
    throttleTimer = null;
    const snap = tracker.snapshot(currentSession());
    paintGauge(snap);
    if (!popup.classList.contains('hidden')) renderPopover();
  }

  function scheduleRefresh() {
    if (throttleTimer) return;
    throttleTimer = setTimeout(refreshNow, 150);
  }

  const popover = attachComposerPopup(seat, trigger, popup, renderPopover, 'center', { hover: true });
  trigger.onclick = popover.toggle;
  CLATI18n.onChange(refreshNow);
  refreshNow();

  return {
    onSessionChange(nextSessionId) {
      if (nextSessionId) tracker.materialize(nextSessionId);
      refreshNow();
    },
    hydrate(sessionId, persisted) {
      if (tracker.hydrate(sessionId, persisted)) refreshNow();
    },
    onModelRequested(event) {
      tracker.onModelRequested(currentSession(), { model: event?.model || '' });
      refreshNow();
    },
    onModelStream(inner) {
      if (!inner || !inner.type) return;
      if (inner.type === 'usage') {
        tracker.onUsage(currentSession(), inner);
      } else if (['text_delta', 'refusal_delta', 'reasoning_delta', 'reasoning_summary_delta', 'tool_arguments_delta'].includes(inner.type)) {
        tracker.onStreamDelta(currentSession(), { text: inner.delta || '' });
        scheduleRefresh();
      }
    },
    onModelResponded() {
      tracker.onModelResponded(currentSession());
      refreshNow();
    },
    onRunFinished(event) {
      tracker.onRunFinished(currentSession(), { usage: event?.usage || null });
      refreshNow();
    },
    snapshot: () => tracker.snapshot(currentSession()),
  };
}
