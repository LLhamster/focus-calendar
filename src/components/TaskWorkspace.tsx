import { useEffect, useState, type ReactNode, type FormEvent } from 'react';
import { isTauri } from '@tauri-apps/api/core';
import { errorMessage, taskService, type Task, type TaskInput } from '../services/tasks';
import { Drawer, Icon, More, TaskNotes } from './Controls';
import { TimerPanel } from './TimerPanel';
import { completedRounds, duration, type DayReport, type DesktopSettings } from '../services/reports';
import type { TimerSnapshot } from '../services/timer';

export function TaskWorkspace({
  compact = false, selected, onSelect, mini, onExpand, onGoToday, themeButton,
  report,
  settings,
  refreshKey = 0,
  onChanged,
  onEnterMini,
  onExitRequested,
}: {
  compact?: boolean;
  selected: string;
  onSelect: (id: string) => void;
  mini: boolean;
  onExpand: () => void;
  onGoToday: () => void;
  themeButton: ReactNode;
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
  const [description, setDescription] = useState('');
  const [filters, setFilters] = useState(false);
  const [detailId, setDetailId] = useState<string | null>(null);
  const [inspectedTask, setInspectedTask] = useState<Task | null>(null);
  const [outcome, setOutcome] = useState('');
  const [deleting, setDeleting] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);

  useEffect(() => {
    if (!notice) return;
    const timeout = window.setTimeout(() => setNotice(''), 2400);
    return () => window.clearTimeout(timeout);
  }, [notice]);

  const visibleTasks = tasks.filter(
    task =>
      showAll ||
      (task.planned_start_utc && task.planned_end_utc
        ? !!report && Date.parse(task.planned_start_utc) < report.end_ms &&
          Date.parse(task.planned_end_utc) > report.start_ms
        : task.all_day_start_date && task.all_day_end_date
          ? !!report && task.all_day_start_date <= report.date && task.all_day_end_date > report.date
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
    setDescription('');
    setOutcome('');
    setFormOpen(false);
  }

  function startCreate() {
    resetForm();
    setNotice('');
    setFormOpen(true);
  }

  function edit(task: Task) {
    setEditing(task);
    setTitle(task.title);
    setMinutes(String(task.target_ms / 60_000));
    setDescription(task.description ?? '');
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
      description,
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
      if (saved.status === 'open') onSelect(saved.task_id);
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
      if (task.task_id === selected) onSelect('');
      if (task.task_id === detailId) setDetailId(null);
      if (editing?.task_id === task.task_id) resetForm();
      setDeleting(null);
      onChanged?.();
    } catch (failure) {
      setError(errorMessage(failure));
    } finally {
      setBusy(false);
    }
  }

  const pending = visibleTasks.filter(task => task.status === 'open');
  const completed = visibleTasks.filter(task => task.status === 'completed');
  const current = pending.find(task => task.task_id === selected) ?? pending[0];
  useEffect(() => {
    if (report && !compact && !loading && current && !selected) onSelect(current.task_id);
  }, [current, selected, onSelect, report, compact, loading]);
  const today = report && new Date(report.start_ms).toLocaleDateString('zh-CN', {
    timeZone: report.time_zone, month: 'long', day: 'numeric', weekday: 'long',
  }).replace('星期', ' · 星期');
  const total = Math.floor((report?.total_active_ms ?? 0) / 60000);
  const doneMs = (task: Task) => report?.cumulative_task_totals[task.task_id] ?? 0;
  const showDetails = Boolean(current && detailId === current.task_id);
  const readonly = (task: Task) => task.source_kind === 'google_calendar' && !task.managed;

  function row(task: Task, runningId?: string) {
    const done = task.status === 'completed';
    const active = runningId ? runningId === task.task_id : !done && current?.task_id === task.task_id;
    const source = task.source_kind === 'google_calendar' ? (readonly(task) ? 'Google 日历（只读）' : 'Google 日历') : '本地任务';
    return <li key={task.task_id}>
      <div className={`plan-row${active ? ' selected' : ''}${done ? ' completed' : ''}`}>
        <button className="plain complete-task" disabled={busy}
          title={done ? '重新打开' : '标记完成'} aria-label={`${done ? '重新打开' : '标记完成'} ${task.title}`}
          onClick={() => void changeTask(task, 'status')}>
          <span>{done && <Icon name="check" size={16} />}</span>
        </button>
        <button className="plain select-plan" title={`${task.title} · ${source} · 累计有效 ${duration(doneMs(task))}`}
          aria-pressed={active} onClick={() => {
            if (runningId || done) { setInspectedTask(task); return; }
            onSelect(task.task_id);
            if (window.matchMedia('(max-width: 760px)').matches) {
              document.querySelector('.timer-stage')?.scrollIntoView({ block: 'start' });
            }
            setDetailId(null);
          }}>
          <span>{task.source_kind === 'google_calendar' && <Icon name="cal" size={15} />}{task.title}</span>
          <small>{runningId && active ? '本轮任务' : `${Math.floor(doneMs(task) / 60000)} / ${Number((task.target_ms / 60000).toFixed(3))} 分钟`}</small>
        </button>
        <More label={`管理 ${task.title}`}>
          <small>{source}</small>
          <button onClick={() => setInspectedTask(task)}>查看详情</button>
          <button disabled={busy || readonly(task)} onClick={() => edit(task)}>编辑</button>
          <button disabled={busy || readonly(task)} onClick={() => setDeleting(task.task_id)}>移除</button>
        </More>
      </div>
      {deleting === task.task_id && <div className="delete-confirm">
        <p>{task.source_kind === 'google_calendar' ? '移除此计划并同步删除 Google 日历对应事件？' : '移除此任务？'}已有专注记录会保留。</p>
        <button disabled={busy} onClick={() => void changeTask(task, 'delete')}>确认移除</button>
        <button className="secondary" onClick={() => setDeleting(null)}>取消</button>
      </div>}
    </li>;
  }

  function editor() {
    return <form className="plan-form" onSubmit={save}>
      <fieldset disabled={busy}>
        <div className="row-between">
          <h1>{editing ? '编辑任务' : '新建任务'}</h1>
          <button type="button" className="plain" aria-label="关闭表单" onClick={resetForm}><Icon name="close" size={23}/></button>
        </div>
        <div className="plan-fields">
          <label>任务名称<input autoFocus required maxLength={200} value={title} onChange={e => setTitle(e.target.value)} /></label>
          <label>目标时长（分钟）<input required type="number" min="0.001" max="1440" step="any" value={minutes} onChange={e => setMinutes(e.target.value)} /></label>
        </div>
        <label>任务描述<span>选填</span>
          <textarea rows={5} maxLength={4000} value={description} onChange={e => setDescription(e.target.value)} placeholder="写下背景、步骤或参考资料" />
        </label>
        <label>预期成果<span>选填</span>
          <textarea rows={2} maxLength={4000} value={outcome} onChange={e => setOutcome(e.target.value)} placeholder="做到什么程度就算完成？" />
        </label>
        {editing?.source_kind === 'google_calendar' && <p className="view-note">任务描述仅保存在本机，预期成果会同步到 Google 日历的事件说明。</p>}
        <div className="form-actions">
          <button type="submit">{busy ? '保存中…' : editing ? '保存修改' : '创建任务'}</button>
          <button type="button" className="plain" onClick={resetForm}>取消</button>
        </div>
      </fieldset>
    </form>;
  }

  function taskPanel(runningId?: string) {
    return <aside id="task-list" className="plans" aria-label="今日任务" aria-busy={loading}>
      {error && <div className="error" role="alert">{error} <button className="plain" onClick={() => void load()}>重新读取</button></div>}
      {notice && <div className="notice" role="status">{notice}</div>}
      {formOpen ? editor() : !runningId && showDetails && current ? <>
        <div className="row-between">
          <button className="plain" onClick={() => setDetailId(null)}><Icon name="back" />返回清单</button>
          <button className="plain" disabled={busy || readonly(current)} onClick={() => edit(current)}><Icon name="edit" />编辑任务</button>
        </div>
        <h2>任务详情</h2>
        {readonly(current) && <p className="view-note">此日历计划只读，仍可正常计时。</p>}
        <TaskNotes task={current} />
      </> : <>
        <div className="row-between">
          <h1>{showAll ? '全部任务' : '今日任务'}</h1>
          <button className="plain add-plan" disabled={busy} onClick={startCreate}><Icon name="plus" />新建任务</button>
        </div>
        <div className="date-options">
          <button className="plain" title={report?.time_zone} aria-expanded={filters} onClick={() => setFilters(!filters)}>
            {showAll ? '全部日期' : today ?? '今天'} <Icon name="down" size={16} />
          </button>
          {filters && <div>
            <label className="checkbox-label"><input type="checkbox" checked={showAll} onChange={e => { setShowAll(e.target.checked); setFilters(false); }}/>全部日期</label>
            <button className="plain" disabled={loading || busy} onClick={() => { setFilters(false); onChanged?.(); }}><Icon name="sync" />刷新</button>
            <small>{report?.time_zone}</small>
          </div>}
        </div>
        <div className="plan-items">
          {!pending.length && <p className="view-note">{loading ? '正在读取本地任务…' : '暂无待办任务，点击「新建任务」开始。'}</p>}
          <ul>{pending.map(task => row(task, runningId))}</ul>
          {completed.length > 0 && <details className="completed-group">
            <summary><Icon name="right" size={16} />已完成 {completed.length}</summary>
            <ul>{completed.map(task => row(task, runningId))}</ul>
          </details>}
        </div>
        <footer title={duration(report?.total_active_ms ?? 0)}>
          <Icon name="clock" size={18} /> 今日已专注
          <strong>{total >= 60 && `${Math.floor(total / 60)} 小时 `}{total % 60} 分钟</strong>
          <span>·</span>完成 {report ? completedRounds(report) : 0} 轮
        </footer>
      </>}
    </aside>;
  }

  return <>
    <TimerPanel task={current} mini={mini} compact={compact} defaults={settings}
      onEnterMini={onEnterMini} onExpand={onExpand} onGoToday={onGoToday}
      themeButton={themeButton} onExitRequested={onExitRequested} renderTasks={taskPanel}
      planning={formOpen} showingDetails={showDetails} cumulative={current ? doneMs(current) : 0}
      toggleDetails={() => { if (!formOpen) setDetailId(showDetails ? null : current?.task_id ?? null); }}
      onChanged={onChanged} />
    {inspectedTask && <Drawer title="任务详情" onClose={() => setInspectedTask(null)}>
      <h2>{inspectedTask.title}</h2>
      <p className="view-note">{inspectedTask.source_kind === 'google_calendar' ? (readonly(inspectedTask) ? 'Google 日历 · 只读计划' : 'Google 日历') : '本地任务'} · 累计有效 {duration(doneMs(inspectedTask))}</p>
      <TaskNotes task={inspectedTask} />
    </Drawer>}
  </>;
}
