//! The presets the plugins themselves bring, as files (WL Studio): `VSTS/<plugin>/Presets/<preset>.wlpreset` in the user
//! folder, one for each of a plugin's programs, written once the plugin has run and told their names; and copies of the
//! `.vstpreset` files its installer put where VST3 presets go. So the preset picker and the PC interface's browser list
//! them as any other file, and the user can put `.vstpreset`, `.fxp` and `.fxb` files there.

use std::path::{Path, PathBuf};

use super::ProjectFiles;
use crate::plugins::Presets;

/// The user folder's folder of the plugins' presets, and each plugin's folder of them.
pub const VSTS_FOLDER: &str = "VSTS";
pub const PLUGIN_PRESETS: &str = "Presets";
/// A plugin's own preset, by its number.
pub const WLPRESET_EXT: &str = "wlpreset";
/// What a plugin module's picker lists beside its own presets.
pub const PLUGIN_EXTS: [&str; 5] = [super::PRESET_EXT, WLPRESET_EXT, "vstpreset", "fxp", "fxb"];
/// The first line of a [`WLPRESET_EXT`].
const HEAD: &str = "WL Studio plugin preset";

/// Whether `path` is a preset of a plugin's that is no preset of ours.
pub fn is_plugin_preset(path: &Path) -> bool {
    (path.extension().and_then(|e| e.to_str()))
        .is_some_and(|e| PLUGIN_EXTS[1..].iter().any(|p| e.eq_ignore_ascii_case(p)))
}

/// `name` as a file or folder may be called.
fn file_name(name: &str) -> String {
    let forbidden =
        |c: char| crate::ui::main_menu::library::FORBIDDEN.contains(c) || c.is_control();
    let name = name.replace(forbidden, "_");
    let name = name.trim().trim_end_matches('.').trim();
    match name.is_empty() {
        true => "_".into(),
        false => name.chars().take(80).collect(),
    }
}

/// The plugin (`format:id`) and the number of the preset a [`WLPRESET_EXT`] file holds.
pub fn read(bytes: &[u8]) -> Option<(String, usize)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.lines();
    if lines.next()? != HEAD {
        return None;
    }
    Some((lines.next()?.to_owned(), lines.next()?.parse().ok()?))
}

/// The state in a preset file of a plugin's maker, as a plugin of `format` takes it: a `.vstpreset` as it is, what a
/// `.fxp` or `.fxb` holds as FL Studio keeps a VST2 plugin's.
pub fn state(format: &str, bytes: &[u8]) -> Result<Vec<u8>, String> {
    let kind = |magic: &[u8]| bytes.starts_with(magic);
    match format {
        "vst3" if kind(b"VST3") => Ok(bytes.to_vec()),
        "vst2" if kind(b"CcnK") => {
            fx(bytes).ok_or_else(|| "This kind of preset can't be read.".into())
        }
        _ => Err("The preset is for another kind of plugin.".into()),
    }
}

/// An `.fxp` of param values, or an `.fxb` of the plugin's own chunk: everything in them is big-endian.
fn fx(bytes: &[u8]) -> Option<Vec<u8>> {
    let int =
        |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize);
    // -9, the kind, -2, the chunk's size, eight zeros.
    let head = |kind: u8, size: usize| {
        let mut out = (-9i32).to_le_bytes().to_vec();
        out.push(kind);
        out.extend((-2i32).to_le_bytes());
        out.extend((size as u32).to_le_bytes());
        out.extend([0; 8]);
        out
    };
    match bytes.get(8..12)? {
        b"FxCk" => {
            let count = int(24)?;
            let values = bytes.get(56..56 + count.checked_mul(4)?)?;
            let mut out = head(4, 0);
            out.extend((count as u32).to_le_bytes());
            for v in values.as_chunks::<4>().0 {
                out.extend(v.iter().rev());
            }
            Some(out)
        }
        b"FBCh" => {
            let size = int(156)?;
            let mut out = head(12, size);
            out.extend(bytes.get(160..160 + size)?);
            Some(out)
        }
        _ => None,
    }
}

impl ProjectFiles {
    /// `VSTS`, where there is a user folder.
    pub fn vsts_dir(&self) -> Option<PathBuf> {
        Some(self.user_dir()?.join(VSTS_FOLDER))
    }

    /// `VSTS/<name>/Presets`.
    pub fn plugin_presets_dir(&self, name: &str) -> Option<PathBuf> {
        let folder = self.vsts_dir()?.join(file_name(name));
        Some(folder.join(PLUGIN_PRESETS))
    }

