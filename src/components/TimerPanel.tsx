import { useEffect, useRef, useState } from 'react';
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
  tasks,
  compact = false,
  defaults,
  onEnterMini,
  onExitRequested,
}: {
  tasks: Task[];
  compact?: boolean;
  defaults?: DesktopSettings | null;
  onEnterMini?: () => void;
  onExitRequested?: (snapshot: TimerSnapshot | null) => void;
}) {
  const [snapshot, setSnapshot] = useState<TimerSnapshot | null>(null);
  const [selected, setSelected] = useState('');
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
  const choices = tasks.filter(task => task.status === 'open');
  useEffect(() => {
    if (defaults) { setFocus(String(defaults.focus_ms / 60000)); setShortBreak(String(defaults.short_break_ms / 60000)); setLongBreak(String(defaults.long_break_ms / 60000)); }
  }, [defaults?.focus_ms, defaults?.short_break_ms, defaults?.long_break_ms]);
  const taskId = choices.some(task => task.task_id === selected) ? selected : choices[0]?.task_id ?? '';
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
          onExitRequested?.(value.exit_requested ? value : null);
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
    const durations = [focus, shortBreak, longBreak].map(value => Math.round(Number(value) * 60000));
    if (durations.some(value => !Number.isSafeInteger(value) || value < 1 || value > 86400000)) {
      setError('周期时长需大于 0，且不超过 1440 分钟。'); return;
    }
    void run({ kind: 'start', task_id: taskId, focus_ms: durations[0], short_break_ms: durations[1], long_break_ms: durations[2] }, null);
  }

  function pause() {
    const trimmed = pauseText.trim();
    const action: TimerAction = pauseCode === 'unknown' && !trimmed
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
  const active = state === 'focusing' || state === 'paused' || state === 'recovery_required';
  const remaining = state === 'resting' ? snapshot?.rest_remaining_ms ?? 0 : state === 'idle' || !snapshot?.session ? Number(focus) * 60000 : snapshot.session.target_ms - snapshot.session.active_ms;
  const totalMs = state === 'resting' ? (snapshot?.short_break_ms ?? 300000) : state === 'idle' || !snapshot?.session ? Number(focus) * 60000 : snapshot.session.target_ms;
  const progressPct = state === 'idle' || totalMs <= 0 ? 0 : Math.min(100, Math.max(0, ((totalMs - remaining) / totalMs) * 100));
  const ringRadius = 60;
  const ringCircumference = 2 * Math.PI * ringRadius;
  const ringOffset = ringCircumference * (1 - progressPct / 100);
  if (compact && state === 'idle' && !snapshot?.exit_requested) return null;
  return (
    <div className="timer-hero" aria-labelledby="timer-title">
      <div className="timer-hero-top">
        <div className="timer-hero-badges">
          <span className={`hero-badge ${state === 'idle' ? 'is-idle' : ''}`} id="timer-title">
            <span className={`status-dot ${state ?? 'idle'}`} aria-hidden="true" />
            {snapshot ? labels[snapshot.state] : '读取计时状态…'}
          </span>
          <span className="hero-cycles">今日已完成 {snapshot?.completed_cycles ?? 0} 个完整周期</span>
        </div>
        {onEnterMini && (
          <button type="button" className="hero-mini-btn" onClick={onEnterMini} title="缩小为只显示任务与时间的置顶小窗">
            <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
              <polyline points="4 14 10 14 10 20" />
              <polyline points="20 10 14 10 14 4" />
              <line x1="14" y1="10" x2="21" y2="3" />
              <line x1="3" y1="21" x2="10" y2="14" />
            </svg>
            迷你悬浮
          </button>
        )}
      </div>

      <div className="timer-hero-main">
        <div className="timer-dial-wrap">
          <svg className="timer-dial-svg" width="144" height="144" viewBox="0 0 144 144" aria-hidden="true">
            <defs>
              <linearGradient id="coralRingGrad" x1="0" y1="0" x2="1" y2="1">
                <stop offset="0%" stopColor="#ff7452" />
                <stop offset="100%" stopColor="#e55032" />
              </linearGradient>
            </defs>
            <circle className="timer-dial-track" cx="72" cy="72" r={ringRadius} />
            <circle
              className="timer-dial-progress"
              cx="72"
              cy="72"
              r={ringRadius}
              strokeDasharray={ringCircumference}
              strokeDashoffset={ringOffset}
            />
          </svg>
          <div className="timer-dial-center">
            <strong aria-label={`剩余时间 ${formatTime(remaining)}`}>{formatTime(remaining)}</strong>
            <span className={state === 'idle' ? 'is-idle' : ''}>
              {state === 'idle' ? '准备就绪' : `${Math.round(progressPct)}%`}
            </span>
          </div>
        </div>

        <div className="timer-hero-info">
          <p className="timer-hero-task">
            {state !== 'idle' && snapshot?.session ? snapshot.session.task.title : (choices.find(t => t.task_id === taskId)?.title ?? '选择或创建一个任务开始专注')}
          </p>
          <p className="timer-hero-sub">
            {state === 'focusing' && '保持节奏，单调时钟每秒持久记录有效专注。'}
            {state === 'paused' && '已暂停计时，暂停期间不计入有效专注时长。'}
            {state === 'resting' && '放松片刻，休息结束后可手动开启下一段专注。'}
            {state === 'idle' && '选择下方任务与时长，点击开始专注即可进入心流。'}
            {state === 'finished' && (snapshot?.session?.end_reason === 'completed' ? '本次周期已达标。任务完成状态由你单独决定。' : '本次为提前结束，不计为完整周期。')}
            {state === 'cancelled' && '过程记录保留，本次专注已排除有效统计。'}
          </p>
          <div className="timer-actions">
            {retry ? <button className="hero-btn-primary" disabled={busy} onClick={() => void run(retry.action)}>重试上次操作</button> : <>
              {state === 'idle' && <button className="hero-btn-primary" disabled={busy || !taskId} onClick={start}>开始专注</button>}
              {state === 'focusing' && <button className="hero-btn-primary" disabled={busy} onClick={pause}>暂停专注</button>}
              {state === 'paused' && <button className="hero-btn-primary" disabled={busy || snapshot?.exit_requested} onClick={() => void run({ kind: 'resume' })}>继续专注</button>}
              {state === 'recovery_required' && <><button className="hero-btn-primary" disabled={busy || snapshot?.exit_requested} onClick={() => resolveRecovery(true)}>确认恢复并继续</button><button className="hero-btn-ghost" disabled={busy || snapshot?.exit_requested} onClick={() => resolveRecovery(false)}>确认恢复并暂停</button></>}
              {active && <button className="hero-btn-ghost" disabled={busy} onClick={() => void run({ kind: 'finish' })}>提前结束</button>}
              {active && <button className="hero-btn-danger" disabled={busy} onClick={() => setConfirmCancel(true)}>取消周期</button>}
              {state === 'finished' && <button className="hero-btn-primary" disabled={busy} onClick={() => void run({ kind: 'start_break' })}>开始休息</button>}
              {(state === 'finished' || state === 'cancelled') && <button className="hero-btn-ghost" disabled={busy} onClick={() => void run({ kind: 'dismiss' })}>返回任务</button>}
              {state === 'resting' && <button className="hero-btn-ghost" disabled={busy} onClick={() => void run({ kind: 'skip_break' })}>跳过休息</button>}
            </>}
          </div>
        </div>
      </div>
      {state === 'idle' && <fieldset disabled={busy || !!retry || !snapshot} className="timer-settings">
        <label>关联任务<SelectField
          value={taskId}
          onChange={setSelected}
          disabled={busy || !!retry || !snapshot}
          placeholder="先创建一个待完成任务"
          options={choices.length === 0 ? [{ value: '', label: '先创建一个待完成任务', disabled: true }] : choices.map(task => ({ value: task.task_id, label: task.title }))}
        /></label>
        <label>专注（分钟）<input type="number" min="0.001" max="1440" step="any" value={focus} onChange={event => setFocus(event.target.value)} /></label>
        <label>短休息（分钟）<input type="number" min="0.001" max="1440" step="any" value={shortBreak} onChange={event => setShortBreak(event.target.value)} /></label>
        <label>长休息（分钟）<input type="number" min="0.001" max="1440" step="any" value={longBreak} onChange={event => setLongBreak(event.target.value)} /></label>
      </fieldset>}
      {state === 'recovery_required' && <div className="recovery-details"><p>检测到{snapshot?.recovery?.reason === 'suspend_resumed' || snapshot?.recovery?.reason === 'suspend' ? '系统休眠' : '重启或时间异常'}。只保留已确认专注时间，未知间隙不会自动计入。</p>{snapshot?.recovery && <><p>上次确认：{new Date(snapshot.recovery.from_utc).toLocaleString()}<br />检测时间：{new Date(snapshot.recovery.to_utc).toLocaleString()}</p><p>可补计上限 {(snapshot.recovery.max_credit_ms / 1000).toFixed(3)} 秒。已知休眠时间不允许补计；其他未知区间最多确认 5 秒。</p><label>确认补计（秒）<input aria-label="确认补计秒数" type="number" min="0" step="0.001" max={snapshot.recovery.max_credit_ms / 1000} value={creditSeconds} onChange={event => setCreditSeconds(event.target.value)} disabled={busy || !!retry || snapshot.exit_requested} /></label></>}</div>}
      {state === 'focusing' && <div className="pause-reason-row">
        <label>暂停原因<span>选填</span><SelectField
          value={pauseCode}
          onChange={setPauseCode}
          disabled={busy || !!retry}
          options={Object.entries(pauseReasonLabels).map(([code, label]) => ({ value: code, label }))}
        /></label>
        <label>暂停说明<span>选填</span><input type="text" maxLength={500} value={pauseText} onChange={event => setPauseText(event.target.value)} placeholder="如：临时会议、思路卡住" disabled={busy || !!retry} /></label>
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
      {confirmCancel && <div className="delete-confirm"><p>取消后，本次所有有效片段将排除统计。确认取消？</p><button className="hero-btn-primary" disabled={busy} onClick={() => void run({ kind: 'cancel' })}>确认取消</button><button className="hero-btn-ghost" disabled={busy} onClick={() => setConfirmCancel(false)}>保留本次周期</button></div>}
    </div>
  );
}
