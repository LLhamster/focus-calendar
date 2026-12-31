import { useEffect, useRef, useState, type ReactNode } from 'react';
import { Icon, More, TaskNotes } from './Controls';
import { FocusDial, Horizon } from './FocusDial';
import { MiniTimerView } from './MiniTimerView';
import { SelectField } from './SelectField';
import { isTauri } from '@tauri-apps/api/core';
import { timerService, type TimerAction, type TimerSnapshot } from '../services/timer';
import { errorMessage, type Task } from '../services/tasks';
import { desktopService, pauseReasonLabels, type DesktopSettings, type NoteInput } from '../services/reports';

const labels: Record<TimerSnapshot['state'], string> = {
  idle: '准备专注', focusing: '专注中', paused: '已暂停', recovery_required: '需要确认恢复',
  finished: '本次专注已结束', cancelled: '本次专注已取消', resting: '休息中',
};

function formatTime(milliseconds: number): string {
  if (!Number.isFinite(milliseconds)) return '--:--';
  const seconds = Math.max(0, Math.ceil(milliseconds / 1000));
  return `${Math.floor(seconds / 60).toString().padStart(2, '0')}:${(seconds % 60).toString().padStart(2, '0')}`;
}

export function TimerPanel({
  task, renderTasks, mini, onExpand, onGoToday, themeButton, showingDetails, toggleDetails, cumulative, planning, onChanged,
  compact = false,
  defaults,
  onEnterMini,
  onExitRequested,
}: {
  task?: Task;
  renderTasks: (runningId?: string) => ReactNode;
  mini: boolean;
  onExpand: () => void;
  onGoToday: () => void;
  themeButton: ReactNode;
  showingDetails: boolean;
  toggleDetails: () => void;
  cumulative: number;
  planning: boolean;
  onChanged?: () => void;
  compact?: boolean;
  defaults?: DesktopSettings | null;
  onEnterMini?: () => void;
  onExitRequested?: (snapshot: TimerSnapshot | null) => void;
}) {
  const [snapshot, setSnapshot] = useState<TimerSnapshot | null>(null);
  const [drawer, setDrawer] = useState<'details' | 'tasks' | null>(null);
  const [options, setOptions] = useState(false);
  const [custom, setCustom] = useState(false);
  const [pauseForm, setPauseForm] = useState(false);
  const [focus, setFocus] = useState('25');
  const [shortBreak, setShortBreak] = useState('5');
  const [longBreak, setLongBreak] = useState('15');
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const [confirmCancel, setConfirmCancel] = useState(false);
  const [creditSeconds, setCreditSeconds] = useState('0');
  const [pauseCode, setPauseCode] = useState('unknown');
  const [pauseText, setPauseText] = useState('');
  const [reviewOutcome, setReviewOutcome] = useState('');
  const [reviewUnfinished, setReviewUnfinished] = useState('');
  const [reviewRating, setReviewRating] = useState('');
  const [reviewNotice, setReviewNotice] = useState('');
  const [reviewBusy, setReviewBusy] = useState(false);
  const [retry, setRetry] = useState<{ id: string; revision: number; action: TimerAction } | null>(null);
  const generation = useRef(0);
  const busyRef = useRef(false);
  const taskId = task?.task_id;
  useEffect(() => {
    if (defaults) { setFocus(String(defaults.focus_ms / 60000)); setShortBreak(String(defaults.short_break_ms / 60000)); setLongBreak(String(defaults.long_break_ms / 60000)); }
  }, [defaults?.focus_ms, defaults?.short_break_ms, defaults?.long_break_ms]);
  useEffect(() => { setCreditSeconds('0'); }, [snapshot?.recovery?.from_utc, snapshot?.recovery?.reason]);
  useEffect(() => {
    setPauseCode('unknown'); setPauseText(''); setReviewOutcome(''); setReviewUnfinished(''); setReviewRating(''); setReviewNotice('');
  }, [snapshot?.session?.id]);

  useEffect(() => {
    if (!isTauri()) return;
    let alive = true;
    let loading = false;
    async function refresh() {
      if (loading || busyRef.current) return;
      loading = true;
      const requestGeneration = generation.current;
      try {
        const value = await timerService.snapshot();
        if (alive && requestGeneration === generation.current) {
          setSnapshot(current => !current || value.revision >= current.revision ? value : current);
          onExitRequested?.(value.exit_requested || value.state === 'recovery_required' ? value : null);
        }
      } catch (failure) { if (alive) setError(errorMessage(failure)); }
      finally { loading = false; }
    }
    void refresh();
    const interval = window.setInterval(() => void refresh(), 1000);
    return () => { alive = false; window.clearInterval(interval); };
  }, [onExitRequested]);

  async function run(action: TimerAction, previous = retry) {
    if (!snapshot || busyRef.current) return;
    const request = previous ?? { id: crypto.randomUUID(), revision: snapshot.revision, action };
    busyRef.current = true;
    generation.current += 1;
    setBusy(true); setError('');
    try {
      const next = await timerService.command(request.id, request.revision, request.action);
      if (action.kind === 'dismiss' || action.kind === 'skip_break') onChanged?.();
      setSnapshot(next);
      onExitRequested?.(next.exit_requested ? next : null);
      setRetry(null); setConfirmCancel(false);
    } catch (failure) {
      setError(errorMessage(failure));
      const code = typeof failure === 'object' && failure !== null && 'code' in failure ? failure.code : undefined;
      setRetry(['conflict', 'invalid_transition', 'validation', 'not_found', 'operation_conflict'].includes(String(code)) ? null : request);
    } finally { busyRef.current = false; setBusy(false); }
  }

  function start() {
    if (!taskId) return;
    const durations = [focus, shortBreak, longBreak].map(value => Math.round(Number(value) * 60000));
    if (durations.some(value => !Number.isSafeInteger(value) || value < 1 || value > 86400000)) {
      setError('周期时长需大于 0，且不超过 1440 分钟。'); return;
    }
    void run({ kind: 'start', task_id: taskId, focus_ms: durations[0], short_break_ms: durations[1], long_break_ms: durations[2] }, null);
  }

  function pause() {
    const trimmed = pauseForm ? pauseText.trim() : '';
    const action: TimerAction = !pauseForm || (pauseCode === 'unknown' && !trimmed)
      ? { kind: 'pause' }
      : { kind: 'pause', reason_code: pauseCode, reason_text: trimmed || undefined };
    setPauseCode('unknown'); setPauseText('');
    void run(action);
  }

  async function saveReflection() {
    if (!snapshot?.session || reviewBusy) return;
    const entries: NoteInput[] = [];
    if (reviewOutcome.trim()) {
      entries.push({ task_id: snapshot.session.task.task_id, session_id: snapshot.session.id, category: 'outcome', content: reviewOutcome.trim(), rating: null, supersedes_id: null });
    }
    if (reviewUnfinished.trim()) {
      entries.push({ task_id: snapshot.session.task.task_id, session_id: snapshot.session.id, category: 'unfinished_reason', content: reviewUnfinished.trim(), rating: null, supersedes_id: null });
    }
    if (reviewRating) {
      const score = Number(reviewRating);
      entries.push({ task_id: snapshot.session.task.task_id, session_id: snapshot.session.id, category: 'rating', content: '', rating: score, supersedes_id: null });
    }
    if (entries.length === 0) { setError('请至少填写一项复盘内容，或直接跳过。'); return; }
    setReviewBusy(true); setError(''); setReviewNotice('');
    try {
      for (const entry of entries) { await desktopService.saveNote(crypto.randomUUID(), entry); }
      setReviewOutcome(''); setReviewUnfinished(''); setReviewRating('');
      setReviewNotice('复盘已保存，可在执行历史中查看或修订。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setReviewBusy(false); }
  }

  function resolveRecovery(continueFocus: boolean) {
    const milliseconds = Math.round(Number(creditSeconds) * 1000);
    if (!Number.isSafeInteger(milliseconds) || milliseconds < 0 || milliseconds > (snapshot?.recovery?.max_credit_ms ?? 0)) {
      setError('补计需为非负时长，且不超过本次待确认上限。'); return;
    }
    void run({ kind: 'resolve_recovery', add_ms: milliseconds, continue_focus: continueFocus });
  }

  const state = snapshot?.state;
  const idle = !state || state === 'idle';
  const active = state === 'focusing' || state === 'paused' || state === 'recovery_required';
  const ended = state === 'finished' || state === 'cancelled';
  const session = snapshot?.session;
  const longRest = session?.end_reason === 'completed' && snapshot && snapshot.completed_cycles > 0 && snapshot.completed_cycles % 4 === 0;
  const restMs = longRest ? snapshot.long_break_ms : snapshot?.short_break_ms;
  const totalMs = state === 'resting' ? restMs ?? 0 : idle ? Number(focus) * 60000 : session?.target_ms ?? 0;
  const remaining = state === 'resting' ? snapshot!.rest_remaining_ms : idle ? totalMs : totalMs - (session?.active_ms ?? 0);
  const progress = idle || !Number.isFinite(totalMs) || totalMs <= 0 ? 0 : Math.max(0, Math.min(100, (1 - remaining / totalMs) * 100));
  const time = formatTime(Math.max(0, remaining));
  const title = state === 'resting' ? '放松一下' : (idle ? task : session?.task)?.title ?? '选择或新建一个任务';
  const label = state ? labels[state] : '正在读取…';
  const quickAction = state === 'idle' && task && !planning ? start :
    state === 'focusing' ? pause : state === 'paused' ? () => void run({ kind: 'resume' }) : undefined;

  useEffect(() => {
    setOptions(false);
    setPauseForm(false);
    setConfirmCancel(false);
    if (!active) setDrawer(null);
    if (state !== 'focusing') { setPauseCode('unknown'); setPauseText(''); }
  }, [state, active]);

  if (mini) return <MiniTimerView title={title} time={time} state={error ? '请还原查看' : label}
    progress={progress} paused={state !== 'focusing'} onExpand={onExpand}
    toggle={busy || retry || snapshot?.exit_requested || error ? undefined : quickAction} />;

  if (compact) return idle && !error ? null : <div className="compact-timer">
    <button className="plain" onClick={onGoToday}>{error || label} · {title} · {time}</button>
    {!idle && quickAction && !retry && <button disabled={busy} onClick={quickAction}>{state === 'focusing' ? '暂停' : '继续'}</button>}
    <button className="plain" onClick={onGoToday}>返回专注</button>
  </div>;

  const detail = drawer === 'details' && active && session;
  const listOpen = drawer === 'tasks' && active;
  const preview = task?.description || task?.expected_outcome;
  const immersive = active;
  return <section className={`workspace ${idle ? 'ready' : 'in-session'}${immersive && !listOpen ? ' immersive' : ''}${detail || listOpen ? ' split' : ''}`}
    aria-label="今日专注" onKeyDown={event => {
      if (event.key !== 'Escape') return;
      if (options) setOptions(false);
      else if (pauseForm) setPauseForm(false);
      else if (confirmCancel) setConfirmCancel(false);
      else setDrawer(null);
    }}>
    {idle && renderTasks()}
    {listOpen && renderTasks(session?.task.task_id)}
    {detail && <aside className="plans session-detail">
      <div className="row-between">任务详情<button className="plain" aria-label="关闭详情" onClick={() => setDrawer(null)}><Icon name="close" size={22} /></button></div>
      <h2>{detail.task.title}</h2>
      <TaskNotes task={detail.task} />
      <button className="plain" onClick={() => setDrawer(null)}><Icon name="back" />返回专注</button>
    </aside>}
    <div className="timer-stage">
      <Horizon />
      <div className="timer-tools">
        {idle && <button className="plain narrow-list" onClick={() => document.getElementById('task-list')?.scrollIntoView()}>
          <Icon name="list" />任务清单
        </button>}
        {active && !detail && <button className="plain" onClick={() => setDrawer(listOpen ? null : 'tasks')}>
          <Icon name="list" />{listOpen ? '返回专注' : '任务清单'}
        </button>}
        <div>{immersive && !listOpen && themeButton}
          <button className="plain" disabled={planning || state === 'recovery_required'} onClick={onEnterMini}><Icon name="mini" />悬浮窗</button>
        </div>
      </div>
      <div className="timer-content">
        {idle ? <div className="timer-intro">
          <h2 title={title}>{title}</h2>
          {task && <div>
            {showingDetails ? <span>已专注 {Math.floor(cumulative / 60000)} 分钟 / 目标 {Number((task.target_ms / 60000).toFixed(3))} 分钟</span> :
              preview && <span className="preview-copy">{preview}</span>}
            {!planning && <button className="plain accent" onClick={toggleDetails}>{showingDetails ? '收起详情' : '查看详情'}<Icon name="right" size={14}/></button>}
          </div>}
        </div> : active && session ?
          <button className="plain running-title" onClick={() => setDrawer(detail ? null : 'details')} aria-expanded={!!detail} title={title}>
            <span>{detail ? '本轮专注' : title}</span><Icon name={detail ? 'right' : 'down'} />
          </button> : <h2>{title}</h2>}
        <FocusDial time={time} progress={progress}>
          {idle ? <button className="plain" disabled={!snapshot || busy || !!retry} aria-expanded={options} onClick={() => { setOptions(!options); setCustom(false); }}>
            本轮时长 <Icon name="down" size={15}/>
          </button> : label}
        </FocusDial>
        {idle && options && <div className="time-options" onBlur={e => {
          if (e.relatedTarget && !e.currentTarget.contains(e.relatedTarget) && !(e.relatedTarget as HTMLElement).closest('.dial-caption')) setOptions(false);
        }}>
          <div className="row-between"><strong>本轮专注</strong>
            <button className="plain" onClick={() => setOptions(false)} aria-label="关闭时长设置"><Icon name="close" /></button>
          </div>
          <div className="preset-row">{['25','50'].map(value => <button key={value} className={focus === value ? '' : 'secondary'}
            onClick={() => { setFocus(value); setOptions(false); }}>{value} 分钟</button>)}
            <button className="secondary" onClick={() => setCustom(!custom)}><Icon name="slider" size={16}/>自定义</button>
          </div>
          {custom && <fieldset disabled={busy || !!retry}>
            <label>专注（分钟）<input type="number" min="0.001" max="1440" step="any" value={focus} onChange={event => setFocus(event.target.value)} /></label>
            <label>短休息（分钟）<input type="number" min="0.001" max="1440" step="any" value={shortBreak} onChange={event => setShortBreak(event.target.value)} /></label>
            <label>长休息（分钟）<input type="number" min="0.001" max="1440" step="any" value={longBreak} onChange={event => setLongBreak(event.target.value)} /></label>
            <button type="button" onClick={() => setOptions(false)}>确定</button>
          </fieldset>}
        </div>}
        {ended && <p className="view-note">{state === 'cancelled' ? '过程记录保留，本轮不计入有效统计。' :
          session?.end_reason === 'completed' ? '本轮已达标，任务完成状态由你决定。' : '本次提前结束，不计为完整周期。'}</p>}
        {state === 'recovery_required' && <div className="recovery-details"><p>检测到{snapshot?.recovery?.reason === 'suspend_resumed' || snapshot?.recovery?.reason === 'suspend' ? '系统休眠' : '重启或时间异常'}。只保留已确认专注时间，未知间隙不会自动计入。</p>{snapshot?.recovery && <><p>上次确认：{new Date(snapshot.recovery.from_utc).toLocaleString()}<br />检测时间：{new Date(snapshot.recovery.to_utc).toLocaleString()}</p><p>可补计上限 {(snapshot.recovery.max_credit_ms / 1000).toFixed(3)} 秒。已知休眠时间不允许补计；其他未知区间最多确认 5 秒。</p><label>确认补计（秒）<input aria-label="确认补计秒数" type="number" min="0" step="0.001" max={snapshot.recovery.max_credit_ms / 1000} value={creditSeconds} onChange={event => setCreditSeconds(event.target.value)} disabled={busy || !!retry || snapshot.exit_requested} /></label></>}</div>}
        <div className="timer-actions">
          {retry ? <button disabled={busy} onClick={() => void run(retry.action)}>重试上次操作</button> : <>
            {(idle || state === 'focusing' || state === 'paused') &&
              <button className="primary-control" disabled={!quickAction || busy || snapshot?.exit_requested} onClick={quickAction}>
                <Icon name={state === 'focusing' ? 'pause' : 'play'} size={17} />
                {idle ? '开始专注' : state === 'focusing' ? '暂停专注' : '继续专注'}
              </button>}
            {state === 'recovery_required' && <><button className="hero-btn-primary" disabled={busy || snapshot?.exit_requested} onClick={() => resolveRecovery(true)}>确认恢复并继续</button><button className="secondary" disabled={busy || snapshot?.exit_requested} onClick={() => resolveRecovery(false)}>确认恢复并暂停</button></>}
            {active && <More label="更多计时操作">
              {state === 'focusing' && <button disabled={busy} onClick={() => setPauseForm(true)}>填写原因并暂停</button>}
              <button disabled={busy} onClick={() => void run({ kind: 'finish' })}>提前结束并保留</button>
              <button className="accent" disabled={busy} onClick={() => setConfirmCancel(true)}>取消周期</button>
            </More>}
            {state === 'finished' && <button disabled={busy || reviewBusy} onClick={() => void run({ kind: 'start_break' })}>开始休息</button>}
            {ended && <button className="secondary" disabled={busy || reviewBusy} onClick={() => void run({ kind: 'dismiss' })}>返回任务</button>}
            {state === 'resting' && <button className="secondary" disabled={busy} onClick={() => void run({ kind: 'skip_break' })}>跳过休息</button>}
          </>}
        </div>
        {pauseForm && state === 'focusing' && <div className="pause-editor">
          <div className="pause-reason-row">
            <label>暂停原因<span>选填</span><SelectField
              value={pauseCode}
              onChange={setPauseCode}
              disabled={busy || !!retry}
              options={Object.entries(pauseReasonLabels).map(([code, label]) => ({ value: code, label }))}
            /></label>
            <label>暂停说明<span>选填</span><input type="text" maxLength={500} value={pauseText} onChange={event => setPauseText(event.target.value)} placeholder="如：临时会议、思路卡住" disabled={busy || !!retry} /></label>
          </div>
          <button disabled={busy || !!retry} onClick={pause}>确认暂停</button>
          <button className="plain" onClick={() => { setPauseForm(false); setPauseText(''); setPauseCode('unknown'); }}>取消</button>
        </div>}
        {(state === 'finished' || state === 'cancelled') && snapshot?.session && <details className="reflection-box">
          <summary>可选复盘（不填写也可直接休息或返回）</summary>
          <fieldset disabled={reviewBusy || busy}>
            <label>实际产出<span>选填</span><input type="text" maxLength={4000} value={reviewOutcome} onChange={event => setReviewOutcome(event.target.value)} placeholder="本次具体完成了什么？" /></label>
            <label>未完成原因<span>选填</span><input type="text" maxLength={4000} value={reviewUnfinished} onChange={event => setReviewUnfinished(event.target.value)} placeholder="如有未完成部分，主要卡在哪里？" /></label>
            <label>主观专注评分<span>选填，1–5 分</span><SelectField
              value={reviewRating}
              onChange={setReviewRating}
              disabled={reviewBusy || busy}
              options={[
                { value: '', label: '不评分' },
                ...[5, 4, 3, 2, 1].map(score => ({ value: String(score), label: `${score} 分` })),
              ]}
            /></label>
            <div className="form-actions"><button type="button" className="hero-btn-primary" onClick={() => void saveReflection()}>{reviewBusy ? '正在保存…' : '保存复盘'}</button></div>
          </fieldset>
          {reviewNotice && <p role="status" className="notice">{reviewNotice}</p>}
        </details>}
        {error && <p role="alert" className="error">{error}</p>}
        {confirmCancel && <div className="delete-confirm"><p>取消后，本次所有有效片段将排除统计。确认取消？</p><button className="hero-btn-primary" disabled={busy} onClick={() => void run({ kind: 'cancel' })}>确认取消</button><button className="secondary" disabled={busy} onClick={() => setConfirmCancel(false)}>保留本次周期</button></div>}
      </div>
    </div>
  </section>;
}
