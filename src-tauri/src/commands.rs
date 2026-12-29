use crate::{
    database::repositories::TaskRepository,
    tasks::{AppError, Task, TaskInput},
};
use std::sync::{Mutex, MutexGuard};
use tauri::{Manager, State};

pub struct DatabaseState(pub Mutex<TaskRepository>);

#[derive(serde::Serialize)]
pub struct DesktopDiagnostics {
    window_visible: bool,
    tray_ready: bool,
    notification_error: String,
    native_window_handle: Option<String>,
}

#[tauri::command]
pub fn desktop_diagnostics(
    app: tauri::AppHandle,
    state: State<'_, DatabaseState>,
) -> Result<DesktopDiagnostics, AppError> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::new("window", "主窗口不存在"))?;
    let visible = window
        .is_visible()
        .map_err(|e| AppError::new("window", e.to_string()))?;
    #[cfg(all(debug_assertions, target_os = "windows"))]
    let handle = Some(
        (window
            .hwnd()
            .map_err(|e| AppError::new("window", e.to_string()))?
            .0 as usize)
            .to_string(),
    );
    #[cfg(not(all(debug_assertions, target_os = "windows")))]
    let handle = None;
    Ok(DesktopDiagnostics {
        window_visible: visible,
        tray_ready: app.tray_by_id("focus-tray").is_some(),
        notification_error: repository(&state)?.notification_error()?,
        native_window_handle: handle,
    })
}

#[tauri::command]
pub fn desktop_settings(
    state: State<'_, DatabaseState>,
) -> Result<crate::reports::DesktopSettings, AppError> {
    repository(&state)?.desktop_settings()
}

#[tauri::command]
pub fn save_desktop_settings(
    state: State<'_, DatabaseState>,
    settings: crate::reports::DesktopSettings,
) -> Result<crate::reports::DesktopSettings, AppError> {
    repository(&state)?.save_desktop_settings(settings)
}

#[tauri::command]
pub fn day_report(
    state: State<'_, DatabaseState>,
    date: String,
    time_zone: String,
) -> Result<crate::reports::DayReport, AppError> {
    repository(&state)?.day_report(&date, &time_zone)
}

#[tauri::command]
pub fn session_events(
    state: State<'_, DatabaseState>,
    session_id: String,
) -> Result<Vec<crate::reports::HistoryEvent>, AppError> {
    repository(&state)?.session_events(&session_id)
}

#[tauri::command]
pub fn task_timeline(
    state: State<'_, DatabaseState>,
    task_id: String,
) -> Result<Vec<crate::reports::HistoryEvent>, AppError> {
    repository(&state)?.task_timeline(&task_id)
}

#[tauri::command]
pub fn list_notes(
    state: State<'_, DatabaseState>,
    task_id: Option<String>,
    session_id: Option<String>,
) -> Result<Vec<crate::reports::ExecutionNote>, AppError> {
    repository(&state)?.list_notes(task_id.as_deref(), session_id.as_deref())
}

#[tauri::command]
pub fn save_note(
    state: State<'_, DatabaseState>,
    operation_id: String,
    input: crate::reports::NoteInput,
) -> Result<crate::reports::ExecutionNote, AppError> {
    repository(&state)?.save_note(&operation_id, input)
}

#[tauri::command]
pub fn delete_note(state: State<'_, DatabaseState>, note_id: String) -> Result<(), AppError> {
    repository(&state)?.delete_note(&note_id)
}

