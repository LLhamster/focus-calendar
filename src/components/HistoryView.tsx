import { useEffect, useState, type FormEvent } from 'react';
import { Drawer, TaskNotes } from './Controls';
import { SelectField } from './SelectField';
import { isTauri } from '@tauri-apps/api/core';
import {
  completedRounds, desktopService, duration, localTime, noteCategoryLabels, pauseReasonLabels,
  type DayReport, type ExecutionNote, type ExportResult, type HistoryEvent, type HistorySession,
} from '../services/reports';
import { errorMessage, taskService, type Task } from '../services/tasks';

const eventNames: Record<string, string> = {
  task_created: '创建任务', plan_changed: '修改任务/计划', task_completed: '标记任务完成',
  task_reopened: '重新打开任务', task_deleted: '移除任务',
  session_started: '开始专注', focus_paused: '暂停', focus_resumed: '继续专注', session_ended: '结束周期',
  session_cancelled: '取消周期', break_started: '开始休息', break_ended: '休息结束', break_skipped: '跳过休息',
  recovery_required: '需要恢复确认', recovery_resolved: '确认恢复', duration_corrected: '确认补计',
  exit_requested: '请求退出', exit_cancelled: '取消退出', exit_confirmed: '确认退出', system_resumed: '系统唤醒',
  session_dismissed: '返回任务', note_added: '新增复盘笔记', note_revised: '修订复盘笔记',
};

function eventTag(event: HistoryEvent): string {
  if (event.payload.is_user_statement) return '用户自述';
  if (event.origin === 'remote_sync') return '远端同步';
  if (event.origin === 'recovery') return '恢复记录';
  return event.actor === 'user' ? '用户操作' : '系统观测';
}