    /// Makes each installed plugin's folder, so that the browser lists it; an empty one of a plugin that is gone goes.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn make_plugin_folders<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        let dirs: Vec<PathBuf> = (names.into_iter())
            .filter_map(|name| self.plugin_presets_dir(name))
            .collect();
        for dir in dirs.iter().filter(|dir| !dir.exists()) {
            let _ = std::fs::create_dir_all(dir);
        }
        let all = self.vsts_dir().and_then(|dir| std::fs::read_dir(dir).ok());
        for folder in all.into_iter().flatten().flatten().map(|e| e.path()) {
            let presets = folder.join(PLUGIN_PRESETS);
            // Only an empty folder is taken away.
            if !dirs.contains(&presets) && std::fs::remove_dir(&presets).is_ok() {
                let _ = std::fs::remove_dir(&folder);
            }
        }
        self.library_changed();
    }

    /// Writes what plugin `presets` brings into its folder, where it is not there as it is now.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn keep_plugin_presets(&mut self, presets: &Presets) {
        let Some(dir) = self.plugin_presets_dir(&presets.folder) else {
            return;
        };
        if let Err(err) = write(&dir, presets) {
            eprintln!("plugins: the presets of {}: {err}", presets.folder);
        }
        for file in installed(&presets.vendor, &presets.name) {
            let there = file.file_name().map(|name| dir.join(name));
            if let Some(there) = there.filter(|t| !t.exists()) {
                let _ = std::fs::copy(file, there);
            }
        }
        self.library_changed();
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write(dir: &Path, presets: &Presets) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let digits = presets.names.len().to_string().len().max(2);
    let files: Vec<(String, String)> = (presets.names.iter().enumerate())
        .map(|(i, name)| {
            // A name that is only a number says no more than the preset's own.
            let named = name.chars().any(char::is_alphabetic);
            let name = if named { name.as_str() } else { "Preset" };
            let file = format!("{:0digits$} {}.{WLPRESET_EXT}", i + 1, file_name(name));
            (file, format!("{HEAD}\n{}\n{i}\n", presets.uid))
        })
        .collect();
    let ours: Vec<_> = (std::fs::read_dir(dir)?.flatten())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == WLPRESET_EXT))
        .collect();
    let same = ours.len() == files.len()
        && (files.iter()).all(|(name, text)| {
            std::fs::read(dir.join(name)).is_ok_and(|held| held == text.as_bytes())
        });
    if same {
        return Ok(());
    }
    for old in ours {
        std::fs::remove_file(old)?;
    }
    for (name, text) in files {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(())
}

/// The `.vstpreset` files of plugin `name` of `vendor`, where a system keeps VST3 presets.
#[cfg(not(target_arch = "wasm32"))]
fn installed(vendor: &str, name: &str) -> Vec<PathBuf> {
    let var = |v: &str| std::env::var_os(v).map(PathBuf::from);
    let bases = [
        var("USERPROFILE").map(|h| h.join("Documents/VST3 Presets")),
        var("APPDATA").map(|h| h.join("VST3 Presets")),
        var("PROGRAMDATA").map(|h| h.join("VST3 Presets")),
        var("HOME").map(|h| h.join(".vst3/presets")),
    ];
    let mut found = Vec::new();
    let mut folders: Vec<PathBuf> = (bases.into_iter().flatten())
        .map(|base| base.join(file_name(vendor)).join(file_name(name)))
        .collect();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("vstpreset"))
            {
                found.push(path);
            }
            if found.len() > 2000 {
                return found;
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vst2_preset_file_is_the_state_a_plugin_takes() {
        let mut fxp = b"CcnK\0\0\0\x40FxCk\0\0\0\x01abcd\0\0\0\x01\0\0\0\x02".to_vec();
        fxp.extend([0; 28]);
        fxp.extend(0.5f32.to_be_bytes());
        fxp.extend(1f32.to_be_bytes());
        let state = state("vst2", &fxp).unwrap();
        assert_eq!(state[4], 4);
        assert_eq!(state[21..25], 2u32.to_le_bytes());
        assert_eq!(state[25..29], 0.5f32.to_le_bytes());
        assert!(super::state("vst3", &fxp).is_err());
    }

    #[test]
    fn a_plugins_presets_become_files_and_read_back() {
        let dir = std::env::temp_dir().join(format!("wl-presets-{}", std::process::id()));
        let mut presets = Presets {
            uid: "vst3:0123".into(),
            folder: "Synth: 1".into(),
            name: "Synth: 1".into(),
            vendor: "Someone".into(),
            names: vec!["Warm / Pad".into(), "2".into(), "Bass.".into()],
        };
        write(&dir, &presets).unwrap();
        std::fs::write(dir.join("Mine.vstpreset"), b"x").unwrap();
        let list = || {
            let mut names: Vec<_> = (std::fs::read_dir(&dir).unwrap().flatten())
                .map(|e| e.file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        let want = [
            "01 Warm _ Pad.wlpreset",
            "02 Preset.wlpreset",
            "03 Bass.wlpreset",
            "Mine.vstpreset",
        ];
        assert_eq!(list(), want);
        let bytes = std::fs::read(dir.join(want[2])).unwrap();
        assert_eq!(read(&bytes), Some(("vst3:0123".into(), 2)));
        // Fewer in a newer version: the old ones go, the user's stay.
        presets.names.truncate(1);
        write(&dir, &presets).unwrap();
        assert_eq!(list(), [want[0], want[3]]);
        assert!(
            is_plugin_preset(Path::new("a/B.VSTPRESET"))
                && !is_plugin_preset(Path::new("a.flmpst"))
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
}
