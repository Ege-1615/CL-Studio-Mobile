//! The user's samples, for the drum view's sample picker: `Load Sample` in the drum row menu and the `+` add-drum
//! button.
//!
//! - Folders: `My Samples` and `My Recordings`, in the user folder, the one that holds the presets; and every other
//!   folder of the user folder but its bin (#191).
//! - File types: `Audio Wave` (`.wav`), `Lossless FLAC Audio` (`.flac`) and `Compressed Audio` (`.mp3`, `.ogg`)
//!   ([`SAMPLE_EXTS`]). `.m4a` is left out.
//!
//! [`ProjectFiles::sample_library`] lists them as [`ProjectFiles::preset_library`] lists presets: on disk on the
//! desktop, the copies this session kept on the web.

use std::io;
use std::path::{Path, PathBuf};

use super::{
    CHORD_SETS_FOLDER, DRUMSET_EXT, DRUMSETS_FOLDER, DWP_EXT, FLGSYNTH_EXT, FLMS_EXT, PRESET_EXT,
    PRESETS_FOLDER, Pick, ProjectFiles, RACK_EXT, RACKS_FOLDER, SAVE_FILE_FAILED, SF2_EXT, SFZ_EXT,
    SOUNDFONTS_FOLDER, UNKNOWN_TYPE,
};
use crate::ui::main_menu::library::RECENTLY_DELETED;
use crate::ui::main_menu::{SONGS_FOLDER, SongEntry, SongLibrary};

/// The user folders samples come from.
pub const SAMPLES_FOLDER: &str = "My Samples";
pub const RECORDINGS_FOLDER: &str = "My Recordings";
/// The audio files a drum pad takes, without the dot, matched without case.
pub const SAMPLE_EXTS: [&str; 4] = ["wav", "flac", "mp3", "ogg"];
/// The user folder MIDI files go to.
pub const MIDI_FOLDER: &str = "My MIDI";
/// The user folders instruments (DirectWave programs, `.dwp`) and audio renders go to.
pub const INSTRUMENTS_FOLDER: &str = "My Instruments";
pub const TRACKS_FOLDER: &str = "My Tracks";
/// The user folder's own folders, made at every start where they are missing ([`make_user_folders`]).
pub const MY_FOLDERS: [&str; 11] = [
    CHORD_SETS_FOLDER,
    DRUMSETS_FOLDER,
    INSTRUMENTS_FOLDER,
    MIDI_FOLDER,
    PRESETS_FOLDER,
    RACKS_FOLDER,
    RECORDINGS_FOLDER,
    SAMPLES_FOLDER,
    SONGS_FOLDER,
    SOUNDFONTS_FOLDER,
    TRACKS_FOLDER,
];
/// The flash after an `Import`.
pub const IMPORTED: &str = "Successfully imported";
/// A failed `Import` of a file of another type.
pub const UNSUPPORTED: &str = "File type not supported";
/// Any other failed `Import`.
pub const IMPORT_FAILED: &str = "Import failed";
/// The marker file the recordings folder holds, which keeps media scanners out.
const NOMEDIA: &str = ".nomedia";

