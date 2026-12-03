// Larp Browser installer / uninstaller.
//
// One small .exe with the browser inside. Installs per user (no
// administrator rights) into %LOCALAPPDATA%\Programs\Larp Browser, adds
// shortcuts and an entry in Windows "Apps" (Settings -> Apps) so it can be
// uninstalled from there. The same .exe, copied as uninstall.exe, removes it.
//
//   LarpBrowserSetup.exe                 install / update
//   uninstall.exe --uninstall            uninstall (relaunches itself from %TEMP%)
#![windows_subsystem = "windows"]

mod system;

use std::path::{Path, PathBuf};
use std::time::Duration;
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

/// The release browser, embedded at build time (see build.rs).
const BROWSER_EXE: &[u8] = include_bytes!(env!("LARP_BROWSER_EXE"));
const UI_HTML: &str = include_str!("ui.html");
const LOGO_PNG: &[u8] = include_bytes!("../../assets/logo-white-64.png");
const LOGO_BIG_PNG: &[u8] = include_bytes!("../../assets/logo-white.png");
const ICON_RGBA: &[u8] = include_bytes!("../../assets/icon-64.rgba");

pub const APP_NAME: &str = "Larp Browser";
pub const EXE_NAME: &str = "LarpBrowser.exe";
pub const UNINSTALLER_NAME: &str = "uninstall.exe";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

enum Ev {
    Ui(String),
    Progress(f32, String),
    Finished(Result<(), String>),
    FolderPicked(String),
}

fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("Programs")
        .join(APP_NAME)
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            out.push(if i <= chunk.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Encodes a string as a JS string literal.
fn js_str(s: &str) -> String {
    serde_json::Value::from(s).to_string()
}

// ---------------------------------------------------------------- install

struct InstallOptions {
    dir: PathBuf,
    desktop: bool,
    start_menu: bool,
}

fn install(opts: InstallOptions, progress: &dyn Fn(f32, &str)) -> Result<(), String> {
    let dir = &opts.dir;
    if dir.as_os_str().is_empty() || !dir.is_absolute() {
        return Err("Podaj pełną ścieżkę folderu instalacji.".into());
    }
    progress(5.0, "Przygotowanie folderu…");
    std::fs::create_dir_all(dir).map_err(|e| format!("Nie można utworzyć folderu {}: {e}", dir.display()))?;
    std::thread::sleep(Duration::from_millis(250));

    // Write the browser in chunks so the progress ring moves.
    progress(10.0, "Kopiowanie plików…");
    let exe = dir.join(EXE_NAME);
    let tmp = dir.join(format!("{EXE_NAME}.new"));
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("Nie można zapisać pliku: {e}"))?;
        let chunks: Vec<&[u8]> = BROWSER_EXE.chunks(BROWSER_EXE.len() / 20 + 1).collect();
        for (i, c) in chunks.iter().enumerate() {
            f.write_all(c).map_err(|e| format!("Błąd zapisu: {e}"))?;
            progress(10.0 + 55.0 * (i + 1) as f32 / chunks.len() as f32, "Kopiowanie plików…");
            std::thread::sleep(Duration::from_millis(25));
        }
    }
    // When updating, Larp may still be closing: wait a moment for it.
    let mut tries = 0;
    while exe.exists() && std::fs::remove_file(&exe).is_err() && tries < 20 {
        std::thread::sleep(Duration::from_millis(500));
        tries += 1;
    }
    if exe.exists() {
        let _ = std::fs::remove_file(&tmp);
        return Err("Larp Browser jest uruchomiony. Zamknij go i spróbuj ponownie.".into());
    }
    std::fs::rename(&tmp, &exe).map_err(|e| format!("Nie można zapisać {EXE_NAME}: {e}"))?;

    // The uninstaller is this same program.
    progress(70.0, "Dodawanie deinstalatora…");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let uninstaller = dir.join(UNINSTALLER_NAME);
    if me != uninstaller {
        std::fs::copy(&me, &uninstaller).map_err(|e| format!("Nie można skopiować deinstalatora: {e}"))?;
    }
    std::thread::sleep(Duration::from_millis(200));

    progress(80.0, "Tworzenie skrótów…");
    system::remove_shortcuts();
    if opts.desktop {
        system::create_shortcut(&system::desktop_dir(), &exe)?;
    }
    if opts.start_menu {
        system::create_shortcut(&system::start_menu_dir(), &exe)?;
    }
    std::thread::sleep(Duration::from_millis(200));

    progress(92.0, "Rejestrowanie w systemie…");
    let size_kb = (BROWSER_EXE.len() as u64 + std::fs::metadata(&uninstaller).map_or(0, |m| m.len())) / 1024;
    system::register_uninstall(dir, size_kb as u32)?;
    // Let Windows offer Larp as a browser (Settings -> Default apps).
    let _ = std::process::Command::new(&exe).arg("--register").status();
    std::thread::sleep(Duration::from_millis(250));

    progress(100.0, "Gotowe");
    Ok(())
}

// -------------------------------------------------------------- uninstall

