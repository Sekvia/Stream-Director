// Hide the console window on Windows in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use director_core::capture::window::{self, WindowInfo};
use director_core::config::Settings;
use director_core::events::{LogLevel, Status};
use director_core::mic::MicInfo;
use director_core::secrets::{self, SecretKey};
use director_core::Director;
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};

struct AppState {
    director: Director,
}

type CmdResult<T> = Result<T, String>;

/// Error text for the control panel, including the underlying cause ("… : caused by").
fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

#[tauri::command]
fn get_settings(state: State<AppState>) -> Settings {
    state.director.settings()
}

#[tauri::command]
fn save_settings(state: State<AppState>, settings: Settings) -> CmdResult<()> {
    state.director.save_settings(settings).map_err(err)
}

#[tauri::command]
fn secret_status() -> HashMap<String, bool> {
    secrets::status()
        .into_iter()
        .map(|(k, set)| {
            (
                serde_json::to_value(k)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_string))
                    .unwrap_or_default(),
                set,
            )
        })
        .collect()
}

#[tauri::command]
fn set_secret(key: SecretKey, value: String) -> CmdResult<()> {
    secrets::set(key, &value).map_err(err)
}

#[tauri::command]
async fn start(state: State<'_, AppState>, app: AppHandle) -> CmdResult<()> {
    state.director.start().map_err(err)?;
    update_tray(&app, true);
    Ok(())
}

#[tauri::command]
async fn stop(state: State<'_, AppState>, app: AppHandle) -> CmdResult<()> {
    state.director.stop();
    update_tray(&app, false);
    Ok(())
}

#[tauri::command]
fn say(state: State<AppState>, text: String) {
    state.director.say(text);
}

#[tauri::command]
fn set_quiet(state: State<AppState>, quiet: bool) {
    state.director.set_quiet(quiet);
}

#[tauri::command]
fn status(state: State<AppState>) -> Status {
    state.director.status()
}

#[tauri::command]
fn overlay_url(state: State<AppState>, look: String) -> String {
    state.director.overlay_url(&look)
}

#[tauri::command]
async fn test_claude(state: State<'_, AppState>) -> CmdResult<String> {
    let (reply, ms) = state.director.test_claude().await.map_err(err)?;
    Ok(format!(
        "Claude answered in {:.1}s: \"{}\"",
        ms as f64 / 1000.0,
        reply.trim()
    ))
}

#[tauri::command]
async fn test_obs(state: State<'_, AppState>) -> CmdResult<String> {
    state.director.test_obs().await.map_err(err)
}

#[derive(Serialize)]
struct AnamCheck {
    persona: String,
    avatar: String,
    voice: String,
}

#[tauri::command]
async fn test_anam(state: State<'_, AppState>) -> CmdResult<AnamCheck> {
    let s = state.director.settings();
    let p = state.director.anam_persona().await.map_err(err)?;
    Ok(AnamCheck {
        persona: p["name"].as_str().unwrap_or("?").into(),
        avatar: p["avatar"]["displayName"].as_str().unwrap_or("?").into(),
        voice: if s.anam_voice_id.trim().is_empty() {
            p["voice"]["displayName"].as_str().unwrap_or("?").into()
        } else {
            format!("custom voice {}", s.anam_voice_id.trim())
        },
    })
}

#[tauri::command]
async fn list_mics(state: State<'_, AppState>) -> CmdResult<Vec<MicInfo>> {
    let d = state.director.clone();
    tokio::task::spawn_blocking(move || d.list_mics())
        .await
        .map_err(err)?
        .map_err(err)
}

#[derive(Serialize)]
struct MicTest {
    device: String,
    peak: f32,
}

#[tauri::command]
async fn test_mic(state: State<'_, AppState>, device: String) -> CmdResult<MicTest> {
    let (device, peak) = state.director.test_mic(device).await.map_err(err)?;
    Ok(MicTest { device, peak })
}

#[tauri::command]
async fn list_windows() -> CmdResult<Vec<WindowInfo>> {
    tokio::task::spawn_blocking(window::list_windows)
        .await
        .map_err(err)?
        .map_err(err)
}

#[tauri::command]
fn log_path(app: AppHandle) -> String {
    app.path()
        .app_log_dir()
        .map(|p| p.display().to_string())
        .unwrap_or_default()
}

// ------------------------------------------------------------------------------------------------
// Updates: signed releases from GitHub (see .github/workflows/release.yml)

#[derive(Serialize, Clone)]
struct UpdateInfo {
    version: String,
    current: String,
    notes: String,
}

async fn find_update(app: &AppHandle) -> anyhow::Result<Option<UpdateInfo>> {
    use tauri_plugin_updater::UpdaterExt;
    Ok(app.updater()?.check().await?.map(|u| UpdateInfo {
        version: u.version.clone(),
        current: u.current_version.clone(),
        notes: u.body.clone().unwrap_or_default(),
    }))
}

#[tauri::command]
async fn check_update(app: AppHandle) -> CmdResult<Option<UpdateInfo>> {
    find_update(&app).await.map_err(err)
}

