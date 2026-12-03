// Embeds the release browser (../target/release/larp-browser.exe) into the
// installer, and gives the installer the Larp icon.
use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let exe = manifest.join("../target/release/larp-browser.exe");
    println!("cargo:rerun-if-changed={}", exe.display());
    println!("cargo:rerun-if-changed=../assets/icon.ico");
    if !exe.exists() {
        panic!(
            "\n\nThe installer embeds the release browser, build it first:\n    cargo build --release -p larp-browser\n\n"
        );
    }
    println!("cargo:rustc-env=LARP_BROWSER_EXE={}", exe.canonicalize().unwrap().display());
    // DLLs the .exe imports are looked up only in System32, never next to the
    // .exe (the uninstaller and updates run from %TEMP%, where anyone could drop
    // a fake DLL). LOAD_LIBRARY_SEARCH_SYSTEM32 = 0x800.
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../assets/icon.ico")
            .set("ProductName", "Larp Browser")
            .set("FileDescription", "Instalator Larp Browser")
            // Per-user install: never ask for administrator rights.
            .set_manifest(
                r#"<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>"#,
            );
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