impl ProjectFiles {
    /// The library the sample picker lists: the user folder holds [`SAMPLES_FOLDER`] and [`RECORDINGS_FOLDER`] (even
    /// before they exist) and its other folders but the bin, and each of those its folders and [`SAMPLE_EXTS`] files.
    /// Read-only.
    pub fn sample_library(&self) -> Box<dyn SongLibrary + '_> {
        Box::new(Samples(self))
    }

    /// The names of the folders right in the user folder `user`: on disk, or the ones this session's copies are in
    /// (the web). Hidden folders and links are left out.
    fn user_folders(&self, user: &Path) -> Vec<String> {
        let names: Vec<String> = if self.copies {
            let listed = self.user_copies.list(Some(user)).unwrap_or_default();
            (listed.into_iter().filter(|e| e.is_folder))
                .map(|e| e.name)
                .collect()
        } else {
            (std::fs::read_dir(user).into_iter().flatten().flatten())
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        };
        names.into_iter().filter(|n| !n.starts_with('.')).collect()
    }

    /// The pickers that list audio files offer `Import`: where this session keeps the files (the web) or the app's
    /// private storage holds them (Android), as nothing else puts audio there. The desktop's pickers list its folders.
    pub fn imports_audio(&self) -> bool {
        self.copies || cfg!(mobile)
    }

    /// `Import` in a picker that lists audio files: asks for one (the web's `<input type="file">`), which
    /// [`Self::update`] keeps in `dir`, the picker's own user folder ([`Self::audio_imported`]).
    pub fn import_audio(&mut self, dir: PathBuf) {
        self.import_dir = Some(dir);
        self.open_pick(Pick::Sample);
    }

    /// The DW Sampler picker's `Import` (issue #176): [`Self::import_audio`] of an audio file or a DW program (`.dwp`,
    /// `.sfz`), which the picker lists beside the audio and loads through the program readers.
    pub fn import_program(&mut self, dir: PathBuf) {
        self.import_dir = Some(dir);
        self.open_pick(Pick::Program);
    }

    /// The MIDI picker's `Import` (issue #113): [`Self::import_audio`] of a MIDI file, into [`MIDI_FOLDER`].
    pub fn import_midi(&mut self) {
        if let Some(dir) = self.user_dir().map(|u| u.join(MIDI_FOLDER)) {
            self.import_dir = Some(dir);
            self.open_pick(Pick::Midi);
        }
    }

    /// Keeps the picked audio file `path` (on the web its name alone) in the folder [`Self::import_audio`] named, under
    /// its name or a free `name (n)`, flashes [`IMPORTED`] and counts it in [`Self::library_changes`], so the open
    /// picker lists it. A file with no name to keep it under is [`IMPORT_FAILED`].
    ///
    /// ponytail: on the web each import stays in memory for the session, with no cap on their total; add one (or an
    /// IndexedDB store) if sessions import enough to strain the tab.
    pub(super) fn audio_imported(&mut self, path: &Path, bytes: Vec<u8>) {
        let Some(dir) = self.import_dir.take() else {
            return self.fail(IMPORT_FAILED, path.display().to_string());
        };
        let zones = external_zones(path, &bytes);
        if let Some(kept) = self.keep_audio(&dir, path, bytes) {
            self.flash = Some(IMPORTED.into());
            self.bring_zones(path, &kept, &zones);
            self.zones_missing(&kept, &zones);
        }
    }

    /// Copies the samples `zones` of the DW program picked at `path` beside its copy `kept` (WL Studio), from where they
    /// are around `path` ([`super::content`]'s `zone_nearby`): on the desktop, where a pick is a file of the disk.
    #[cfg(not(target_arch = "wasm32"))]
    fn bring_zones(&mut self, path: &Path, kept: &Path, zones: &[String]) {
        for name in zones {
            let own = path.with_extension("").join(name);
            let Some(from) =
                (own.is_file().then(|| own.clone())).or_else(|| super::content::zone_nearby(&own))
            else {
                continue;
            };
            let to = kept.with_extension("").join(name);
            let read = || std::fs::File::open(from).map_err(|e| e.to_string());
            if !self.user_file_exists(&to)
                && let Ok(data) =
                    read().and_then(|f| super::read_file_limited(f, super::MAX_FILE_BYTES))
            {
                let _ = self.write_user_file(&to, data);
            }
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn bring_zones(&mut self, _: &Path, _: &Path, _: &[String]) {}

    /// Says so when the DW program kept at `kept` came without the samples it plays, `zones` (WL Studio): a file picker
    /// hands over the `.dwp` alone, and it would play nothing of its own.
    pub(super) fn zones_missing(&mut self, kept: &Path, zones: &[String]) {
        let folder = kept.with_extension("");
        let missing = (zones.iter())
            .filter(|name| {
                self.user_shorthand(&folder.join(name))
                    .and_then(|path| self.resolve(&path))
                    .is_none_or(|path| !self.user_file_exists(&path))
            })
            .count();
        if missing > 0 {
            let name = super::stem(kept);
            self.message = Some(vec![
                format!(
                    "{name}: {missing} of its {} samples are missing.",
                    zones.len()
                ),
                "A .dwp file keeps its samples in a folder of the same name beside it.".into(),
                "Use SONGS > Import > Import folder and choose the folder that holds both,".into(),
                "or import them together as a .zip.".into(),
            ]);
        }
    }

    /// A DW program opened by itself from SONGS: kept in `My Instruments`, with a word on the samples it lacks.
    pub(super) fn import_program_alone(&mut self, path: &Path, bytes: Vec<u8>, zones: &[String]) {
        let Some(dir) = self.user_dir().map(|u| u.join(INSTRUMENTS_FOLDER)) else {
            return self.fail(IMPORT_FAILED, path.display().to_string());
        };
        if let Some(kept) = self.keep_audio(&dir, path, bytes) {
            self.flash = Some(IMPORTED.into());
            self.bring_zones(path, &kept, zones);
            self.zones_missing(&kept, zones);
        }
    }

    /// The SoundFont picker's `Import` (WL Studio): [`Self::import_audio`] of a `.sf2` or `.sfz`, into `My SoundFonts`.
    pub fn import_soundfont(&mut self) {
        if let Some(dir) = self.soundfonts_dir() {
            self.import_dir = Some(dir);
            self.open_pick(Pick::SoundFont);
        }
    }

    /// Keeps the audio file `path`'s `bytes` in `dir` under its name or a free `name (n)` and counts it in
    /// [`Self::library_changes`]; returns where it is kept. A failure shows its message and gives `None`.
    fn keep_audio(&mut self, dir: &Path, path: &Path, bytes: Vec<u8>) -> Option<PathBuf> {
        let Some(ext) = path.extension() else {
            self.fail(IMPORT_FAILED, path.display().to_string());
            return None;
        };
        let ext = ext.to_string_lossy();
        let name = self.free_name(Some(dir), &super::stem(path), &ext, None);
        let target = dir.join(format!("{name}.{ext}"));
        match self.write_user_file(&target, bytes) {
            Ok(()) => {
                self.library_changes += 1;
                Some(target)
            }
            Err(err) => {
                self.fail(SAVE_FILE_FAILED, format!("{}: {err}", target.display()));
                None
            }
        }
    }

    /// A file a built-in plugin's editor saved where there is no save dialog (Android, the web;
    /// `os_plugkit::save_file`), `path` its proposed name: kept in the user's [`RECORDINGS_FOLDER`] as `Import` keeps
    /// one ([`Self::keep_audio`]), under that name or a free `name (n)`, nothing overwritten. Returns where it is kept.
    pub fn keep_saved(&mut self, path: &Path, bytes: Vec<u8>) -> Option<PathBuf> {
        let dir = match self.recordings_dir() {
            Some(Ok(dir)) => dir,
            _ => self
                .user_dir()
                .unwrap_or(Path::new(""))
                .join(RECORDINGS_FOLDER),
        };
        let name = Path::new(path.file_name()?);
        let kept = self.keep_audio(&dir, name, bytes)?;
        self.flash = Some(format!("Saved to {RECORDINGS_FOLDER}"));
        Some(kept)
    }

    /// An audio file dropped on the window (the web hands its bytes, the desktop its path), kept in the user's
    /// [`SAMPLES_FOLDER`] as `Import` keeps a picked one ([`Self::keep_audio`]), so that songs refer to the copy. Returns
    /// where it is kept; a file that does not read shows [`IMPORT_FAILED`] and gives `None`.
    pub(crate) fn keep_dropped(&mut self, file: &eframe::egui::DroppedFile) -> Option<PathBuf> {
        let path = (file.path.clone()).unwrap_or_else(|| PathBuf::from(&file.name));
        let bytes = match (&file.bytes, &file.path) {
            (Some(bytes), _) => Ok(bytes.to_vec()),
            #[cfg(not(target_arch = "wasm32"))]
            (None, Some(at)) => std::fs::File::open(at)
                .map_err(|e| e.to_string())
                .and_then(|f| super::read_file_limited(f, super::MAX_FILE_BYTES)),
            _ => Err(String::new()),
        };
        let dir = self.user_dir()?.join(SAMPLES_FOLDER);
        match bytes {
            Ok(bytes) => self.keep_audio(&dir, &path, bytes),
            Err(err) => {
                self.fail(IMPORT_FAILED, format!("{}: {err}", path.display()));
                None
            }
        }
    }

    /// Saves an instrument the DW Sampler's builder mapped ([`crate::token_map`]): its samples, the files `sources` (by
    /// the regions' order; an unparsed one is left out) copied into `My Instruments/<name>/` under their names (a
    /// repeat numbered, [`crate::token_map::unique`]), then `My Instruments/<name>.sfz` naming them. `name` is free with
    /// its folder, else `<name> (2)` and so on: nothing is overwritten. Returns the `.sfz`. The library lists it at once.
    // ponytail: copies on the UI thread, read whole; a worker with progress if large libraries stall the frame.
    /// With `dwp`, a DirectWave program (`.dwp`) in place of the `.sfz`: it has no round robins, so of each the first
    /// plays (WL Studio).
    pub fn save_instrument(
        &mut self,
        name: &str,
        regions: &[crate::token_map::Region],
        sources: &[PathBuf],
        dwp: bool,
    ) -> io::Result<PathBuf> {
        use crate::token_map::{Flag, free, sfz, unique};
        let ext = if dwp { DWP_EXT } else { SFZ_EXT };
        let dir = self
            .user_dir()
            .ok_or(io::ErrorKind::NotFound)?
            .join(INSTRUMENTS_FOLDER);
        let base = name.trim().replace(['/', '\\'], "-");
        let base = if base.is_empty() { "Instrument" } else { &base };
        let name = free(base, |n| {
            self.taken(&dir.join(format!("{n}.{ext}"))) || self.taken(&dir.join(n))
        });
        let kept: Vec<(&crate::token_map::Region, &PathBuf)> = (regions.iter().zip(sources))
            .filter(|(r, _)| !matches!(r.flag, Some(Flag::Unparsed(_))))
            .filter(|(r, _)| !dwp || r.seq.is_none_or(|(position, _)| position == 1))
            .collect();
        let files: Vec<String> = kept.iter().map(|(r, _)| r.file.clone()).collect();
        let mut written = Vec::with_capacity(kept.len());
        let mut sizes = Vec::new();
        for ((region, source), file) in kept.into_iter().zip(unique(&files)) {
            let bytes = (self.read_user_file(source))
                .map_err(|e| io::Error::other(format!("{}: {e}", source.display())))?;
            if dwp {
                let sample = honeydew_audio::sample::decode(&bytes)
                    .map_err(|_| io::Error::other(format!("{}: no sound", source.display())))?;
                let frames = u32::try_from(sample.frames()).unwrap_or(u32::MAX);
                sizes.push((frames, sample.right.is_some()));
            }
            self.write_user_file(&dir.join(&name).join(&file), bytes)?;
            written.push(crate::token_map::Region {
                file,
                ..region.clone()
            });
        }
        let path = dir.join(format!("{name}.{ext}"));
        let bytes = match dwp {
            true => dwp_of(&name, &written, &sizes),
            false => sfz(&name, &written).into_bytes(),
        };
        self.write_user_file(&path, bytes)?;
        self.library_changes += 1;
        Ok(path)
    }

    /// A failed `Import` (the pick or its read): [`UNSUPPORTED`] for a file of another type, else [`IMPORT_FAILED`].
    /// The pick is over.
    pub(super) fn import_failed(&mut self, title: &str, detail: String) {
        (self.pick, self.import_dir) = (None, None);
        let title = if title == UNKNOWN_TYPE {
            UNSUPPORTED
        } else {
            IMPORT_FAILED
        };
        self.fail(title, detail);
    }

    /// The folder recordings are written to, `<user>/My Recordings`, made with its [`NOMEDIA`] file where they are
    /// missing. `None` where the user folder is not on disk (the web, in-memory files) or there is
    /// none: nothing records there.
    pub fn recordings_dir(&self) -> Option<io::Result<PathBuf>> {
        let dir = self
            .user
            .as_ref()
            .filter(|_| !self.copies)?
            .join(RECORDINGS_FOLDER);
        let made = std::fs::create_dir_all(&dir).and_then(|()| {
            match std::fs::File::create_new(dir.join(NOMEDIA)) {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e),
                _ => Ok(()),
            }
        });
        Some(made.map(|()| dir))
    }

    /// Whether the user file `path` exists: on disk on the desktop, among this session's copies on the web.
    pub fn user_file_exists(&self, path: &Path) -> bool {
        match self.copies {
            true => self.user_copies.exists(path),
            false => path.exists(),
        }
    }

    /// Writes `bytes` as the user file `path` (the audio editor's edited sample): this session's copy on
    /// the web; on the desktop the file, whole or not at all, its folder made where it is missing. Never into the
    /// original content's folder.
    pub fn write_user_file(&mut self, path: &Path, bytes: Vec<u8>) -> io::Result<()> {
        // The Original Content folder is read-only (`content`): no path into it writes there, through a link or in
        // another case either.
        if self.in_content(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "original content is read-only",
            ));
        }
        if self.copies {
            return self.user_copies.put(path.to_owned(), &bytes);
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let dir = path.parent().unwrap_or(Path::new(""));
            std::fs::create_dir_all(dir).and_then(|()| super::write_atomic(path, &bytes))
        }
        // The web always keeps copies.
        #[cfg(target_arch = "wasm32")]
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The regions, each file's frames and whether it is stereo, as a DirectWave program.
fn dwp_of(name: &str, regions: &[crate::token_map::Region], sizes: &[(u32, bool)]) -> Vec<u8> {
    use honeydew_audio::dwp::Zone;
    let zones: Vec<_> = (regions.iter().zip(sizes))
        .map(|(r, &(frames, stereo))| {
            let zone = Zone {
                root: r.root,
                key_low: r.keys[0],
                key_high: r.keys[1],
                vel_low: r.vels[0],
                vel_high: r.vels[1],
                floats: [0.0, 1.0, 1.0, 0.3],
                ..Zone::default()
            };
            (zone, r.file.as_str(), frames, stereo)
        })
        .collect();
    honeydew_audio::dwp::write(name, &zones)
}

