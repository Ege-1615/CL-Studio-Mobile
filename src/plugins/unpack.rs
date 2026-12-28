//! `Download Plugin` (WL Studio): unpacks a plugin's setup program into a folder. Nothing in the setup is run: its files
//! are read out of it, whichever tool made it (Inno Setup, NSIS, Windows Installer, a self-extracting `.7z`, `.zip` or
//! `.cab`), or out of a plain archive, and a setup inside an archive is unpacked in turn. What the setup would do
//! besides copying files (registry entries, a licence, a runtime) is not done.
//!
//! The setup is a stranger's file: each name is made one that stays inside the folder ([`inside`]), and the files are
//! limited in number and in all ([`Out`]).

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The most files taken from a setup, and the most bytes in all.
const MAX_FILES: usize = 50_000;
const MAX_BYTES: u64 = 16 << 30;
/// The largest setup read whole, which NSIS's needs: a phone has little memory to spare.
const MAX_WHOLE: u64 = if cfg!(target_os = "android") {
    600 << 20
} else {
    3 << 30
};
/// The most an unpacked NSIS stream may take in memory.
const MAX_STREAM: usize = MAX_WHOLE as usize;
/// Setups inside archives inside … are followed this deep.
const MAX_DEPTH: usize = 3;

/// What a setup gave.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Unpacked {
    pub dir: PathBuf,
    /// The files, by their path in `dir`.
    pub files: Vec<PathBuf>,
}

/// The plugin files of a list, as a scan finds them (a `.vst3` folder counts once).
pub fn plugins(files: &[PathBuf]) -> usize {
    let mut found: Vec<PathBuf> = (files.iter())
        .filter_map(|file| {
            let parts: Vec<_> = file.components().collect();
            let bundle = parts.iter().position(|part| {
                let name = part.as_os_str().to_string_lossy().to_ascii_lowercase();
                name.ends_with(".vst3") || name.ends_with(".clap")
            });
            match bundle {
                Some(at) => Some(parts[..=at].iter().collect()),
                None => (ext(file) == "dll").then(|| file.clone()),
            }
        })
        .collect();
    found.sort();
    found.dedup();
    found.len()
}

fn ext(path: &Path) -> String {
    (path.extension().unwrap_or_default().to_string_lossy()).to_ascii_lowercase()
}

/// Unpacks the setup or archive `file`, called `name`, into a folder of its own in `parent`. A folder an earlier
/// unpacking of that name left is replaced once this one is done.
pub fn unpack(file: &Path, name: &str, parent: &Path) -> Result<Unpacked, String> {
    let stem = Path::new(name).file_stem().unwrap_or_default();
    let folder = clean(&stem.to_string_lossy());
    let folder = if folder.is_empty() {
        "Plugin".into()
    } else {
        folder
    };
    let (dir, staging) = (parent.join(&folder), parent.join(format!(".{folder}.part")));
    let at = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| at(&staging, e))?;
    let mut out = Out {
        dir: staging.clone(),
        files: Vec::new(),
        bytes: 0,
    };
    let done = (open(file, &mut out, 0)).and_then(|()| match out.files.is_empty() {
        true => Err(UNKNOWN.to_owned()),
        false => Ok(()),
    });
    if let Err(err) = done {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(err);
    }
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| at(&dir, e))?;
    }
    std::fs::rename(&staging, &dir).map_err(|e| at(&dir, e))?;
    Ok(Unpacked {
        dir,
        files: out.files,
    })
}

/// The unpacking under way, and what the last one gave, until the app takes it.
static JOB: Mutex<Job> = Mutex::new(Job::None);

#[derive(Default)]
enum Job {
    #[default]
    None,
    /// The system's file dialog is open, or the setup unpacks.
    Running,
    Done(String, Result<Unpacked, String>),
}

fn set(job: Job) {
    *JOB.lock().unwrap_or_else(|e| e.into_inner()) = job;
}

