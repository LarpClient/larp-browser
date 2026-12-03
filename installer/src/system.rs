//! Windows parts of the installer: shortcuts, the "Apps" uninstall entry,
//! folder picker, window corners.

use crate::{APP_NAME, EXE_NAME, UNINSTALLER_NAME, VERSION};
use std::path::{Path, PathBuf};
use windows::core::{Interface, HSTRING, PCWSTR, PWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Shell::{
    FileOpenDialog, IFileOpenDialog, IShellLinkW, SHGetKnownFolderPath, ShellLink, FOLDERID_Desktop,
    FOLDERID_Programs, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, KNOWN_FOLDER_FLAG, SIGDN_FILESYSPATH,
};
use winreg::enums::HKEY_CURRENT_USER;
use winreg::RegKey;

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\LarpBrowser";

pub fn com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let p: PWSTR = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

/// The Desktop (also when it's moved into OneDrive).
pub fn desktop_dir() -> PathBuf {
    known_folder(&FOLDERID_Desktop).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join("Desktop")
    })
}

/// Start menu > Programs (for this user).
pub fn start_menu_dir() -> PathBuf {
    known_folder(&FOLDERID_Programs).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
            .join(r"Microsoft\Windows\Start Menu\Programs")
    })
}

fn shortcut_name() -> String {
    format!("{APP_NAME}.lnk")
}

/// Creates "<dir>\Larp Browser.lnk" pointing at the browser.
pub fn create_shortcut(dir: &Path, exe: &Path) -> Result<(), String> {
    unsafe {
        let link: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| format!("Skrót: {e}"))?;
        let exe_h = HSTRING::from(exe.as_os_str());
        link.SetPath(&exe_h).map_err(|e| e.to_string())?;
        if let Some(parent) = exe.parent() {
            link.SetWorkingDirectory(&HSTRING::from(parent.as_os_str())).map_err(|e| e.to_string())?;
        }
        link.SetDescription(&HSTRING::from("Lekka przeglądarka Larp")).map_err(|e| e.to_string())?;
        link.SetIconLocation(&exe_h, 0).map_err(|e| e.to_string())?;
        let file: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        let path = dir.join(shortcut_name());
        file.Save(&HSTRING::from(path.as_os_str()), true)
            .map_err(|e| format!("Nie można zapisać skrótu {}: {e}", path.display()))?;
    }
    Ok(())
}

pub fn remove_shortcuts() {
    let _ = std::fs::remove_file(desktop_dir().join(shortcut_name()));
    let _ = std::fs::remove_file(start_menu_dir().join(shortcut_name()));
}

/// Where Larp is installed now (from the "Apps" entry), if it is.
pub fn installed_dir() -> Option<PathBuf> {
    let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(UNINSTALL_KEY).ok()?;
    let dir: String = key.get_value("InstallLocation").ok()?;
    let dir = PathBuf::from(dir);
    dir.join(EXE_NAME).exists().then_some(dir)
}

/// Adds Larp to Settings -> Apps, so it can be uninstalled from there.
pub fn register_uninstall(dir: &Path, size_kb: u32) -> Result<(), String> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER)
        .create_subkey(UNINSTALL_KEY)
        .map_err(|e| format!("Rejestr: {e}"))?;
    let exe = dir.join(EXE_NAME);
    let uninstaller = dir.join(UNINSTALLER_NAME);
    let set = |name: &str, value: &str| key.set_value(name, &value.to_string()).map_err(|e| e.to_string());
    set("DisplayName", APP_NAME)?;
    set("DisplayVersion", VERSION)?;
    set("Publisher", "Larp")?;
    set("DisplayIcon", &format!("{},0", exe.display()))?;
    set("InstallLocation", &dir.display().to_string())?;
    set("UninstallString", &format!("\"{}\" --uninstall", uninstaller.display()))?;
    set("InstallDate", &today())?;
    key.set_value("EstimatedSize", &size_kb).map_err(|e| e.to_string())?;
    key.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
    key.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn unregister_uninstall() {
    let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(UNINSTALL_KEY);
}

/// YYYYMMDD (the format Windows expects for InstallDate).
fn today() -> String {
    let days = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() / 86_400) as i64;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}")
}

/// Windows "choose folder" dialog.
pub fn pick_folder(window: &tao::window::Window) -> Option<PathBuf> {
    use tao::platform::windows::WindowExtWindows;
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dialog.GetOptions().ok()?;
        dialog.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let _ = dialog.SetTitle(&HSTRING::from("Wybierz folder instalacji"));
        let hwnd = windows::Win32::Foundation::HWND(window.hwnd() as _);
        dialog.Show(Some(hwnd)).ok()?; // Err when cancelled
        let item = dialog.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

/// Rounded window corners on Windows 11 (the window has no system frame).
pub fn round_corners(window: &tao::window::Window) {
    use tao::platform::windows::WindowExtWindows;
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND};
    unsafe {
        let hwnd = windows::Win32::Foundation::HWND(window.hwnd() as _);
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as _,
            std::mem::size_of_val(&pref) as u32,
        );
    }
}

/// The installer window needs the WebView2 runtime (built into Windows 11).
pub fn webview2_missing() {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING, MB_OK, SW_SHOWNORMAL};
    unsafe {
        MessageBoxW(
            None,
            &HSTRING::from(
                "Larp Browser potrzebuje Microsoft Edge WebView2 Runtime.\n\nZa chwilę otworzy się strona Microsoft, z której możesz go pobrać. Po instalacji uruchom instalator Larp ponownie.",
            ),
            &HSTRING::from("Larp Browser"),
            MB_OK | MB_ICONWARNING,
        );
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            &HSTRING::from("https://go.microsoft.com/fwlink/p/?LinkId=2124703"),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

/// After uninstalling, the temporary copy of the uninstaller removes itself
/// once it has exited.
pub fn delete_self_later() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let Ok(me) = std::env::current_exe() else { return };
    if !me.starts_with(std::env::temp_dir()) {
        return; // only the temp copy
    }
    // the copy sits alone in its own larp-uninstall-<random> folder: remove both
    let folder = me.parent().filter(|d| {
        d.parent() == Some(std::env::temp_dir().as_path())
            && d.file_name().is_some_and(|n| n.to_string_lossy().starts_with("larp-uninstall-"))
    });
    let rmdir = folder.map(|d| format!(" & rmdir \"{}\"", d.display())).unwrap_or_default();
    let _ = std::process::Command::new("cmd")
        .raw_arg(format!("/C ping -n 3 127.0.0.1 >NUL & del /F /Q \"{}\"{rmdir}", me.display()))
        .creation_flags(CREATE_NO_WINDOW)
        .spawn();
}
