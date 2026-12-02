//! The macOS app: the dashboard in a system WebKit view, served in-process
//! through the `chronicles://` scheme, with a menu bar item and an optional Dock icon.

use crate::{collector::Collector, sync, usage, web::Site};
use serde_json::json;
use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use tauri::{
    image::Image,
    menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    webview::DownloadEvent,
    window::Color,
    ActivationPolicy, AppHandle, Manager, RunEvent, Theme, TitleBarStyle, WebviewUrl,
    WebviewWindowBuilder, WindowEvent,
};

use tauri_plugin_updater::UpdaterExt;

const WINDOW: &str = "main";
static CHECKING_UPDATE: AtomicBool = AtomicBool::new(false);

// Run native dialogs outside the UI thread. Arguments are passed separately, never as script.
fn dialog(message: &str, confirm: bool) -> bool {
    let script = if confirm {
        "on run argv
button returned of (display dialog (item 1 of argv) with title \"Chronicles\" buttons {\"Later\", \"Update and restart\"} default button 2)
end run"
    } else {
        "on run argv
display dialog (item 1 of argv) with title \"Chronicles\" buttons {\"OK\"} default button 1
end run"
    };
    std::process::Command::new("/usr/bin/osascript")
        .args(["-e", script, message])
        .output()
        .map(|result| {
            result.status.success()
                && (!confirm
                    || String::from_utf8_lossy(&result.stdout).trim() == "Update and restart")
        })
        .unwrap_or(false)
}

fn check_for_updates(app: AppHandle, manual: bool) {
    if CHECKING_UPDATE.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let result = async {
            let updater = app
                .updater_builder()
                .timeout(Duration::from_secs(30))
                .build()?;
            if let Some(update) = updater.check().await? {
                let message = format!(
                    "Chronicles {} is available. Install it and restart now?",
                    update.version
                );
                if dialog(&message, true) {
                    update.download_and_install(|_, _| {}, || {}).await?;
                    app.restart();
                }
            } else if manual {
                dialog("Chronicles is up to date.", false);
            }
            Ok::<(), tauri_plugin_updater::Error>(())
        }
        .await;
        if let Err(error) = result {
            eprintln!("chronicles: update check failed: {error}");
            if manual {
                dialog(&format!("Could not update Chronicles: {error}"), false);
            }
        }
        CHECKING_UPDATE.store(false, Ordering::SeqCst);
    });
}

/// Settings live next to the engine's other local state.
fn settings_path(root: &Path) -> PathBuf {
    root.join(".local/app.json")
}

/// The Dock icon is off unless the user turned it on.
fn shows_in_dock(path: &Path) -> bool {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
        .and_then(|settings| settings["showInDock"].as_bool())
        .unwrap_or(false)
}

fn save_shows_in_dock(path: &Path, dock: bool) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Err(error) = std::fs::write(path, json!({ "showInDock": dock }).to_string()) {
        eprintln!("chronicles: could not save {}: {error}", path.display());
    }
}

fn policy(dock: bool) -> ActivationPolicy {
    if dock {
        ActivationPolicy::Regular
    } else {
        ActivationPolicy::Accessory
    }
}

/// The page background (`--background` in shadcn.css), shown behind the transparent title bar.
fn page_background(theme: Theme) -> Color {
    match theme {
        Theme::Dark => Color(10, 10, 10, 255),
        _ => Color(255, 255, 255, 255),
    }
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(WINDOW) {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

pub fn run(root: PathBuf, config: std::io::Result<()>) -> Result<(), Box<dyn Error>> {
    let zone = usage::timezone()?;
    let collector = Collector::new(&root, false, zone, config);
    let remote = sync::Remote {
        root: root.clone(),
        binary: std::env::current_exe()?,
        offline: false,
        zone,
    };
    let site = Arc::new(Site::new(false, None, Some(collector), Some(remote)));
    let settings = settings_path(&root);
    let dock = shows_in_dock(&settings);

    let app = tauri::Builder::default()
        .plugin(
            tauri_plugin_updater::Builder::new()
                .target("macos-universal")
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("chronicles", move |_, request, responder| {
            let site = site.clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(site.respond_in_app(request).await);
            });
        })
        .setup(move |app| {
            app.set_activation_policy(policy(dock));

            let open = MenuItem::with_id(app, "open", "Open Chronicles", true, None::<&str>)?;
            let dock_item =
                CheckMenuItem::with_id(app, "dock", "Show in Dock", true, dock, None::<&str>)?;
            let update =
                MenuItem::with_id(app, "update", "Check for updates…", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit Chronicles", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &open,
                    &PredefinedMenuItem::separator(app)?,
                    &dock_item,
                    &update,
                    &PredefinedMenuItem::separator(app)?,
                    &quit,
                ],
            )?;
            TrayIconBuilder::with_id("chronicles")
                .icon(Image::from_bytes(include_bytes!("../icons/tray.png"))?)
                .icon_as_template(true)
                .tooltip("Chronicles")
                .menu(&menu)
                .show_menu_on_left_click(true)
                .on_menu_event(move |app, event| match event.id().as_ref() {
                    "open" => show_window(app),
                    "dock" => {
                        let dock = dock_item.is_checked().unwrap_or(false);
                        save_shows_in_dock(&settings, dock);
                        let _ = app.set_activation_policy(policy(dock));
                        // Leaving the Dock deactivates the app; bring the window back.
                        show_window(app);
                    }
                    "update" => check_for_updates(app.clone(), true),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            let updater_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                loop {
                    check_for_updates(updater_app.clone(), false);
                    tokio::time::sleep(Duration::from_secs(24 * 60 * 60)).await;
                }
            });

            let url = "chronicles://localhost/".parse()?;
            let window = WebviewWindowBuilder::new(app, WINDOW, WebviewUrl::CustomProtocol(url))
                .title("Chronicles")
                // The page already shows its name. An empty, transparent title bar shows
                // the window background, which matches the page, and still drags the window.
                .hidden_title(true)
                .title_bar_style(TitleBarStyle::Transparent)
                .inner_size(1280.0, 860.0)
                .min_inner_size(720.0, 520.0)
                .on_download(|_, event| {
                    if let DownloadEvent::Finished {
                        path: Some(path),
                        success: true,
                        ..
                    } = event
                    {
                        // Show the saved CSV, as a browser would.
                        let _ = std::process::Command::new("/usr/bin/open")
                            .arg("-R")
                            .arg(path)
                            .spawn();
                    }
                    true
                })
                .build()?;
            let theme = window.theme().unwrap_or(Theme::Light);
            window.set_background_color(Some(page_background(theme)))?;
            Ok(())
        })
        .build(tauri::generate_context!())?;

    app.run(|app, event| match event {
        // Clicking the Dock icon with no visible window.
        RunEvent::Reopen { .. } => show_window(app),
        // Closing the window keeps Chronicles in the menu bar.
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::CloseRequested { api, .. },
            ..
        } if label == WINDOW => {
            api.prevent_close();
            if let Some(window) = app.get_webview_window(WINDOW) {
                let _ = window.hide();
            }
        }
        // The page follows the system appearance; keep the title bar in step with it.
        RunEvent::WindowEvent {
            label,
            event: WindowEvent::ThemeChanged(theme),
            ..
        } if label == WINDOW => {
            if let Some(window) = app.get_webview_window(WINDOW) {
                let _ = window.set_background_color(Some(page_background(theme)));
            }
        }
        _ => {}
    });
    Ok(())
}