export function HistoryView({ report, date, onDate }: { report: DayReport | null; date: string; onDate: (date: string) => void }) {
  const [selected, setSelected] = useState<string | null>(null);
  const [events, setEvents] = useState<Record<string, HistoryEvent[]>>({});
  const [eventScope, setEventScope] = useState<Record<string, 'session' | 'task'>>({});
  const [notes, setNotes] = useState<Record<string, ExecutionNote[]>>({});
  const [drafts, setDrafts] = useState<Record<string, { category: ExecutionNote['category']; content: string; rating: string; supersedes_id: string | null }>>({});
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [exportStart, setExportStart] = useState(date);
  const [exportEnd, setExportEnd] = useState(date);
  const [exportTaskId, setExportTaskId] = useState('');
  const [exportDir, setExportDir] = useState('');
  const [exportTasks, setExportTasks] = useState<Task[]>([]);
  const [exportResult, setExportResult] = useState<ExportResult | null>(null);
  const [confirmOverwrite, setConfirmOverwrite] = useState(false);

  useEffect(() => { setExportStart(date); setExportEnd(date); }, [date]);
  useEffect(() => {
    if (!isTauri()) return;
    void desktopService.defaultExportDir().then(setExportDir).catch(() => {});
    void taskService.list().then(setExportTasks).catch(() => {});
  }, []);

  async function runExport(overwrite: boolean) {
    if (!report) return;
    setBusy('export'); setError(''); setNotice(''); setConfirmOverwrite(false);
    try {
      const result = await desktopService.exportReport({
        output_dir: exportDir,
        start_date: exportStart,
        end_date: exportEnd,
        time_zone: report.time_zone,
        task_id: exportTaskId || null,
        overwrite,
      });
      setExportResult(result);
      setNotice(`已导出 ZIP 报告：${result.file_path}`);
    } catch (failure) {
      const code = typeof failure === 'object' && failure !== null && 'code' in failure ? String(failure.code) : '';
      if (code === 'file_exists') setConfirmOverwrite(true);
      setError(errorMessage(failure));
    } finally { setBusy(null); }
  }

  async function showEvents(session: HistorySession, scope: 'session' | 'task') {
    setBusy(`${scope}:${session.session_id}`); setError('');
    try {
      const value = scope === 'session'
        ? await desktopService.events(session.session_id)
        : await desktopService.taskTimeline(session.task_id);
      setEvents(current => ({ ...current, [session.session_id]: value }));
      setEventScope(current => ({ ...current, [session.session_id]: scope }));
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(null); }
  }

  async function loadNotes(sessionId: string) {
    setBusy(`notes:${sessionId}`); setError('');
    try {
      const value = await desktopService.listNotes({ sessionId });
      setNotes(current => ({ ...current, [sessionId]: value }));
      setDrafts(current => current[sessionId] ? current : {
        ...current,
        [sessionId]: { category: 'outcome', content: '', rating: '', supersedes_id: null },
      });
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(null); }
  }

  async function submitNote(event: FormEvent, session: HistorySession) {
    event.preventDefault();
    const draft = drafts[session.session_id];
    if (!draft) return;
    setBusy(`save-note:${session.session_id}`); setError(''); setNotice('');
    try {
      await desktopService.saveNote(crypto.randomUUID(), {
        task_id: session.task_id,
        session_id: session.session_id,
        category: draft.category,
        content: draft.content,
        rating: draft.rating ? Number(draft.rating) : null,
        supersedes_id: draft.supersedes_id,
      });
      setDrafts(current => ({
        ...current,
        [session.session_id]: { category: 'outcome', content: '', rating: '', supersedes_id: null },
      }));
      const updatedNotes = await desktopService.listNotes({ sessionId: session.session_id });
      setNotes(current => ({ ...current, [session.session_id]: updatedNotes }));
      if (events[session.session_id]) {
        const scope = eventScope[session.session_id] ?? 'session';
        const updatedEvents = scope === 'session'
          ? await desktopService.events(session.session_id)
          : await desktopService.taskTimeline(session.task_id);
        setEvents(current => ({ ...current, [session.session_id]: updatedEvents }));
      }
      setNotice(draft.supersedes_id ? '已生成复盘笔记新版本。' : '复盘笔记已保存。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(null); }
  }

  async function removeNote(session: HistorySession, noteId: string) {
    setBusy(`delete-note:${noteId}`); setError(''); setNotice('');
    try {
      await desktopService.deleteNote(noteId);
      const updatedNotes = await desktopService.listNotes({ sessionId: session.session_id });
      setNotes(current => ({ ...current, [session.session_id]: updatedNotes }));
      if (events[session.session_id]) {
        const scope = eventScope[session.session_id] ?? 'session';
        const updatedEvents = scope === 'session'
          ? await desktopService.events(session.session_id)
          : await desktopService.taskTimeline(session.task_id);
        setEvents(current => ({ ...current, [session.session_id]: updatedEvents }));
      }
      setNotice('已清除该笔记及其历史版本。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(null); }
  }

  return <section className="history-view" aria-labelledby="history-title">
    <div className="view-heading"><h1 id="history-title">执行历史</h1><label>查看日期<input type="date" value={date} onChange={event => { if (event.target.value) { setEvents({}); setNotes({}); onDate(event.target.value); } }} /></label></div>
    {report && <p>{report.time_zone} · 有效专注 {duration(report.total_active_ms)} · 完成 {completedRounds(report)} 轮</p>}
    <details className="reflection-box">
      <summary>导出结构化执行报告（ZIP）</summary>
      <form onSubmit={e => { e.preventDefault(); void runExport(false); }}>
        <fieldset disabled={busy !== null || !report}>
          <div className="pause-reason-row">
            <label>开始日期<input type="date" value={exportStart} onChange={e => setExportStart(e.target.value)} required /></label>
            <label>结束日期<input type="date" value={exportEnd} onChange={e => setExportEnd(e.target.value)} required /></label>
          </div>
          <label>任务范围<SelectField
            value={exportTaskId}
            onChange={setExportTaskId}
            options={[
              { value: '', label: '全部任务' },
              ...exportTasks.map(task => ({ value: task.task_id, label: task.title })),
            ]}
          /></label>
          <label>导出目录<input type="text" value={exportDir} onChange={e => setExportDir(e.target.value)} placeholder="请输入目标目录路径" required /></label>
          <div className="form-actions">
            <button type="submit">{busy === 'export' ? '正在导出…' : '导出 ZIP 包'}</button>
            {confirmOverwrite && <button type="button" className="secondary" onClick={() => void runExport(true)}>确认覆盖已有文件</button>}
            {confirmOverwrite && <button type="button" className="text-button" onClick={() => { setConfirmOverwrite(false); setNotice('已取消覆盖导出。'); setError(''); }}>取消导出</button>}
          </div>
        </fieldset>
      </form>
      {exportResult && <p className="view-note">导出路径：{exportResult.file_path}（任务 {exportResult.tasks_count}、周期 {exportResult.sessions_count}、事件 {exportResult.events_count}、有效笔记 {exportResult.active_notes_count}，有效专注 {duration(exportResult.total_effective_focus_ms)}）</p>}
    </details>
    {error && <p role="alert" className="error">{error}</p>}
    {notice && <p role="status" className="notice">{notice}</p>}
    {!report ? <p>正在读取历史…</p> : report.sessions.length === 0 ? <p className="empty-state">这一天还没有执行记录。开始一次专注后，过程会保存在这里。</p> : <ul className="history-list">{report.sessions.map(session => {
      const sessionNotes = notes[session.session_id];
      const activeNotes = sessionNotes?.filter(note => note.is_active) ?? [];
      const archivedNotes = sessionNotes?.filter(note => !note.is_active) ?? [];
      const draft = drafts[session.session_id];
      return <li key={session.session_id}>
        <button className="plain history-row" onClick={() => setSelected(session.session_id)}>
          <span>{new Date(session.started_at).toLocaleTimeString('zh-CN', {timeZone: report.time_zone, hour: '2-digit', minute:'2-digit'})}</span>
          <strong>{session.title}</strong>
          <span>{session.state === 'cancelled' ? '已取消' : duration(session.day_active_ms)}</span>
          <span className="accent">查看详情</span>
        </button>
        {selected === session.session_id && <Drawer title="专注记录" onClose={() => setSelected(null)}>
          <div className="task-summary"><h2>{session.title}</h2><span>{session.state === 'cancelled' ? '已取消' : session.end_reason === 'completed' ? '自然完成' : session.end_reason === 'early_end' ? '提前结束' : '未结束'}</span></div>
          <TaskNotes task={session} />
          <p>{localTime(session.started_at, report.time_zone)} → {session.ended_at ? localTime(session.ended_at, report.time_zone) : '尚未结束'}</p>
          <p>本日有效 {duration(session.day_active_ms)} · 周期原始累计 {duration(session.confirmed_active_ms)} · 周期目标 {duration(session.target_ms)}</p>
          <details><summary>查看 {session.segments.length} 个专注片段</summary><ul>{session.segments.map(segment => <li key={segment.segment_id}>{localTime(segment.started_at, report.time_zone)} → {localTime(segment.ended_at, report.time_zone)} · {duration(segment.active_ms)}{!segment.valid ? ' · 不计入统计' : ''}{segment.recovery_reason ? ' · 用户确认补计' : ''}</li>)}</ul></details>
          <div className="history-actions">
            <button className="secondary" disabled={busy !== null} onClick={() => void showEvents(session, 'session')}>{busy === `session:${session.session_id}` ? '读取中…' : '查看本周期时间线'}</button>
            <button className="secondary" disabled={busy !== null} onClick={() => void showEvents(session, 'task')}>{busy === `task:${session.session_id}` ? '读取中…' : '查看任务完整时间线'}</button>
            <button className="secondary" disabled={busy !== null} onClick={() => void loadNotes(session.session_id)}>{busy === `notes:${session.session_id}` ? '读取中…' : '查看 / 管理复盘笔记'}</button>
          </div>
          {error && <p className="error" role="alert">{error}</p>}
          {notice && <p className="notice" role="status">{notice}</p>}
          {sessionNotes && <div className="reflection-box">
            <h3>复盘笔记（当前有效 {activeNotes.length} 条）</h3>
            {activeNotes.length === 0 ? <p className="view-note">暂无复盘笔记，可在下方补充。</p> : <ul className="note-list">{activeNotes.map(note => <li key={note.note_id}>
              <div><strong>{noteCategoryLabels[note.category]}</strong> <small>v{note.version} · {localTime(note.created_at, report.time_zone)}{note.rating ? ` · ${note.rating} 分` : ''}</small></div>
              <p>{note.content}</p>
              <div className="task-actions">
                <button type="button" className="secondary" disabled={busy !== null} onClick={() => setDrafts(current => ({ ...current, [session.session_id]: { category: note.category, content: note.content, rating: note.rating ? String(note.rating) : '', supersedes_id: note.note_id } }))}>修订为新版本</button>
                <button type="button" className="text-button" disabled={busy !== null} onClick={() => void removeNote(session, note.note_id)}>清除笔记</button>
              </div>
            </li>)}</ul>}
            {archivedNotes.length > 0 && <details><summary>查看 {archivedNotes.length} 条历史修订版本</summary><ul className="note-list">{archivedNotes.map(note => <li key={note.note_id}><strong>{noteCategoryLabels[note.category]}</strong> <small>v{note.version}（已被取代）· {localTime(note.created_at, report.time_zone)}</small><p>{note.content}</p></li>)}</ul></details>}
            {draft && <form className="note-form" onSubmit={e => void submitNote(e, session)}>
              <h4>{draft.supersedes_id ? '修订复盘笔记（将保留旧版本）' : '添加复盘笔记'}</h4>
              <fieldset disabled={busy !== null}>
                <label>类别<SelectField
                  value={draft.category}
                  disabled={!!draft.supersedes_id}
                  onChange={next => setDrafts(current => ({ ...current, [session.session_id]: { ...draft, category: next as ExecutionNote['category'] } }))}
                  options={Object.entries(noteCategoryLabels).map(([key, label]) => ({ value: key, label }))}
                /></label>
                <label>主观专注评分<span>选填，1–5 分</span><SelectField
                  value={draft.rating}
                  onChange={next => setDrafts(current => ({ ...current, [session.session_id]: { ...draft, rating: next } }))}
                  options={[
                    { value: '', label: '不评分' },
                    ...[5, 4, 3, 2, 1].map(score => ({ value: String(score), label: `${score} 分` })),
                  ]}
                /></label>
                <label>内容<textarea rows={2} maxLength={4000} value={draft.content} onChange={e => setDrafts(current => ({ ...current, [session.session_id]: { ...draft, content: e.target.value } }))} placeholder="写下产出、中断原因或复盘想法" /></label>
                <div className="form-actions">
                  <button type="submit">{draft.supersedes_id ? '保存新版本' : '保存笔记'}</button>
                  {draft.supersedes_id && <button type="button" className="secondary" onClick={() => setDrafts(current => ({ ...current, [session.session_id]: { category: 'outcome', content: '', rating: '', supersedes_id: null } }))}>取消修订</button>}
                </div>
              </fieldset>
            </form>}
          </div>}
          {events[session.session_id] && <>
            <p className="view-note">当前展示：{eventScope[session.session_id] === 'task' ? '任务完整时间线（含任务变更与各次专注）' : '本周期执行时间线'}</p>
            <ol className="event-list">{events[session.session_id].map(event => <li key={event.event_id}>
              <span>{localTime(event.occurred_at, report.time_zone)}</span> {eventNames[event.event_type] ?? event.event_type} <small>{eventTag(event)}</small>
              {event.event_type === 'duration_corrected' && event.payload.recovery && <p>修正前 {duration(event.payload.recovery.original_active_ms)}，本次补计 {event.payload.recovery.credited_ms} 毫秒</p>}
              {event.event_type === 'focus_paused' && event.payload.pause_reason && <p>暂停原因（自述）：{pauseReasonLabels[event.payload.pause_reason.code] ?? event.payload.pause_reason.code}{event.payload.pause_reason.text ? ` — ${event.payload.pause_reason.text}` : ''}</p>}
              {event.event_type === 'session_cancelled' && event.payload.excluded_from_focus_totals && <p>已标记排除有效专注统计</p>}
              {(event.event_type === 'note_added' || event.event_type === 'note_revised') && <p>{event.payload.redacted ? '对应笔记内容已由用户清除' : `${noteCategoryLabels[(event.payload.category as ExecutionNote['category']) ?? 'reflection'] ?? event.payload.category} · v${event.payload.version ?? 1}${event.payload.rating ? ` · ${event.payload.rating} 分` : ''}`}</p>}
              {(event.event_type === 'task_completed' || event.event_type === 'task_reopened') && event.payload.before_status && event.payload.after_status && <p>状态：{event.payload.before_status} → {event.payload.after_status}</p>}
            </li>)}</ol>
          </>}
        </Drawer>}
      </li>;
    })}</ul>}
    <p className="view-note">记录区分系统观测事实与用户自述；取消周期保留过程但排除有效专注统计。</p>
  </section>;
}
