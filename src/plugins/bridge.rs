//! Windows plugins on a phone (WL Studio): a process under Wine and Box64 holds them (`crates/bridge`), and the app
//! plays them through it. The runtime, some 300 MB of Wine and Box64 (`tools/wine/README.md`), is downloaded once, when
//! the user asks for it ([`download`]); the two small programs that Android lets the app start come with the app.
//!
//! One process holds the plugins of the songs ([`load`]); one that crashes takes those with it, and the next plugin
//! started starts another. Scans have a process of their own ([`scan`]).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use os_host::{Format, Library};
use wl_bridge::client::{Bridge, Remote};

/// The runtime this build works with: its release's tag, and what its folder says once it is whole.
pub const RUNTIME: &str = "wine-1";
const MARK: &str = "runtime.txt";

static PLAYING: Mutex<Option<Arc<Bridge>>> = Mutex::new(None);
static SCANNING: Mutex<Option<Arc<Bridge>>> = Mutex::new(None);

/// The runtime's folder, in the app's own.
pub fn dir() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    let base = crate::android::data_dir()?;
    #[cfg(not(target_os = "android"))]
    let base = PathBuf::from(std::env::var_os("WL_BRIDGED_RUNTIME")?);
    Some(base.join("wine"))
}

/// Whether the runtime is there, whole and this build's.
pub fn installed() -> bool {
    let mark = dir().and_then(|dir| std::fs::read_to_string(dir.join(MARK)).ok());
    cfg!(not(target_os = "android")) || mark.is_some_and(|mark| mark.trim() == RUNTIME)
}

/// The command that starts `wl-bridge`, but for its port and token.
#[cfg(target_os = "android")]
fn command() -> Option<Command> {
    let dir = dir()?;
    let launcher = crate::android::library_dir()?.join("libwllauncher.so");
    let mut command = Command::new(launcher);
    command
        .arg(dir.join("wine/bin/wine"))
        .arg(dir.join("wl-bridge.exe"))
        .current_dir(&dir)
        .env_clear()
        .env("WL_RUNTIME", &dir)
        .env("WINEPREFIX", dir.join("prefix"))
        .env("HOME", &dir)
        .env("TMPDIR", dir.join("tmp"))
        .env("USER", "phone")
        .env("PATH", dir.join("wine/bin"))
        .env("WINEDEBUG", "-all")
        .env("WINEDLLOVERRIDES", "mscoree,mshtml=")
        .env("BOX64_LOG", "0")
        .env("BOX64_NOBANNER", "1")
        .env("BOX64_NORCFILES", "1")
        .env("BOX64_LD_LIBRARY_PATH", dir.join("x64lib"))
        .env("GLIBC_TUNABLES", "glibc.pthread.rseq=0");
    Some(command)
}

/// Off a phone, to try it: the program `WL_BRIDGE` names, with its arguments.
#[cfg(not(target_os = "android"))]
fn command() -> Option<Command> {
    let line = std::env::var("WL_BRIDGE").ok()?;
    let mut words = line.split(' ');
    let mut command = Command::new(words.next()?);
    command.args(words);
    Some(command)
}

/// The process of `held`, started where there is none (any more).
fn running(held: &Mutex<Option<Arc<Bridge>>>) -> Result<Arc<Bridge>, String> {
    let mut held = held.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(bridge) = held.as_ref().filter(|b| b.alive()) {
        return Ok(bridge.clone());
    }
    *held = None;
    if !installed() {
        return Err("Windows plugin support is not installed: SETTINGS has it.".into());
    }
    let mut command = command().ok_or("Windows plugins can't run here")?;
    let log = dir().and_then(|dir| std::fs::File::create(dir.join("log.txt")).ok());
    let bridge = Bridge::start(|port, token| {
        let out = |log: &Option<std::fs::File>| {
            let copy = log.as_ref().and_then(|log| log.try_clone().ok());
            copy.map_or_else(Stdio::null, Stdio::from)
        };
        command
            .arg(port.to_string())
            .arg(token)
            .stdin(Stdio::null())
            .stdout(out(&log))
            .stderr(out(&log))
            .spawn()
    })?;
    *held = Some(bridge.clone());
    Ok(bridge)
}

/// Loads plugin file `path` for a song.
pub fn load(path: &Path, format: Format) -> Result<Arc<dyn Library>, String> {
    let library = running(&PLAYING)?.load(path, format)?;
    Ok(library)
}

/// Loads plugin file `path` to see what is in it; the error says whether its process ended over it.
pub fn scan(path: &Path, format: Format) -> Result<Arc<Remote>, (bool, String)> {
    let bridge = running(&SCANNING).map_err(|why| (false, why))?;
    bridge
        .load(path, format)
        .map_err(|why| (!bridge.alive(), why))
}

/// The scan is over: its process goes.
pub fn scanned() {
    *SCANNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}