#[derive(Serialize, Clone)]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
    done: bool,
}

#[tauri::command]
async fn install_update(app: AppHandle, state: State<'_, AppState>) -> CmdResult<()> {
    use tauri_plugin_updater::UpdaterExt;
    if state.director.is_running() {
        return Err("Stop the director before updating, so your stream isn't interrupted.".into());
    }
    let director = state.director.clone();
    let updater = app
        .updater_builder()
        // On Windows the app closes itself to run the installer, which then restarts it.
        .on_before_exit(move || director.stop())
        .build()
        .map_err(err)?;
    let update = updater
        .check()
        .await
        .map_err(err)?
        .ok_or("You already have the latest version.")?;
    tracing::info!("Installing update {}", update.version);
    let mut downloaded = 0u64;
    let progress = app.clone();
    let finished = app.clone();
    update
        .download_and_install(
            move |chunk, total| {
                downloaded += chunk as u64;
                let _ = progress.emit(
                    "update-progress",
                    UpdateProgress {
                        downloaded,
                        total,
                        done: false,
                    },
                );
            },
            move || {
                let _ = finished.emit(
                    "update-progress",
                    UpdateProgress {
                        downloaded: 0,
                        total: None,
                        done: true,
                    },
                );
            },
        )
        .await
        .map_err(err)?;
    // Reached on other platforms; on Windows the installer has already taken over.
    app.restart();
}

/// Checks for updates shortly after start and then every 6 hours, and tells the control panel.
fn spawn_update_checks(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(15)).await;
        loop {
            match find_update(&app).await {
                Ok(Some(info)) => {
                    tracing::info!("Update available: {}", info.version);
                    let _ = app.emit("update-available", info);
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("Update check failed: {e:#}"),
            }
            tokio::time::sleep(std::time::Duration::from_secs(6 * 3600)).await;
        }
    });
}

// ------------------------------------------------------------------------------------------------

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

struct TrayItems {
    toggle: MenuItem<tauri::Wry>,
}

fn update_tray(app: &AppHandle, running: bool) {
    if let Some(items) = app.try_state::<Mutex<TrayItems>>() {
        let _ = items.lock().unwrap().toggle.set_text(if running {
            "Stop director"
        } else {
            "Start director"
        });
    }
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(if running {
            "Stream Director: running"
        } else {
            "Stream Director"
        }));
    }
}

fn setup_logging(app: &AppHandle) {
    let Ok(dir) = app.path().app_log_dir() else {
        return;
    };
    let _ = std::fs::create_dir_all(&dir);
    let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("stream-director.log"))
    else {
        return;
    };
    let _ = tracing_subscriber::fmt()
        .with_writer(Mutex::new(file))
        .with_ansi(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new("info"))
        .try_init();
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main(app)
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            setup_logging(&handle);

            let settings_path = app.path().app_config_dir()?.join("settings.json");
            let director = Director::new(settings_path);

            // Local server for the OBS overlay.
            tauri::async_runtime::spawn(director_core::server::serve(director.clone()));

            // Forward engine events to the control panel.
            let mut rx = director.subscribe();
            let emit_handle = handle.clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            let _ = emit_handle.emit("director", ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            });

            // Tray icon: the app keeps running there when the window is closed.
            let show = MenuItem::with_id(app, "show", "Open Stream Director", true, None::<&str>)?;
            let toggle = MenuItem::with_id(app, "toggle", "Start director", true, None::<&str>)?;
            let quiet =
                MenuItem::with_id(app, "quiet", "Be quiet / interrupt", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
            let sep = PredefinedMenuItem::separator(app)?;
            let menu = Menu::with_items(app, &[&show, &toggle, &quiet, &sep, &quit])?;
            app.manage(Mutex::new(TrayItems {
                toggle: toggle.clone(),
            }));

            let tray_icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;
            TrayIconBuilder::with_id("main")
                .icon(tray_icon)
                .tooltip("Stream Director")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| {
                    let state = app.state::<AppState>();
                    match event.id.as_ref() {
                        "show" => show_main(app),
                        "toggle" => {
                            if state.director.is_running() {
                                state.director.stop();
                                update_tray(app, false);
                            } else {
                                let d = state.director.clone();
                                let app = app.clone();
                                tauri::async_runtime::spawn(async move {
                                    match d.start() {
                                        Ok(()) => update_tray(&app, true),
                                        Err(e) => d.log(LogLevel::Error, e.to_string()),
                                    }
                                });
                            }
                        }
                        "quiet" => state.director.set_quiet(true),
                        "quit" => {
                            state.director.stop();
                            app.exit(0);
                        }
                        _ => {}
                    }
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;

            app.manage(AppState { director });
            spawn_update_checks(handle.clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            // Closing the window hides it to the tray instead of quitting.
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            secret_status,
            set_secret,
            start,
            stop,
            say,
            set_quiet,
            status,
            overlay_url,
            test_claude,
            test_obs,
            test_anam,
            list_windows,
            list_mics,
            test_mic,
            log_path,
            check_update,
            install_update,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Stream Director");
}
