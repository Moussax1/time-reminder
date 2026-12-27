#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::env;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use time_reminder::config::{load_config, save_config, Config};
use time_reminder::detector::{
    detect_game_fullscreen_filtered, format_session, SessionTracker, IDLE_ACTIVE_THRESHOLD,
};
use time_reminder::enable_dpi_awareness;
use time_reminder::overlay::OverlayWindow;
use time_reminder::renderer::format_clock;
use time_reminder::settings_gui::{show_settings_dialog, SettingsAction};
use time_reminder::tray::{
    log_debug, TrayIcon, CMD_EXIT, CMD_INTERVAL_15, CMD_INTERVAL_30, CMD_INTERVAL_45,
    CMD_INTERVAL_60, CMD_RESET_SESSION, CMD_SETTINGS, CMD_TEST_NOTIF, NIN_SELECT, WM_TRAYICON,
};
use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WPARAM,
};
use windows::Win32::System::StationsAndDesktops::{
    CloseDesktop, CloseWindowStation, OpenDesktopW, OpenWindowStationW, SetProcessWindowStation,
    SetThreadDesktop, DESKTOP_CONTROL_FLAGS,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, KillTimer, PostMessageW, PostQuitMessage, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, TranslateMessage,
    GWLP_USERDATA, HCURSOR, HICON, WM_APP, WM_CONTEXTMENU, WM_DESTROY, WM_HOTKEY, WM_NCDESTROY,
    WM_TIMER, WNDCLASSW, WS_EX_TOOLWINDOW, WS_POPUP,
};

const WM_APP_TRAY_GUI: u32 = WM_APP + 200;
const WM_APP_TRAY_MENU: u32 = WM_APP + 201;
const WM_APP_RE_ADD_TRAY: u32 = WM_APP + 202;

static WM_TASKBAR_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn get_config_path() -> PathBuf {
    if let Ok(exe_path) = env::current_exe() {
        if let Some(dir) = exe_path.parent() {
            return dir.join("config.json");
        }
    }
    PathBuf::from("config.json")
}

struct DaemonState {
    config: Config,
    config_path: PathBuf,
    tracker: SessionTracker,
    overlay: OverlayWindow,
    tray: Option<TrayIcon>,
    settings_open: bool,
    needs_tray_re_add: bool,
    last_tick: Instant,
}

struct UserDataGuard(HWND);

impl Drop for UserDataGuard {
    fn drop(&mut self) {
        // SAFETY: Clears the GWLP_USERDATA pointer before the stack-allocated RefCell<DaemonState> drops.
        unsafe {
            if !self.0.is_invalid() {
                let _ = SetWindowLongPtrW(self.0, GWLP_USERDATA, 0);
            }
        }
    }
}