/// The sample files the DW program `bytes`, named `path`, plays from beside it, each once; none for any other file.
pub(super) fn external_zones(path: &Path, bytes: &[u8]) -> Vec<String> {
    if !(path.extension()).is_some_and(|e| e.eq_ignore_ascii_case(DWP_EXT)) {
        return Vec::new();
    }
    let mut names: Vec<String> = (honeydew_audio::dwp::read(bytes)
        .unwrap_or_default()
        .into_iter())
    .filter(|z| !z.embedded())
    .filter_map(|z| z.file)
    .collect();
    names.sort();
    names.dedup();
    names
}

/// The built-in plugins' presets, in folders named after them, follow them to their WL Studio names (`Lemon Delay` to
/// `Delay`); a folder that is there under the new name already is left alone, with the old one.
#[cfg(not(target_arch = "wasm32"))]
fn rename_preset_folders(presets: &Path) {
    for entry in std::fs::read_dir(presets).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|n| n.strip_prefix("Lemon ")) else {
            continue;
        };
        let names = [rest.to_owned(), format!("WL {rest}")];
        let known = |name: &&String| {
            (crate::plugins::builtin::all().iter()).any(|b| b.name == **name)
                || ["WL Reverb", "WL Limiter"].contains(&name.as_str())
        };
        if let Some(new) = names.iter().find(known).map(|n| presets.join(n))
            && !new.exists()
            && let Err(err) = std::fs::rename(entry.path(), &new)
        {
            eprintln!("{}: {err}", entry.path().display());
        }
    }
}