#[tauri::command]
pub fn default_export_dir(app: tauri::AppHandle) -> Result<String, AppError> {
    let base = app
        .path()
        .document_dir()
        .or_else(|_| app.path().app_data_dir())
        .map_err(|e| AppError::new("io", format!("无法获取默认导出目录：{e}")))?;
    let dir = base.join("FocusCalendarExports");
    std::fs::create_dir_all(&dir)
        .map_err(|e| AppError::new("io", format!("无法创建默认导出目录：{e}")))?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
pub fn export_report(
    state: State<'_, DatabaseState>,
    request: crate::export::ExportRequest,
) -> Result<crate::export::ExportResult, AppError> {
    repository(&state)?.export_zip(request)
}

#[tauri::command]
pub fn oauth_client_config(
    state: State<'_, DatabaseState>,
) -> Result<crate::auth::OAuthClientConfig, AppError> {
    repository(&state)?.oauth_client_config()
}

#[tauri::command]
pub fn save_oauth_client_config(
    state: State<'_, DatabaseState>,
    config: crate::auth::OAuthClientConfig,
) -> Result<crate::auth::OAuthClientConfig, AppError> {
    repository(&state)?.save_oauth_client_config(config)
}

#[tauri::command]
pub fn list_google_accounts(
    state: State<'_, DatabaseState>,
) -> Result<Vec<crate::auth::GoogleAccount>, AppError> {
    repository(&state)?.list_accounts()
}

#[tauri::command]
pub async fn connect_google_account(
    app: tauri::AppHandle,
    write_access: bool,
    records_sync: Option<bool>,
) -> Result<crate::auth::GoogleAccount, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let config = {
            let state = app.state::<DatabaseState>();
            let repo = repository(&state)?;
            repo.oauth_client_config()?.validate()?
        };
        let endpoints = crate::auth::OAuthEndpoints::default();
        let verifier = crate::auth::generate_pkce_verifier();
        let challenge = crate::auth::pkce_s256_challenge(&verifier);
        let oauth_state = crate::auth::generate_state();
        let (listener, redirect_uri) = crate::auth::start_loopback_listener()?;
        let auth_url = crate::auth::build_authorization_url(
            &config,
            &endpoints,
            &redirect_uri,
            &oauth_state,
            &challenge,
            write_access,
            records_sync.unwrap_or(false),
        );
        crate::auth::open_system_browser(&auth_url)?;
        let code = crate::auth::wait_for_loopback_callback(
            listener,
            &oauth_state,
            std::time::Duration::from_secs(180),
        )?;
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::auth::complete_oauth_exchange(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &config,
            &endpoints,
            crate::auth::OAuthExchangeInput {
                code: &code,
                redirect_uri: &redirect_uri,
                code_verifier: &verifier,
            },
        )
    })
    .await
    .map_err(|e| AppError::new("oauth_runtime", format!("授权任务中断：{e}")))?
}

#[tauri::command]
pub fn sign_out_google_account(
    state: State<'_, DatabaseState>,
    account_id: String,
) -> Result<crate::auth::GoogleAccount, AppError> {
    let creds = crate::auth::default_credential_store();
    let mut repo = repository(&state)?;
    crate::auth::sign_out_account(&mut repo, creds.as_ref(), &account_id)
}

#[tauri::command]
pub async fn verify_google_account(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<crate::auth::GoogleAccount, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let endpoints = crate::auth::OAuthEndpoints::default();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        let _ = crate::auth::ensure_valid_access_token(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &endpoints,
            &account_id,
            chrono::Utc::now().timestamp_millis(),
        )?;
        repo.account_by_id(&account_id)
    })
    .await
    .map_err(|e| AppError::new("oauth_runtime", format!("验证任务中断：{e}")))?
}

#[tauri::command]
pub fn list_google_calendars(
    state: State<'_, DatabaseState>,
    account_id: String,
) -> Result<Vec<crate::google_sync::GoogleCalendar>, AppError> {
    repository(&state)?.list_calendars(&account_id)
}

#[tauri::command]
pub async fn refresh_google_calendars(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<Vec<crate::google_sync::GoogleCalendar>, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::google_sync::refresh_calendars(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &crate::auth::OAuthEndpoints::default(),
            &crate::google_sync::CalendarApiEndpoints::default(),
            &account_id,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("刷新日历中断：{e}")))?
}

#[tauri::command]
pub fn set_google_calendar_selected(
    state: State<'_, DatabaseState>,
    account_id: String,
    calendar_id: String,
    selected: bool,
) -> Result<crate::google_sync::GoogleCalendar, AppError> {
    repository(&state)?.set_calendar_selected(&account_id, &calendar_id, selected)
}

