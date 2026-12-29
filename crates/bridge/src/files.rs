//! Which files are Windows plugins a 64-bit Wine can load, told from the files alone.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use os_host::Format;

/// Folders in folders are searched this deep.
const MAX_DEPTH: u32 = 8;

/// The plugin files in `folders`: `.clap` and `.vst3` files and folders with a 64-bit Windows part, and libraries that
/// export VST 2's entry.
pub fn discover(folders: &[PathBuf]) -> Vec<(PathBuf, Format)> {
    let mut found = Vec::new();
    let mut stack: Vec<_> = folders.iter().rev().map(|f| (f.clone(), 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect();
        entries.sort();
        for path in entries {
            let ext = path.extension().unwrap_or_default();
            let format = match ext.to_string_lossy().to_lowercase().as_str() {
                "vst3" => Some(Format::Vst3),
                "clap" => Some(Format::Clap),
                "dll" => Some(Format::Vst2),
                _ => None,
            };
            match format {
                Some(format) if module(&path, format).is_some() => found.push((path, format)),
                None if depth < MAX_DEPTH && path.is_dir() => stack.push((path, depth + 1)),
                _ => {}
            }
        }
    }
    found.dedup();
    found
}

/// The library in plugin `path`, itself or in its `Contents/x86_64-win`, if it is 64-bit Windows code of `format`.
pub fn module(path: &Path, format: Format) -> Option<PathBuf> {
    let file = if path.is_dir() {
        let inside = std::fs::read_dir(path.join("Contents/x86_64-win")).ok()?;
        (inside.flatten().map(|e| e.path())).find(|p| p.extension().is_some_and(|e| e == "vst3"))?
    } else {
        path.to_owned()
    };
    let exports = exports(&file)?;
    let entry = |names: &[&str]| exports.iter().any(|e| names.contains(&&**e));
    let is = match format {
        Format::Vst3 => entry(&["GetPluginFactory"]),
        Format::Clap => entry(&["clap_entry"]),
        _ => entry(&["VSTPluginMain", "main"]),
    };
    is.then_some(file)
}

/// The names a 64-bit x86 Windows library exports; `None` for any other file.
fn exports(path: &Path) -> Option<Vec<String>> {
    let mut file = File::open(path).ok()?;
    let mut at = |from: u64, len: usize| -> Option<Vec<u8>> {
        file.seek(SeekFrom::Start(from)).ok()?;
        let mut data = vec![0; len];
        file.read_exact(&mut data).ok()?;
        Some(data)
    };
    let u32_of = |d: &[u8], i: usize| Some(u32::from_le_bytes(d.get(i..i + 4)?.try_into().ok()?));
    let u16_of = |d: &[u8], i: usize| Some(u16::from_le_bytes(d.get(i..i + 2)?.try_into().ok()?));
    let dos = at(0, 64)?;
    if !dos.starts_with(b"MZ") {
        return None;
    }
    let pe = u64::from(u32_of(&dos, 60)?);
    let head = at(pe, 24)?;
    // x86-64 code.
    if !head.starts_with(b"PE\0\0") || u16_of(&head, 4)? != 0x8664 {
        return None;
    }
    let (sections, optional) = (u16_of(&head, 6)? as usize, u16_of(&head, 20)? as usize);
    let options = at(pe + 24, optional)?;
    if u16_of(&options, 0)? != 0x20B {
        return None;
    }
    let table = at(pe + 24 + optional as u64, 40 * sections)?;
    let place = |rva: u32| {
        table.chunks_exact(40).find_map(|s| {
            let (size, from) = (u32_of(s, 16)?.max(u32_of(s, 8)?), u32_of(s, 12)?);
            let inside = (from..from.checked_add(size)?).contains(&rva);
            inside.then(|| u64::from(rva - from) + u64::from(u32_of(s, 20).unwrap_or(0)))
        })
    };
    let directory = at(place(u32_of(&options, 112)?)?, 40)?;
    let count = (u32_of(&directory, 24)? as usize).min(65_536);
    let names = at(place(u32_of(&directory, 32)?)?, 4 * count)?;
    let name = |i: usize| {
        let text = at(place(u32_of(&names, 4 * i)?)?, 64).or_else(|| Some(Vec::new()))?;
        let end = text.iter().position(|&b| b == 0)?;
        Some(String::from_utf8_lossy(&text[..end]).into_owned())
    };
    Some((0..count).filter_map(name).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_windows_plugins_are_found() {
        let dir = std::env::temp_dir().join(format!("wl-bridge-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("In/Deep.vst3/Contents/x86_64-win")).unwrap();
        std::fs::write(dir.join("Not.dll"), b"MZ and nothing else").unwrap();
        std::fs::write(dir.join("Linux.vst3"), b"\x7FELF").unwrap();
        std::fs::write(
            dir.join("In/Deep.vst3/Contents/x86_64-win/Deep.vst3"),
            b"MZ",
        )
        .unwrap();
        assert_eq!(discover(&[dir.clone()]), []);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
