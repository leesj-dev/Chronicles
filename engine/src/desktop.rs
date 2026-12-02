//! The macOS app: the dashboard in a system WebKit view, served in-process
//! through the `chronicles://` scheme, with a menu bar item and an optional Dock icon.

use crate::{collector::Collector, sync, usage, web::Site};
use serde_json::json;
use std::{
    error::Error,
    path::{Path, PathBuf},
    sync::Arc,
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

const WINDOW: &str = "main";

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
            let quit = MenuItem::with_id(app, "quit", "Quit Chronicles", true, None::<&str>)?;
            let menu = Menu::with_items(
                app,
                &[
                    &open,
                    &PredefinedMenuItem::separator(app)?,
                    &dock_item,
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
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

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