#[tauri::command]
pub async fn sync_google_account(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<crate::google_sync::SyncRunReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::google_sync::sync_account(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &crate::auth::OAuthEndpoints::default(),
            &crate::google_sync::CalendarApiEndpoints::default(),
            &account_id,
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("同步任务中断：{e}")))?
}

#[tauri::command]
pub fn google_sync_status(
    state: State<'_, DatabaseState>,
    account_id: String,
) -> Result<crate::google_sync::SyncStatusSummary, AppError> {
    repository(&state)?.sync_status_summary(&account_id)
}

#[tauri::command]
pub fn create_google_task(
    state: State<'_, DatabaseState>,
    account_id: String,
    calendar_id: String,
    input: TaskInput,
) -> Result<Task, AppError> {
    repository(&state)?.enqueue_google_task_create(&account_id, &calendar_id, input)
}

#[tauri::command]
pub fn update_google_task(
    state: State<'_, DatabaseState>,
    id: String,
    revision: i64,
    input: TaskInput,
) -> Result<Task, AppError> {
    repository(&state)?.enqueue_google_task_update(&id, revision, input)
}

#[tauri::command]
pub fn delete_google_task(
    state: State<'_, DatabaseState>,
    id: String,
    revision: i64,
) -> Result<(), AppError> {
    repository(&state)?.enqueue_google_task_delete(&id, revision)
}

#[tauri::command]
pub fn list_sync_conflicts(
    state: State<'_, DatabaseState>,
    account_id: String,
) -> Result<Vec<crate::google_sync::SyncConflict>, AppError> {
    repository(&state)?.list_open_conflicts(&account_id)
}

#[tauri::command]
pub fn resolve_sync_conflict(
    state: State<'_, DatabaseState>,
    conflict_id: String,
    choice: String,
) -> Result<crate::google_sync::SyncConflict, AppError> {
    repository(&state)?.resolve_conflict_in_db(&conflict_id, &choice)
}

#[tauri::command]
pub async fn discover_records_calendars(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<Vec<crate::cross_device::RecordsCalendarCandidate>, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::cross_device::discover_records_calendars(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &crate::auth::OAuthEndpoints::default(),
            &crate::google_sync::CalendarApiEndpoints::default(),
            &account_id,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("扫描专用日历中断：{e}")))?
}

#[tauri::command]
pub async fn create_records_calendar(
    app: tauri::AppHandle,
    account_id: String,
    time_zone: String,
) -> Result<crate::google_sync::GoogleCalendar, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::cross_device::create_records_calendar(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &crate::auth::OAuthEndpoints::default(),
            &crate::google_sync::CalendarApiEndpoints::default(),
            &account_id,
            &time_zone,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("创建专用日历中断：{e}")))?
}

#[tauri::command]
pub fn bind_records_calendar(
    state: State<'_, DatabaseState>,
    account_id: String,
    calendar_id: String,
    summary: String,
    time_zone: String,
) -> Result<crate::google_sync::GoogleCalendar, AppError> {
    repository(&state)?.bind_records_calendar(&account_id, &calendar_id, &summary, &time_zone)
}

#[tauri::command]
pub async fn sync_focus_records(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<crate::cross_device::CrossDeviceSyncReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::cross_device::sync_focus_records(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &crate::auth::OAuthEndpoints::default(),
            &crate::google_sync::CalendarApiEndpoints::default(),
            &account_id,
            chrono::Utc::now().timestamp_millis(),
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("专注记录同步中断：{e}")))?
}

#[tauri::command]
pub fn cross_device_summary(
    state: State<'_, DatabaseState>,
    account_id: String,
) -> Result<crate::cross_device::CrossDeviceSummary, AppError> {
    repository(&state)?.cross_device_summary(&account_id)
}

#[tauri::command]
pub async fn acquire_active_lease(
    app: tauri::AppHandle,
    account_id: String,
    session_id: String,
    task_id: String,
    takeover: bool,
) -> Result<crate::cross_device::LeaseAcquireResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let oauth = crate::auth::OAuthEndpoints::default();
        let api = crate::google_sync::CalendarApiEndpoints::default();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        let ctx = crate::cross_device::LeaseContext {
            oauth_endpoints: &oauth,
            api_endpoints: &api,
            account_id: &account_id,
            now_ms: chrono::Utc::now().timestamp_millis(),
        };
        crate::cross_device::acquire_active_lease(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &ctx,
            &session_id,
            &task_id,
            takeover,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("占用获取中断：{e}")))?
}

