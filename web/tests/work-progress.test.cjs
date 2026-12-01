const { test } = require('node:test');
const assert = require('node:assert/strict');
const fs = require('node:fs');
const vm = require('node:vm');

function loadWorkProgress() {
  const scope = {
    console,
    performance: { now: () => 0 },
  };
  vm.createContext(scope);
  vm.runInContext(fs.readFileSync('web/work-progress-orb.js', 'utf8'), scope);
  vm.runInContext(fs.readFileSync('web/work-progress.js', 'utf8'), scope);
  return scope;
}

test('resolveWorkOrbMode maps all 10 lifecycle and tool states accurately', () => {
  const { resolveWorkOrbMode } = loadWorkProgress();
  assert.equal(resolveWorkOrbMode({ status: 'idle' }), 'idle');
  assert.equal(resolveWorkOrbMode({ status: 'complete' }), 'complete');
  assert.equal(resolveWorkOrbMode({ status: 'stopped' }), 'stopped');
  assert.equal(resolveWorkOrbMode({ status: 'error' }), 'error');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'thinking' }), 'solving');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'waiting_model' }), 'connecting');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'retrying' }), 'connecting');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'streaming' }), 'composing');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'waiting' }), 'breathing');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'tool', toolName: 'read_file' }), 'searching');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'tool', toolName: 'grep_search' }), 'searching');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'tool', toolName: 'mcp_github_list' }), 'connecting');
  assert.equal(resolveWorkOrbMode({ status: 'running', phase: 'tool', toolName: 'exec_command' }), 'working');
});

test('work progress tracker updates phases, tool trail, todos, and never fakes percent without todos', () => {
  const { createWorkProgressTracker } = loadWorkProgress();
  const tracker = createWorkProgressTracker();
  const sid = 'sess-main';

  // 空闲无 todo 无工具调用时不显示卡片。
  let snap = tracker.snapshot(sid, 1000);
  assert.equal(snap.visible, false);
  assert.equal(snap.percent, null);

  // 运行启动后展示粒子球与计时，但不伪造百分比。
  tracker.onRunStarted(sid, { now: 1000 });
  snap = tracker.snapshot(sid, 3500);
  assert.equal(snap.visible, true);
  assert.equal(snap.status, 'running');
  assert.equal(snap.orbMode, 'solving');
  assert.equal(snap.percent, null);
  assert.equal(snap.elapsedMs, 2500);

  // 模型请求与流式阶段切换。
  tracker.onModelRequested(sid);
  assert.equal(tracker.snapshot(sid, 3600).orbMode, 'connecting');
  tracker.onModelStream(sid, { type: 'text_delta', delta: 'hi' });
  assert.equal(tracker.snapshot(sid, 3700).orbMode, 'composing');

  // 工具执行阶段切换与耗时记录。
  tracker.onToolRequested(sid, { id: 'c1', tool: 'read_file', now: 4000 });
  snap = tracker.snapshot(sid, 4500);
  assert.equal(snap.orbMode, 'searching');
  assert.equal(snap.toolCount, 1);
  assert.equal(snap.recentTools[0].status, 'running');

  // 等待用户确认时进入 breathing 态。
  tracker.onWaitingChange(sid, { key: 'rpc-1', waiting: true, kind: 'approval' });
  assert.equal(tracker.snapshot(sid, 4600).orbMode, 'breathing');
  tracker.onWaitingChange(sid, { key: 'rpc-1', waiting: false, kind: 'approval' });
  assert.equal(tracker.snapshot(sid, 4700).orbMode, 'searching');

  tracker.onToolFinished(sid, { id: 'c1', tool: 'read_file', isError: false, now: 5200 });
  snap = tracker.snapshot(sid, 5300);
  assert.equal(snap.recentTools[0].status, 'complete');
  assert.equal(snap.recentTools[0].durationMs, 1200);
  assert.equal(snap.orbMode, 'solving');

  // 接入 todo_write 后呈现真实百分比。
  tracker.syncWorkflow(sid, {
    busy: true,
    todos: [
      { content: 'Step 1', status: 'completed' },
      { content: 'Step 2', status: 'completed' },
      { content: 'Step 3', status: 'in_progress' },
    ],
  }, { now: 5500, runActive: true });
  snap = tracker.snapshot(sid, 6000);
  assert.equal(snap.done, 2);
  assert.equal(snap.total, 3);
  assert.equal(snap.percent, 67);

  // 运行完成进入 complete 终态，锁定累计用时。
  tracker.onRunFinished(sid, { type: 'run_completed', now: 8000 });
  snap = tracker.snapshot(sid, 15000);
  assert.equal(snap.status, 'complete');
  assert.equal(snap.orbMode, 'complete');
  assert.equal(snap.elapsedMs, 7000);
});

test('replay staging commits cleanly to target session without corrupting previous session', () => {
  const { createWorkProgressTracker } = loadWorkProgress();
  const tracker = createWorkProgressTracker();

  // 会话 A 已有工具调用记录。
  tracker.onRunStarted('sess-a', { now: 100 });
  tracker.onToolRequested('sess-a', { id: 'a1', tool: 'shell', now: 200 });
  tracker.onToolFinished('sess-a', { id: 'a1', tool: 'shell', isError: false, now: 700 });
  tracker.onRunFinished('sess-a', { type: 'run_completed', now: 1100 });

  // 切到会话 B：replay.begin 先于 subscribed 到达，期间使用暂存桶不破坏 sess-a。
  tracker.resetReplay();
  tracker.onReplayEvent({ type: 'user_message', time_ms: 10_000 });
  tracker.onReplayEvent({ type: 'tool_requested', time_ms: 10_200, call: { id: 'b1', name: 'read_file' } });
  tracker.onReplayEvent({ type: 'tool_finished', time_ms: 11_200, call_id: 'b1', tool: 'read_file', is_error: false });
  tracker.onReplayEvent({ type: 'tool_requested', time_ms: 11_300, call: { id: 'b2', name: 'edit_file' } });
  tracker.onReplayEvent({ type: 'tool_finished', time_ms: 12_300, call_id: 'b2', tool: 'edit_file', is_error: false });
  tracker.onReplayEvent({ type: 'turn_ended', time_ms: 15_000, reason: 'completed' });
  // 10 小时后开启第 2 轮（耗时 3 秒）：回放累计用时只算活跃轮次（5s + 3s = 8s），不计入 10 小时静置间隔。
  const tenHoursLater = 15_000 + 10 * 3600 * 1000;
  tracker.onReplayEvent({ type: 'user_message', time_ms: tenHoursLater });
  tracker.onReplayEvent({ type: 'turn_ended', time_ms: tenHoursLater + 3000, reason: 'completed' });
  tracker.commitReplay('sess-b');

  const snapB = tracker.snapshot('sess-b');
  assert.equal(snapB.visible, true);
  assert.equal(snapB.status, 'complete');
  assert.equal(snapB.toolCount, 2);
  assert.equal(snapB.elapsedMs, 8000);
  assert.equal(snapB.recentTools[0].durationMs, 1000);

  // 原会话 A 数据完全未受影响。
  const snapA = tracker.snapshot('sess-a');
  assert.equal(snapA.toolCount, 1);
  assert.equal(snapA.elapsedMs, 1000);
});
