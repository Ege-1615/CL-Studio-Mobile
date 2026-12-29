//! Windows plugins on a phone (WL Studio): a process under Wine and Box64 holds them (`crates/bridge`), and the app
//! plays them through it. The runtime, 200 MB of Wine and Box64 (`tools/wine/README.md`), is downloaded once, when
//! the user asks for it ([`download`]); the two small programs that Android lets the app start come with the app.
//!
//! One process holds the plugins of the songs ([`load`]); one that crashes takes those with it, and the next plugin
//! started starts another. Scans have a process of their own ([`scan`]).

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use super::scan::Status;
use os_host::{Format, Library};
use wl_bridge::client::{Bridge, Remote};

/// The runtime this build works with: its release's tag, and what its folder says once it is whole.
pub const RUNTIME: &str = include_str!("../../tools/wine/runtime.tag").trim_ascii();
const MARK: &str = "runtime.txt";
/// Its file there, the SHA-256 that file must have, and its size, for the question.
const FILE: &str = "wl-wine-arm64.7z";
const SHA256: &str = include_str!("../../tools/wine/runtime.sha256");
pub const MB: &str = include_str!("../../tools/wine/runtime.mb");

/// The runtime's download and unpacking.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Job {
    #[default]
    None,
    /// Bytes in, of how many.
    Downloading(u64, u64),
    Unpacking,
    Failed(String),
}

static JOB: Mutex<(Job, bool)> = Mutex::new((Job::None, false));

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

/// Whether the runtime there is another build's: its owner wanted Windows plugins, and gets this build's.
pub fn outdated() -> bool {
    let mark = dir().and_then(|dir| std::fs::read_to_string(dir.join(MARK)).ok());
    cfg!(target_os = "android") && mark.is_some_and(|mark| mark.trim() != RUNTIME)
}

pub fn job() -> Job {
    JOB.lock().unwrap_or_else(|e| e.into_inner()).0.clone()
}

/// How the runtime's installation ended, once.
pub fn take_end() -> Option<Result<(), String>> {
    let mut job = JOB.lock().unwrap_or_else(|e| e.into_inner());
    if !std::mem::take(&mut job.1) {
        return None;
    }
    Some(match &job.0 {
        Job::Failed(why) => Err(why.clone()),
        _ => Ok(()),
    })
}

fn set(job: Job, ended: bool) {
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = (job, ended);
    os_host::wake();
}

/// Downloads the runtime and unpacks it into its folder, on a worker; [`job`] says how far it is.
pub fn download() {
    if matches!(job(), Job::Downloading(..) | Job::Unpacking) {
        return;
    }
    set(Job::Downloading(0, 0), false);
    std::thread::spawn(|| match install() {
        Ok(()) => set(Job::None, true),
        Err(err) => set(Job::Failed(err.to_string()), true),
    });
}

/// Takes the runtime away; the plugins' own files stay where the user has them.
pub fn remove() -> io::Result<()> {
    for held in [&PLAYING, &SCANNING] {
        *held.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
    let dir = dir().ok_or(io::ErrorKind::NotFound)?;
    std::fs::remove_dir_all(dir)
}

fn install() -> io::Result<()> {
    let dir = dir().ok_or(io::ErrorKind::NotFound)?;
    let (packed, fresh) = (dir.with_extension("7z"), dir.with_extension("part"));
    let total = MB.trim().parse::<u64>().unwrap_or(0) * 1_000_000;
    let url = format!(
        "https://github.com/MysticMoonless/WL-Studio-Mobile/releases/download/{RUNTIME}/{FILE}"
    );
    crate::update::get(&url, &packed, &|n| {
        set(Job::Downloading(n, total.max(n)), false);
    })?;
    set(Job::Unpacking, false);
    if sha256(&packed)? != SHA256.trim() {
        let _ = std::fs::remove_file(&packed);
        return Err(io::Error::other("The download came damaged: try it again."));
    }
    let _ = std::fs::remove_dir_all(&fresh);
    std::fs::create_dir_all(&fresh)?;
    unpack(&packed, &fresh)?;
    link(&fresh)?;
    std::fs::write(fresh.join(MARK), RUNTIME)?;
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::rename(&fresh, &dir)?;
    let _ = std::fs::remove_file(&packed);
    Ok(())
}

fn sha256(path: &Path) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let (mut hash, mut chunk) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        match file.read(&mut chunk)? {
            0 => break,
            n => hash.update(&chunk[..n]),
        }
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn unpack(packed: &Path, to: &Path) -> io::Result<()> {
    use sevenz_rust2::{ArchiveReader, Password};
    let mut reader = ArchiveReader::open(packed, Password::empty()).map_err(io::Error::other)?;
    let write = |entry: &sevenz_rust2::ArchiveEntry, data: &mut dyn io::Read| {
        let name = Path::new(entry.name());
        let own = |c| matches!(c, std::path::Component::Normal(_));
        if !name.components().all(own) {
            return Ok(true);
        }
        let path = to.join(name);
        if entry.is_directory() {
            std::fs::create_dir_all(&path)?;
            return Ok(true);
        }
        std::fs::create_dir_all(path.parent().unwrap_or(to))?;
        io::copy(data, &mut std::fs::File::create(&path)?)?;
        // Box64 starts only what may be run.
        #[cfg(unix)]
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
        Ok(true)
    };
    reader.for_each_entries(write).map_err(io::Error::other)
}

/// The links an archive does not keep: Wine's drives, and its libraries, which are the prefix's.
fn link(dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let drives = dir.join("prefix/dosdevices");
        std::fs::create_dir_all(&drives)?;
        std::fs::create_dir_all(dir.join("tmp"))?;
        symlink("../drive_c", drives.join("c:"))?;
        symlink("/", drives.join("z:"))?;
        symlink(
            "../../../prefix/drive_c/windows/system32",
            dir.join("wine/lib/wine/x86_64-windows"),
        )?;
    }
    Ok(())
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
        // A plugin's threads count on a PC's order of memory writes, and its sums on a PC's rounding: without these its
        // sound can come out broken.
        .env("BOX64_DYNAREC_STRONGMEM", "1")
        .env("BOX64_DYNAREC_FASTROUND", "0")
        .env("BOX64_DYNAREC_FASTNAN", "0")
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

/// Starts the songs' process ahead of the first plugin, which would wait for it.
pub fn warm() {
    if installed() {
        std::thread::spawn(|| {
            if let Err(why) = running(&PLAYING) {
                eprintln!("{why}");
            }
        });
    }
}

/// Loads plugin file `path` to see what is in it.
pub fn scan(path: &Path, format: Format) -> Result<Arc<Remote>, (Status, String)> {
    let bridge = running(&SCANNING).map_err(|why| (Status::Untried, why))?;
    bridge.load(path, format).map_err(|why| {
        let status = match bridge.alive() {
            true => Status::Error,
            false => Status::Crashed,
        };
        (status, why)
    })
}

/// The scan is over: its process goes.
pub fn scanned() {
    *SCANNING.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The published runtime, downloaded and unpacked as on a phone: into `WL_BRIDGED_RUNTIME`.
    #[test]
    #[ignore = "downloads the runtime"]
    fn the_runtime_installs() {
        install().unwrap();
        let dir = dir().unwrap();
        for file in ["box64", "wl-bridge.exe", "wine/bin/wine", MARK] {
            assert!(dir.join(file).is_file(), "{file}");
        }
        let linked = dir.join("wine/lib/wine/x86_64-windows/ntdll.dll");
        assert!(linked.is_file(), "the libraries' link");
        assert!(dir.join("prefix/dosdevices/c:/windows").is_dir());
    }
}
