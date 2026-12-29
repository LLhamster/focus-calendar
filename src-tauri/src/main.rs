#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use focus_calendar::{
    analysis, auth, backlog, cross_device, database, export, google_sync, reports, tasks, timer,
    updater,
};

mod commands;
mod desktop;
mod lifecycle;

use tauri::Manager;

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            desktop::show_window(app)
        }))
        .plugin(tauri_plugin_notification::init())
        .setup(|app| {
            let directory = app.path().app_data_dir()?;
            #[cfg(debug_assertions)]
            let directory = std::env::var_os("FOCUS_CALENDAR_TEST_DATA_DIR")
                .map(std::path::PathBuf::from)
                .unwrap_or(directory);
            if !directory.is_absolute() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "Data directory must be absolute",
                )
                .into());
            }
            std::fs::create_dir_all(&directory)?;
            let repository =
                database::repositories::TaskRepository::open(&directory.join("focus.sqlite3"))?;
            app.manage(commands::DatabaseState(std::sync::Mutex::new(repository)));
            lifecycle::install(app)?;
            desktop::install(app)?;
            let handle = app.handle().clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(1));
                desktop::background_tick(&handle);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<commands::DatabaseState>();
                let hide = match state.0.lock() {
                    Ok(repository) => repository
                        .desktop_settings()
                        .map(|settings| settings.close_to_tray),
                    Err(_) => Err(tasks::AppError::new(
                        "database_unavailable",
                        "数据库状态异常",
                    )),
                };
                match hide {
                    Ok(true) => {
                        api.prevent_close();
                        if let Err(error) = window.hide() {
                            eprintln!("Hide window failed: {error}");
                        }
                        return;
                    }
                    Err(error) => {
                        eprintln!("{error}");
                        api.prevent_close();
                        return;
                    }
                    Ok(false) => {}
                }
                match state.0.lock() {
                    Ok(mut repository) => match repository.request_exit() {
                        Ok(true) => api.prevent_close(),
                        Ok(false) => {}
                        Err(error) => {
                            repository.lifecycle_error(&error);
                            api.prevent_close();
                        }
                    },
                    Err(_) => api.prevent_close(),
                };
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_tasks,
            commands::create_task,
            commands::update_task,
            commands::set_task_completed,
            commands::delete_task,
            commands::timer_snapshot,
            commands::timer_command,
            commands::desktop_settings,
            commands::save_desktop_settings,
            commands::day_report,
            commands::session_events,
            commands::task_timeline,
            commands::list_notes,
            commands::save_note,
            commands::delete_note,
            commands::default_export_dir,
            commands::export_report,
            commands::oauth_client_config,
            commands::save_oauth_client_config,
            commands::list_google_accounts,
            commands::connect_google_account,
            commands::sign_out_google_account,
            commands::verify_google_account,
            commands::list_google_calendars,
            commands::refresh_google_calendars,
            commands::set_google_calendar_selected,
            commands::sync_google_account,
            commands::google_sync_status,
            commands::create_google_task,
            commands::update_google_task,
            commands::delete_google_task,
            commands::list_sync_conflicts,
            commands::resolve_sync_conflict,
            commands::discover_records_calendars,
            commands::create_records_calendar,
            commands::bind_records_calendar,
            commands::sync_focus_records,
            commands::cross_device_summary,
            commands::acquire_active_lease,
            commands::renew_active_lease,
            commands::backup_database,
            commands::verify_backup_file,
            commands::restore_database,
            commands::diagnostics_health,
            commands::model_adapter_config,
            commands::save_model_adapter_config,
            commands::save_model_api_key,
            commands::has_model_api_key,
            commands::preview_analysis,
            commands::run_analysis,
            commands::list_analysis_runs,
            commands::notification_error,
            commands::request_quit,
            commands::set_mini_mode,
            commands::desktop_diagnostics,
            commands::list_backlog_items,
            commands::create_backlog_item,
            commands::update_backlog_item,
            commands::set_backlog_status,
            commands::delete_backlog_item,
            commands::promote_backlog_item,
            commands::backlog_sync_settings,
            commands::save_backlog_sync_dir,
            commands::detect_cloud_sync_dirs,
            commands::sync_backlog_folder,
            commands::sync_backlog_google,
            commands::check_for_updates,
            commands::open_release_page,
            commands::download_and_launch_update
        ])
        .run(tauri::generate_context!())
        .expect("Failed to run Focus Calendar desktop application");
}
