use crate::{commands::DatabaseState, tasks::AppError};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Manager,
};
use tauri_plugin_notification::NotificationExt;

pub fn show_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if let Err(error) = window
            .unminimize()
            .and_then(|_| window.show())
            .and_then(|_| window.set_focus())
        {
            eprintln!("Show window failed: {error}");
        }
    }
}

pub fn request_quit(app: &tauri::AppHandle) -> Result<(), AppError> {
    let state = app.state::<DatabaseState>();
    let pending = {
        let mut repository = state
            .0
            .lock()
            .map_err(|_| AppError::new("database_unavailable", "数据库状态异常"))?;
        match repository.request_exit() {
            Ok(value) => value,
            Err(error) => {
                repository.lifecycle_error(&error);
                return Err(error);
            }
        }
    };
    if pending {
        show_window(app);
    } else {
        app.exit(0);
    }
    Ok(())
}

pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let show = MenuItem::with_id(app, "show", "显示 Focus Calendar", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出应用", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    TrayIconBuilder::with_id("focus-tray")
        .icon(app.default_window_icon().ok_or("Missing app icon")?.clone())
        .tooltip("Focus Calendar · 准备专注")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_window(app),
            "quit" => {
                if let Err(error) = request_quit(app) {
                    eprintln!("{error}");
                    show_window(app);
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

pub fn background_tick(app: &tauri::AppHandle) {
    let state = app.state::<DatabaseState>();
    let result = (|| -> Result<(String, Option<String>), AppError> {
        let mut repository = state
            .0
            .lock()
            .map_err(|_| AppError::new("database_unavailable", "数据库状态异常"))?;
        repository.timer_tick()?;
        let snapshot = repository.timer_snapshot()?;
        let label = match snapshot.state.as_str() {
            "focusing" => "专注中",
            "paused" => "已暂停",
            "resting" => "休息中",
            "recovery_required" => "待恢复确认",
            "finished" => "周期已结束",
            _ => "准备专注",
        };
        let title = repository.claim_completion_notification()?;
        Ok((label.into(), title))
    })();
    match result {
        Ok((label, title)) => {
            if let Some(tray) = app.tray_by_id("focus-tray") {
                if let Err(error) = tray.set_tooltip(Some(format!("Focus Calendar · {label}"))) {
                    eprintln!("Tray tooltip failed: {error}");
                }
            }
            if let Some(title) = title {
                let outcome = app
                    .notification()
                    .builder()
                    .title("专注周期已完成")
                    .body(format!("{title}：本次专注已达标，是否开始休息由你决定。"))
                    .show();
                if let Ok(mut repository) = state.0.lock() {
                    if let Err(error) =
                        repository.record_notification_error(outcome.err().map(|e| e.to_string()))
                    {
                        eprintln!("{error}");
                    }
                }
            }
        }
        Err(error) => eprintln!("Background update failed: {error}"),
    }
}