/// Makes the user folder `user`'s own folders ([`MY_FOLDERS`]) where they are missing.
#[cfg(not(target_arch = "wasm32"))]
pub fn make_user_folders(user: &Path) -> io::Result<()> {
    rename_preset_folders(&user.join(PRESETS_FOLDER));
    MY_FOLDERS
        .iter()
        .try_for_each(|folder| std::fs::create_dir_all(user.join(folder)))
}

/// The user folder an archive's file of this name is imported into, by its type, in any case: samples, presets of
/// every kind, SoundFonts, songs ([`SONGS_FOLDER`], the songs folder), MIDI files and instruments. `None` for any other
/// type, and for archive junk: a hidden file or one in a hidden folder (`.DS_Store`, `.git/`), and anything in a macOS
/// archive's `__MACOSX` folder (its `._x.wav` resource forks). Windows' `Thumbs.db` and `desktop.ini` are no known
/// type.
pub(crate) fn import_folder(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let junk = |part: &std::ffi::OsStr| {
        (part.to_str()).is_none_or(|part| part.starts_with('.') || part == "__MACOSX")
    };
    if path.iter().any(junk) {
        return None;
    }
    Some(match ext.as_str() {
        ext if SAMPLE_EXTS.contains(&ext) => SAMPLES_FOLDER,
        PRESET_EXT | FLMS_EXT | FLGSYNTH_EXT => PRESETS_FOLDER,
        RACK_EXT => RACKS_FOLDER,
        DRUMSET_EXT => DRUMSETS_FOLDER,
        SF2_EXT | SFZ_EXT | super::NKI_EXT => SOUNDFONTS_FOLDER,
        "flm" => SONGS_FOLDER,
        "mid" | "midi" => MIDI_FOLDER,
        DWP_EXT => INSTRUMENTS_FOLDER,
        _ => return None,
    })
}

