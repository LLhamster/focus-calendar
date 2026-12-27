import { useEffect, useRef, useState } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { timerService, type TimerAction, type TimerSnapshot } from '../services/timer';
import { taskService, type Task } from '../services/tasks';
import type { DesktopSettings } from '../services/reports';

const stateLabels: Record<TimerSnapshot['state'], string> = {
  idle: '待专注',
  focusing: '专注中',
  paused: '已暂停',
  recovery_required: '待恢复',
  finished: '已完成',
  cancelled: '已取消',
  resting: '休息中',
};

function formatClock(milliseconds: number): string {
  if (!Number.isFinite(milliseconds)) return '--:--';
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000));
  const mins = Math.floor(seconds / 60);
  const secs = seconds % 60;
  return `${String(mins).padStart(2, '0')}:${String(secs).padStart(2, '0')}`;
}

export function MiniTimerView({
  settings,
  onExpand,
  onExitRequested,
}: {
  settings: DesktopSettings | null;
  onExpand: () => void;
  onExitRequested?: (snapshot: TimerSnapshot | null) => void;
}) {
  const [snapshot, setSnapshot] = useState<TimerSnapshot | null>(null);
  const [fallbackTask, setFallbackTask] = useState<Task | null>(null);
  const [busy, setBusy] = useState(false);
  const busyRef = useRef(false);

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    void taskService
      .list()
      .then(list => {
        if (alive) setFallbackTask(list.find(t => t.status === 'open') ?? list[0] ?? null);
      })
      .catch(() => {});
    async function refresh() {
      if (busyRef.current) return;
      try {
        const value = await timerService.snapshot();
        if (!alive) return;
        setSnapshot(value);
        if (value.exit_requested) {
          onExitRequested?.(value);
          onExpand();
        } else if (value.state === 'recovery_required') {
          onExpand();
        }
      } catch {
        /* keep last reading */
      }
    }
    void refresh();
    const timer = window.setInterval(() => void refresh(), 1000);
    return () => {
      alive = false;
      window.clearInterval(timer);
    };
  }, [onExpand, onExitRequested]);

  async function send(action: TimerAction) {
    if (!snapshot || busyRef.current) return;
    busyRef.current = true;
    setBusy(true);
    try {
      const next = await timerService.command(crypto.randomUUID(), snapshot.revision, action);
      setSnapshot(next);
    } catch {
      /* ignore transient conflict, next tick refreshes */
    } finally {
      busyRef.current = false;
      setBusy(false);
    }
  }

  const state = snapshot?.state ?? 'idle';
  const defaultFocusMs = settings?.focus_ms ?? 1_500_000;
  const remaining =
    state === 'resting'
      ? (snapshot?.rest_remaining_ms ?? 0)
      : state === 'idle' || !snapshot?.session
        ? defaultFocusMs
        : snapshot.session.target_ms - snapshot.session.active_ms;
  const totalMs =
    state === 'resting'
      ? (snapshot?.short_break_ms ?? 300_000)
      : state === 'idle' || !snapshot?.session
        ? defaultFocusMs
        : snapshot.session.target_ms;
  const progressPct =
    state === 'idle' || totalMs <= 0
      ? 0
      : Math.min(100, Math.max(0, ((totalMs - remaining) / totalMs) * 100));

  const taskTitle =
    state !== 'idle' && snapshot?.session
      ? snapshot.session.task.title
      : (fallbackTask?.title ?? '暂无待完成任务');

  const canQuickToggle =
    state === 'focusing' ||
    state === 'paused' ||
    (state === 'idle' && fallbackTask !== null && fallbackTask.status === 'open');

  function handleQuickToggle() {
    if (state === 'focusing') {
      void send({ kind: 'pause' });
    } else if (state === 'paused') {
      void send({ kind: 'resume' });
    } else if (state === 'idle' && fallbackTask) {
      void send({
        kind: 'start',
        task_id: fallbackTask.task_id,
        focus_ms: settings?.focus_ms ?? 1_500_000,
        short_break_ms: settings?.short_break_ms ?? 300_000,
        long_break_ms: settings?.long_break_ms ?? 900_000,
      });
    }
  }

  return (
    <div className="mini-shell" data-tauri-drag-region aria-label="迷你专注模式">
      <div className="mini-body" data-tauri-drag-region>
        <div className="mini-task-col" data-tauri-drag-region>
          <div className="mini-status-row">
            <span className={`status-dot ${state}`} aria-hidden="true" />
            <span>{stateLabels[state]}</span>
          </div>
          <p className="mini-task-title" title={taskTitle}>
            {taskTitle}
          </p>
        </div>

        <div className="mini-right">
          <strong className="mini-time" aria-label={`剩余时间 ${formatClock(remaining)}`}>
            {formatClock(remaining)}
          </strong>
          <div className="mini-controls">
            {canQuickToggle && (
              <button
                type="button"
                className="icon-btn primary"
                disabled={busy}
                onClick={handleQuickToggle}
                title={state === 'focusing' ? '暂停' : state === 'paused' ? '继续专注' : '开始专注'}
                aria-label={state === 'focusing' ? '暂停' : state === 'paused' ? '继续专注' : '开始专注'}
              >
                {state === 'focusing' ? (
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.2" strokeLinecap="round">
                    <line x1="8" y1="5" x2="8" y2="19" />
                    <line x1="16" y1="5" x2="16" y2="19" />
                  </svg>
                ) : (
                  <svg width="14" height="14" viewBox="0 0 24 24" fill="currentColor">
                    <polygon points="7,4 20,12 7,20" />
                  </svg>
                )}
              </button>
            )}
            <button
              type="button"
              className="icon-btn"
              onClick={onExpand}
              title="还原完整窗口"
              aria-label="还原完整窗口"
            >
              <svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                <polyline points="15 3 21 3 21 9" />
                <polyline points="9 21 3 21 3 15" />
                <line x1="21" y1="3" x2="14" y2="10" />
                <line x1="3" y1="21" x2="10" y2="14" />
              </svg>
            </button>
          </div>
        </div>
      </div>

      <div className="mini-progress-track" aria-hidden="true">
        <div className="mini-progress-fill" style={{ width: `${progressPct}%` }} />
      </div>
    </div>
  );
}