fn uninstall(dir: &Path, wipe_data: bool, progress: &dyn Fn(f32, &str)) -> Result<(), String> {
    progress(10.0, "Usuwanie skrótów…");
    system::remove_shortcuts();
    std::thread::sleep(Duration::from_millis(250));

    progress(35.0, "Usuwanie plików…");
    if dir.join(EXE_NAME).exists() {
        let _ = std::process::Command::new(dir.join(EXE_NAME)).arg("--unregister").status();
    }
    if dir.join(EXE_NAME).exists() && std::fs::remove_file(dir.join(EXE_NAME)).is_err() {
        return Err("Larp Browser jest uruchomiony. Zamknij go i spróbuj ponownie.".into());
    }
    // Everything else in the folder (uninstall.exe, WebView2 cache...).
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("Nie można usunąć {}: {e}", dir.display()))?;
    }
    std::thread::sleep(Duration::from_millis(250));

    if wipe_data {
        progress(65.0, "Usuwanie Twoich danych…");
        if let Some(data) = std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("LarpBrowser")) {
            let _ = std::fs::remove_dir_all(data);
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    progress(85.0, "Wyrejestrowywanie z systemu…");
    system::unregister_uninstall();
    std::thread::sleep(Duration::from_millis(250));
    progress(100.0, "Gotowe");
    Ok(())
}

// --------------------------------------------------------------------- UI

/// Value after a command-line flag ("--dir C:\x").
fn arg_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1)).map(String::as_str)
}

/// Install / uninstall without a window:
///   LarpBrowserSetup.exe --silent [--dir <folder>] [--no-desktop] [--no-startmenu]
///   LarpBrowserSetup.exe --silent --uninstall-run <folder> [--wipe]
/// Exit code 0 = OK, 1 = error (message on stderr).
fn run_silent(args: &[String]) -> i32 {
    system::com_init();
    let quiet = |_: f32, _: &str| {};
    let result = if let Some(dir) = arg_value(args, "--uninstall-run") {
        uninstall(Path::new(dir), args.iter().any(|a| a == "--wipe"), &quiet)
    } else {
        let dir = arg_value(args, "--dir").map(PathBuf::from).unwrap_or_else(default_dir);
        // --update (automatic update from Larp): keep the shortcuts the user has.
        let update = args.iter().any(|a| a == "--update");
        let shortcut = format!("{APP_NAME}.lnk");
        let desktop = if update { system::desktop_dir().join(&shortcut).exists() } else { !args.iter().any(|a| a == "--no-desktop") };
        let start_menu = if update { system::start_menu_dir().join(&shortcut).exists() } else { !args.iter().any(|a| a == "--no-startmenu") };
        let r = install(InstallOptions { dir: dir.clone(), desktop, start_menu }, &quiet);
        // --launch: start Larp again afterwards (after an update)
        if r.is_ok() && args.iter().any(|a| a == "--launch") {
            let _ = std::process::Command::new(dir.join(EXE_NAME)).current_dir(&dir).spawn();
        }
        r
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}

/// DLLs loaded later (by name) also come only from System32 or folders added on
/// purpose - never from the folder the installer runs in (%TEMP%, Downloads).
fn safe_dll_search() {
    use windows::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32, LOAD_LIBRARY_SEARCH_USER_DIRS,
    };
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_SEARCH_USER_DIRS);
    }
}

/// A folder with a random name in %TEMP% (the name can't be guessed in advance).
fn random_temp_dir(prefix: &str) -> std::io::Result<PathBuf> {
    use std::hash::{BuildHasher, Hasher};
    // RandomState is seeded from the system's random generator
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos()));
    let dir = std::env::temp_dir().join(format!("{prefix}-{:016x}", h.finish()));
    std::fs::create_dir(&dir)?;
    Ok(dir)
}