unsafe extern "system" fn main_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<DaemonState>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }
    let state_ref = &*ptr;

    match msg {
        WM_NCDESTROY => {
            let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_DESTROY => {
            log_debug("main_wndproc: WM_DESTROY");
            PostQuitMessage(0);
            LRESULT(0)
        }
        WM_TRAYICON => {
            let event = (lparam.0 & 0xFFFF) as u32;
            let id = ((lparam.0 >> 16) & 0xFFFF) as u32;
            log_debug(&format!(
                "main_wndproc: WM_TRAYICON event=0x{:04X} ({}), id={}",
                event, event, id
            ));

            // Differentiate Right-Click (Context Menu) vs Left-Click (Retro Settings GUI)
            // Under NOTIFYICON_VERSION_4, right-click sends WM_CONTEXTMENU and left-click sends NIN_SELECT.
            if event == WM_CONTEXTMENU {
                log_debug("main_wndproc: Right-click received -> posting WM_APP_TRAY_MENU");
                let _ = SetForegroundWindow(hwnd);
                let _ = PostMessageW(hwnd, WM_APP_TRAY_MENU, wparam, lparam);
            } else if event == NIN_SELECT {
                log_debug("main_wndproc: Left-click received -> posting WM_APP_TRAY_GUI");
                let _ = SetForegroundWindow(hwnd);
                let _ = PostMessageW(
                    hwnd,
                    WM_APP_TRAY_GUI,
                    windows::Win32::Foundation::WPARAM(0),
                    lparam,
                );
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == 100 => {
            if let Ok(mut state) = state_ref.try_borrow_mut() {
                let (playing, game_pid) = detect_game_fullscreen_filtered(
                    &state.config.ignored_processes,
                    &state.config.custom_games,
                );
                // Sample user input idle duration once per tick
                let idle_duration = time_reminder::detector::get_idle_duration();
                let is_active = idle_duration < IDLE_ACTIVE_THRESHOLD;

                let now = Instant::now();
                let delta = now
                    .saturating_duration_since(state.last_tick)
                    .min(Duration::from_secs(5));
                state.last_tick = now;

                if playing && is_active {
                    // Actively playing: accumulate clamped wall-clock delta
                    state.tracker.tick_with_pid(true, game_pid, delta);
                } else if playing && !is_active {
                    // In-game but idle (e.g. cutscene, pause screen, short break):
                    // If AFK for more than 30 minutes, reset session so leaving game overnight doesn't linger
                    if idle_duration >= Duration::from_secs(1800) {
                        state.tracker.reset();
                    } else {
                        state.tracker.tick_with_pid(true, game_pid, Duration::ZERO);
                    }
                } else {
                    // Not in a game (e.g. desktop, watching movie, or game closed): advance inactivity towards session reset
                    state.tracker.tick_with_pid(false, None, delta);
                }

                // Suppress reminder popups while Settings is open so they do not collide with the preview HUD.
                if !state.settings_open {
                    let interval_secs = (state.config.interval_minutes as u64) * 60;
                    if playing && is_active && state.tracker.check_reminder(interval_secs) {
                        let DaemonState {
                            ref mut overlay,
                            ref tracker,
                            ref config,
                            ..
                        } = *state;
                        trigger_time_reminder(overlay, tracker, config);
                    }
                    state.overlay.update();
                }
            }
            LRESULT(0)
        }
        WM_HOTKEY => {
            if let Ok(mut state) = state_ref.try_borrow_mut() {
                if !state.settings_open {
                    log_debug("WM_HOTKEY received -> triggering reminder OSD");
                    let DaemonState {
                        ref mut overlay,
                        ref tracker,
                        ref config,
                        ..
                    } = *state;
                    trigger_time_reminder(overlay, tracker, config);
                    overlay.update();
                }
            }
            LRESULT(0)
        }
        WM_APP_TRAY_MENU => {
            let taken = match state_ref.try_borrow_mut() {
                Ok(mut state) => {
                    let tray = state.tray.take();
                    tray.map(|t| (t, state.config.interval_minutes, state.config.hotkey.clone()))
                }
                Err(_) => return LRESULT(0),
            };
            let Some((tray, active_interval, active_hotkey)) = taken else {
                return LRESULT(0);
            };

            log_debug("Displaying tray context menu...");
            let cmd = tray.show_menu_with_hotkey(hwnd, active_interval, &active_hotkey);

            let (should_destroy, leftover_tray) = match state_ref.try_borrow_mut() {
                Ok(mut state) => {
                    let leftover = if state.tray.is_none() {
                        state.tray = Some(tray);
                        None
                    } else {
                        Some(tray)
                    };
                    if state.needs_tray_re_add {
                        state.needs_tray_re_add = false;
                        if let Some(ref mut t) = state.tray {
                            let _ = t.re_add();
                        }
                    }

                    let destroy = match cmd {
                        CMD_INTERVAL_15 => {
                            state.config.interval_minutes = 15;
                            if let Err(e) = save_config(&state.config_path, &state.config) {
                                eprintln!(
                                    "[WARN] Failed to save config to {:?}: {}",
                                    state.config_path, e
                                );
                            }
                            log_debug("Interval changed to 15m via tray menu.");
                            false
                        }
                        CMD_INTERVAL_30 => {
                            state.config.interval_minutes = 30;
                            if let Err(e) = save_config(&state.config_path, &state.config) {
                                eprintln!(
                                    "[WARN] Failed to save config to {:?}: {}",
                                    state.config_path, e
                                );
                            }
                            log_debug("Interval changed to 30m via tray menu.");
                            false
                        }
                        CMD_INTERVAL_45 => {
                            state.config.interval_minutes = 45;
                            if let Err(e) = save_config(&state.config_path, &state.config) {
                                eprintln!(
                                    "[WARN] Failed to save config to {:?}: {}",
                                    state.config_path, e
                                );
                            }
                            log_debug("Interval changed to 45m via tray menu.");
                            false
                        }
                        CMD_INTERVAL_60 => {
                            state.config.interval_minutes = 60;
                            if let Err(e) = save_config(&state.config_path, &state.config) {
                                eprintln!(
                                    "[WARN] Failed to save config to {:?}: {}",
                                    state.config_path, e
                                );
                            }
                            log_debug("Interval changed to 60m via tray menu.");
                            false
                        }
                        CMD_SETTINGS => {
                            let _ = PostMessageW(hwnd, WM_APP_TRAY_GUI, WPARAM(0), LPARAM(0));
                            false
                        }
                        CMD_TEST_NOTIF => {
                            log_debug("Test notification triggered via tray menu.");
                            if !state.settings_open {
                                let DaemonState {
                                    ref mut overlay,
                                    ref tracker,
                                    ref config,
                                    ..
                                } = *state;
                                trigger_time_reminder(overlay, tracker, config);
                                overlay.update();
                            }
                            false
                        }
                        CMD_RESET_SESSION => {
                            log_debug("Session timer reset via tray menu.");
                            state.tracker.reset();
                            if !state.settings_open {
                                let DaemonState {
                                    ref mut overlay,
                                    ref tracker,
                                    ref config,
                                    ..
                                } = *state;
                                trigger_time_reminder(overlay, tracker, config);
                                overlay.update();
                            }
                            false
                        }
                        CMD_EXIT => {
                            log_debug("Exit requested via tray menu.");
                            true
                        }
                        _ => false,
                    };
                    (destroy, leftover)
                }
                Err(_) => (false, Some(tray)),
            };
            drop(leftover_tray);

            if should_destroy {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_TRAY_GUI => {
            let (cfg_snapshot, elapsed) = {
                let Ok(mut state) = state_ref.try_borrow_mut() else {
                    return LRESULT(0);
                };
                // If activated from an external second instance (wParam == 1), ensure tray icon is restored
                if wparam.0 == 1 {
                    if let Some(ref mut tray) = state.tray {
                        let _ = tray.re_add();
                    } else {
                        state.needs_tray_re_add = true;
                    }
                }
                if state.settings_open {
                    return LRESULT(0);
                }
                state.settings_open = true;
                state.overlay.hide();
                (state.config.clone(), state.tracker.elapsed_playtime())
            };

            // Left-click -> Retro Settings GUI
            log_debug("Opening 8-Bit Retro Settings GUI...");
            let action = show_settings_dialog(&cfg_snapshot, Some(elapsed));

            let should_destroy = {
                let Ok(mut state) = state_ref.try_borrow_mut() else {
                    return LRESULT(0);
                };
                state.settings_open = false;
                match action {
                    SettingsAction::Save(new_cfg) => {
                        let old_hotkey = state.config.hotkey.clone();
                        state.config = new_cfg;
                        let DaemonState {
                            ref config,
                            ref config_path,
                            ref mut overlay,
                            ..
                        } = *state;
                        apply_config(config_path, config, Some(overlay));

                        // If hotkey changed, update registration
                        if state.config.hotkey != old_hotkey {
                            let _ = UnregisterHotKey(hwnd, 1);
                            let (mod_flags, vk) =
                                time_reminder::config::parse_hotkey(&state.config.hotkey);
                            let _ = RegisterHotKey(
                                hwnd,
                                1,
                                windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(
                                    mod_flags,
                                ),
                                vk,
                            );
                        }

                        log_debug("Settings saved. OSD preview closed.");
                        false
                    }
                    SettingsAction::ResetSession(new_cfg) => {
                        state.config = new_cfg;
                        let DaemonState {
                            ref config,
                            ref config_path,
                            ref mut tracker,
                            ref mut overlay,
                            ..
                        } = *state;
                        apply_config(config_path, config, Some(overlay));
                        log_debug("Session timer reset via Settings GUI.");
                        tracker.reset();
                        trigger_time_reminder(overlay, tracker, config);
                        overlay.update();
                        false
                    }
                    SettingsAction::ExitApp => {
                        log_debug("ExitApp chosen in Retro Settings GUI. Exiting daemon.");
                        true
                    }
                    SettingsAction::Cancel => {
                        log_debug("Retro Settings GUI cancelled/closed.");
                        false
                    }
                }
            };

            if should_destroy {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_APP_RE_ADD_TRAY => {
            log_debug("Re-adding tray icon after Explorer restart (TaskbarCreated)...");
            if let Ok(mut state) = state_ref.try_borrow_mut() {
                if let Some(ref mut tray) = state.tray {
                    let _ = tray.re_add();
                } else {
                    state.needs_tray_re_add = true;
                }
            }
            LRESULT(0)
        }
        _ => {
            let taskbar_msg = WM_TASKBAR_CREATED.load(std::sync::atomic::Ordering::Relaxed);
            if taskbar_msg != 0 && msg == taskbar_msg {
                log_debug("main_wndproc: TaskbarCreated broadcast received from Explorer -> posting WM_APP_RE_ADD_TRAY");
                let _ = PostMessageW(hwnd, WM_APP_RE_ADD_TRAY, wparam, lparam);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
    }
}

fn trigger_time_reminder(overlay: &mut OverlayWindow, tracker: &SessionTracker, config: &Config) {
    // Windows local time via SystemTime conversion
    // SAFETY: GetLocalTime safely queries current local time into a SYSTEMTIME structure.
    let local = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };

    let (time_str, ampm_str) = format_clock(
        local.wHour as u32,
        local.wMinute as u32,
        &config.time_format,
    );
    let session_str = format_session(tracker.elapsed_playtime());

    overlay.trigger(&time_str, &ampm_str, &session_str);
}

fn apply_config(
    config_path: &std::path::Path,
    config: &Config,
    overlay: Option<&mut OverlayWindow>,
) {
    if let Err(e) = save_config(config_path, config) {
        eprintln!("[WARN] Failed to save config to {:?}: {}", config_path, e);
    }
    if let Err(e) = time_reminder::config::set_run_on_startup(config.run_on_startup) {
        eprintln!("[WARN] Failed to update startup registry setting: {}", e);
    }
    if let Some(ov) = overlay {
        ov.set_position(&config.position);
    }
}

struct MutexGuardHandle(HANDLE);

impl Drop for MutexGuardHandle {
    fn drop(&mut self) {
        // SAFETY: Closes the mutex handle owned by this guard when the daemon exits.
        unsafe {
            if !self.0.is_invalid() {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn main() {
    // Ensure the daemon thread is attached to the interactive desktop (WinSta0\Default)
    // using minimal access rights (no WRITE_DAC / WRITE_OWNER) and close any unused handles.
    const WINSTA_ATTACH_RIGHTS: u32 = 0x0001 // WINSTA_ENUMDESKTOPS
        | 0x0002 // WINSTA_READATTRIBUTES
        | 0x0010 // WINSTA_WRITEATTRIBUTES (required by RegisterHotKey)
        | 0x0020 // WINSTA_ACCESSGLOBALATOMS
        | 0x0200; // WINSTA_READSCREEN
    const DESKTOP_ATTACH_RIGHTS: u32 = 0x0001 // DESKTOP_READOBJECTS
        | 0x0002 // DESKTOP_CREATEWINDOW
        | 0x0004 // DESKTOP_CREATEMENU
        | 0x0008 // DESKTOP_HOOKCONTROL
        | 0x0040 // DESKTOP_ENUMERATE
        | 0x0080; // DESKTOP_WRITEOBJECTS

    unsafe {
        if let Ok(winsta) = OpenWindowStationW(w!("WinSta0"), false, WINSTA_ATTACH_RIGHTS) {
            if SetProcessWindowStation(winsta).is_ok() {
                if let Ok(desktop) = OpenDesktopW(
                    w!("Default"),
                    DESKTOP_CONTROL_FLAGS(0),
                    false,
                    DESKTOP_ATTACH_RIGHTS,
                ) {
                    if SetThreadDesktop(desktop).is_err() {
                        let _ = CloseDesktop(desktop);
                    }
                }
            } else {
                let _ = CloseWindowStation(winsta);
            }
        }
    }
    enable_dpi_awareness();
    time_reminder::tray::enable_dark_mode_menu();
    let args: Vec<String> = env::args().collect();
    let config_path = get_config_path();
    let config = load_config(&config_path);

    // Clean CLI exit flag
    if args.iter().any(|a| a == "--exit" || a == "--quit") {
        unsafe {
            if let Ok(existing_hwnd) = windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                w!("TimeReminderDaemonClass"),
                None,
            ) {
                if !existing_hwnd.is_invalid() {
                    let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                        existing_hwnd,
                        windows::Win32::UI::WindowsAndMessaging::WM_CLOSE,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                    println!("Sent exit signal to running Time Reminder daemon.");
                    return;
                }
            }
        }
        println!("No running Time Reminder daemon found.");
        return;
    }

    // Enforce single instance with a named mutex held for the daemon's lifetime.
    // (Exempt --test-overlay so animation tests can run freely without interrupting the background daemon.)
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const std::ffi::c_void,
            b_initial_owner: windows::Win32::Foundation::BOOL,
            lp_name: windows::core::PCWSTR,
        ) -> HANDLE;
    }

    let _instance_mutex = if !args.iter().any(|a| a == "--test-overlay") {
        // SAFETY: Creates or opens a session-local named mutex; handle is closed by MutexGuardHandle on drop.
        unsafe {
            let handle = CreateMutexW(
                std::ptr::null(),
                windows::Win32::Foundation::BOOL(0),
                w!(r"Local\TimeReminderSingleInstanceMutex"),
            );
            if !handle.is_invalid() {
                let already_exists = GetLastError() == ERROR_ALREADY_EXISTS;
                let guard = MutexGuardHandle(handle);
                if already_exists {
                    if let Ok(existing_hwnd) =
                        windows::Win32::UI::WindowsAndMessaging::FindWindowW(
                            w!("TimeReminderDaemonClass"),
                            None,
                        )
                    {
                        if !existing_hwnd.is_invalid() {
                            println!("Time Reminder daemon is already running. Restoring tray icon on active instance.");
                            let _ = windows::Win32::UI::WindowsAndMessaging::PostMessageW(
                                existing_hwnd,
                                WM_APP_RE_ADD_TRAY,
                                windows::Win32::Foundation::WPARAM(0),
                                windows::Win32::Foundation::LPARAM(0),
                            );
                        }
                    }
                    return;
                }
                Some(guard)
            } else {
                eprintln!(
                    "[WARN] Failed to create single-instance mutex: {:?}",
                    GetLastError()
                );
                None
            }
        }
    } else {
        None
    };

    // Test overlay CLI mode
    if args.iter().any(|a| a == "--test-overlay") {
        println!("Flashing test overlay with slide animation...");
        let mut overlay =
            OverlayWindow::new(&config.position, 4).expect("Failed to create overlay");
        overlay.trigger("10:45", "PM", "01H 30M");
        let start = std::time::Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            overlay.update();
            std::thread::sleep(Duration::from_millis(16));
        }
        println!("Test overlay completed.");
        return;
    }

    // Direct Settings CLI mode
    if args.iter().any(|a| a == "--settings") {
        match show_settings_dialog(&config, None) {
            SettingsAction::Save(new_cfg) => {
                apply_config(&config_path, &new_cfg, None);
                println!("Settings saved.");
            }
            SettingsAction::ResetSession(new_cfg) => {
                apply_config(&config_path, &new_cfg, None);
                println!("Settings saved and session timer reset.");
            }
            SettingsAction::ExitApp => {
                println!("Exit requested.");
            }
            SettingsAction::Cancel => {
                println!("Settings cancelled.");
            }
        }
        return;
    }

    println!("Starting Time Reminder daemon...");

    // SAFETY: Initializes the Win32 message-only daemon window,
    // global hotkey, system tray icon, and tick timer.
    unsafe {
        let hinstance = match windows::Win32::System::LibraryLoader::GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return,
        };

        let class_name = w!("TimeReminderDaemonClass");
        let wc = WNDCLASSW {
            style: windows::Win32::UI::WindowsAndMessaging::WNDCLASS_STYLES(0),
            lpfnWndProc: Some(main_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance.into(),
            hIcon: HICON::default(),
            hCursor: HCURSOR::default(),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH::default(),
            lpszMenuName: windows::core::PCWSTR::null(),
            lpszClassName: class_name,
        };

        let _ = RegisterClassW(&wc);

        let hwnd = match CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            w!("Time Reminder Daemon"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        ) {
            Ok(h) if !h.is_invalid() => h,
            _ => return,
        };

        // Register Global Hotkey using parsed config with logging
        let (mod_flags, vk) = time_reminder::config::parse_hotkey(&config.hotkey);
        let hotkey_res = RegisterHotKey(
            hwnd,
            1,
            windows::Win32::UI::Input::KeyboardAndMouse::HOT_KEY_MODIFIERS(mod_flags),
            vk,
        );
        match hotkey_res {
            Ok(_) => println!("Global hotkey {} registered.", config.hotkey),
            Err(e) => eprintln!(
                "[WARN] Failed to register global hotkey {}: {:?}. Another application may be using this shortcut.",
                config.hotkey, e
            ),
        }

        let wm_taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        WM_TASKBAR_CREATED.store(wm_taskbar_created, std::sync::atomic::Ordering::Relaxed);
        let tray = match TrayIcon::new(hwnd) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("Failed to initialize system tray icon: {:?}", e);
                return;
            }
        };
        let mut overlay = match OverlayWindow::new(&config.position, config.display_duration_secs) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("Failed to create overlay window: {:?}", e);
                return;
            }
        };
        let tracker = SessionTracker::new();
        let overlay_hwnd = overlay.hwnd();

        // 1-second background tick timer
        SetTimer(hwnd, 100, 1000, None);

        // Flash once on startup to show the player it's working!
        trigger_time_reminder(&mut overlay, &tracker, &config);
        overlay.update();
        // Trim working set memory after initialization
        time_reminder::trim_working_set();

        let state_cell = RefCell::new(DaemonState {
            config,
            config_path,
            tracker,
            overlay,
            tray: Some(tray),
            settings_open: false,
            needs_tray_re_add: false,
            last_tick: Instant::now(),
        });
        SetWindowLongPtrW(
            hwnd,
            GWLP_USERDATA,
            (&state_cell as *const RefCell<DaemonState>) as isize,
        );
        let _user_data_guard = UserDataGuard(hwnd);

        let mut msg = windows::Win32::UI::WindowsAndMessaging::MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if msg.hwnd == overlay_hwnd {
                if let Ok(mut state) = state_cell.try_borrow_mut() {
                    if !state.settings_open {
                        state.overlay.update();
                    }
                }
            }
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }

        let _ = KillTimer(hwnd, 100);
        let _ = UnregisterHotKey(hwnd, 1);
        drop(_user_data_guard);
        drop(state_cell);
    }

    println!("Time Reminder daemon stopped cleanly.");
}
