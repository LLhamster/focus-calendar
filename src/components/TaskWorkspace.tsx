import { useEffect, useState, type FormEvent } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { errorMessage, taskService, type Task, type TaskInput } from '../services/tasks';
import { TimerPanel } from './TimerPanel';
import { duration, type DayReport, type DesktopSettings } from '../services/reports';
import type { TimerSnapshot } from '../services/timer';

export function TaskWorkspace({
  compact = false,
  report,
  settings,
  refreshKey = 0,
  onChanged,
  onEnterMini,
  onExitRequested,
}: {
  compact?: boolean;
  report?: DayReport | null;
  settings?: DesktopSettings | null;
  refreshKey?: number;
  onChanged?: () => void;
  onEnterMini?: () => void;
  onExitRequested?: (snapshot: TimerSnapshot | null) => void;
}) {
  const [tasks, setTasks] = useState<Task[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [formOpen, setFormOpen] = useState(false);
  const [editing, setEditing] = useState<Task | null>(null);
  const [title, setTitle] = useState('');
  const [minutes, setMinutes] = useState('25');
  const [outcome, setOutcome] = useState('');
  const [deleting, setDeleting] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);

  const visibleTasks = tasks.filter(
    task =>
      showAll ||
      !report ||
      (task.planned_start_utc && task.planned_end_utc
        ? Date.parse(task.planned_start_utc) < report.end_ms &&
          Date.parse(task.planned_end_utc) > report.start_ms
        : task.all_day_start_date && task.all_day_end_date
          ? task.all_day_start_date <= report.date && task.all_day_end_date > report.date
          : true),
  );

  async function load() {
    setLoading(true);
    setError('');
    try {
      if (!isTauri()) throw new Error('请在桌面客户端中管理任务，浏览器预览无法访问本地数据库。');
      setTasks(await taskService.list());
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setLoading(false);
    }
  }
  useEffect(() => {
    void load();
  }, [refreshKey]);

  function resetForm() {
    setEditing(null);
    setTitle('');
    setMinutes('25');
    setOutcome('');
    setFormOpen(false);
  }

  function startCreate() {
    setEditing(null);
    setTitle('');
    setMinutes('25');
    setOutcome('');
    setNotice('');
    setFormOpen(open => !open);
  }

  function edit(task: Task) {
    setEditing(task);
    setTitle(task.title);
    setMinutes(String(task.target_ms / 60_000));
    setOutcome(task.expected_outcome);
    setNotice('');
    setFormOpen(true);
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    const targetMs = Math.round(Number(minutes) * 60_000);
    if (!Number.isSafeInteger(targetMs) || targetMs < 1 || targetMs > 86_400_000) {
      setError('专注目标需大于 0，且不超过 1440 分钟。');
      return;
    }
    const input: TaskInput = {
      title,
      target_ms: targetMs,
      expected_outcome: outcome,
      time_zone:
        editing?.time_zone ??
        settings?.time_zone ??
        Intl.DateTimeFormat().resolvedOptions().timeZone,
      planned_start_utc: editing?.planned_start_utc ?? null,
      planned_end_utc: editing?.planned_end_utc ?? null,
      all_day_start_date: editing?.all_day_start_date ?? null,
      all_day_end_date: editing?.all_day_end_date ?? null,
    };
    setBusy(true);
    setError('');
    setNotice('');
    try {
      const saved = editing
        ? await taskService.update(editing, input)
        : await taskService.create(input);
      setTasks(current =>
        editing
          ? current.map(task => (task.task_id === saved.task_id ? saved : task))
          : [saved, ...current],
      );
      resetForm();
      setNotice('任务已保存到本机。');
      onChanged?.();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  async function changeTask(task: Task, action: 'status' | 'delete') {
    if (busy) return;
    setBusy(true);
    setError('');
    setNotice('');
    try {
      if (action === 'delete') {
        await taskService.delete(task);
        setTasks(current => current.filter(item => item.task_id !== task.task_id));
        setNotice('任务已移除，已有执行记录会保留。');
      } else {
        const saved = await taskService.setCompleted(task);
        setTasks(current =>
          current.map(item => (item.task_id === saved.task_id ? saved : item)),
        );
        setNotice(saved.status === 'completed' ? '已标记完成。' : '已重新打开任务。');
      }
      if (editing?.task_id === task.task_id) resetForm();
      setDeleting(null);
      onChanged?.();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  return (
    <section
      className={`workspace ${compact ? 'compact' : ''}`}
      aria-label={compact ? '当前计时' : '今日任务'}
    >
      <TimerPanel
        tasks={tasks}
        compact={compact}
        defaults={settings}
        onEnterMini={onEnterMini}
        onExitRequested={onExitRequested}
      />

      <div hidden={compact}>
        <div className="tasks-section" aria-busy={loading}>
          <div className="tasks-toolbar">
            <div className="tasks-toolbar-left">
              <h2>任务清单</h2>
              <span className="count-chip">{visibleTasks.length}</span>
            </div>
            <div className="tasks-toolbar-right">
              <label className="checkbox-label">
                <input
                  type="checkbox"
                  checked={showAll}
                  onChange={event => setShowAll(event.target.checked)}
                />
                全部日期
              </label>
              <button
                type="button"
                className="secondary"
                disabled={busy || loading}
                onClick={() => void load()}
              >
                刷新
              </button>
              <button
                type="button"
                className="ink-button"
                disabled={busy || loading || !isTauri()}
                onClick={startCreate}
              >
                {formOpen && !editing ? '收起新建' : '+ 新建任务'}
              </button>
            </div>
          </div>

          {error && (
            <p role="alert" className="error">
              {error}
            </p>
          )}
          {notice && (
            <p role="status" className="notice">
              {notice}
            </p>
          )}

          {formOpen && (
            <form onSubmit={save} className="inline-task-form">
              <fieldset disabled={busy || loading || !isTauri()}>
                <div className="inline-form-grid">
                  <label htmlFor="task-title">
                    {editing ? '编辑任务名称' : '任务名称'}
                    <input
                      id="task-title"
                      required
                      maxLength={200}
                      value={title}
                      onChange={e => setTitle(e.target.value)}
                      placeholder="例如：完成 Rust 所有权练习"
                    />
                  </label>
                  <label htmlFor="task-minutes">
                    专注目标（分钟）
                    <input
                      id="task-minutes"
                      type="number"
                      required
                      min="0.001"
                      max="1440"
                      step="any"
                      value={minutes}
                      onChange={e => setMinutes(e.target.value)}
                    />
                  </label>
                </div>
                <label htmlFor="task-outcome">
                  预期成果<span>选填</span>
                  <textarea
                    id="task-outcome"
                    maxLength={4000}
                    rows={2}
                    value={outcome}
                    onChange={e => setOutcome(e.target.value)}
                    placeholder="结束时，希望具体完成什么？"
                  />
                </label>
                <div className="form-actions">
                  <button type="submit">
                    {busy ? '正在保存…' : editing ? '保存修改' : '创建任务'}
                  </button>
                  <button type="button" className="secondary" onClick={resetForm}>
                    取消
                  </button>
                </div>
              </fieldset>
            </form>
          )}

          {loading ? (
            <p className="empty-state">正在读取本地任务…</p>
          ) : visibleTasks.length === 0 && !error ? (
            <p className="empty-state">
              还没有任务。点击右上角「+ 新建任务」，写下今天最想推进的目标。
            </p>
          ) : (
            <ul className="task-cards">
              {visibleTasks.map(task => {
                const isGoogle = task.source_kind === 'google_calendar';
                const readonlyPlan = isGoogle && !task.managed;
                const doneMs = report?.cumulative_task_totals[task.task_id] ?? 0;
                const pct =
                  task.target_ms > 0 ? Math.min(100, (doneMs / task.target_ms) * 100) : 0;
                const completed = task.status === 'completed';
                return (
                  <li
                    key={task.task_id}
                    className={`task-card ${completed ? 'is-completed' : ''}`}
                  >
                    <button
                      type="button"
                      className={`task-check-btn ${completed ? 'is-checked' : ''}`}
                      disabled={busy}
                      onClick={() => void changeTask(task, 'status')}
                      aria-label={completed ? `重新打开 ${task.title}` : `标记完成 ${task.title}`}
                      title={completed ? '重新打开' : '标记完成'}
                    >
                      {completed && (
                        <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round">
                          <polyline points="20 6 9 17 4 12" />
                        </svg>
                      )}
                    </button>

                    <div className="task-card-body">
                      <div className="task-card-top">
                        <h3 className="task-card-title">{task.title}</h3>
                        <div className="task-badges">
                          <span className={`task-state ${completed ? 'completed' : ''}`}>
                            {completed ? '已完成' : '进行中'}
                          </span>
                        </div>
                      </div>

                      <div className="task-meta-row">
                        <span>
                          {isGoogle
                            ? readonlyPlan
                              ? 'Google 日历（只读/重复实例）'
                              : 'Google 日历'
                            : '本地任务'}
                        </span>
                        <span>目标 {Number((task.target_ms / 60_000).toFixed(3))} 分钟</span>
                        <span>
                          累计有效 <strong>{duration(doneMs)}</strong>
                        </span>
                      </div>

                      {task.target_ms > 0 && (
                        <div
                          className="custom-progress"
                          role="progressbar"
                          aria-label={`${task.title}累计专注达成比例`}
                          aria-valuenow={Math.round(pct)}
                          aria-valuemin={0}
                          aria-valuemax={100}
                        >
                          <div className="custom-progress-fill" style={{ width: `${pct}%` }} />
                        </div>
                      )}

                      {task.expected_outcome && (
                        <p className="task-outcome">{task.expected_outcome}</p>
                      )}
                      {readonlyPlan && (
                        <p className="view-note">
                          会议或重复事件实例首轮只读，禁止修改其日历计划；你仍可直接为其开始专注计时。
                        </p>
                      )}

                      <div className="task-actions">
                        <button
                          type="button"
                          className={completed ? 'text-button' : 'accent-text-button'}
                          disabled={busy}
                          onClick={() => void changeTask(task, 'status')}
                        >
                          {completed ? '重新打开' : '标记完成'}
                        </button>
                        <button
                          type="button"
                          className="text-button"
                          disabled={busy || readonlyPlan}
                          onClick={() => edit(task)}
                        >
                          编辑
                        </button>
                        <button
                          type="button"
                          className="text-button"
                          disabled={busy || readonlyPlan}
                          onClick={() => setDeleting(task.task_id)}
                        >
                          移除
                        </button>
                      </div>

                      {deleting === task.task_id && (
                        <div className="delete-confirm">
                          <p>
                            {isGoogle
                              ? '移除此计划并同步删除 Google 日历对应事件？已有专注记录会保留。'
                              : '移除此任务？已有执行记录会保留。'}
                          </p>
                          <button
                            type="button"
                            disabled={busy}
                            onClick={() => void changeTask(task, 'delete')}
                          >
                            确认移除
                          </button>
                          <button
                            type="button"
                            className="secondary"
                            disabled={busy}
                            onClick={() => setDeleting(null)}
                          >
                            取消
                          </button>
                        </div>
                      )}
                    </div>
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </div>
    </section>
  );
}
