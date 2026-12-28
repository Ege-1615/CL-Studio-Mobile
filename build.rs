use std::path::Path;

fn main() {
    println!("cargo::rustc-check-cfg=cfg(has_app_font)");
    println!("cargo::rustc-check-cfg=cfg(plugin_host)");
    // Third-party plugins (VST3, VST2, CLAP) are hosted on the desktop only: not on the web, Android or iOS.
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // WL Studio: on a 64-bit ARM phone they are Windows ones, in a process of their own (`plugins::bridge`). On Linux
    // `WL_BRIDGED` builds the same, to try it.
    println!("cargo::rustc-check-cfg=cfg(bridged)");
    println!("cargo::rerun-if-env-changed=WL_BRIDGED");
    let bridged = (os == "android" && arch == "aarch64")
        || (os == "linux" && std::env::var_os("WL_BRIDGED").is_some());
    if bridged {
        println!("cargo::rustc-cfg=bridged");
    }
    if arch != "wasm32" && os != "ios" && (os != "android" || bridged) {
        println!("cargo::rustc-cfg=plugin_host");
    }
    // `desktop`: the desktop sound modes and the MCP token (getrandom). `x11`: plugin editor
    // windows are X11 ones (x11rb). `native_midi`: midir has a MIDI input backend (its ALSA one is Linux only). Each
    // set matches its dependencies' target in Cargo.toml. `mobile`: the phones (Android, iOS), which have no file
    // dialogs, file manager or desktop sound library. `multi_core`: the rack worker pool (rayon), the desktop and,
    // as a Honeydew change (#145, #156), Android.
    for (name, systems) in [
        ("desktop", &["linux", "freebsd", "macos", "windows"][..]),
        ("x11", &["linux", "freebsd"]),
        ("native_midi", &["linux", "macos", "windows"]),
        ("mobile", &["android", "ios"]),
        (
            "multi_core",
            &["linux", "freebsd", "macos", "windows", "android"],
        ),
    ] {
        println!("cargo::rustc-check-cfg=cfg({name})");
        if systems.contains(&os.as_str()) {
            println!("cargo::rustc-cfg={name}");
        }
    }
    // The Windows app's icon and its Properties page. Only built on Windows, whose SDK has the resource compiler.
    #[cfg(windows)]
    if os == "windows" {
        println!("cargo::rerun-if-changed=assets/windows/wl-studio.ico");
        let mut resource = winresource::WindowsResource::new();
        resource
            .set_icon("assets/windows/wl-studio.ico")
            .set("ProductName", "WL Studio")
            .set("FileDescription", "WL Studio")
            .set("LegalCopyright", "GPL-3.0-or-later; based on Honeydew");
        resource.compile().expect("the Windows resources");
    }
    println!("cargo::rerun-if-changed=assets/fonts");
    if Path::new("assets/fonts/OpenSans_SemiCondensed-SemiBold.ttf").exists() {
        println!("cargo::rustc-cfg=has_app_font");
    }
}
