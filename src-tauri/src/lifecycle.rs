#[cfg(target_os = "windows")]
mod windows {
    use tauri::Manager;

    type SubclassProc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;
    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: isize, proc: SubclassProc, id: usize, data: usize) -> i32;
        fn RemoveWindowSubclass(hwnd: isize, proc: SubclassProc, id: usize) -> i32;
        fn DefSubclassProc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    unsafe extern "system" fn power_callback(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        id: usize,
        data: usize,
    ) -> isize {
        if msg == 0x0218 && matches!(wparam, 4 | 7 | 18) {
            // The boxed handle lives until WM_NCDESTROY removes this subclass.
            let app = unsafe { &*(data as *const tauri::AppHandle) };
            let state = app.state::<crate::commands::DatabaseState>();
            if let Ok(mut repository) = state.0.lock() {
                let result = if wparam == 4 {
                    repository.suspend_timer()
                } else {
                    repository.resume_system()
                };
                if let Err(error) = result {
                    repository.lifecycle_error(&error);
                }
            };
            return 1;
        }
        if msg == 0x0082 {
            unsafe {
                RemoveWindowSubclass(hwnd, power_callback, id);
                drop(Box::from_raw(data as *mut tauri::AppHandle));
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
        let window = app
            .get_webview_window("main")
            .ok_or("Main window missing")?;
        let hwnd = window.hwnd()?.0 as isize;
        let handle = Box::into_raw(Box::new(app.handle().clone()));
        // Install and remove on the window thread; callback ownership follows the HWND.
        if unsafe { SetWindowSubclass(hwnd, power_callback, 1, handle as usize) } == 0 {
            unsafe {
                drop(Box::from_raw(handle));
            }
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(())
    }
}

pub fn install(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "windows")]
    windows::install(app)?;
    #[cfg(not(target_os = "windows"))]
    let _ = app;
    Ok(())
}
