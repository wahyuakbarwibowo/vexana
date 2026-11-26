#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tauri::{
    ipc::{InvokeBody, Request, Response},
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent,
};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

struct Recording(Mutex<Option<(Child, PathBuf)>>);

fn stamp() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis()
}

fn out_dir() -> Result<PathBuf, String> {
    let home = std::env::var("HOME").map_err(|e| e.to_string())?;
    let dir = PathBuf::from(home).join("Pictures/Vexana");
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// Run `script` through sh with `file` as $1 (never interpolated into the script).
fn sh(script: &str, file: &Path) -> Command {
    let mut c = Command::new("sh");
    c.args(["-c", script, "sh"]).arg(file);
    c
}

fn has(bin: &str) -> bool {
    Command::new("sh")
        .args(["-c", "command -v \"$1\" >/dev/null", "sh", bin])
        .status()
        .is_ok_and(|s| s.success())
}

fn wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

/// First installed tool wins.
// ponytail: shells out to common CLI tools instead of xdg-desktop-portal; add the `ashpd` crate if a desktop ships none of these.
fn pick(cands: &[(&str, String)]) -> Result<String, String> {
    cands
        .iter()
        .find(|(bin, _)| has(bin))
        .map(|(_, s)| s.clone())
        .ok_or_else(|| {
            let names: Vec<_> = cands.iter().map(|(b, _)| *b).collect();
            format!("Install one of: {}", names.join(", "))
        })
}

fn shot_script(mode: &str) -> Result<String, String> {
    if cfg!(target_os = "macos") {
        let flag = match mode { "area" => "-i", "window" => "-iW", _ => "" };
        return Ok(format!("screencapture -x {flag} \"$1\""));
    }
    let s = |x: &str| x.to_string();
    let grim_sel = s(r#"grim -g "$(slurp)" "$1""#);
    pick(&match (mode, wayland()) {
        ("area", true) => vec![("grim", grim_sel), ("gnome-screenshot", s(r#"gnome-screenshot -a -f "$1""#)), ("spectacle", s(r#"spectacle -rbno "$1""#))],
        ("area", false) => vec![("maim", s(r#"maim -s "$1""#)), ("gnome-screenshot", s(r#"gnome-screenshot -a -f "$1""#)), ("spectacle", s(r#"spectacle -rbno "$1""#))],
        ("window", true) => vec![("gnome-screenshot", s(r#"gnome-screenshot -w -f "$1""#)), ("spectacle", s(r#"spectacle -abno "$1""#)), ("grim", grim_sel)],
        ("window", false) => vec![("maim", s(r#"maim -s "$1""#)), ("gnome-screenshot", s(r#"gnome-screenshot -w -f "$1""#)), ("spectacle", s(r#"spectacle -abno "$1""#))],
        (_, true) => vec![("grim", s(r#"grim "$1""#)), ("gnome-screenshot", s(r#"gnome-screenshot -f "$1""#)), ("spectacle", s(r#"spectacle -fbno "$1""#))],
        (_, false) => vec![("maim", s(r#"maim "$1""#)), ("gnome-screenshot", s(r#"gnome-screenshot -f "$1""#)), ("spectacle", s(r#"spectacle -fbno "$1""#))],
    })
}

#[tauri::command]
async fn capture(window: WebviewWindow, mode: String) -> Result<Response, String> {
    let script = shot_script(&mode)?;
    let file = std::env::temp_dir().join(format!("vexana-{}.png", stamp()));
    window.hide().map_err(|e| e.to_string())?;
    thread::sleep(Duration::from_millis(250)); // let the window fade out
    let status = sh(&script, &file).status();
    let _ = window.show();
    let _ = window.set_focus();
    status.map_err(|e| e.to_string())?;
    let bytes = fs::read(&file).map_err(|_| "Capture cancelled".to_string())?;
    let _ = fs::remove_file(&file);
    Ok(Response::new(bytes))
}

/// `area`: record a region. On macOS the UI passes `rect` ("x,y,w,h" in points);
/// on Linux the region is picked here with slurp/slop.
#[tauri::command]
async fn record_start(window: WebviewWindow, rec: State<'_, Recording>, mic: bool, area: bool, rect: Option<String>) -> Result<(), String> {
    if rec.0.lock().unwrap().is_some() {
        return Err("Already recording".into());
    }
    let rect = rect.unwrap_or_default();
    if !rect.chars().all(|c| c.is_ascii_digit() || c == ',') {
        return Err("Bad rect".into());
    }
    let (script, ext) = if cfg!(target_os = "macos") {
        (format!("exec screencapture -v -k {} ${{2:+-R\"$2\"}} \"$1\"", if mic { "-g" } else { "" }), "mov")
    } else if wayland() {
        let geo = if area { r#"-g "$(slurp)""# } else { "" };
        (pick(&[("wf-recorder", format!("exec wf-recorder {geo} {} -f \"$1\"", if mic { "-a" } else { "" }))])?, "mp4")
    } else {
        let audio = if mic { "-f pulse -i default" } else { "" };
        // slop prints the ffmpeg args itself; $G is word-split on purpose.
        let (bin, grab) = if area {
            ("slop", r#"G=$(slop -f "-video_size %wx%h -i $DISPLAY+%x,%y") || exit 1; "#)
        } else {
            ("ffmpeg", r#"G="-i $DISPLAY"; "#)
        };
        (pick(&[(bin, format!("{grab}exec ffmpeg -y -f x11grab $G {audio} -vf 'crop=trunc(iw/2)*2:trunc(ih/2)*2' -pix_fmt yuv420p \"$1\""))])?, "mp4")
    };
    let file = out_dir()?.join(format!("vexana-{}.{ext}", stamp()));
    window.hide().map_err(|e| e.to_string())?;
    thread::sleep(Duration::from_millis(250));
    let child = sh(&script, &file).arg(&rect).stdin(Stdio::null()).spawn();
    let child = match child {
        Ok(c) => c,
        Err(e) => {
            let _ = window.show();
            return Err(e.to_string());
        }
    };
    *rec.0.lock().unwrap() = Some((child, file));
    Ok(())
}

#[tauri::command]
fn record_stop(rec: State<'_, Recording>) -> Result<String, String> {
    let (mut child, file) = rec.0.lock().unwrap().take().ok_or("Not recording")?;
    // SIGINT lets screencapture/ffmpeg/wf-recorder finalize the file.
    Command::new("kill").args(["-INT", &child.id().to_string()]).status().map_err(|e| e.to_string())?;
    child.wait().map_err(|e| e.to_string())?;
    if !file.exists() {
        return Err("Recording failed or was cancelled".into());
    }
    Ok(file.display().to_string())
}

fn body(req: &Request<'_>) -> Result<Vec<u8>, String> {
    match req.body() {
        InvokeBody::Raw(b) => Ok(b.clone()),
        _ => Err("Expected PNG bytes".into()),
    }
}

#[tauri::command]
fn save_png(request: Request<'_>) -> Result<String, String> {
    let file = out_dir()?.join(format!("vexana-{}.png", stamp()));
    fs::write(&file, body(&request)?).map_err(|e| e.to_string())?;
    Ok(file.display().to_string())
}

#[tauri::command]
fn copy_png(request: Request<'_>) -> Result<(), String> {
    let file = std::env::temp_dir().join("vexana-clip.png");
    fs::write(&file, body(&request)?).map_err(|e| e.to_string())?;
    let script = if cfg!(target_os = "macos") {
        r#"osascript -e 'on run a' -e 'set the clipboard to (read (POSIX file (item 1 of a)) as «class PNGf»)' -e 'end run' "$1""#.to_string()
    } else if wayland() {
        pick(&[("wl-copy", r#"wl-copy -t image/png < "$1""#.into())])?
    } else {
        pick(&[("xclip", r#"xclip -selection clipboard -t image/png -i "$1""#.into())])?
    };
    let ok = sh(&script, &file).status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err("Copy to clipboard failed".into()) }
}

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    let script = if cfg!(target_os = "macos") { r#"open -R "$1""# } else { r#"xdg-open "$(dirname "$1")""# };
    sh(script, Path::new(&path)).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// Bring the editor forward and tell the UI what to do ("area", "window", "full", "rec", "show").
fn trigger(app: &AppHandle, cmd: &str) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
    }
    let _ = app.emit("cmd", cmd);
}

const HOTKEYS: [(Code, &str); 4] = [(Code::Digit1, "area"), (Code::Digit2, "window"), (Code::Digit3, "full"), (Code::Digit5, "rec")];

fn main() {
    tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, sc, ev| {
                    if ev.state() != ShortcutState::Pressed { return; }
                    if let Some((_, cmd)) = HOTKEYS.iter().find(|(c, _)| *c == sc.key) {
                        trigger(app, cmd);
                    }
                })
                .build(),
        )
        .setup(|app| {
            for (code, _) in HOTKEYS {
                // Wayland compositors usually refuse global grabs; bind `vexana` in DE settings instead.
                let _ = app.global_shortcut().register(Shortcut::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), code));
            }
            let item = |id: &str, label: &str| MenuItem::with_id(app, id, label, true, None::<&str>);
            let menu = Menu::with_items(app, &[
                &item("area", "Capture Area\t⌃⇧1")?,
                &item("window", "Capture Window\t⌃⇧2")?,
                &item("full", "Capture Full Screen\t⌃⇧3")?,
                &item("rec", "Record / Stop\t⌃⇧5")?,
                &PredefinedMenuItem::separator(app)?,
                &item("show", "Open Editor")?,
                &item("quit", "Quit Vexana")?,
            ])?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().unwrap().clone())
                .tooltip("Vexana")
                .menu(&menu)
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "quit" => app.exit(0),
                    id => trigger(app, id),
                })
                .build(app)?;
            Ok(())
        })
        .on_window_event(|w, e| {
            // Closing the editor keeps the app alive in the tray.
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .manage(Recording(Mutex::new(None)))
        .invoke_handler(tauri::generate_handler![capture, record_start, record_stop, save_png, copy_png, reveal])
        .run(tauri::generate_context!())
        .expect("failed to start Vexana");
}