/// The setup program last picked, where it can be run (Windows).
static SETUP: Mutex<Option<PathBuf>> = Mutex::new(None);
/// How the setup that [`run`] started ended, until the app takes it.
static RAN: Mutex<Option<Result<(), String>>> = Mutex::new(None);

/// The setup program last picked, if Windows can run it: some do more than copy files, and some no unpacker opens.
pub fn runnable() -> Option<PathBuf> {
    let setup = SETUP.lock().unwrap_or_else(|e| e.into_inner()).clone();
    setup.filter(|f| cfg!(windows) && ["exe", "msi"].contains(&&*ext(f)))
}

/// Runs the user's own setup program `setup` as Windows does from its folder, which asks for the administrator's leave
/// where it needs it, on a thread of its own ([`take_ran`]).
pub fn run(setup: PathBuf, ctx: eframe::egui::Context) {
    std::thread::spawn(move || {
        let ended = start(&setup)
            .and_then(|mut child| child.wait())
            .map(drop)
            .map_err(|e| format!("{}: {e}", setup.display()));
        *RAN.lock().unwrap_or_else(|e| e.into_inner()) = Some(ended);
        ctx.request_repaint();
    });
}

/// How the setup [`run`] started ended, once.
pub fn take_ran() -> Option<Result<(), String>> {
    RAN.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// `start /wait` opens it as Explorer would; a program started straight would fail where it needs an administrator.
#[cfg(windows)]
fn start(setup: &Path) -> io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("cmd");
    // The path in the environment, delayed: nothing in its name is read as a command.
    cmd.raw_arg(r#"/V:ON /D /C start "" /WAIT "!WL_SETUP!""#)
        .env("WL_SETUP", setup)
        .current_dir(setup.parent().unwrap_or(Path::new(".")))
        .creation_flags(0x0800_0000)
        .spawn()
}

#[cfg(not(windows))]
fn start(_: &Path) -> io::Result<std::process::Child> {
    Err(io::Error::other("Setups run in Windows."))
}

pub fn running() -> bool {
    matches!(*JOB.lock().unwrap_or_else(|e| e.into_inner()), Job::Running)
}

/// The setup unpacked since the last call: its name, and what it gave.
pub fn take() -> Option<(String, Result<Unpacked, String>)> {
    let mut job = JOB.lock().unwrap_or_else(|e| e.into_inner());
    match std::mem::take(&mut *job) {
        Job::Done(name, result) => Some((name, result)),
        other => {
            *job = other;
            None
        }
    }
}

/// Asks for a setup with the system's file dialog and unpacks it into a folder in `parent` on a thread of its own;
/// `ctx` shows a frame once it is done ([`take`]).
pub fn pick(parent: PathBuf, ctx: eframe::egui::Context) {
    if running() {
        return;
    }
    set(Job::Running);
    // `copied`: the pick is the app's own copy, which goes once it is unpacked.
    let start = move |picked: Option<Result<PathBuf, String>>, copied: bool| {
        let Some(picked) = picked else {
            set(Job::None);
            return ctx.request_repaint();
        };
        *SETUP.lock().unwrap_or_else(|e| e.into_inner()) =
            picked.as_ref().ok().filter(|_| !copied).cloned();
        let unpacked = std::thread::Builder::new().spawn(move || {
            let name = picked.as_ref().map_or(String::new(), |p| {
                p.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            });
            let result = picked.and_then(|file| {
                // A damaged setup that makes a reader panic is an error too.
                let read = std::panic::catch_unwind(|| unpack(&file, &name, &parent));
                if copied {
                    let _ = std::fs::remove_file(&file);
                }
                read.unwrap_or_else(|_| Err("The setup is damaged.".into()))
            });
            set(Job::Done(name, result));
            ctx.request_repaint();
        });
        if let Err(err) = unpacked {
            set(Job::Done(String::new(), Err(err.to_string())));
        }
    };
    #[cfg(target_os = "android")]
    crate::android::pick_document(crate::project_files::MAX_IMPORT_BYTES, move |p| {
        start(p, true)
    });
    #[cfg(target_os = "ios")]
    crate::ios::pick(false, move |p| start(p, true));
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    start(
        rfd::FileDialog::new()
            .add_filter("Setup", &["exe", "msi", "zip", "7z", "cab"])
            .pick_file()
            .map(Ok),
        false,
    );
}

/// The folder in the user folder that setups are unpacked into.
pub const FOLDER: &str = "Plugins";

const UNKNOWN: &str = "WL Studio can't unpack this file. It opens setups made with Inno Setup, NSIS and Windows \
                       Installer (.msi), and .zip, .7z and .cab archives.";

/// Where the files go.
struct Out {
    dir: PathBuf,
    files: Vec<PathBuf>,
    bytes: u64,
}

impl Out {
    /// Writes the file a setup calls `name`. A second one of a name already written (the 32-bit and the 64-bit build of
    /// a plugin, for one) goes into a folder `2`, `3` …
    fn put(&mut self, name: &str, data: &mut dyn Read) -> Result<(), String> {
        let inner = inside(name);
        if inner.as_os_str().is_empty() {
            return Ok(());
        }
        if self.files.len() >= MAX_FILES {
            return Err("too many files in it".into());
        }
        let mut rel = inner.clone();
        let mut copy = 2;
        while self.dir.join(&rel).exists() {
            rel = Path::new(&copy.to_string()).join(&inner);
            copy += 1;
        }
        let path = self.dir.join(&rel);
        let failed = |e: io::Error| format!("{name}: {e}");
        std::fs::create_dir_all(path.parent().expect("in the folder")).map_err(failed)?;
        let mut file = File::create(&path).map_err(failed)?;
        let room = MAX_BYTES - self.bytes;
        let n = io::copy(&mut data.take(room + 1), &mut file).map_err(failed)?;
        if n > room {
            return Err("it unpacks to too much".into());
        }
        file.flush().map_err(failed)?;
        self.bytes += n;
        self.files.push(rel);
        Ok(())
    }
}

/// One part of a path, without what a file name may not hold on any system.
fn clean(part: &str) -> String {
    let part: String = (part.chars())
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '|' | '?' | '*' | '/' | '\\' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(120)
        .collect();
    let part = part.trim_matches([' ', '.']).to_owned();
    // Windows' device names.
    let stem = part
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let numbered = ["COM", "LPT"]
        .iter()
        .any(|d| stem.starts_with(d) && stem.len() == 4);
    match numbered || ["CON", "PRN", "AUX", "NUL"].contains(&&*stem) {
        true => format!("_{part}"),
        false => part,
    }
}

/// The path in the folder of what a setup calls `name`: a setup's own constants (`{app}`, `{cf64}`, `$INSTDIR`) are
/// folders of that name, but the one it installs to, which is the folder itself; `..`, drives and roots are left out.
fn inside(name: &str) -> PathBuf {
    let parts = name.split(['/', '\\']);
    parts
        .enumerate()
        .filter_map(|(i, part)| {
            let part = match part.trim_matches(['{', '}', '$']) {
                own if i == 0 && ["app", "INSTDIR", "OUTDIR"].contains(&own) => return None,
                // `{code:GetVst3Dir|C:\…}`, `{commoncf64}`.
                part => part,
            };
            let part = clean(part);
            let drive = i == 0 && part.len() == 2 && part.ends_with('_');
            (!part.is_empty() && !drive).then_some(part)
        })
        .collect()
}

/// Unpacks `path` by what it holds, whatever its name says.
fn open(path: &Path, out: &mut Out, depth: usize) -> Result<(), String> {
    let failed = |e: io::Error| format!("could not read the file: {e}");
    let mut file = File::open(path).map_err(failed)?;
    let mut head = [0; 8];
    let n = file.read(&mut head).map_err(failed)?;
    file.rewind().map_err(failed)?;
    let from = out.files.len();
    match &head[..n] {
        [b'P', b'K', 3, 4, ..] => zip(BufReader::new(file), out)?,
        [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C, ..] => seven_zip(file, out)?,
        [b'M', b'S', b'C', b'F', ..] => {
            cabinet(BufReader::new(file), out, &|name| name.to_owned())?
        }
        [0xD0, 0xCF, 0x11, 0xE0, ..] => windows_installer(file, out)?,
        [b'R', b'a', b'r', b'!', ..] => {
            return Err(
                "WL Studio can't open .rar files: unpack it, then pick what is in it.".into(),
            );
        }
        [b'M', b'Z', ..] => return program(file, out),
        _ => return Err(UNKNOWN.into()),
    }
    if depth < MAX_DEPTH {
        nested(out, from, depth);
    }
    Ok(())
}

/// The setups among the files an archive gave from `from` on: each that unpacks is replaced by what is in it, in a
/// folder of its name. An archive that holds plugins is taken as it is.
fn nested(out: &mut Out, from: usize, depth: usize) {
    if plugins(&out.files[from..]) > 0 {
        return;
    }
    let setups: Vec<PathBuf> = (out.files[from..].iter())
        .filter(|f| ["exe", "msi", "zip", "7z"].contains(&&*ext(f)))
        .cloned()
        .collect();
    for setup in setups {
        let (path, folder) = (out.dir.join(&setup), setup.with_extension(""));
        let mut inner = Out {
            dir: out.dir.join(&folder),
            files: Vec::new(),
            bytes: out.bytes,
        };
        if inner.dir.exists() || std::fs::create_dir_all(&inner.dir).is_err() {
            continue;
        }
        if open(&path, &mut inner, depth + 1).is_ok() && !inner.files.is_empty() {
            out.bytes = inner.bytes;
            out.files.retain(|f| *f != setup);
            out.files.extend(inner.files.iter().map(|f| folder.join(f)));
            let _ = std::fs::remove_file(path);
        } else {
            let _ = std::fs::remove_dir_all(&inner.dir);
        }
    }
}

/// A setup program: Inno Setup's, NSIS's, or one with an archive after its own code.
fn program(mut file: File, out: &mut Out) -> Result<(), String> {
    match inno(&file, out) {
        Some(result) => return result,
        None => file.rewind().map_err(|e| e.to_string())?,
    }
    let size = file.metadata().map_or(0, |m| m.len());
    if size > MAX_WHOLE {
        return Err("This setup is too large to unpack here.".into());
    }
    let mut bytes = Vec::with_capacity(size as usize);
    file.read_to_end(&mut bytes)
        .map_err(|e| format!("could not read the file: {e}"))?;
    if let Some(result) = nsis(&bytes, out) {
        return result;
    }
    // After the program: the first archive that opens.
    let marks: [&[u8]; 3] = [
        b"7z\xBC\xAF\x27\x1C",
        b"MSCF\0\0\0\0",
        b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1",
    ];
    for at in 512..bytes.len().saturating_sub(8) {
        let Some(mark) = marks.iter().position(|m| bytes[at..].starts_with(m)) else {
            continue;
        };
        let inner = Cursor::new(&bytes[at..]);
        let opened = match mark {
            0 => seven_zip(inner, out),
            1 => cabinet(inner, out, &|name| name.to_owned()),
            _ => windows_installer(inner, out),
        };
        if opened.is_ok() && !out.files.is_empty() {
            return Ok(());
        }
    }
    // A zip counts its places from its own start or from the program's.
    let zipped = (bytes.windows(4)).position(|w| w == b"PK\x03\x04");
    for at in [Some(0), zipped].into_iter().flatten() {
        if zip(Cursor::new(&bytes[at..]), out).is_ok() && !out.files.is_empty() {
            return Ok(());
        }
    }
    Err(UNKNOWN.into())
}

/// `None`: not Inno Setup's.
fn inno(file: &File, out: &mut Out) -> Option<Result<(), String>> {
    let mut setup = inno::Inno::new(BufReader::new(file)).ok()?;
    let mut read = || {
        let mut files = setup.streaming_files(|_| true);
        while let Some(next) = files.next() {
            let (entry, mut data) = next.map_err(|e| {
                format!("This setup can't be unpacked (it may need a password): {e}")
            })?;
            let name = entry.file().destination().unwrap_or_default().to_owned();
            // The uninstaller's own entry has no name.
            if !name.is_empty() {
                out.put(&name, &mut data)?;
            }
        }
        Ok(())
    };
    Some(read())
}

/// `None`: not NSIS's.
fn nsis(bytes: &[u8], out: &mut Out) -> Option<Result<(), String>> {
    let setup = (nsis::NsisInstaller::builder(bytes))
        .max_decompressed_size(MAX_STREAM)
        .parse()
        .ok()?;
    let mut read = || {
        for file in setup.files() {
            let damaged = |e| format!("This setup can't be unpacked: {e}");
            let file = file.map_err(damaged)?;
            let name = file.dest_path().map_err(damaged)?.to_path();
            // Its pages' own pictures and plugins.
            if name.starts_with("_plugins/") && !name.to_ascii_lowercase().ends_with(".7z") {
                continue;
            }
            let data = file.decompress().map_err(damaged)?;
            out.put(&name, &mut &data[..])?;
        }
        Ok(())
    };
    Some(read())
}

fn seven_zip(file: impl Read + Seek, out: &mut Out) -> Result<(), String> {
    use sevenz_rust2::{ArchiveReader, Password};
    let damaged = |e| format!("The .7z archive can't be unpacked: {e}");
    let mut archive = ArchiveReader::new(file, Password::empty()).map_err(damaged)?;
    let mut failed = None;
    archive
        .for_each_entries(|entry, data| {
            if !entry.is_directory()
                && let Err(err) = out.put(entry.name(), data)
            {
                failed = Some(err);
                return Ok(false);
            }
            Ok(true)
        })
        .map_err(damaged)?;
    failed.map_or(Ok(()), Err)
}

fn zip(mut file: impl Read + Seek, out: &mut Out) -> Result<(), String> {
    let damaged = |e: String| format!("The .zip archive can't be unpacked: {e}");
    let listed = crate::zip::scan(&mut file, MAX_BYTES).map_err(|e| damaged(e.to_string()))?;
    for entry in listed {
        let mut data = crate::zip::stream(&mut file, &entry).map_err(|e| damaged(e.to_string()))?;
        out.put(&entry.path, &mut data)?;
    }
    Ok(())
}

/// Each file of a cabinet, under what `named` makes of its name.
fn cabinet(
    file: impl Read + Seek,
    out: &mut Out,
    named: &dyn Fn(&str) -> String,
) -> Result<(), String> {
    let damaged = |e: io::Error| format!("The cabinet can't be unpacked: {e}");
    let mut cabinet = cab::Cabinet::new(file).map_err(damaged)?;
    let names: Vec<String> = (cabinet.folder_entries())
        .flat_map(|folder| folder.file_entries().map(|f| f.name().to_owned()))
        .collect();
    for name in names {
        let mut data = cabinet.read_file(&name).map_err(damaged)?;
        out.put(&named(&name), &mut data)?;
    }
    Ok(())
}

/// A Windows Installer package: its cabinets name the files by key, which its tables lead to their folders and names.
fn windows_installer(file: impl Read + Seek, out: &mut Out) -> Result<(), String> {
    use std::collections::HashMap;
    let damaged = |e: io::Error| format!("The .msi package can't be unpacked: {e}");
    let mut package = msi::Package::open(file).map_err(damaged)?;
    let mut table = |name: &str, columns: [&str; 3]| -> Result<Vec<[String; 3]>, String> {
        let select = msi::Select::table(name).columns(&columns);
        let rows = package.select_rows(select).map_err(damaged)?;
        let text = |row: &msi::Row, i: usize| row[i].as_str().unwrap_or_default().to_owned();
        Ok(rows
            .map(|row| std::array::from_fn(|i| text(&row, i)))
            .collect())
    };
    let folders: HashMap<String, (String, String)> =
        table("Directory", ["Directory", "Directory_Parent", "DefaultDir"])?
            .into_iter()
            .map(|[id, parent, name]| (id, (parent, name)))
            .collect();
    let components: HashMap<String, String> =
        table("Component", ["Component", "Directory_", "Component"])?
            .into_iter()
            .map(|[id, folder, _]| (id, folder))
            .collect();
    let files = table("File", ["File", "Component_", "FileName"])?;
    // `short|long`, and for a folder `target:source`.
    let long = |name: &str| name.rsplit('|').next().unwrap_or_default().to_owned();
    let folder = |id: &str| {
        let (mut parts, mut at) = (Vec::new(), id.to_owned());
        while let Some((parent, name)) = folders.get(&at).filter(|_| parts.len() < 32) {
            let name = long(name.split(':').next().unwrap_or_default());
            if name != "." && name != "SourceDir" {
                parts.push(name);
            }
            if *parent == at {
                break;
            }
            at.clone_from(parent);
        }
        parts.reverse();
        parts.join("/")
    };
    let paths: HashMap<String, String> = (files.into_iter())
        .map(|[key, component, name]| {
            let dir = components
                .get(&component)
                .map_or(String::new(), |d| folder(d));
            (key, format!("{dir}/{}", long(&name)))
        })
        .collect();
    let streams: Vec<String> = package.streams().collect();
    for stream in streams {
        let mut data = Vec::new();
        let read = package.read_stream(&stream).map_err(damaged)?;
        read.take(MAX_WHOLE)
            .read_to_end(&mut data)
            .map_err(damaged)?;
        if data.starts_with(b"MSCF") {
            let named = |key: &str| paths.get(key).cloned().unwrap_or_else(|| key.to_owned());
            cabinet(Cursor::new(data), out, &named)?;
        }
    }
    if out.files.is_empty() {
        return Err(
            "This .msi package keeps its files outside it, so there is nothing to unpack.".into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("wl-unpack-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fixture(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/setups")
            .join(name)
    }

    /// What unpacking `file` gives: each file by its path with `/`, in order, all of them there.
    fn listed(file: &Path, into: &Path) -> Result<Vec<String>, String> {
        let name = file.file_name().unwrap().to_string_lossy();
        let unpacked = unpack(file, &name, into)?;
        for f in &unpacked.files {
            assert!(unpacked.dir.join(f).is_file(), "{}", f.display());
        }
        let mut files: Vec<_> = (unpacked.files.iter())
            .map(|f| f.to_string_lossy().replace('\\', "/"))
            .collect();
        files.sort();
        Ok(files)
    }

    #[test]
    fn a_nsis_setup_gives_its_files_in_their_folders() {
        let dir = temp("nsis");
        let files = listed(&fixture("nsis.exe"), &dir).unwrap();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.contains(&"Synth64.dll".into()), "{files:?}");
        assert!(files.contains(&"Presets/Kick.wav".into()), "{files:?}");
        assert!(
            files.iter().any(|f| f.ends_with("VST3/Synth.vst3")),
            "{files:?}"
        );
        assert_eq!(
            std::fs::read(dir.join("nsis/Synth64.dll")).unwrap(),
            b"plugin 64"
        );
        assert_eq!(
            std::fs::read(dir.join("nsis/Presets/Kick.wav")).unwrap(),
            [b'w'; 3000]
        );
        // Again: in place of the first.
        assert_eq!(listed(&fixture("nsis.exe"), &dir).unwrap(), files);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn archives_and_a_setup_in_an_archive_unpack() {
        let dir = temp("archives");
        let files = listed(&fixture("s.7z"), &dir).unwrap();
        assert_eq!(files, ["Presets/Kick.wav", "Synth64.dll"]);
        assert_eq!(listed(&fixture("s.cab"), &dir).unwrap(), ["Synth.vst3"]);
        let files = listed(&fixture("s.msi"), &dir).unwrap();
        assert_eq!(files.len(), 1);
        assert!(files[0].ends_with("VST3/Synth.vst3"), "{files:?}");
        let files = listed(&fixture("nested.zip"), &dir).unwrap();
        assert_eq!(files.len(), 3, "{files:?}");
        assert!(files.contains(&"nsis/Synth64.dll".into()), "{files:?}");
        // A program with an archive after it.
        let sfx = [
            b"MZ".to_vec(),
            vec![0; 4000],
            std::fs::read(fixture("s.7z")).unwrap(),
        ]
        .concat();
        std::fs::write(dir.join("Sfx.exe"), sfx).unwrap();
        let files = listed(&dir.join("Sfx.exe"), &dir).unwrap();
        assert_eq!(files, ["Presets/Kick.wav", "Synth64.dll"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_no_setup_or_is_damaged_says_so_and_leaves_nothing() {
        let dir = temp("damaged");
        let whole = std::fs::read(fixture("nsis.exe")).unwrap();
        let half = [&whole[..whole.len() / 2], &[0; 64]].concat();
        for (name, bytes) in [
            ("a.exe", b"MZ and nothing else".to_vec()),
            ("b.exe", half),
            ("c.zip", b"PK\x03\x04 cut".to_vec()),
            ("d.7z", b"7z\xBC\xAF\x27\x1C cut".to_vec()),
            ("e.msi", b"\xD0\xCF\x11\xE0 cut".to_vec()),
            ("f.txt", b"text".to_vec()),
            ("g.exe", Vec::new()),
        ] {
            let file = dir.join(name);
            std::fs::write(&file, bytes).unwrap();
            let result = std::panic::catch_unwind(|| unpack(&file, name, &dir.join("out")));
            assert!(!matches!(result, Ok(Ok(_))), "{name}");
        }
        let left = std::fs::read_dir(dir.join("out")).unwrap().count();
        assert_eq!(left, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_stay_in_the_folder() {
        let at = |name| inside(name).to_string_lossy().replace('\\', "/");
        assert_eq!(at(r"{app}\Bin\Synth.dll"), "Bin/Synth.dll");
        assert_eq!(
            at(r"{commoncf64}\VST3\Synth.vst3"),
            "commoncf64/VST3/Synth.vst3"
        );
        assert_eq!(at(r"..\..\Windows\x.dll"), "Windows/x.dll");
        assert_eq!(at(r"C:\Windows\x.dll"), "Windows/x.dll");
        assert_eq!(at("/etc/passwd"), "etc/passwd");
        assert_eq!(at(r"{app}\con.txt\a:b?"), "_con.txt/a_b_");
        assert_eq!(at(r"{app}\"), "");
    }

    #[test]
    fn plugin_files_count_once_a_bundle() {
        let files = [
            "A.dll",
            "V/B.vst3/Contents/x86_64-win/B.vst3",
            "V/B.vst3/Contents/moduleinfo.json",
            "C.clap",
            "read.txt",
        ];
        assert_eq!(plugins(&files.map(PathBuf::from)), 3);
    }

    /// `WL_INNO=<dir with s.exe and locked.exe>`: Inno Setup's own, compiled from `tests/fixtures/setups/inno`.
    #[test]
    #[ignore]
    fn an_inno_setup_gives_its_files_in_their_folders() {
        let setups = PathBuf::from(std::env::var_os("WL_INNO").expect("WL_INNO"));
        let dir = temp("inno");
        let files = listed(&setups.join("inno.exe"), &dir).unwrap();
        println!("{files:?}");
        assert_eq!(files.len(), 4, "{files:?}");
        for file in [
            "Synth.dll",
            "2/Synth.dll",
            "Presets/Kick.wav",
            "commoncf64/VST3/Synth.vst3",
        ] {
            assert!(files.contains(&file.into()), "{file}: {files:?}");
        }
        assert_eq!(
            std::fs::read(dir.join("inno/Presets/Kick.wav")).unwrap(),
            [b'w'; 3000]
        );
        let locked = listed(&setups.join("locked.exe"), &dir).unwrap_err();
        println!("{locked}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
