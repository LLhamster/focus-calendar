import { invoke } from '@tauri-apps/api/core';

export type ThemeMode = 'light' | 'dark' | 'system';
export interface DesktopSettings {
  time_zone: string; focus_ms: number; short_break_ms: number; long_break_ms: number;
  notifications_enabled: boolean; close_to_tray: boolean;
  theme?: ThemeMode;
}
export interface UpdateCheckResult {
  current_version: string;
  latest_version: string;
  has_update: boolean;
  release_name: string;
  release_notes: string;
  release_url: string;
  published_at: string | null;
  download_url: string | null;
  asset_name: string | null;
  asset_size: number | null;
  checked_at: string;
}
export interface UpdateDownloadResult {
  file_path: string;
  asset_name: string;
  bytes_written: number;
  launched: boolean;
}
export interface HistorySegment {
  segment_id: string; ordinal: number; started_at: number; ended_at: number; active_ms: number;
  valid: boolean; recovery_reason: string | null;
}
export interface HistorySession {
  description: string; expected_outcome: string;
  session_id: string; task_id: string; title: string; state: string; end_reason: string | null;
  started_at: number; ended_at: number | null; target_ms: number; confirmed_active_ms: number;
  day_active_ms: number; segments: HistorySegment[];
}
export interface DayReport {
  date: string; time_zone: string; start_ms: number; end_ms: number; total_active_ms: number;
  task_totals: Record<string, number>; cumulative_task_totals: Record<string, number>; sessions: HistorySession[];
}
export function completedRounds(report: DayReport): number {
  return report.sessions.filter(session => session.end_reason === 'completed' && session.ended_at !== null &&
    session.ended_at >= report.start_ms && session.ended_at < report.end_ms).length;
}