#[tauri::command]
pub async fn renew_active_lease(
    app: tauri::AppHandle,
    account_id: String,
    current: crate::cross_device::ActiveLeaseInfo,
) -> Result<crate::cross_device::ActiveLeaseInfo, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let oauth = crate::auth::OAuthEndpoints::default();
        let api = crate::google_sync::CalendarApiEndpoints::default();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        let ctx = crate::cross_device::LeaseContext {
            oauth_endpoints: &oauth,
            api_endpoints: &api,
            account_id: &account_id,
            now_ms: chrono::Utc::now().timestamp_millis(),
        };
        crate::cross_device::renew_active_lease(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &ctx,
            &current,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("续租中断：{e}")))?
}

#[tauri::command]
pub fn backup_database(
    state: State<'_, DatabaseState>,
    output_dir: String,
) -> Result<crate::database::repositories::maintenance_store::BackupResult, AppError> {
    repository(&state)?.backup_database(&output_dir)
}

#[tauri::command]
pub fn verify_backup_file(
    path: String,
) -> Result<crate::database::repositories::maintenance_store::BackupVerifyResult, AppError> {
    TaskRepository::verify_backup_file(&path)
}

#[tauri::command]
pub fn restore_database(
    state: State<'_, DatabaseState>,
    backup_path: String,
) -> Result<crate::database::repositories::maintenance_store::RestoreResult, AppError> {
    repository(&state)?.restore_database(&backup_path)
}

#[tauri::command]
pub fn diagnostics_health(
    state: State<'_, DatabaseState>,
) -> Result<crate::database::repositories::maintenance_store::HealthReport, AppError> {
    repository(&state)?.diagnostics_health()
}

#[tauri::command]
pub fn model_adapter_config(
    state: State<'_, DatabaseState>,
) -> Result<crate::analysis::ModelAdapterConfig, AppError> {
    repository(&state)?.model_adapter_config()
}

#[tauri::command]
pub fn save_model_adapter_config(
    state: State<'_, DatabaseState>,
    config: crate::analysis::ModelAdapterConfig,
) -> Result<crate::analysis::ModelAdapterConfig, AppError> {
    repository(&state)?.save_model_adapter_config(config)
}

#[tauri::command]
pub fn save_model_api_key(api_key: String) -> Result<(), AppError> {
    let creds = crate::auth::default_credential_store();
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        creds.delete(crate::analysis::MODEL_API_KEY_CRED_REF)
    } else {
        creds.save(crate::analysis::MODEL_API_KEY_CRED_REF, trimmed)
    }
}

#[tauri::command]
pub fn has_model_api_key() -> Result<bool, AppError> {
    let creds = crate::auth::default_credential_store();
    Ok(creds
        .load(crate::analysis::MODEL_API_KEY_CRED_REF)?
        .is_some_and(|v| !v.is_empty()))
}

#[tauri::command]
pub fn preview_analysis(
    state: State<'_, DatabaseState>,
    request: crate::analysis::AnalysisRequest,
) -> Result<crate::analysis::AnalysisPreview, AppError> {
    let mut repo = repository(&state)?;
    crate::analysis::preview_analysis(&mut repo, &request)
}

#[tauri::command]
pub async fn run_analysis(
    app: tauri::AppHandle,
    request: crate::analysis::AnalysisRequest,
) -> Result<crate::analysis::AnalysisRunRecord, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        crate::analysis::run_analysis(&mut repo, creds.as_ref(), http.as_ref(), &request)
    })
    .await
    .map_err(|e| AppError::new("analysis_runtime", format!("模型分析中断：{e}")))?
}

#[tauri::command]
pub fn list_analysis_runs(
    state: State<'_, DatabaseState>,
    current_snapshot_hash: Option<String>,
) -> Result<Vec<crate::analysis::AnalysisRunRecord>, AppError> {
    repository(&state)?.list_analysis_runs(current_snapshot_hash.as_deref())
}

