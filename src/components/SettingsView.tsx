import { useEffect, useState, type FormEvent } from 'react';
import { version } from '../../package.json';
import { SelectField } from './SelectField';
import { isTauri } from '@tauri-apps/api/core';
import {
  desktopService, duration, type CrossDeviceSummary, type DesktopSettings, type GoogleAccount,
  type GoogleCalendar, type HealthReport, type RecordsCalendarCandidate, type SyncConflict,
  type SyncStatusSummary, type ThemeMode, type UpdateCheckResult,
} from '../services/reports';
import { errorMessage } from '../services/tasks';

const accountStatusLabels: Record<GoogleAccount['status'], string> = {
  connected: '已连接',
  reauth_required: '需重新授权',
  signed_out: '已退出',
};
const syncStateLabels: Record<string, string> = {
  synced: '已同步', pending: '有待推送变更', conflicted: '存在冲突待解决',
  reauth_required: '需重新授权', disconnected: '未连接', idle: '未选择日历或未同步',
};

export function SettingsView({
  settings,
  onSaved,
  initialUpdate = null,
  onUpdateChecked,
}: {
  settings: DesktopSettings;
  onSaved: (settings: DesktopSettings) => void;
  initialUpdate?: UpdateCheckResult | null;
  onUpdateChecked?: (result: UpdateCheckResult | null) => void;
}) {
  const [draft, setDraft] = useState<DesktopSettings>({ ...settings, theme: settings.theme ?? 'system' });
  const [durations, setDurations] = useState({ focus_ms: String(settings.focus_ms / 60000), short_break_ms: String(settings.short_break_ms / 60000), long_break_ms: String(settings.long_break_ms / 60000) });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const [notice, setNotice] = useState('');
  const [clientId, setClientId] = useState('');
  const [clientSecret, setClientSecret] = useState('');
  const [accounts, setAccounts] = useState<GoogleAccount[]>([]);
  const [calendars, setCalendars] = useState<Record<string, GoogleCalendar[]>>({});
  const [statuses, setStatuses] = useState<Record<string, SyncStatusSummary>>({});
  const [conflicts, setConflicts] = useState<Record<string, SyncConflict[]>>({});
  const [crossSummaries, setCrossSummaries] = useState<Record<string, CrossDeviceSummary>>({});
  const [recordsCandidates, setRecordsCandidates] = useState<Record<string, RecordsCalendarCandidate[]>>({});
  const [backupDir, setBackupDir] = useState('');
  const [restorePath, setRestorePath] = useState('');
  const [health, setHealth] = useState<HealthReport | null>(null);
  const [authBusy, setAuthBusy] = useState(false);
  const [updateResult, setUpdateResult] = useState<UpdateCheckResult | null>(initialUpdate);
  const [updateBusy, setUpdateBusy] = useState(false);
  const [updateMessage, setUpdateMessage] = useState('');
  const [updateError, setUpdateError] = useState('');

  useEffect(() => {
    setDraft(cur => ({ ...cur, theme: settings.theme ?? 'system' }));
  }, [settings.theme]);

  useEffect(() => {
    if (initialUpdate) setUpdateResult(initialUpdate);
  }, [initialUpdate]);

  async function checkUpdates() {
    setUpdateBusy(true); setUpdateError(''); setUpdateMessage('');
    try {
      const res = await desktopService.checkForUpdates();
      setUpdateResult(res);
      onUpdateChecked?.(res);
      setUpdateMessage(res.has_update ? `发现新版本 v${res.latest_version}` : `当前已是最新版本（v${res.current_version}）。`);
    } catch (failure) {
      setUpdateError(errorMessage(failure));
    } finally {
      setUpdateBusy(false);
    }
  }

  async function downloadUpdate() {
    if (!updateResult?.download_url || !updateResult.asset_name) return;
    setUpdateBusy(true); setUpdateError(''); setUpdateMessage('正在从 GitHub Releases 下载安装包…');
    try {
      const res = await desktopService.downloadAndLaunchUpdate(updateResult.download_url, updateResult.asset_name);
      const mb = (res.bytes_written / 1024 / 1024).toFixed(1);
      setUpdateMessage(res.launched
        ? `已下载 ${res.asset_name}（${mb} MB）并启动安装程序。`
        : `已下载至 ${res.file_path}（${mb} MB），请手动运行安装。`);
    } catch (failure) {
      setUpdateMessage('');
      setUpdateError(errorMessage(failure));
    } finally {
      setUpdateBusy(false);
    }
  }

  async function openRelease() {
    if (!updateResult?.release_url) return;
    try {
      await desktopService.openReleasePage(updateResult.release_url);
    } catch (failure) {
      setUpdateError(errorMessage(failure));
    }
  }

  async function loadAccountDetails(accountList: GoogleAccount[]) {
    for (const acc of accountList) {
      if (acc.status === 'signed_out') continue;
      try {
        const [cals, st, confs, cross] = await Promise.all([
          desktopService.listGoogleCalendars(acc.account_id),
          desktopService.googleSyncStatus(acc.account_id),
          desktopService.listSyncConflicts(acc.account_id),
          desktopService.crossDeviceSummary(acc.account_id),
        ]);
        setCalendars(cur => ({ ...cur, [acc.account_id]: cals }));
        setStatuses(cur => ({ ...cur, [acc.account_id]: st }));
        setConflicts(cur => ({ ...cur, [acc.account_id]: confs }));
        setCrossSummaries(cur => ({ ...cur, [acc.account_id]: cross }));
      } catch { /* keep partial view */ }
    }
  }

  useEffect(() => {
    if (!isTauri()) return;
    void desktopService.oauthClientConfig().then(cfg => {
      setClientId(cfg.client_id);
      setClientSecret(cfg.client_secret ?? '');
    }).catch(() => {});
    void desktopService.defaultExportDir().then(setBackupDir).catch(() => {});
    void desktopService.listGoogleAccounts().then(list => {
      setAccounts(list);
      void loadAccountDetails(list);
    }).catch(() => {});
  }, []);

  async function saveOAuthClient(event: FormEvent) {
    event.preventDefault();
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const saved = await desktopService.saveOAuthClientConfig({ client_id: clientId, client_secret: clientSecret || null });
      setClientId(saved.client_id); setClientSecret(saved.client_secret ?? '');
      setNotice('Google Desktop OAuth 客户端配置已保存（不包含用户令牌）。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function connectGoogle(writeAccess: boolean, recordsSync = false) {
    setAuthBusy(true); setError(''); setNotice('已在系统浏览器打开 Google 授权页面，请完成授权…');
    try {
      const account = await desktopService.connectGoogleAccount(writeAccess, recordsSync);
      const list = await desktopService.listGoogleAccounts();
      setAccounts(list);
      await loadAccountDetails(list);
      setNotice(`已连接 Google 账号：${account.email ?? account.google_sub}（令牌已存入系统凭据库）。`);
    } catch (failure) { setNotice(''); setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function discoverRecords(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const list = await desktopService.discoverRecordsCalendars(accountId);
      setRecordsCandidates(cur => ({ ...cur, [accountId]: list }));
      await loadAccountDetails(accounts);
      setNotice(list.length === 0 ? '未发现已有 Focus Records 日历，你可以新建一个。' : `发现 ${list.length} 个 Focus Records 候选日历，请确认并手动绑定。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function createRecords(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const cal = await desktopService.createRecordsCalendar(accountId, draft.time_zone);
      await loadAccountDetails(accounts);
      setNotice(`已创建并绑定专用日历 Focus Records（${cal.calendar_id}）。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function bindRecords(accountId: string, candidate: RecordsCalendarCandidate) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      await desktopService.bindRecordsCalendar(accountId, candidate.calendar_id, candidate.summary, candidate.time_zone);
      setRecordsCandidates(cur => ({ ...cur, [accountId]: [] }));
      await loadAccountDetails(accounts);
      setNotice(`已绑定 Focus Records 日历：${candidate.summary || candidate.calendar_id}。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function runFocusRecordsSync(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const report = await desktopService.syncFocusRecords(accountId);
      await loadAccountDetails(accounts);
      setNotice(report.calendar_missing
        ? '绑定的 Focus Records 日历已删除或无权限，已停止推送；请重新绑定。'
        : `跨设备同步完成：上传片段 ${report.segments_uploaded}、拉取片段 ${report.segments_pulled}、状态同步 ${report.task_states_synced}、汇总回写 ${report.summaries_written}、异常 ${report.anomalies_recorded}。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function signOutGoogle(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      await desktopService.signOutGoogleAccount(accountId);
      const list = await desktopService.listGoogleAccounts();
      setAccounts(list);
      await loadAccountDetails(list);
      setNotice('已退出 Google 账号并清除系统凭据；本机离线任务与专注记录已完整保留。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function refreshCalendars(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const cals = await desktopService.refreshGoogleCalendars(accountId);
      setCalendars(cur => ({ ...cur, [accountId]: cals }));
      const st = await desktopService.googleSyncStatus(accountId);
      setStatuses(cur => ({ ...cur, [accountId]: st }));
      setNotice(`已刷新自有日历列表（共 ${cals.length} 个）。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function toggleCalendar(accountId: string, calendarId: string, selected: boolean) {
    setAuthBusy(true); setError('');
    try {
      await desktopService.setGoogleCalendarSelected(accountId, calendarId, selected);
      await loadAccountDetails(accounts);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function runSync(accountId: string) {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const report = await desktopService.syncGoogleAccount(accountId);
      await loadAccountDetails(accounts);
      setNotice(`同步完成：日历 ${report.calendars_synced} 个，拉取事件 ${report.pulled_events} 条，重复实例 ${report.recurring_instances_pulled} 条，推送 ${report.pushed_operations} 条，新增冲突 ${report.conflicts_created} 条。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function resolveConflict(accountId: string, conflictId: string, choice: 'keep_local' | 'keep_remote' | 'save_as_new') {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      await desktopService.resolveSyncConflict(conflictId, choice);
      await loadAccountDetails(accounts);
      setNotice('冲突已处理并记录审计；如选择保留本地，请再次同步推送。');
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }
  async function save(event: FormEvent) {
    event.preventDefault(); setBusy(true); setError(''); setNotice('');
    try {
      try { new Intl.DateTimeFormat('zh-CN', { timeZone: draft.time_zone }).format(); }
      catch { throw new Error('该时区无法在本机显示，请检查 IANA 时区名称。'); }
      const candidate = { ...draft, focus_ms: Math.round(Number(durations.focus_ms) * 60000), short_break_ms: Math.round(Number(durations.short_break_ms) * 60000), long_break_ms: Math.round(Number(durations.long_break_ms) * 60000) };
      if ([candidate.focus_ms, candidate.short_break_ms, candidate.long_break_ms].some(value => !Number.isSafeInteger(value) || value < 1 || value > 86400000)) throw new Error('周期长度需大于 0 且不超过 1440 分钟。');
      const value = await desktopService.saveSettings(candidate); onSaved(value); setDraft(value); setNotice('设置已保存，下次启动仍会保留。周期长度从下一次开始生效。');
      try { const failure = await desktopService.notificationError(); if (failure) setError(`上次系统通知请求失败：${failure}`); }
      catch { setError('设置已保存，但通知状态读取失败，请稍后重试。'); }
    }
    catch (failure) { setError(errorMessage(failure)); }
    finally { setBusy(false); }
  }
  async function runHealthCheck() {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const report = await desktopService.diagnosticsHealth();
      setHealth(report);
      setNotice(`健康检查通过：schema v${report.schema_version}，integrity=${report.integrity_check}，耗时 ${report.query_elapsed_ms} ms。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function runBackup() {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const res = await desktopService.backupDatabase(backupDir);
      setRestorePath(res.file_path);
      setNotice(`在线备份完成并校验通过：${res.file_path}（SHA-256 前缀 ${res.sha256.slice(0, 12)}）`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  async function runRestore() {
    setAuthBusy(true); setError(''); setNotice('');
    try {
      const res = await desktopService.restoreDatabase(restorePath);
      setNotice(`已从备份安全恢复（原库已自动保全至 ${res.safety_backup_path}）。`);
    } catch (failure) { setError(errorMessage(failure)); }
    finally { setAuthBusy(false); }
  }

  return <section className="settings-view" aria-labelledby="settings-title"><h1 id="settings-title">偏好设置</h1>
    <form onSubmit={save}><fieldset disabled={busy}>
      <label>显示时区<input required list="time-zones" value={draft.time_zone} onChange={event => setDraft({ ...draft, time_zone: event.target.value })} /></label>
      <datalist id="time-zones">{['Asia/Shanghai', 'UTC', 'Asia/Tokyo', 'Europe/London', 'America/New_York'].map(zone => <option key={zone} value={zone} />)}</datalist>
      <p>使用 IANA 时区名称；改变时区会重新分摊日期，不改写记录的总时长。</p>
      {([['focus_ms', '默认专注'], ['short_break_ms', '默认短休息'], ['long_break_ms', '默认长休息']] as const).map(([key, label]) => <label key={key}>{label}（分钟）<input required type="number" min="0.001" max="1440" step="any" value={durations[key]} onChange={event => setDurations({ ...durations, [key]: event.target.value })} /></label>)}
      <label>外观主题
        <SelectField
          value={draft.theme ?? 'system'}
          onChange={next => setDraft({ ...draft, theme: next as ThemeMode })}
          options={[
            { value: 'system', label: '跟随系统' },
            { value: 'light', label: '浅色模式' },
            { value: 'dark', label: '黑夜模式' },
          ]}
        />
      </label>
      <label className="checkbox-label"><input type="checkbox" checked={draft.notifications_enabled} onChange={event => setDraft({ ...draft, notifications_enabled: event.target.checked })} />周期自然完成时请求系统通知</label>
      <p>系统可能受免打扰或通知权限影响。Windows 调试版可能显示 PowerShell 名称；正式安装后的通知需另行验收。</p>
      <label className="checkbox-label"><input type="checkbox" checked={draft.close_to_tray} onChange={event => setDraft({ ...draft, close_to_tray: event.target.checked })} />关闭窗口时收起到托盘，继续计时</label>
      <p>关闭后可从托盘或再次启动应用恢复窗口。要退出程序，请使用“退出应用”；活动周期会先暂停并询问确认。</p>
      <button type="submit">{busy ? '保存中…' : '保存设置'}</button>
    </fieldset></form>{error && <p role="alert" className="error">{error}</p>}{notice && <p role="status" className="notice">{notice}</p>}
    <details className="reflection-box">
      <summary>Google Calendar 账号</summary>
      <p className="view-note">使用 Google Cloud Desktop OAuth（PKCE S256 + 本地回环）连接。访问与刷新令牌仅保存于系统凭据库，绝不写入 SQLite；离线本地任务与计时独立于 Google 账号。</p>
      <form onSubmit={e => void saveOAuthClient(e)}>
        <fieldset disabled={authBusy}>
          <label>Desktop OAuth Client ID<input value={clientId} onChange={e => setClientId(e.target.value)} placeholder="xxxx.apps.googleusercontent.com" required /></label>
          <label>Client Secret<span>选填（按 Google Cloud Desktop Client 配置）</span><input type="password" value={clientSecret} onChange={e => setClientSecret(e.target.value)} placeholder="留空表示仅使用 PKCE" /></label>
          <div className="form-actions">
            <button type="submit" className="secondary">{authBusy ? '处理中…' : '保存客户端配置'}</button>
            <button type="button" disabled={!clientId.trim()} onClick={() => void connectGoogle(false, false)}>连接 Google（只读）</button>
            <button type="button" className="secondary" disabled={!clientId.trim()} onClick={() => void connectGoogle(true, false)}>授权计划双向读写</button>
            <button type="button" className="secondary" disabled={!clientId.trim()} onClick={() => void connectGoogle(true, true)}>授权跨设备专注同步</button>
          </div>
        </fieldset>
      </form>
      {accounts.length === 0 ? <p className="view-note">尚未连接 Google 账号。未登录时仍可正常使用全部本地任务、计时与导出功能。</p> : <ul className="note-list">{accounts.map(account => <li key={account.account_id}>
        <div><strong>{account.email ?? account.google_sub}</strong> <small>{accountStatusLabels[account.status]} · 主体 {account.google_sub}</small></div>
        <p className="view-note">已授权范围：{account.granted_scopes.length > 0 ? account.granted_scopes.join(' ') : '无'}</p>
        <div className="task-actions">
          {account.status === 'connected' && <button type="button" className="secondary" disabled={authBusy} onClick={() => void refreshCalendars(account.account_id)}>刷新日历列表</button>}
          {account.status === 'connected' && <button type="button" disabled={authBusy} onClick={() => void runSync(account.account_id)}>立即同步</button>}
          {account.status !== 'connected' && <button type="button" className="secondary" disabled={authBusy || !clientId.trim()} onClick={() => void connectGoogle(false)}>重新授权</button>}
          {account.status !== 'signed_out' && <button type="button" className="text-button" disabled={authBusy} onClick={() => void signOutGoogle(account.account_id)}>退出登录</button>}
        </div>
        {statuses[account.account_id] && <p className="view-note">同步状态：{syncStateLabels[statuses[account.account_id].state] ?? statuses[account.account_id].state} · 已选日历 {statuses[account.account_id].selected_calendars_count} · 待推送 {statuses[account.account_id].pending_outbox_count} · 冲突 {statuses[account.account_id].open_conflicts_count}{statuses[account.account_id].last_success_at ? ` · 上次拉取 ${statuses[account.account_id].last_success_at}` : ''}</p>}
        {(calendars[account.account_id]?.length ?? 0) > 0 && <div className="note-form">
          <h4>自有日历选择</h4>
          {calendars[account.account_id].map(cal => <label key={cal.calendar_id} className="checkbox-label">
            <input type="checkbox" checked={cal.selected} disabled={authBusy} onChange={e => void toggleCalendar(account.account_id, cal.calendar_id, e.target.checked)} />
            {cal.summary || cal.calendar_id}（{cal.time_zone}）
          </label>)}
        </div>}
        {(conflicts[account.account_id]?.length ?? 0) > 0 && <div className="delete-confirm">
          <h4>待解决同步冲突（{conflicts[account.account_id].length}）</h4>
          <ul className="note-list">{conflicts[account.account_id].map(item => <li key={item.conflict_id}>
            <div><strong>{item.entity_key}</strong> <small>冲突字段：{item.field_set}</small></div>
            {item.base_json && <p>基线 B：{item.base_json}</p>}
            {item.local_json && <p>本地 L：{item.local_json}</p>}
            {item.remote_json && <p>远端 R：{item.remote_json}</p>}
            <div className="task-actions">
              <button type="button" className="secondary" disabled={authBusy} onClick={() => void resolveConflict(account.account_id, item.conflict_id, 'keep_local')}>保留本地</button>
              <button type="button" className="secondary" disabled={authBusy} onClick={() => void resolveConflict(account.account_id, item.conflict_id, 'keep_remote')}>接受远端</button>
              <button type="button" className="text-button" disabled={authBusy} onClick={() => void resolveConflict(account.account_id, item.conflict_id, 'save_as_new')}>另存为新本地任务</button>
            </div>
          </li>)}</ul>
        </div>}
        {crossSummaries[account.account_id] && <div className="note-form">
          <h4>Focus Records 跨设备专注同步（0.2）</h4>
          <p className="view-note">
            绑定日历：{crossSummaries[account.account_id].bound_calendar_id ?? '未绑定'} · 云端完整周期 {crossSummaries[account.account_id].complete_sessions_count} · 未完整周期 {crossSummaries[account.account_id].incomplete_sessions_count} · 云端有效专注 {duration(crossSummaries[account.account_id].total_cloud_active_ms)} · 本机待同步 {duration(crossSummaries[account.account_id].pending_local_active_ms)}
          </p>
          <div className="task-actions">
            {account.status === 'connected' && <button type="button" className="secondary" disabled={authBusy} onClick={() => void discoverRecords(account.account_id)}>扫描 Focus Records</button>}
            {account.status === 'connected' && <button type="button" className="secondary" disabled={authBusy} onClick={() => void createRecords(account.account_id)}>新建 Focus Records</button>}
            {account.status === 'connected' && crossSummaries[account.account_id].bound_calendar_id && <button type="button" disabled={authBusy} onClick={() => void runFocusRecordsSync(account.account_id)}>同步专注与完成状态</button>}
          </div>
          {(recordsCandidates[account.account_id]?.length ?? 0) > 0 && <ul className="note-list">{recordsCandidates[account.account_id].map(cand => <li key={cand.calendar_id}>
            <span>{cand.summary || cand.calendar_id}（{cand.time_zone}）</span>
            <button type="button" className="secondary" disabled={authBusy} onClick={() => void bindRecords(account.account_id, cand)}>绑定此日历</button>
          </li>)}</ul>}
          {crossSummaries[account.account_id].overlap_warnings.length > 0 && <p className="error">检测到 {crossSummaries[account.account_id].overlap_warnings.length} 处跨设备时间重叠，已保留原始片段并在统计中提示。</p>}
          {crossSummaries[account.account_id].anomalies.length > 0 && <ul className="note-list">{crossSummaries[account.account_id].anomalies.map(a => <li key={a.anomaly_id}><strong>[{a.kind}]</strong> {a.detail}</li>)}</ul>}
        </div>}
      </li>)}</ul>}
    </details>
    <details className="reflection-box">
      <summary>数据备份、恢复与健康检查</summary>
      <p className="view-note">使用 SQLite 在线备份与完整性校验；恢复前自动保全当前数据库副本，损坏或高版本备份会被安全拒绝。</p>
      <label>备份输出目录<input value={backupDir} onChange={e => setBackupDir(e.target.value)} placeholder="备份保存目录" /></label>
      <div className="form-actions">
        <button type="button" className="secondary" disabled={authBusy || !backupDir.trim()} onClick={() => void runBackup()}>创建完整数据库备份</button>
        <button type="button" className="secondary" disabled={authBusy} onClick={() => void runHealthCheck()}>运行数据库健康检查</button>
      </div>
      <label>待恢复备份文件路径<input value={restorePath} onChange={e => setRestorePath(e.target.value)} placeholder="focus-backup-xxxx.sqlite3" /></label>
      <div className="form-actions">
        <button type="button" className="text-button" disabled={authBusy || !restorePath.trim()} onClick={() => void runRestore()}>校验并安全恢复备份</button>
      </div>
      {health && <p className="view-note">v{health.schema_version} · {health.integrity_check} · {health.journal_mode} · 任务 {health.tasks_count} · 周期 {health.sessions_count} · 片段 {health.segments_count} · 事件 {health.events_count} · 笔记 {health.notes_count} · 分析 {health.analysis_runs_count} · 查询 {health.query_elapsed_ms} ms</p>}
    </details>
    <details className="reflection-box" open={initialUpdate?.has_update}>
      <summary>软件更新</summary>
      <p className="view-note">检查 <code>LLhamster/focus-calendar</code> 仓库的最新正式 Release，支持一键下载安装包并启动安装。</p>
      <p className="view-note">当前版本：<strong>v{updateResult?.current_version ?? version}</strong>{updateResult ? ` · 最新版本：v${updateResult.latest_version}` : ''}</p>
      <div className="form-actions">
        <button type="button" disabled={updateBusy} onClick={() => void checkUpdates()}>{updateBusy ? '检查中…' : '检查更新'}</button>
        {updateResult?.has_update && updateResult.download_url && updateResult.asset_name && (
          <button type="button" className="secondary" disabled={updateBusy} onClick={() => void downloadUpdate()}>
            下载并安装 {updateResult.asset_name}{updateResult.asset_size ? `（${(updateResult.asset_size / 1024 / 1024).toFixed(1)} MB）` : ''}
          </button>
        )}
        {updateResult?.release_url && (
          <button type="button" className="text-button" disabled={updateBusy} onClick={() => void openRelease()}>打开 GitHub Release 页面</button>
        )}
      </div>
      {updateMessage && <p role="status" className="notice">{updateMessage}</p>}
      {updateError && <p role="alert" className="error">{updateError}</p>}
      {updateResult?.has_update && updateResult.release_notes && (
        <pre className="update-notes">{updateResult.release_notes}</pre>
      )}
    </details>
  </section>;
}