export interface HistoryEvent {
  event_id: string; event_type: string; task_id: string | null; session_id: string | null;
  occurred_at: string; recorded_at: string; origin: string; actor: string;
  payload: {
    recovery?: { original_active_ms: number; credited_ms: number; reason: string };
    pause_reason?: { code: string; text?: string | null; is_user_statement?: boolean };
    excluded_from_focus_totals?: boolean;
    note_id?: string; version?: number; category?: string; rating?: number | null;
    is_user_statement?: boolean; redacted?: boolean;
    before_status?: string; after_status?: string;
  };
}
export interface ExecutionNote {
  note_id: string; task_id: string; session_id: string | null; version: number;
  category: 'outcome' | 'unfinished_reason' | 'rating' | 'pause_reason' | 'reflection';
  content: string; rating: number | null; created_at: string;
  supersedes_id: string | null; is_active: boolean;
}
export interface NoteInput {
  task_id: string; session_id: string | null;
  category: ExecutionNote['category']; content: string;
  rating: number | null; supersedes_id: string | null;
}
export const pauseReasonLabels: Record<string, string> = {
  unknown: '未指定', planned_break: '计划休息', external_interruption: '外部打断',
  task_difficulty: '任务困难', voluntary_switch: '主动切换', other: '其他',
};
export const noteCategoryLabels: Record<ExecutionNote['category'], string> = {
  outcome: '实际产出', unfinished_reason: '未完成原因', rating: '主观专注评分',
  pause_reason: '暂停说明', reflection: '复盘备注',
};
export interface ExportRequest {
  output_dir: string;
  start_date: string;
  end_date: string;
  time_zone: string;
  task_id: string | null;
  overwrite?: boolean;
}
export interface ExportResult {
  export_id: string;
  file_path: string;
  tasks_count: number;
  sessions_count: number;
  events_count: number;
  active_notes_count: number;
  total_effective_focus_ms: number;
}
export interface OAuthClientConfig {
  client_id: string;
  client_secret: string | null;
}
export interface GoogleAccount {
  account_id: string;
  google_sub: string;
  email: string | null;
  display_name: string | null;
  credential_ref: string;
  granted_scopes: string[];
  status: 'connected' | 'reauth_required' | 'signed_out';
  created_at: string;
  updated_at: string;
}
export interface GoogleCalendar {
  account_id: string;
  calendar_id: string;
  summary: string;
  role: string;
  selected: boolean;
  records_calendar: boolean;
  time_zone: string;
}
export interface SyncConflict {
  conflict_id: string;
  account_id: string;
  entity_key: string;
  base_json: string | null;
  local_json: string | null;
  remote_json: string | null;
  field_set: string;
  resolution: string | null;
  created_at: string;
}
export interface SyncStatusSummary {
  account_id: string;
  account_status: string;
  has_write_scope: boolean;
  selected_calendars_count: number;
  last_success_at: string | null;
  pending_outbox_count: number;
  failed_outbox_count: number;
  open_conflicts_count: number;
  state: string;
}
export interface SyncRunReport {
  calendars_synced: number;
  pulled_events: number;
  recurring_instances_pulled: number;
  rebuilt_410_count: number;
  pushed_operations: number;
  conflicts_created: number;
  retries_scheduled: number;
}
export interface RecordsCalendarCandidate {
  calendar_id: string;
  summary: string;
  time_zone: string;
  has_marker: boolean;
}
export interface OverlapWarning {
  task_id: string;
  first_segment_id: string;
  first_device_id: string;
  second_segment_id: string;
  second_device_id: string;
  overlap_start_utc: number;
  overlap_end_utc: number;
}
export interface SyncAnomaly {
  anomaly_id: string;
  account_id: string;
  kind: string;
  entity_ref: string;
  detail: string;
  created_at: string;
}
export interface CrossDeviceSummary {
  bound_calendar_id: string | null;
  complete_sessions_count: number;
  incomplete_sessions_count: number;
  total_cloud_active_ms: number;
  pending_local_active_ms: number;
  task_cloud_totals: Record<string, number>;
  overlap_warnings: OverlapWarning[];
  anomalies: SyncAnomaly[];
}
export interface CrossDeviceSyncReport {
  segments_uploaded: number;
  segments_pulled: number;
  task_states_synced: number;
  summaries_written: number;
  anomalies_recorded: number;
  calendar_missing: boolean;
}
export interface BackupResult {
  file_path: string; sha256: string; size_bytes: number; schema_version: number; integrity_ok: boolean;
}
export interface BackupVerifyResult {
  file_path: string; schema_version: number; integrity_ok: boolean;
  tasks_count: number; sessions_count: number; events_count: number; notes_count: number;
}
export interface RestoreResult {
  safety_backup_path: string; restored_from: string; schema_version: number;
  tasks_count: number; sessions_count: number;
}
export interface HealthReport {
  schema_version: number; integrity_check: string; journal_mode: string; synchronous_mode: number;
  tasks_count: number; sessions_count: number; segments_count: number;
  events_count: number; notes_count: number; analysis_runs_count: number; query_elapsed_ms: number;
}
export interface ModelAdapterConfig {
  enabled: boolean; endpoint_url: string; model_id: string;
  include_titles: boolean; include_notes: boolean; include_timeline: boolean;
}
export interface AnalysisRequest {
  start_date: string; end_date: string; time_zone: string;
  task_id: string | null; user_confirmed_send?: boolean;
}
export interface StructuredAnalysisResult {
  fact_summary: string; observed_patterns: string[]; possible_explanations: string[];
  suggestions: string[]; evidence_refs: { kind: string; id: string }[];
  applicable_scope: string; insufficient_evidence: string[];
}
export interface AnalysisPreview {
  input_snapshot_hash: string; coverage_summary: string;
  deterministic_summary: {
    selected_task_count: number; completed_task_count: number; total_effective_focus_ms: number;
    completed_cycles: number; early_end_count: number; cancelled_session_count: number; pause_count: number;
  };
  truncated: boolean; truncation_notice: string | null; sample_size_warning: string | null;
  send_payload_preview: unknown; valid_event_ids: string[]; valid_session_ids: string[];
}
export interface AnalysisRunRecord {
  analysis_id: string; input_snapshot_hash: string; start_date: string; end_date: string;
  time_zone: string; task_id: string | null; model_id: string; prompt_version: string;
  metric_version: string; coverage_summary: string; status: 'completed' | 'failed' | 'rejected';
  result: StructuredAnalysisResult | null; error_message: string | null;
  created_at: string; is_stale_snapshot: boolean;
}
export const desktopService = {
  settings: () => invoke<DesktopSettings>('desktop_settings'),
  saveSettings: (settings: DesktopSettings) => invoke<DesktopSettings>('save_desktop_settings', { settings }),
  report: (date: string, timeZone: string) => invoke<DayReport>('day_report', { date, timeZone }),
  events: (sessionId: string) => invoke<HistoryEvent[]>('session_events', { sessionId }),
  taskTimeline: (taskId: string) => invoke<HistoryEvent[]>('task_timeline', { taskId }),
  listNotes: (filter: { taskId?: string | null; sessionId?: string | null }) =>
    invoke<ExecutionNote[]>('list_notes', { taskId: filter.taskId ?? null, sessionId: filter.sessionId ?? null }),
  saveNote: (operationId: string, input: NoteInput) => invoke<ExecutionNote>('save_note', { operationId, input }),
  deleteNote: (noteId: string) => invoke<void>('delete_note', { noteId }),
  defaultExportDir: () => invoke<string>('default_export_dir'),
  exportReport: (request: ExportRequest) => invoke<ExportResult>('export_report', { request }),
  oauthClientConfig: () => invoke<OAuthClientConfig>('oauth_client_config'),
  saveOAuthClientConfig: (config: OAuthClientConfig) => invoke<OAuthClientConfig>('save_oauth_client_config', { config }),
  listGoogleAccounts: () => invoke<GoogleAccount[]>('list_google_accounts'),
  connectGoogleAccount: (writeAccess: boolean, recordsSync = false) =>
    invoke<GoogleAccount>('connect_google_account', { writeAccess, recordsSync }),
  signOutGoogleAccount: (accountId: string) => invoke<GoogleAccount>('sign_out_google_account', { accountId }),
  listGoogleCalendars: (accountId: string) => invoke<GoogleCalendar[]>('list_google_calendars', { accountId }),
  refreshGoogleCalendars: (accountId: string) => invoke<GoogleCalendar[]>('refresh_google_calendars', { accountId }),
  setGoogleCalendarSelected: (accountId: string, calendarId: string, selected: boolean) =>
    invoke<GoogleCalendar>('set_google_calendar_selected', { accountId, calendarId, selected }),
  syncGoogleAccount: (accountId: string) => invoke<SyncRunReport>('sync_google_account', { accountId }),
  googleSyncStatus: (accountId: string) => invoke<SyncStatusSummary>('google_sync_status', { accountId }),
  listSyncConflicts: (accountId: string) => invoke<SyncConflict[]>('list_sync_conflicts', { accountId }),
  resolveSyncConflict: (conflictId: string, choice: 'keep_local' | 'keep_remote' | 'save_as_new') =>
    invoke<SyncConflict>('resolve_sync_conflict', { conflictId, choice }),
  discoverRecordsCalendars: (accountId: string) =>
    invoke<RecordsCalendarCandidate[]>('discover_records_calendars', { accountId }),
  createRecordsCalendar: (accountId: string, timeZone: string) =>
    invoke<GoogleCalendar>('create_records_calendar', { accountId, timeZone }),
  bindRecordsCalendar: (accountId: string, calendarId: string, summary: string, timeZone: string) =>
    invoke<GoogleCalendar>('bind_records_calendar', { accountId, calendarId, summary, timeZone }),
  syncFocusRecords: (accountId: string) =>
    invoke<CrossDeviceSyncReport>('sync_focus_records', { accountId }),
  crossDeviceSummary: (accountId: string) =>
    invoke<CrossDeviceSummary>('cross_device_summary', { accountId }),
  backupDatabase: (outputDir: string) => invoke<BackupResult>('backup_database', { outputDir }),
  verifyBackupFile: (path: string) => invoke<BackupVerifyResult>('verify_backup_file', { path }),
  restoreDatabase: (backupPath: string) => invoke<RestoreResult>('restore_database', { backupPath }),
  diagnosticsHealth: () => invoke<HealthReport>('diagnostics_health'),
  modelAdapterConfig: () => invoke<ModelAdapterConfig>('model_adapter_config'),
  saveModelAdapterConfig: (config: ModelAdapterConfig) =>
    invoke<ModelAdapterConfig>('save_model_adapter_config', { config }),
  saveModelApiKey: (apiKey: string) => invoke<void>('save_model_api_key', { apiKey }),
  hasModelApiKey: () => invoke<boolean>('has_model_api_key'),
  previewAnalysis: (request: AnalysisRequest) => invoke<AnalysisPreview>('preview_analysis', { request }),
  runAnalysis: (request: AnalysisRequest) => invoke<AnalysisRunRecord>('run_analysis', { request }),
  listAnalysisRuns: (currentSnapshotHash?: string | null) =>
    invoke<AnalysisRunRecord[]>('list_analysis_runs', { currentSnapshotHash: currentSnapshotHash ?? null }),
  notificationError: () => invoke<string>('notification_error'),
  quit: () => invoke<void>('request_quit'),
  setMiniMode: (enabled: boolean) => invoke<void>('set_mini_mode', { enabled }),
  checkForUpdates: () => invoke<UpdateCheckResult>('check_for_updates'),
  openReleasePage: (url: string) => invoke<void>('open_release_page', { url }),
  downloadAndLaunchUpdate: (downloadUrl: string, assetName: string) =>
    invoke<UpdateDownloadResult>('download_and_launch_update', { downloadUrl, assetName }),
};

export function dateInZone(zone: string): string {
  const parts = new Intl.DateTimeFormat('en-CA', { timeZone: zone, year: 'numeric', month: '2-digit', day: '2-digit' }).formatToParts(new Date());
  const value = (type: string) => parts.find(part => part.type === type)?.value ?? '';
  return `${value('year')}-${value('month')}-${value('day')}`;
}
export function duration(milliseconds: number): string {
  const seconds = Math.floor(milliseconds / 1000);
  return `${Math.floor(seconds / 60)} 分 ${seconds % 60} 秒`;
}
export function localTime(value: number | string, zone: string): string {
  return new Intl.DateTimeFormat('zh-CN', { timeZone: zone, month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit', hour12: false }).format(new Date(value));
}