#[tauri::command]
pub fn notification_error(state: State<'_, DatabaseState>) -> Result<String, AppError> {
    repository(&state)?.notification_error()
}

#[tauri::command]
pub fn request_quit(app: tauri::AppHandle) -> Result<(), AppError> {
    crate::desktop::request_quit(&app)
}

#[tauri::command]
pub fn set_mini_mode(app: tauri::AppHandle, enabled: bool) -> Result<(), AppError> {
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| AppError::new("window", "主窗口不存在"))?;
    if enabled {
        let _ = window.unmaximize();
        window
            .set_min_size(Some(tauri::LogicalSize::new(260.0, 96.0)))
            .map_err(|e| AppError::new("window", e.to_string()))?;
        window
            .set_size(tauri::LogicalSize::new(348.0, 126.0))
            .map_err(|e| AppError::new("window", e.to_string()))?;
        window
            .set_always_on_top(true)
            .map_err(|e| AppError::new("window", e.to_string()))?;
    } else {
        window
            .set_always_on_top(false)
            .map_err(|e| AppError::new("window", e.to_string()))?;
        window
            .set_min_size(Some(tauri::LogicalSize::new(360.0, 540.0)))
            .map_err(|e| AppError::new("window", e.to_string()))?;
        window
            .set_size(tauri::LogicalSize::new(1120.0, 760.0))
            .map_err(|e| AppError::new("window", e.to_string()))?;
    }
    Ok(())
}

#[tauri::command]
pub fn timer_snapshot(
    state: State<'_, DatabaseState>,
) -> Result<crate::timer::TimerSnapshot, AppError> {
    repository(&state)?.timer_snapshot()
}

#[tauri::command]
pub fn timer_command(
    app: tauri::AppHandle,
    state: State<'_, DatabaseState>,
    operation_id: String,
    revision: i64,
    action: crate::timer::TimerAction,
) -> Result<crate::timer::TimerSnapshot, AppError> {
    let exit = matches!(action, crate::timer::TimerAction::Exit { .. });
    let snapshot = repository(&state)?.timer_command(&operation_id, revision, action)?;
    if exit {
        app.exit(0);
    } else {
        crate::desktop::background_tick(&app);
    }
    Ok(snapshot)
}

fn repository(state: &DatabaseState) -> Result<MutexGuard<'_, TaskRepository>, AppError> {
    state
        .0
        .lock()
        .map_err(|_| AppError::new("database_unavailable", "数据库状态异常，请重启应用"))
}

#[tauri::command]
pub fn list_tasks(state: State<'_, DatabaseState>) -> Result<Vec<Task>, AppError> {
    repository(&state)?.list()
}

#[tauri::command]
pub fn create_task(state: State<'_, DatabaseState>, input: TaskInput) -> Result<Task, AppError> {
    repository(&state)?.create(input)
}

#[tauri::command]
pub fn update_task(
    state: State<'_, DatabaseState>,
    id: String,
    revision: i64,
    input: TaskInput,
) -> Result<Task, AppError> {
    repository(&state)?.update(&id, revision, input)
}

#[tauri::command]
pub fn set_task_completed(
    state: State<'_, DatabaseState>,
    id: String,
    revision: i64,
    completed: bool,
) -> Result<Task, AppError> {
    repository(&state)?.set_completed(&id, revision, completed)
}

#[tauri::command]
pub fn delete_task(
    state: State<'_, DatabaseState>,
    id: String,
    revision: i64,
) -> Result<(), AppError> {
    repository(&state)?.delete(&id, revision)
}

#[tauri::command]
pub fn list_backlog_items(
    state: State<'_, DatabaseState>,
    include_closed: Option<bool>,
) -> Result<Vec<crate::backlog::BacklogItem>, AppError> {
    repository(&state)?.list_backlog(include_closed.unwrap_or(false))
}

#[tauri::command]
pub fn create_backlog_item(
    state: State<'_, DatabaseState>,
    input: crate::backlog::BacklogInput,
) -> Result<crate::backlog::BacklogItem, AppError> {
    repository(&state)?.create_backlog_item(input)
}