fn main() {
    safe_dll_search();
    let args: Vec<String> = std::env::args().collect();
    let me = std::env::current_exe().unwrap_or_default();
    if args.iter().any(|a| a == "--silent") {
        std::process::exit(run_silent(&args));
    }

    // Uninstall: a program can't delete its own .exe, so the copy inside the
    // install folder relaunches itself from %TEMP% and that copy does the work.
    let mut mode = "install";
    let mut target_dir = system::installed_dir().unwrap_or_else(default_dir);
    if args.iter().any(|a| a == "--uninstall") {
        let install_dir = me.parent().map(Path::to_path_buf).unwrap_or_default();
        let temp_copy = random_temp_dir("larp-uninstall").map(|d| d.join("LarpBrowserUninstall.exe"));
        if let Some(temp_copy) = temp_copy.ok().filter(|t| std::fs::copy(&me, t).is_ok()) {
            let _ = std::process::Command::new(&temp_copy)
                .arg("--uninstall-run")
                .arg(&install_dir)
                .spawn();
            return;
        }
        mode = "uninstall";
        target_dir = install_dir;
    }
    if let Some(i) = args.iter().position(|a| a == "--uninstall-run") {
        mode = "uninstall";
        if let Some(d) = args.get(i + 1) {
            target_dir = PathBuf::from(d);
        }
    }

    let event_loop = EventLoopBuilder::<Ev>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let icon = tao::window::Icon::from_rgba(ICON_RGBA.to_vec(), 64, 64).ok();

    let builder = WindowBuilder::new()
        .with_title(if mode == "install" { "Instalator Larp Browser" } else { "Odinstalowywanie Larp Browser" })
        .with_window_icon(icon)
        .with_inner_size(LogicalSize::new(540.0, 500.0))
        .with_resizable(false)
        .with_decorations(false)
        .with_visible(false);
    #[cfg(windows)]
    let builder = {
        use tao::platform::windows::WindowBuilderExtWindows;
        builder.with_undecorated_shadow(true)
    };
    let window = builder.build(&event_loop).expect("window");
    // Center on the screen
    if let Some(m) = window.current_monitor() {
        let ms = m.size();
        let ws = window.outer_size();
        let pos = m.position();
        window.set_outer_position(tao::dpi::PhysicalPosition::new(
            pos.x + (ms.width as i32 - ws.width as i32) / 2,
            pos.y + (ms.height as i32 - ws.height as i32) / 2,
        ));
    }
    system::round_corners(&window);

    let update = mode == "install" && system::installed_dir().is_some();
    let data = serde_json::json!({
        "mode": mode,
        "dir": target_dir.to_string_lossy(),
        "update": update,
    });
    let html = UI_HTML
        .replace("__LOGO_BIG__", &format!("data:image/png;base64,{}", base64(LOGO_BIG_PNG)))
        .replace("__LOGO__",&format!("data:image/png;base64,{}", base64(LOGO_PNG)))
        .replace("/*DATA*/null", &data.to_string());

    let p = proxy.clone();
    let webview = match WebViewBuilder::new()
        .with_html(html)
        .with_ipc_handler(move |req| {
            let _ = p.send_event(Ev::Ui(req.body().clone()));
        })
        .build(&window)
    {
        Ok(w) => w,
        Err(_) => {
            system::webview2_missing();
            return;
        }
    };
    window.set_visible(true);

    let mut installed_exe: Option<PathBuf> = None;
    let mut busy = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let send = |p: &EventLoopProxy<Ev>| {
            let p = p.clone();
            move |pct: f32, text: &str| {
                let _ = p.send_event(Ev::Progress(pct, text.to_string()));
            }
        };
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } => {
                if !busy {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(Ev::Ui(msg)) => match msg.as_str() {
                "drag" => {
                    let _ = window.drag_window();
                }
                "minimize" => window.set_minimized(true),
                "close" if !busy => {
                    if mode == "uninstall" {
                        system::delete_self_later();
                    }
                    *control_flow = ControlFlow::Exit;
                }
                "browse" => {
                    if let Some(d) = system::pick_folder(&window) {
                        let _ = proxy.send_event(Ev::FolderPicked(d.join(APP_NAME).to_string_lossy().into_owned()));
                    }
                }
                "launch" => {
                    if let Some(exe) = &installed_exe {
                        let _ = std::process::Command::new(exe).current_dir(exe.parent().unwrap()).spawn();
                    }
                    *control_flow = ControlFlow::Exit;
                }
                m if m.starts_with("install:") && !busy => {
                    let v: serde_json::Value = serde_json::from_str(&m[8..]).unwrap_or_default();
                    let opts = InstallOptions {
                        dir: PathBuf::from(v["dir"].as_str().unwrap_or("")),
                        desktop: v["desktop"].as_bool().unwrap_or(true),
                        start_menu: v["startmenu"].as_bool().unwrap_or(true),
                    };
                    installed_exe = Some(opts.dir.join(EXE_NAME));
                    busy = true;
                    let report = send(&proxy);
                    let done = proxy.clone();
                    std::thread::spawn(move || {
                        system::com_init();
                        let r = install(opts, &report);
                        let _ = done.send_event(Ev::Finished(r));
                    });
                }
                m if m.starts_with("uninstall:") && !busy => {
                    let v: serde_json::Value = serde_json::from_str(&m[10..]).unwrap_or_default();
                    let wipe = v["wipe"].as_bool().unwrap_or(false);
                    let dir = target_dir.clone();
                    busy = true;
                    let report = send(&proxy);
                    let done = proxy.clone();
                    std::thread::spawn(move || {
                        let r = uninstall(&dir, wipe, &report);
                        let _ = done.send_event(Ev::Finished(r));
                    });
                }
                _ => {}
            },
            Event::UserEvent(Ev::Progress(pct, text)) => {
                let _ = webview.evaluate_script(&format!("window.progress({pct}, {})", js_str(&text)));
            }
            Event::UserEvent(Ev::Finished(result)) => {
                busy = false;
                let js = match result {
                    Ok(()) => "window.finished(true, '')".to_string(),
                    Err(e) => format!("window.finished(false, {})", js_str(&e)),
                };
                let _ = webview.evaluate_script(&js);
            }
            Event::UserEvent(Ev::FolderPicked(d)) => {
                let _ = webview.evaluate_script(&format!("window.setDir({})", js_str(&d)));
            }
            _ => {}
        }
    });
}
