// Embeds the Larp icon (assets/icon.ico) and version info into the .exe,
// so Explorer, the taskbar and shortcuts show it.
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico")
            .set("ProductName", "Larp Browser")
            .set("FileDescription", "Larp Browser");
        if let Err(e) = res.compile() {
            // Not fatal: the browser still works, just with the default .exe icon.
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