#[tauri::command]
pub fn update_backlog_item(
    state: State<'_, DatabaseState>,
    item_id: String,
    revision: i64,
    input: crate::backlog::BacklogInput,
) -> Result<crate::backlog::BacklogItem, AppError> {
    repository(&state)?.update_backlog_item(&item_id, revision, input)
}

#[tauri::command]
pub fn set_backlog_status(
    state: State<'_, DatabaseState>,
    item_id: String,
    revision: i64,
    status: String,
) -> Result<crate::backlog::BacklogItem, AppError> {
    repository(&state)?.set_backlog_status(&item_id, revision, &status)
}

#[tauri::command]
pub fn delete_backlog_item(
    state: State<'_, DatabaseState>,
    item_id: String,
    revision: i64,
) -> Result<(), AppError> {
    repository(&state)?.delete_backlog_item(&item_id, revision)
}

#[derive(serde::Serialize)]
pub struct PromoteBacklogResult {
    pub item: crate::backlog::BacklogItem,
    pub task: Task,
}

#[tauri::command]
pub fn promote_backlog_item(
    state: State<'_, DatabaseState>,
    item_id: String,
    revision: i64,
    target_ms: i64,
    time_zone: String,
) -> Result<PromoteBacklogResult, AppError> {
    let (item, task) =
        repository(&state)?.promote_backlog_item(&item_id, revision, target_ms, &time_zone)?;
    Ok(PromoteBacklogResult { item, task })
}

#[tauri::command]
pub fn backlog_sync_settings(
    state: State<'_, DatabaseState>,
) -> Result<crate::backlog::BacklogSyncSettings, AppError> {
    repository(&state)?.backlog_sync_settings()
}

#[tauri::command]
pub fn save_backlog_sync_dir(
    state: State<'_, DatabaseState>,
    sync_dir: String,
) -> Result<crate::backlog::BacklogSyncSettings, AppError> {
    repository(&state)?.save_backlog_sync_dir(&sync_dir)
}

#[tauri::command]
pub fn detect_cloud_sync_dirs() -> Vec<crate::backlog::DetectedCloudFolder> {
    crate::backlog::detect_cloud_sync_dirs()
}

#[tauri::command]
pub fn sync_backlog_folder(
    state: State<'_, DatabaseState>,
    sync_dir: Option<String>,
) -> Result<crate::backlog::BacklogSyncReport, AppError> {
    let mut repo = repository(&state)?;
    crate::backlog::sync_backlog_folder(&mut *repo, sync_dir.as_deref())
}

#[tauri::command]
pub async fn sync_backlog_google(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<crate::backlog::BacklogSyncReport, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        let creds = crate::auth::default_credential_store();
        let http = crate::auth::default_http_transport();
        let oauth_endpoints = crate::auth::OAuthEndpoints::default();
        let api_endpoints = crate::google_sync::CalendarApiEndpoints::default();
        let state = app.state::<DatabaseState>();
        let mut repo = repository(&state)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        crate::backlog::sync_backlog_google(
            &mut repo,
            creds.as_ref(),
            http.as_ref(),
            &oauth_endpoints,
            &api_endpoints,
            &account_id,
            now_ms,
        )
    })
    .await
    .map_err(|e| AppError::new("sync_runtime", format!("Google 待计划池同步中断：{e}")))?
}

#[tauri::command]
pub async fn check_for_updates() -> Result<crate::updater::UpdateCheckResult, AppError> {
    tauri::async_runtime::spawn_blocking(crate::updater::check_for_updates)
        .await
        .map_err(|e| AppError::new("update_runtime", format!("检查更新任务中断：{e}")))?
}

#[tauri::command]
pub fn open_release_page(url: String) -> Result<(), AppError> {
    crate::updater::validate_github_release_url(&url)?;
    crate::auth::open_system_browser(&url)
}

#[tauri::command]
pub async fn download_and_launch_update(
    download_url: String,
    asset_name: String,
) -> Result<crate::updater::UpdateDownloadResult, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::updater::download_and_launch_update(&download_url, &asset_name)
    })
    .await
    .map_err(|e| AppError::new("update_runtime", format!("下载更新任务中断：{e}")))?
}