/// [`ProjectFiles::sample_library`].
struct Samples<'a>(&'a ProjectFiles);

impl SongLibrary for Samples<'_> {
    fn list(&self, folder: Option<&Path>) -> io::Result<Vec<SongEntry>> {
        let (Some(dir), Some(user)) = (folder, self.0.user_dir()) else {
            return Ok(Vec::new());
        };
        // Honeydew change (#188, #191): every folder of the user folder, not only the two sample folders (listed
        // even before they exist), so that audio copied anywhere in it shows. Not the bin.
        if dir == user {
            let mut names = vec![SAMPLES_FOLDER.to_owned(), RECORDINGS_FOLDER.to_owned()];
            for name in self.0.user_folders(user) {
                if !names.contains(&name) && name != RECENTLY_DELETED {
                    names.push(name);
                }
            }
            let folder = |name: String| SongEntry {
                path: user.join(&name),
                name,
                is_folder: true,
                recency: 0,
            };
            return Ok(names.into_iter().map(folder).collect());
        }
        let mut entries = self.0.preset_library(&SAMPLE_EXTS).list(Some(dir))?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(entries)
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        self.0.read_user_file(path).map_err(io::Error::other)
    }

    fn store(&mut self, _: &str, _: &[u8]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::project_files::mem::MemFiles;

    /// (name, path, folder) of `dir`'s entries, by path.
    fn listed(files: &ProjectFiles, dir: &Path) -> Vec<(String, PathBuf, bool)> {
        let library = files.sample_library();
        let mut entries: Vec<_> = (library.list(Some(dir)).unwrap().into_iter())
            .map(|e| (e.name, e.path, e.is_folder))
            .collect();
        entries.sort_by(|a, b| a.1.cmp(&b.1));
        entries
    }

    fn folder(user: &Path, name: &str) -> (String, PathBuf, bool) {
        (name.into(), user.join(name), true)
    }

    fn file(path: &Path) -> (String, PathBuf, bool) {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        (name, path.to_owned(), false)
    }

    #[test]
    fn preset_folders_follow_the_renamed_plugins() {
        let user = std::env::temp_dir().join(format!("wl-preset-names-{}", std::process::id()));
        let presets = user.join(PRESETS_FOLDER);
        let _ = std::fs::remove_dir_all(&user);
        for old in ["Delay", "Chorus", "Reverb", "Tree", "Trio"] {
            std::fs::create_dir_all(presets.join(format!("Lemon {old}"))).unwrap();
        }
        std::fs::create_dir_all(presets.join("Trio")).unwrap();
        std::fs::write(presets.join("Lemon Delay").join("Mine.flmpst"), b"x").unwrap();
        make_user_folders(&user).unwrap();
        assert!(presets.join("Delay").join("Mine.flmpst").is_file());
        for there in ["WL Chorus", "WL Reverb", "Lemon Tree", "Trio"] {
            assert!(presets.join(there).is_dir(), "{there}");
        }
        // Both were there: both stay.
        assert!(presets.join(format!("Lemon {}", "Trio")).is_dir());
        assert!(!presets.join(format!("Lemon {}", "Chorus")).exists());
        std::fs::remove_dir_all(&user).unwrap();
    }

    /// A picked `.dwp` without its samples says which are missing; with none of its own to miss it says nothing.
    #[test]
    fn a_dw_program_imported_alone_names_its_missing_samples() {
        let program = honeydew_audio::dwp::write(
            "Keys",
            &[
                (honeydew_audio::dwp::Zone::default(), "C4.wav", 10, false),
                (honeydew_audio::dwp::Zone::default(), "C5.wav", 10, false),
            ],
        );
        let path = Path::new("Keys.dwp");
        assert_eq!(external_zones(path, &program), ["C4.wav", "C5.wav"]);
        assert!(external_zones(Path::new("Keys.wav"), &program).is_empty());
        let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
        files
            .write_user_file(Path::new("My Instruments/Keys/C5.wav"), b"x".to_vec())
            .unwrap();
        files.import_program_alone(path, program.clone(), &external_zones(path, &program));
        let message = files.message.take().expect("a message");
        assert_eq!(message[0], "Keys: 1 of its 2 samples are missing.");
        assert_eq!(
            files
                .read_user_file(Path::new("My Instruments/Keys.dwp"))
                .unwrap(),
            program
        );
    }

    /// WL Studio: a `.dwp` picked from the disk brings the samples it finds around it, whatever folder they are in.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_dw_program_picked_on_disk_brings_its_samples() {
        let tmp = std::env::temp_dir().join(format!("wl-dwp-pick-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("down/Old Name")).unwrap();
        let zone = honeydew_audio::dwp::Zone::default();
        let rows = [(zone, "C4.wav", 10, false), (zone, "C5.wav", 10, false)];
        let program = honeydew_audio::dwp::write("Old Name", &rows);
        let path = tmp.join("down/New.dwp");
        std::fs::write(&path, &program).unwrap();
        std::fs::write(tmp.join("down/Old Name/c4.WAV"), b"a").unwrap();
        std::fs::write(tmp.join("down/C5.wav"), b"b").unwrap();
        let mut files = ProjectFiles::on_disk(&tmp.join("user"));
        files.import_program_alone(&path, program.clone(), &external_zones(&path, &program));
        assert_eq!(files.message, None);
        let kept = tmp.join("user/My Instruments/New");
        assert_eq!(std::fs::read(kept.join("C4.wav")).unwrap(), b"a");
        assert_eq!(std::fs::read(kept.join("C5.wav")).unwrap(), b"b");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// At start the user folder gets its eleven own folders where they are missing; what is there stays.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_user_folders_own_folders_are_made_where_missing() {
        let user = std::env::temp_dir().join(format!("honeydew-my-folders-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&user);
        std::fs::create_dir_all(user.join(SAMPLES_FOLDER)).unwrap();
        std::fs::write(user.join(SAMPLES_FOLDER).join("kick.wav"), b"kick").unwrap();
        make_user_folders(&user).unwrap();
        let mut made: Vec<_> = (std::fs::read_dir(&user).unwrap())
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        made.sort();
        let all = [
            "My Chord Sets",
            "My Drumsets",
            "My Instruments",
            "My MIDI",
            "My Presets",
            "My Racks",
            "My Recordings",
            "My Samples",
            "My Songs",
            "My SoundFonts",
            "My Tracks",
        ];
        assert_eq!(made, all);
        assert!(all.iter().all(|f| user.join(f).is_dir()));
        assert_eq!(
            std::fs::read(user.join("My Samples/kick.wav")).unwrap(),
            b"kick"
        );
        let _ = std::fs::remove_dir_all(&user);
    }

    #[test]
    fn on_the_web_the_sample_folders_list_this_sessions_audio_copies() {
        let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
        let user = files.user_dir().unwrap().to_owned();
        let samples = user.join(SAMPLES_FOLDER);
        let audio = ["Kick 01.wav", "Loop.FLAC", "Vox.mp3", "Pad.ogg"].map(|n| samples.join(n));
        let take = user.join(RECORDINGS_FOLDER).join("Take.wav");
        let other = [
            samples.join("Song.flm"),
            samples.join("Voice.m4a"),
            user.join("Kick.wav"),
            user.join("My Presets/Reverb/Hall.flmpst"),
        ];
        for path in audio.iter().chain([&take]).chain(&other) {
            files.keep_user_file(path, b"RIFF".to_vec());
        }
        // The user folder holds the two sample folders and every other folder there (#191), not its files.
        assert_eq!(
            listed(&files, &user),
            [
                folder(&user, "My Presets"),
                folder(&user, RECORDINGS_FOLDER),
                folder(&user, SAMPLES_FOLDER)
            ]
        );
        let mut want: Vec<_> = audio.iter().map(|p| file(p)).collect();
        want.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(listed(&files, &samples), want);
        assert_eq!(listed(&files, &user.join(RECORDINGS_FOLDER)), [file(&take)]);
        let library = files.sample_library();
        assert_eq!(library.read(&take).unwrap(), b"RIFF");
    }

    /// A failed `Import` says so: `File type not supported` for a file of another type, else
    /// `Import failed`. It forgets the pick, so the next file opened is a song again.
    #[test]
    fn a_failed_audio_import_says_so_and_forgets_the_pick() {
        let ctx = eframe::egui::Context::default();
        let mut song = crate::song::Song::default();
        for (picked, title) in [("Notes.txt", UNSUPPORTED), ("Gone.wav", IMPORT_FAILED)] {
            let mem = MemFiles::with_file("Notes.txt", b"text");
            mem.0.borrow_mut().pick = Some(PathBuf::from(picked));
            let mut files = ProjectFiles::with_provider(Box::new(mem));
            let dir = files.user_dir().unwrap().join(SAMPLES_FOLDER);
            files.import_audio(dir);
            assert_eq!(files.update(&ctx, &mut song, false, None), None);
            let message = files.message.take().unwrap();
            assert_eq!(message[0], title, "{picked}");
            assert!(message[1].contains(picked), "{message:?}");
            assert!(
                files.pick.is_none() && files.import_dir.is_none(),
                "{picked}"
            );
            assert_eq!(files.library_changes(), 0);
        }
    }

    /// A picked file with no name to keep it under (no stem and extension) is no silent no-op: `Import failed`.
    #[test]
    fn an_imported_file_with_no_name_says_import_failed() {
        let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
        let dir = files.user_dir().unwrap().join(SAMPLES_FOLDER);
        files.import_audio(dir);
        files.audio_imported(Path::new(".wav"), b"RIFF".to_vec());
        assert_eq!(files.message.take().unwrap(), [IMPORT_FAILED, ".wav"]);
        assert_eq!((files.library_changes(), files.take_flash()), (0, None));
    }

    #[test]
    fn in_memory_files_have_no_recordings_folder() {
        let files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
        assert!(files.recordings_dir().is_none());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_recordings_folder_is_made_once_with_its_nomedia_file() {
        let user =
            std::env::temp_dir().join(format!("honeydew-h11-nomedia-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&user);
        let files = ProjectFiles {
            user: Some(user.clone()),
            copies: false,
            ..ProjectFiles::with_provider(
                Box::<crate::project_files::native::NativeFiles>::default(),
            )
        };
        let dir = user.join(RECORDINGS_FOLDER);
        assert_eq!(files.recordings_dir().unwrap().unwrap(), dir);
        assert_eq!(std::fs::read(dir.join(NOMEDIA)).unwrap(), b"");
        // Made once: a second call keeps the folder's files, its marker included.
        std::fs::write(dir.join(NOMEDIA), b"kept").unwrap();
        std::fs::write(dir.join("Take.wav"), b"RIFF").unwrap();
        assert_eq!(files.recordings_dir().unwrap().unwrap(), dir);
        assert_eq!(std::fs::read(dir.join(NOMEDIA)).unwrap(), b"kept");
        assert!(dir.join("Take.wav").exists());
        // The sample picker does not list the marker.
        assert_eq!(listed(&files, &dir), [file(&dir.join("Take.wav"))]);
        std::fs::remove_dir_all(&user).unwrap();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn on_the_desktop_the_sample_folders_list_their_folders_and_audio_files() {
        let user = std::env::temp_dir().join(format!("honeydew-k2-samples-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&user);
        let samples = user.join(SAMPLES_FOLDER);
        let kicks = samples.join("Kicks");
        std::fs::create_dir_all(&kicks).unwrap();
        let big = kicks.join("Big.WAV");
        let pad = samples.join("Pad.ogg");
        // Audio copied into another folder of the user folder (#188, #191); the bin and a hidden folder are no rows.
        let loops = user.join("Loops");
        for dir in [&loops, &user.join("Recently Deleted"), &user.join(".cache")] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let beat = loops.join("Beat.wav");
        for path in [
            &big,
            &pad,
            &samples.join(".hidden.wav"),
            &samples.join("notes.txt"),
            &beat,
            &user.join("Stray.wav"),
        ] {
            std::fs::write(path, b"RIFF").unwrap();
        }
        let files = ProjectFiles {
            user: Some(user.clone()),
            copies: false,
            ..ProjectFiles::with_provider(
                Box::<crate::project_files::native::NativeFiles>::default(),
            )
        };
        assert_eq!(
            listed(&files, &user),
            [
                folder(&user, "Loops"),
                folder(&user, RECORDINGS_FOLDER),
                folder(&user, SAMPLES_FOLDER)
            ]
        );
        assert_eq!(listed(&files, &loops), [file(&beat)]);
        assert_eq!(
            listed(&files, &samples),
            [folder(&samples, "Kicks"), file(&pad)]
        );
        assert_eq!(listed(&files, &kicks), [file(&big)]);
        // My Recordings does not exist yet: nothing in it.
        let recordings = files
            .sample_library()
            .list(Some(&user.join(RECORDINGS_FOLDER)));
        assert!(recordings.unwrap_or_default().is_empty());
        std::fs::remove_dir_all(&user).unwrap();
    }
}
