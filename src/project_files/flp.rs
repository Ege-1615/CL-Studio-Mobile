//! FL Studio projects: opening an `.flp` (or the `.zip` of one and its samples, FL's "Zipped loop package" and our
//! own export), its samples found and kept, the missing ones' stand-ins, `Locate samples…`, and the Save dialog's FLP
//! export, saved as a `.zip` of the `.flp` and its samples.
//!
//! **Finding a sample**, in order: the exact path; the path relative to the project; the archive's file of that path or
//! name; a file of that name in the project's folder and below; one in the user's `My Samples` and `My Recordings`
//! (the web: any file this session holds). FL's path variables (`%FLStudioFactoryData%\…`) never resolve, so their
//! samples are found by name. A found sample is copied to `Unzipped songs/<project name>/`, where a song's files can be
//! named, and loads into its channel (a DW Sampler playing the file, its root key at FL's).
//!
//! **A missing sample** keeps its channel, notes, volume and pan, and plays the closest sound of ours, guessed from
//! the channel's and the sample's names. One summary lists every stand-in, replaced plugin and dropped effect, with
//! `Locate samples…` when samples are missing: the user picks a folder, and each missing sample found there by name
//! loads into its channel (a drum stand-in becomes a one-pad kit of it).

use std::borrow::Cow;
use std::path::{Path, PathBuf};

#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::FileEvent;
use super::{LOAD_FAILED, ProjectFiles, UNZIPPED_FOLDER, created_now, stand_ins, stem};
#[cfg(not(target_arch = "wasm32"))]
use super::{RECORDINGS_FOLDER, SAMPLES_FOLDER};
use crate::flm::chunk::ContentPath;
use crate::flp::import::{NativeRef, SampleRef, file_name, file_stem};
use crate::flp::natives::Generator;
use crate::panels::cstm::{load_dw_program, load_dw_programs, pick_dw_program};
use crate::sample_cache::{SampleCache, reader};
use crate::smf::gm;
use crate::song::{ChannelKind, DrumKit, Event, LaneKind, SamplerSlot, Song, SynthKind};
use crate::zip::Entry;
use honeydew_audio::dwp::{self, Zone};

/// The summary's tag while samples are missing, and its choice.
pub const LOCATE_TAG: &str = "project_files_locate";
pub const LOCATE: &str = "Locate samples...";
/// A project's samples' folder is searched this deep, and at most this many entries.
#[cfg(not(target_arch = "wasm32"))]
const SEARCH_DEPTH: usize = 6;
#[cfg(not(target_arch = "wasm32"))]
const SEARCH_ENTRIES: usize = 20_000;
/// A one-shot's Release in a DW Sampler: FL's Sampler plays a sample out after a short note.
const ONE_SHOT_RELEASE: f32 = 0.75;

/// A sample the last FLP open could not find.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Missing {
    /// The channel it belongs to, by id.
    channel: i32,
    /// Its file name, which `Locate samples…` looks for.
    name: String,
    root: u8,
    reverse: bool,
    /// Where the project's samples are kept.
    dir: PathBuf,
}

/// A project read on a worker ([`ProjectFiles::open_behind`]).
#[cfg(not(target_arch = "wasm32"))]
pub(super) struct Behind {
    song: Option<Song>,
    message: Option<Vec<String>>,
    missing: Vec<Missing>,
    locate_asked: bool,
    samples: SampleCache,
}

#[cfg(not(target_arch = "wasm32"))]
impl ProjectFiles {
    /// Reads the FLP `bytes` of `path` on a worker, its samples decoded too: a big one takes many seconds, in which a phone
    /// takes an app that does not answer down. [`Self::take_behind`] has it once it is in; the song that is open stays
    /// till then.
    pub(super) fn open_behind(
        &mut self,
        path: PathBuf,
        bytes: Vec<u8>,
        entries: Option<Vec<Entry>>,
    ) {
        let (tx, rx) = std::sync::mpsc::channel();
        let (root, dir, user) = (self.root.clone(), self.dir.clone(), self.user.clone());
        let (codec, factory) = (self.codec, self.factory);
        let streamed = self.streamed.take();
        let disk = crate::sample_cache::disk_locator(self);
        let plugins = crate::plugins::listed();
        self.behind = Some(rx);
        let open = move || {
            crate::plugins::know(plugins);
            let mut files = ProjectFiles::with_provider(Box::new(super::Nowhere));
            (files.codec, files.factory) = (codec, factory);
            (files.root, files.dir, files.user) = (root, dir, user);
            (files.copies, files.worker, files.streamed) = (false, true, streamed);
            let song = files.open_flp(&path, Cow::Owned(bytes), entries.as_deref());
            drop(entries);
            let mut samples = SampleCache::default();
            samples.set_disk(disk);
            if let Some(song) = &song {
                samples.load(song, &reader(&files));
            }
            let _ = tx.send(Behind {
                song,
                message: files.message.take(),
                missing: std::mem::take(&mut files.missing),
                locate_asked: files.locate_asked,
                samples,
            });
        };
        let worker = std::thread::Builder::new().name("project".into());
        // The main thread's stack, as the import had before.
        if worker.stack_size(8 << 20).spawn(open).is_err() {
            self.behind = None;
            self.fail(LOAD_FAILED, "There is not enough memory.".into());
        }
    }

    /// Whether a project is being read on a worker.
    pub fn opening_behind(&self) -> bool {
        self.behind.is_some()
    }

    /// The song read on the worker, once it is in.
    pub(super) fn take_behind(&mut self) -> Option<Song> {
        use std::sync::mpsc::TryRecvError;
        let read = match self.behind.as_ref()?.try_recv() {
            Err(TryRecvError::Empty) => return None,
            read => read,
        };
        self.behind = None;
        let Ok(read) = read else {
            // It panicked: the project, and not the app, is lost.
            self.fail(LOAD_FAILED, "WL Studio can't read this project.".into());
            return None;
        };
        self.message = read.message.or(self.message.take());
        let song = read.song?;
        (self.missing, self.locate_asked) = (read.missing, read.locate_asked);
        self.decoded = Some(read.samples);
        self.path = None;
        self.saved();
        self.autosave(song.clone());
        self.library_changed();
        self.from_flp = true;
        Some(song)
    }

    /// The samples decoded with the song just opened, for the audio to take over.
    pub fn take_decoded(&mut self) -> Option<SampleCache> {
        self.decoded.take()
    }
}

impl ProjectFiles {
    /// Whether an FLP was opened since the last call.
    pub fn take_from_flp(&mut self) -> bool {
        std::mem::take(&mut self.from_flp)
    }

    /// Opens the FLP `bytes` of `path` (from the archive `entries`, which hold its samples) as a new untitled song
    /// titled after the file: its samples found and kept, a stand-in for each one that is missing, and the summary of
    /// what was replaced.
    pub(super) fn open_flp(
        &mut self,
        path: &Path,
        bytes: Cow<'_, [u8]>,
        entries: Option<&[Entry]>,
    ) -> Option<Song> {
        let imported = match crate::flp::import::import_whole(bytes, self.factory) {
            Ok(imported) => imported,
            Err(err) => {
                self.fail(LOAD_FAILED, err);
                return None;
            }
        };
        let (mut song, notices) = (imported.song, imported.notices);
        let dir = self
            .user
            .clone()
            .map(|u| u.join(UNZIPPED_FOLDER).join(stem(path)));
        self.missing.clear();
        let mut missing = Vec::new();
        let (zones, samples): (Vec<&SampleRef>, Vec<&SampleRef>) =
            imported.samples.iter().partition(|s| s.zone.is_some());
        for split in zones.chunk_by(|a, b| a.channel == b.channel) {
            missing.extend(self.load_zones(&mut song, split, path, entries, dir.as_deref()));
        }
        for sample in samples {
            let found = (self.find_sample(path, &sample.path, entries))
                .and_then(|data| self.keep_sample(dir.as_deref()?, file_name(&sample.path), &data));
            match found {
                Some((shorthand, kept)) => load_sample(
                    &mut song,
                    sample.channel,
                    &shorthand,
                    &kept,
                    (sample.root, sample.reverse),
                    self,
                ),
                None => missing.push(self.stand_in(&mut song, sample, dir.clone())),
            }
        }
        let mut native = Vec::new();
        for found in imported.natives {
            native.extend(self.load_native(&mut song, found, path, entries, dir.as_deref()));
        }
        load_dw_programs(&mut song, &reader(self));
        song.title = stem(path);
        song.file.meta.created = created_now();
        self.path = None;
        self.saved();
        // A worker's song is not open yet ([`Self::open_behind`]).
        if !self.worker {
            self.autosave(song.clone());
            self.from_flp = true;
        }
        // The missing samples first: they are what `Locate samples…` is for.
        missing.extend(native);
        missing.extend(notices);
        self.message = stand_ins(missing);
        self.locate_asked = self.message.is_some() && !self.missing.is_empty();
        Some(song)
    }

    /// A key split's samples (`split`, of one channel) as one DW program: each one found is kept as
    /// `<dir>/<channel name>/<file name>`, and `<dir>/<channel name>.dwp` plays each on its keys at its root key, with a
    /// one-shot's release (a second channel of that name takes ` (2)`, and so on). A missing one is left out with a summary line; with none found the channel plays a stand-in.
    // ponytail: a missing zone sample is not offered to `Locate samples…`; add it when key splits from elsewhere need it.
    fn load_zones(
        &mut self,
        song: &mut Song,
        split: &[&SampleRef],
        path: &Path,
        entries: Option<&[Entry]>,
        dir: Option<&Path>,
    ) -> Vec<String> {
        let index = split[0].channel;
        let channel = &song.channels[index].name;
        let mut name = channel.replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        // A channel of the same name before it has its program by that name.
        let before = (song.channels[..index].iter())
            .filter(|c| c.name == *channel)
            .count();
        if before > 0 {
            name = format!("{name} ({})", before + 1);
        }
        let (mut zones, mut lines) = (Vec::new(), Vec::new());
        for sample in split {
            let file = file_name(&sample.path).to_owned();
            let found = (self.find_sample(path, &sample.path, entries)).and_then(|data| {
                let decoded = honeydew_audio::sample::decode(&data).ok()?;
                self.keep_sample(&dir?.join(&name), &file, &data)?;
                Some(decoded)
            });
            let Some(decoded) = found else {
                let channel = &song.channels[index].name;
                lines.push(format!(
                    "{channel}: missing sample {}",
                    short_path(&sample.path)
                ));
                continue;
            };
            let (lo, hi) = sample.zone.expect("a zone");
            let zone = Zone {
                root: sample.root,
                key_low: lo,
                key_high: hi,
                floats: [0.0, 1.0, 1.0, ONE_SHOT_RELEASE],
                ..Zone::user_sample()
            };
            let frames = u32::try_from(decoded.frames()).unwrap_or(u32::MAX);
            zones.push((zone, file, frames, decoded.right.is_some()));
        }
        let rows: Vec<_> = (zones.iter())
            .map(|(z, f, n, st)| (*z, f.as_str(), *n, *st))
            .collect();
        let kept = (dir.filter(|_| !rows.is_empty())).and_then(|dir| {
            self.keep_sample(dir, &format!("{name}.dwp"), &dwp::write(&name, &rows))
        });
        let Some((shorthand, kept)) = kept else {
            return vec![self.stand_in(song, split[0], dir.map(Path::to_owned))];
        };
        let channel = &mut song.channels[index];
        channel.kind = ChannelKind::Synth(SynthKind::DwSampler);
        let module = gm::instrument(&mut channel.rack, SynthKind::DwSampler);
        pick_dw_program(module, &shorthand, None);
        self.name_module(module, &kept);
        // Pitch 0: the zones' roots are FL's.
        module.params[3] = 24.5 / 48.0;
        module.params[8] = f32::from(u8::from(split.iter().all(|s| s.reverse)));
        load_dw_program(module, &reader(self));
        lines
    }

    /// A stand-in for the missing `sample` ([`gm::stand_in_notes`]), remembered for `Locate samples…`; its summary line.
    fn stand_in(&mut self, song: &mut Song, sample: &SampleRef, dir: Option<PathBuf>) -> String {
        let channel = &song.channels[sample.channel];
        let (id, name) = (channel.id, channel.name.clone());
        let loaded = match sample.audio {
            true => "its audio clips stay silent".to_owned(),
            false => {
                let names = [name.as_str(), &file_stem(&sample.path)];
                format!(
                    "plays {}",
                    gm::stand_in_notes(song, sample.channel, &names, None, self.factory)
                )
            }
        };
        if let Some(dir) = dir {
            self.missing.push(Missing {
                channel: id,
                name: file_name(&sample.path).to_owned(),
                root: sample.root,
                reverse: sample.reverse,
                dir,
            });
        }
        format!(
            "{name}: missing sample {}, {loaded}",
            short_path(&sample.path)
        )
    }

    /// The bytes of the sample `stored` names, for the project at `project` (from the archive `entries`), searched as
    /// the module docs say; `None` when it is nowhere.
    fn find_sample(
        &self,
        project: &Path,
        stored: &str,
        entries: Option<&[Entry]>,
    ) -> Option<Vec<u8>> {
        let name = file_name(stored);
        if name.is_empty() {
            return None;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(path) = self.exact_file(project, stored) {
            return read(&path);
        }
        let plain = stored.replace('\\', "/");
        let same = |e: &&Entry| {
            e.path.eq_ignore_ascii_case(&plain) || file_name(&e.path).eq_ignore_ascii_case(name)
        };
        if let Some(entry) = entries.and_then(|all| all.iter().find(same)) {
            return self.data_of(entry).ok().map(|data| data.into_owned());
        }
        if self.copies {
            let path = self.user_copies.find_name(name)?;
            return self.read_user_file(&path).ok();
        }
        #[cfg(not(target_arch = "wasm32"))]
        return read(&self.file_named(project, name)?);
        #[cfg(target_arch = "wasm32")]
        None
    }

    /// The file `stored` names where it says: by its whole path, from the project's folder, or in an FL Studio installed
    /// here (`%FLStudioFactoryData%\\…`, and an older installation's own path).
    #[cfg(not(target_arch = "wasm32"))]
    fn exact_file(&self, project: &Path, stored: &str) -> Option<PathBuf> {
        if self.copies {
            return None;
        }
        let plain = stored.replace('\\', "/");
        // FL's `%…%` variables name folders on the machine that saved it.
        let found = (!plain.starts_with('%')).then(|| {
            let exact = Path::new(&plain);
            let folder = project.parent().filter(|d| !d.as_os_str().is_empty());
            let relative = folder
                .filter(|_| exact.is_relative())
                .map(|d| d.join(exact));
            [Some(exact.to_owned()), relative]
                .into_iter()
                .flatten()
                .find(|path| path.is_absolute() && path.is_file())
        });
        found.flatten().or_else(|| {
            let inside = factory_path(&plain)?;
            let mut roots = fl_studios().iter().map(|root| root.join(&inside));
            roots.find(|path| path.is_file())
        })
    }

    /// A file called `name` in the project's folder, the user's samples, recordings and SoundFonts, or a library folder.
    #[cfg(not(target_arch = "wasm32"))]
    fn file_named(&self, project: &Path, name: &str) -> Option<PathBuf> {
        let folder = project.parent().filter(|d| !d.as_os_str().is_empty());
        let user = self.user.as_deref();
        let places = [folder.map(Path::to_owned)]
            .into_iter()
            .chain(
                [SAMPLES_FOLDER, RECORDINGS_FOLDER, super::SOUNDFONTS_FOLDER]
                    .map(|f| user.map(|u| u.join(f))),
            )
            .flatten()
            .chain(crate::ui::main_menu::library::library_folders());
        places.into_iter().find_map(|dir| search(&dir, name))
    }

    /// Fills in the channel of one of FL's own plugins (WL Studio, [`crate::flp::natives`]): its files found and kept as
    /// a Sampler's are. The summary's lines: what is missing, or the closest sound where nothing of it plays.
    fn load_native(
        &mut self,
        song: &mut Song,
        native: NativeRef,
        project: &Path,
        entries: Option<&[Entry]>,
        dir: Option<&Path>,
    ) -> Vec<String> {
        let (index, name) = (native.channel, song.channels[native.channel].name.clone());
        let mut lines = Vec::new();
        let done = match native.generator {
            Generator::Plugin(plugin) => {
                let files = crate::plugins::files::count(&plugin);
                let mut missing = Vec::new();
                let rack = &mut song.channels[index].rack;
                gm::clear_instruments(rack);
                let id = rack.insert(0, crate::song::plugin::PLUGIN_INSTRUMENT);
                if let Some(module) = rack.get_mut(id) {
                    module.file.plugin = Some(plugin);
                }
                let mut kept: Vec<(String, Option<String>)> = Vec::new();
                crate::plugins::files::relink_module(&mut song.channels[index], id, &mut |path| {
                    if let Some((_, there)) = kept.iter().find(|(p, _)| p == path) {
                        return there.clone();
                    }
                    let found = (self.find_sample(project, path, entries))
                        .and_then(|data| self.keep_sample(dir?, file_name(path), &data))
                        .map(|(_, at)| at.to_string_lossy().into_owned());
                    if found.is_none() {
                        missing.push(short_path(path));
                    }
                    kept.push((path.to_owned(), found.clone()));
                    found
                });
                lines.extend(
                    missing
                        .iter()
                        .take(4)
                        .map(|m| format!("{name}: missing sample {m}")),
                );
                if missing.len() > 4 {
                    lines.push(format!(
                        "{name}: {} more missing samples",
                        missing.len() - 4
                    ));
                }
                // With none of its files it would be silent.
                files == 0 || kept.iter().any(|(_, found)| found.is_some())
            }
            Generator::Loop { path, wav } => {
                let data = wav.or_else(|| self.find_sample(project, &path, entries));
                let file = format!("{}.wav", file_stem(&path));
                let file = match &data {
                    Some(d) if !d.starts_with(b"RIFF") => file_name(&path).to_owned(),
                    _ => file,
                };
                let kept = data.and_then(|data| {
                    let cues = honeydew_audio::sample::decode(&data).ok()?.meta.cues.len();
                    Some((self.keep_sample(dir?, &file, &data)?, cues))
                });
                match kept {
                    Some(((shorthand, at), cues)) => {
                        load_loop(song, index, shorthand, &at, cues);
                        true
                    }
                    None => {
                        lines.push(format!("{name}: missing sample {}", short_path(&path)));
                        false
                    }
                }
            }
            Generator::Program(program) => {
                let (loaded, missing) =
                    self.load_program(song, index, &program, project, entries, dir);
                lines.extend(
                    missing
                        .iter()
                        .take(4)
                        .map(|m| format!("{name}: missing sample {m}")),
                );
                loaded
            }
            Generator::Font { path, bank, patch } => {
                let found = self.find_font(project, &path, entries);
                let loaded = found.is_some_and(|(shorthand, patches)| {
                    let at = (patches
                        .iter()
                        .position(|p| (p.bank, p.preset) == (bank, patch)))
                    .or_else(|| {
                        patches
                            .iter()
                            .position(|p| p.name.eq_ignore_ascii_case(&name))
                    })
                    .unwrap_or(0);
                    let channel = &mut song.channels[index];
                    channel.kind = ChannelKind::Synth(SynthKind::SoundFontPlayer);
                    let module = gm::instrument(&mut channel.rack, SynthKind::SoundFontPlayer);
                    let sf2d = crate::flm::sf2d::Sf2d {
                        path: shorthand,
                        patch: at as i32,
                    };
                    let blob = sf2d.write(module.file.custom_data.as_deref());
                    module.file.custom_data = blob.ok().or(module.file.custom_data.take());
                    true
                });
                if !loaded {
                    lines.push(format!("{name}: missing SoundFont {}", short_path(&path)));
                }
                loaded
            }
        };
        if !done {
            let plugin = native.plugin.as_str();
            let names = [name.as_str(), plugin];
            let sound = gm::stand_in_notes(song, index, &names, Some(plugin), self.factory);
            lines.push(format!("{name}: {plugin} replaced by {sound}"));
        }
        lines
    }

    /// A DirectWave channel's program, kept as `<dir>/<channel>.dwp` with the files it plays beside it: whether any of
    /// it plays, and what is missing.
    fn load_program(
        &mut self,
        song: &mut Song,
        index: usize,
        program: &[u8],
        project: &Path,
        entries: Option<&[Entry]>,
        dir: Option<&Path>,
    ) -> (bool, Vec<String>) {
        let mut missing = Vec::new();
        let Some(dir) = dir else {
            return (false, missing);
        };
        let clean = song.channels[index]
            .name
            .replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_");
        // Beside another channel's of the name, with its own number.
        let (file, folder) = (1..)
            .map(|n| match n {
                1 => clean.clone(),
                n => format!("{clean} ({n})"),
            })
            .map(|name| (format!("{name}.dwp"), dir.join(name)))
            .find(|(file, _)| self.kept_name(dir, file, program) == dir.join(file))
            .expect("an unbounded range has a free number");
        let held = dwp::read(program).is_some_and(|zones| zones.iter().any(|z| z.embedded()));
        let mut found = 0;
        for path in dwp::paths(program) {
            let kept = (self.find_sample(project, &path, entries)).and_then(|data| {
                let at = folder.join(file_name(&path));
                self.write_user_file(&at, data).ok()
            });
            match kept {
                Some(()) => found += 1,
                None => missing.push(short_path(&path)),
            }
        }
        if !held && found == 0 {
            return (false, missing);
        }
        let Some((shorthand, kept)) = self.keep_sample(dir, &file, program) else {
            return (false, missing);
        };
        let channel = &mut song.channels[index];
        channel.kind = ChannelKind::Synth(SynthKind::DwSampler);
        let module = gm::instrument(&mut channel.rack, SynthKind::DwSampler);
        pick_dw_program(module, &shorthand, None);
        self.name_module(module, &kept);
        load_dw_program(module, &reader(self));
        (true, missing)
    }

    /// The SoundFont `stored` names, as a song names it, and its patches: where it is when that is a folder the library
    /// has, else kept in `My SoundFonts`.
    fn find_font(
        &mut self,
        project: &Path,
        stored: &str,
        entries: Option<&[Entry]>,
    ) -> Option<(ContentPath, Vec<crate::sf2::Preset>)> {
        let name = file_name(stored);
        #[cfg(not(target_arch = "wasm32"))]
        {
            let own = (!self.copies)
                .then(|| self.file_named(project, name))
                .flatten();
            if let Some(shorthand) = own.and_then(|path| self.shorthand(&path))
                && let Ok(patches) = self.soundfont(&shorthand)
            {
                return Some((shorthand, patches));
            }
        }
        let data = self.find_sample(project, stored, entries)?;
        let (shorthand, _) = self.keep_sample(&self.soundfonts_dir()?, name, &data)?;
        let patches = self.soundfont(&shorthand).ok()?;
        Some((shorthand, patches))
    }

    /// Keeps `data` as `<dir>/<name>` in the user folder: its shorthand and path, `None` when it cannot be written.
    fn keep_sample(
        &mut self,
        dir: &Path,
        name: &str,
        data: &[u8],
    ) -> Option<(ContentPath, PathBuf)> {
        let path = self.kept_name(dir, name, data);
        self.write_user_file(&path, data.to_vec()).ok()?;
        Some((self.user_shorthand(&path)?, path))
    }

    /// Where a sample called `name` goes in `dir`: that name, or `name (2)`, `(3)` … where another sample is there by
    /// it (two folders' `Kick.wav`, two projects of one name), which another song may play.
    fn kept_name(&self, dir: &Path, name: &str, data: &[u8]) -> PathBuf {
        let (stem, ext) = match name.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => (stem, format!(".{ext}")),
            _ => (name, String::new()),
        };
        let names =
            std::iter::once(name.to_owned()).chain((2..1000).map(|n| format!("{stem} ({n}){ext}")));
        let mut paths = names.map(|n| dir.join(n));
        let free = |path: &PathBuf| match self.copies {
            true => match self.read_user_file(path) {
                Ok(held) => held == data,
                Err(_) => true,
            },
            #[cfg(not(target_arch = "wasm32"))]
            false => match std::fs::metadata(path) {
                Ok(m) => m.len() == data.len() as u64 && read(path).is_some_and(|h| h == data),
                Err(_) => true,
            },
            #[cfg(target_arch = "wasm32")]
            false => true,
        };
        paths.find(free).unwrap_or_else(|| dir.join(name))
    }

    /// The names of the samples the last FLP open could not find.
    fn missing_names(&self) -> Vec<String> {
        self.missing.iter().map(|m| m.name.clone()).collect()
    }

    /// `Locate samples…` answered: on `yes` a folder to look in is asked for.
    pub(super) fn locate_answered(&mut self, yes: bool) {
        self.locate_asked = false;
        if yes && !self.missing.is_empty() {
            self.provider.locate(self.missing_names());
        }
    }

    /// The files `Locate samples…` found, by name: each missing sample among them is kept and loads into its channel
    /// in `song` (one the user deleted takes nothing); the app then rebuilds ([`Self::take_relinked`]). A flash counts
    /// them.
    pub(super) fn located(&mut self, song: &mut Song, files: Vec<(String, Vec<u8>)>) {
        let mut loaded = 0;
        for missing in std::mem::take(&mut self.missing) {
            let file = files
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&missing.name));
            let index = song.channels.iter().position(|c| c.id == missing.channel);
            let kept =
                file.and_then(|(_, data)| self.keep_sample(&missing.dir, &missing.name, data));
            match (index, kept) {
                (Some(i), Some((shorthand, path))) => {
                    load_sample(
                        song,
                        i,
                        &shorthand,
                        &path,
                        (missing.root, missing.reverse),
                        self,
                    );
                    loaded += 1;
                }
                (Some(_), None) => self.missing.push(missing),
                (None, _) => {}
            }
        }
        let left = self.missing.len();
        self.flash = Some(match left {
            0 => format!("Located {loaded} sample(s)"),
            _ => format!("Located {loaded} sample(s), {left} still missing"),
        });
        self.relinked |= loaded > 0;
    }

    /// Samples were located into the song since the last call: the app makes the edit and rebuilds its audio.
    pub fn take_relinked(&mut self) -> bool {
        std::mem::take(&mut self.relinked)
    }

    /// The FLP export with `Include rendered audio`, once its stems are rendered ([`super::export::Done::Rendered`]):
    /// the archive of `song` with them ([`Self::flp_archive`]), written to `export`'s file.
    pub fn flp_rendered(
        &mut self,
        song: &Song,
        export: &super::export::Export,
        stems: &[(usize, Vec<u8>)],
    ) {
        match self.flp_archive(song, &stem(&export.path), stems) {
            Ok(bytes) => self.write_export(export, bytes),
            Err(err) => self.fail(super::export::COMPRESS_FAILED, err),
        }
    }

    /// The Save dialog's FLP export: `<name>.flp` and the samples it plays, as a `.zip`, with each channel's render in
    /// `rendered` (by song channel) as an audio clip; the notices of what does not carry over show once it is written.
    pub(super) fn flp_archive(
        &mut self,
        song: &Song,
        name: &str,
        rendered: &[(usize, Vec<u8>)],
    ) -> Result<Vec<u8>, String> {
        // The plugins' states as they are now (the song holds them as added or read).
        let mut song = song.clone();
        crate::plugins::store_states(&mut song);
        let song = &song;
        let mut cache = SampleCache::default();
        cache.load(song, &reader(self));
        let out = crate::flp::export::export(song, &cache, rendered);
        let mut files = vec![(format!("{name}.flp"), out.flp)];
        files.extend(out.samples);
        self.export_notices = out.notices;
        crate::zip::write(&files).map_err(|e| e.to_string())
    }
}

/// `path` as a summary shows it: a long one as `...` and its last two parts, so that the line wraps on screen.
fn short_path(path: &str) -> String {
    let separator = if path.contains('\\') { '\\' } else { '/' };
    let parts: Vec<&str> = path.split(['/', '\\']).collect();
    match parts.len() > 3 && path.chars().count() > 40 {
        true => format!(
            "...{separator}{}",
            parts[parts.len() - 2..].join(&separator.to_string())
        ),
        false => path.to_owned(),
    }
}

/// Channel `index` plays the kept sample `shorthand` (its file `path`): a Drums channel (a missing sample's drum
/// stand-in) as a kit of that one pad, its hits on it; any other as a DW Sampler of the file, at FL's root key `root`
/// (a pick plays an audio file at [`dwp::USER_SAMPLE_ROOT`]) and a one-shot's release.
pub(super) fn load_sample(
    song: &mut Song,
    index: usize,
    shorthand: &ContentPath,
    path: &Path,
    (root, reverse): (u8, bool),
    files: &ProjectFiles,
) {
    let channel = &mut song.channels[index];
    let slot = || {
        let mut slot = SamplerSlot {
            name: path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            // The pad shows its folder's last part: the sample's own name.
            folder: path.with_extension("").to_string_lossy().replace('\\', "/"),
            ..SamplerSlot::default()
        };
        slot.file.path = Some(shorthand.clone());
        slot.file.reverse = reverse;
        slot
    };
    if channel.kind == ChannelKind::AudioClip {
        for clip in channel
            .lanes
            .iter_mut()
            .filter(|l| l.kind == LaneKind::Audio)
            .flat_map(|l| &mut l.clips)
        {
            clip.file.sample = Some(Box::new(slot()));
        }
        return;
    }
    if channel.kind == ChannelKind::Drums {
        let mut kit = DrumKit::default();
        kit.insert_slot(0, slot());
        channel.drum_kit = Some(kit);
        for event in channel
            .lanes
            .iter_mut()
            .flat_map(|l| l.clips.iter_mut().flat_map(|c| &mut c.events))
        {
            if let Event::Drum { pad, .. } = event {
                *pad = 0;
            }
        }
        return;
    }
    channel.kind = ChannelKind::Synth(SynthKind::DwSampler);
    let module = gm::instrument(&mut channel.rack, SynthKind::DwSampler);
    pick_dw_program(module, shorthand, None);
    files.name_module(module, path);
    // trunc(48v − 24) semitones: the pick's root − root.
    let shift = (i32::from(dwp::USER_SAMPLE_ROOT) - i32::from(root)).clamp(-24, 24);
    module.params[3] = ((shift + 24) as f32 + 0.5) / 48.0;
    module.params[2] = ONE_SHOT_RELEASE;
    module.params[8] = f32::from(u8::from(reverse));
    load_dw_program(module, &reader(files));
}

/// Channel `index` plays the loop `shorthand` (its file `path`) in a Slicer whose first slice is on C5, as Slicex's is,
/// cut where the file's `cues` say, or by its beats without any.
fn load_loop(song: &mut Song, index: usize, shorthand: ContentPath, path: &Path, cues: usize) {
    let channel = &mut song.channels[index];
    channel.kind = ChannelKind::Synth(SynthKind::Slicer);
    let module = gm::instrument(&mut channel.rack, SynthKind::Slicer);
    let _ = super::load_pick(module, path, &[], Some(shorthand));
    module.file.key_low = 60;
    module.file.preset_name = file_stem(&path.to_string_lossy());
    if let Some(blob) = &mut module.file.custom_data
        && let Some(at) = blob.windows(4).position(|w| w == b"SENS")
        && let Some(sens) = blob.get_mut(at + 8..at + 13)
    {
        if cues > 1 {
            sens[..4].fill(0);
        }
        // AUTO off: the project has its notes.
        sens[4] = 0;
    }
}

/// `path` (with `/`) below an FL Studio folder, when it is one of FL's own files: after a `%…%` variable, or from
/// `Data/Patches` on in another installation's path.
#[cfg(not(target_arch = "wasm32"))]
fn factory_path(path: &str) -> Option<PathBuf> {
    let clean = |rest: &str| {
        let inside = PathBuf::from(rest.trim_start_matches('/'));
        ProjectFiles::stays_inside(&inside).then_some(inside)
    };
    if let Some((variable, rest)) = path.strip_prefix('%').and_then(|p| p.split_once('%')) {
        return match variable.to_ascii_lowercase().as_str() {
            "flstudiofactorydata" => clean(rest),
            "flstudiodata" => Some(Path::new("Data").join(clean(rest)?)),
            _ => None,
        };
    }
    let at = path.to_ascii_lowercase().find("/data/patches/")?;
    clean(path.get(at..)?)
}

/// The FL Studio folders on this computer, the newest first: Windows only, whose projects play FL's own samples.
#[cfg(not(target_arch = "wasm32"))]
fn fl_studios() -> &'static [PathBuf] {
    static FOUND: std::sync::OnceLock<Vec<PathBuf>> = std::sync::OnceLock::new();
    FOUND.get_or_init(|| {
        let programs = ["ProgramFiles", "ProgramFiles(x86)"].map(std::env::var_os);
        let programs = (programs.into_iter().flatten()).filter(|_| cfg!(windows));
        let mut found: Vec<PathBuf> = programs
            .flat_map(|p| std::fs::read_dir(Path::new(&p).join("Image-Line")))
            .flat_map(|dir| dir.flatten().map(|e| e.path()))
            .filter(|p| p.join("Data").is_dir())
            .chain(
                std::env::var_os("WL_FL_STUDIO")
                    .filter(|_| cfg!(test))
                    .map(PathBuf::from),
            )
            .collect();
        found.sort();
        found.reverse();
        found
    })
}

/// A file named `name` (any case) in `dir` or below, at most [`SEARCH_DEPTH`] deep and [`SEARCH_ENTRIES`] entries;
/// links are not followed.
#[cfg(not(target_arch = "wasm32"))]
fn search(dir: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![(dir.to_owned(), 0)];
    let mut seen = 0;
    while let Some((dir, depth)) = stack.pop() {
        for entry in std::fs::read_dir(&dir).ok()?.flatten() {
            seen += 1;
            if seen > SEARCH_ENTRIES {
                return None;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_file()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(name)
            {
                return Some(entry.path());
            }
            if kind.is_dir() && depth < SEARCH_DEPTH {
                stack.push((entry.path(), depth + 1));
            }
        }
    }
    None
}

#[cfg(not(target_arch = "wasm32"))]
fn read(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    super::read_limited(file, super::MAX_FILE_BYTES).ok()
}

/// The desktop's `Locate samples…`: a folder dialog, then each file named one of `names` in it or below.
#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn locate_native(names: &[String]) -> Option<FileEvent> {
    let dir = rfd::FileDialog::new().pick_folder()?;
    let found = (names.iter())
        .filter_map(|name| Some((name.clone(), read(&search(&dir, name)?)?)))
        .collect();
    Some(FileEvent::Located(found))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flp::tests::{ev, flp, note, utf16};
    use crate::flp::{Value, id};
    use crate::project_files::mem::MemFiles;
    use crate::ui::views::Overlay;

    /// A Fruity Wrapper state naming the plugin `name` (record 54).
    fn wrapper(name: &str) -> Value {
        let mut state = 10u32.to_le_bytes().to_vec();
        state.extend(54u32.to_le_bytes());
        state.extend((name.len() as u64).to_le_bytes());
        state.extend(name.as_bytes());
        Value::var(state)
    }

    /// Every FL Studio project below `WL_FLP_DIR`, as `WL_FLP_DIR=… cargo test --lib real_projects -- --ignored
    /// --nocapture`: each opens, builds its engine and is summed up. The projects are not ours to keep here.
    #[test]
    #[ignore = "needs FL Studio projects"]
    fn real_projects_open_and_play() {
        use crate::audio_engine::{SongAudioEngine, heal};
        use honeydew_audio::device::AudioRenderer;
        let root = PathBuf::from(std::env::var_os("WL_FLP_DIR").expect("WL_FLP_DIR"));
        let user = std::env::temp_dir().join(format!("honeydew-flps-{}", std::process::id()));
        let mut stack = vec![root];
        let mut projects = Vec::new();
        while let Some(path) = stack.pop() {
            if path.is_dir() {
                stack.extend(std::fs::read_dir(path).unwrap().flatten().map(|e| e.path()));
            } else if (path.extension()).is_some_and(|e| e.eq_ignore_ascii_case("flp")) {
                projects.push(path);
            }
        }
        projects.sort();
        for path in projects {
            let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
            (files.user, files.copies) = (Some(user.clone()), false);
            let bytes = std::fs::read(&path).unwrap();
            let name = file_stem(&path.to_string_lossy());
            let started = std::time::Instant::now();
            let Some(song) = files.open_flp(&path, bytes.into(), None) else {
                println!("== {name}: NOT OPENED {:?}", files.message);
                continue;
            };
            let opening = started.elapsed().as_millis();
            let mut samples = crate::sample_cache::SampleCache::default();
            samples.load(&song, &crate::sample_cache::reader(&files));
            let mut peak = 0.0f32;
            let built = crate::plugins::rendering(|| {
                SongAudioEngine::playing(&song, 44_100.0, &samples, None)
            });
            match built {
                Ok(mut engine) => {
                    engine.play();
                    let started = std::time::Instant::now();
                    let mut out = vec![0.0f32; 2048];
                    for _ in 0..44_100 * 8 / 1024 {
                        engine.render(&mut out, 2);
                        peak = out.iter().fold(peak, |p, v| p.max(v.abs()));
                    }
                    println!("   8 s in {} ms", started.elapsed().as_millis());
                }
                Err(e) => println!("   NO ENGINE {e:?}"),
            }
            let count = song.channels.len();
            let racks: Vec<_> = (song.channels.iter())
                .flat_map(|c| &c.rack.modules)
                .filter(|m| m.params.first() != Some(&0.0))
                .map(|m| {
                    m.file
                        .plugin
                        .as_ref()
                        .map_or(m.type_id.to_string(), |p| p.name.clone())
                })
                .collect();
            println!("== {name}: {count} channels, {opening} ms, peak {peak:.3} {racks:?}");
            let lanes: Vec<_> = (song.channels.iter())
                .flat_map(|c| c.lanes.iter().map(move |l| (c, l)))
                .filter_map(|(c, l)| Some((c.name.as_str(), l.target?, l.clips.len())))
                .filter(|(_, t, _)| t.instance_id != 0 || t.param == 4)
                .collect();
            println!("   pitch {} moved {lanes:?}", song.channels[0].params.0[4]);
            for line in (files.message.iter().flatten()).chain(&heal::take_left_out()) {
                println!("   {}", line.replace('\n', " | "));
            }
        }
        let _ = std::fs::remove_dir_all(user);
    }

    /// WL Studio: each real project under `WL_FLP_DIR` renders whole, twice, as an export does: what the passes hold each
    /// ten seconds, and whether they are alike and finite.
    #[test]
    #[ignore = "needs WL_FLP_DIR"]
    fn real_projects_render() {
        use crate::render::{Render, RenderSpec};
        let user = std::env::temp_dir().join(format!("honeydew-renders-{}", std::process::id()));
        let root = PathBuf::from(std::env::var_os("WL_FLP_DIR").expect("WL_FLP_DIR"));
        let mut projects: Vec<_> = std::fs::read_dir(root)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        projects.sort();
        for path in projects {
            let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
            (files.user, files.copies) = (Some(user.clone()), false);
            let bytes = std::fs::read(&path).unwrap();
            let song = files.open_flp(&path, bytes.into(), None).unwrap();
            let mut samples = crate::sample_cache::SampleCache::default();
            samples.set_disk(crate::sample_cache::disk_locator(&files));
            samples.load(&song, &crate::sample_cache::reader(&files));
            let spec = RenderSpec {
                range: Default::default(),
                remainder: Default::default(),
                normalize: false,
                high_quality: true,
                rate: 44_100,
                solo: None,
                master_effects: true,
            };
            let started = std::time::Instant::now();
            println!("== {}", path.display());
            let mut render = Render::new(&song, &samples, spec).unwrap();
            let mut first = Vec::new();
            render.watch(&mut |block| first.extend_from_slice(block));
            println!("   pass 1 {:?}", started.elapsed());
            let levels = |audio: &[f32]| -> Vec<String> {
                let level =
                    |b: &[f32]| (b.iter().map(|v| v * v).sum::<f32>() / b.len() as f32).sqrt();
                audio
                    .chunks(2 * 441_000)
                    .map(|b| format!("{:.3}", level(b)))
                    .collect()
            };
            let odd = first.iter().filter(|v| !v.is_finite()).count();
            let peak = first.iter().fold(0f32, |m, v| m.max(v.abs()));
            println!("   {odd} not finite, peak {peak:.3}, {:?}", levels(&first));
            match render.finish() {
                Err(e) => println!("   {e:?}"),
                Ok(mut stream) => {
                    let mut second = Vec::new();
                    while !stream.done() {
                        if let Some([l, r]) = stream.step() {
                            second.extend(l.iter().zip(r).flat_map(|(l, r)| [*l, *r]));
                        }
                    }
                    let far = first
                        .iter()
                        .zip(&second)
                        .fold(0f32, |m, (a, b)| m.max((a - b).abs()));
                    println!(
                        "   pass 2: {} frames, {far:.4} apart, {:?}",
                        second.len() / 2,
                        levels(&second)
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(user);
    }

    /// WL Studio: a SoundFont Player channel plays its SoundFont, found in a folder below the project's, at its patch;
    /// a Slicex one the loop its state holds, from C5 up; and each says what it misses where the file is nowhere.
    #[test]
    fn fls_own_players_open_their_files() {
        let dir = std::env::temp_dir().join(format!("honeydew-players-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Project/Fonts")).unwrap();
        let font = crate::sf2::tests::soundfont(&[("Piano", 0, 0), ("Flute", 73, 0)]);
        std::fs::write(dir.join("Project/Fonts/Set.sf2"), font).unwrap();
        let player = |path: &str| {
            let mut state: Vec<u8> = [5i32, 74, 0, 128, 128, 0, -1]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            state.push(path.len() as u8);
            state.extend(path.as_bytes());
            state.extend([0xFF; 4]);
            Value::var(state)
        };
        // A WAV of a second, with cues at its start and its middle.
        let chunk = |id: &[u8; 4], body: &[u8]| {
            [&id[..], &(body.len() as u32).to_le_bytes(), body].concat()
        };
        let cue = |id: u32, at: u32| {
            let words = [id, at, u32::from_le_bytes(*b"data"), 0, 0, at];
            words.map(u32::to_le_bytes).concat()
        };
        let mut fmt = vec![1, 0, 1, 0];
        fmt.extend(44_100u32.to_le_bytes());
        fmt.extend(88_200u32.to_le_bytes());
        fmt.extend([2, 0, 16, 0]);
        let pcm: Vec<u8> = (0..44_100i32)
            .flat_map(|i| (((i % 100) * 200 - 10_000) as i16).to_le_bytes())
            .collect();
        let cues = [&2u32.to_le_bytes()[..], &cue(1, 0), &cue(2, 22_050)].concat();
        let wav = [
            &b"WAVE"[..],
            &chunk(b"fmt ", &fmt),
            &chunk(b"data", &pcm),
            &chunk(b"cue ", &cues),
        ]
        .concat();
        let mut slicex = vec![0; 8];
        slicex.push(8);
        slicex.extend(b"Loop.wav");
        slicex.extend([0; 4]);
        slicex.extend(chunk(b"RIFF", &wav));
        let channel = |i: u16, name: &str, plugin: &str, state: Value| {
            vec![
                ev(id::CH_NEW, Value::U16(i)),
                ev(id::CH_TYPE, Value::U8(2)),
                ev(id::PLUGIN_NAME, utf16(plugin)),
                ev(id::DISPLAY_NAME, utf16(name)),
                ev(id::PLUGIN_STATE, state),
            ]
        };
        let font = "Fruity Soundfont Player";
        let project = flp(
            96,
            [
                vec![ev(id::VERSION, Value::var(b"24.2.2.4597\0".to_vec()))],
                channel(0, "Wind", font, player(r"D:\Old PC\SET.SF2")),
                channel(1, "Gone", font, player(r"D:\Old PC\Other.sf2")),
                channel(2, "Break", "Slicex", Value::var(slicex)),
            ]
            .concat(),
        );
        let mut files = ProjectFiles::with_provider(Box::new(MemFiles::default()));
        (files.user, files.copies) = (Some(dir.join("User")), false);
        let song = files
            .open_flp(&dir.join("Project/Song.flp"), Cow::Borrowed(&project), None)
            .unwrap();
        let lines = files.message.clone().unwrap_or_default().join("\n");
        let kind = |c: usize| song.channels[c].kind;
        assert_eq!(kind(1), ChannelKind::Synth(SynthKind::SoundFontPlayer));
        let module = &song.channels[1].rack.modules[0];
        let font = crate::flm::sf2d::Sf2d::read(module.file.custom_data.as_deref().unwrap());
        assert_eq!(font.unwrap().patch, 1);
        assert_ne!(kind(2), ChannelKind::Synth(SynthKind::SoundFontPlayer));
        assert!(lines.contains("Gone: missing SoundFont"), "{lines}");
        assert!(
            !lines.contains("Wind") && !lines.contains("Break"),
            "{lines}"
        );
        assert_eq!(kind(3), ChannelKind::Synth(SynthKind::Slicer));
        let slicer = &song.channels[3].rack.modules[0];
        assert_eq!(slicer.file.key_low, 60);
        let mut samples = crate::sample_cache::SampleCache::default();
        samples.load(&song, &reader(&files));
        assert_eq!(samples.missing().count(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_zipped_project_finds_its_samples_and_sums_up_every_stand_in_once() {
        let project = flp(
            96,
            vec![
                ev(id::VERSION, Value::var(b"24.2.2.4597\0".to_vec())),
                ev(id::PAT_NEW, Value::U16(1)),
                ev(
                    id::PAT_NOTES,
                    Value::var(
                        [
                            note(0, 0, 24, 60, 100),
                            note(0, 1, 96, 60, 100),
                            note(0, 2, 96, 64, 100),
                        ]
                        .concat(),
                    ),
                ),
                ev(id::CH_NEW, Value::U16(0)),
                ev(id::CH_TYPE, Value::U8(0)),
                ev(id::DISPLAY_NAME, utf16("Kick")),
                ev(
                    id::SAMPLE_PATH,
                    utf16(r"%FLStudioFactoryData%\Data\Patches\Packs\Drums\Kicks\FPC_Kick_01.wav"),
                ),
                ev(id::CH_NEW, Value::U16(1)),
                ev(id::CH_TYPE, Value::U8(0)),
                ev(id::DISPLAY_NAME, utf16("Vox")),
                ev(id::SAMPLE_PATH, utf16(r"C:\Users\me\Samples\vox.wav")),
                ev(id::CH_NEW, Value::U16(2)),
                ev(id::CH_TYPE, Value::U8(2)),
                ev(id::PLUGIN_NAME, utf16("Fruity Wrapper")),
                ev(id::PLUGIN_STATE, wrapper("Serum")),
                ev(id::CH_TARGET, Value::U16(1)),
                ev(id::MX_FLAGS, Value::var(vec![0; 12])),
                ev(id::MX_OUTPUT, Value::U32(0)),
                ev(id::MX_FLAGS, Value::var(vec![0; 12])),
                ev(id::PLUGIN_NAME, utf16("Fruity Limiter")),
                ev(id::MX_SLOT, Value::U16(0)),
                ev(id::PLUGIN_NAME, utf16("Gross Beat")),
                ev(id::MX_SLOT, Value::U16(1)),
                ev(id::MX_OUTPUT, Value::U32(0)),
            ],
        );
        let wav = honeydew_audio::wav_writer::float32_wav(44_100, &[[0.5f32; 64]]);
        let zip = crate::zip::write(&[
            ("Beat.flp".into(), project),
            ("samples/vox.wav".into(), wav.clone()),
        ])
        .unwrap();
        let mut files =
            ProjectFiles::with_provider(Box::new(MemFiles::with_file("Beat.zip", &zip)));
        files.open();
        let song = files.poll(&mut Song::default()).expect("the project opens");
        // Untitled, titled after the archive.
        assert_eq!((song.title.as_str(), files.path.as_deref()), ("Beat", None));
        // The archive's vox.wav is kept with the project's files and plays in its channel.
        let kept = Path::new(UNZIPPED_FOLDER).join("Beat/vox.wav");
        assert_eq!(files.read_user_file(&kept).unwrap(), wav);
        assert_eq!(
            song.channels[2].kind,
            ChannelKind::Synth(SynthKind::DwSampler)
        );
        // The kick, whose FL path cannot resolve, plays our kit's; Serum, our closest instrument.
        // It stays a notes channel: a missing kick does not turn its channel into a drum kit.
        assert_eq!(
            song.channels[1].kind,
            ChannelKind::Synth(SynthKind::SuperSaw)
        );
        assert_eq!(
            song.channels[3].kind,
            ChannelKind::Synth(SynthKind::MiniSynth)
        );
        let Some(Overlay::Message {
            tag,
            lines,
            confirm,
            ..
        }) = files.take_overlay()
        else {
            panic!("one summary");
        };
        assert_eq!(
            (tag, confirm),
            (LOCATE_TAG, Some((LOCATE.to_owned(), "OK".to_owned())))
        );
        assert_eq!(
            lines,
            [
                crate::project_files::STAND_INS,
                r"Kick: missing sample ...\Kicks\FPC_Kick_01.wav, plays Wood Mallet",
                "Serum: Serum replaced by Neon Ribbon",
                "Serum: Fruity Limiter as WL Limiter at its default settings",
                "Serum: Gross Beat as WL Beat Bender, its settings can't be read",
            ]
        );
        assert_eq!(files.missing_names(), ["FPC_Kick_01.wav"]);
    }

    #[test]
    fn a_bundled_program_and_a_zone_list_export_as_layers_of_their_zones_and_play_on_every_key_when_opened_again()
     {
        use crate::content::bundle::{Kind, tests::fixture};
        use crate::flm::chunk::ContentRoot;
        use crate::ui::save_dialog::ExportFormat;
        use honeydew_audio::device::AudioRenderer;
        let tmp = crate::project_files::content::tests::Temp::new("flp-zones");
        let sine: Vec<f32> = (0..4410).map(|i| (i as f32 * 0.0627).sin() * 0.5).collect();
        let flac = honeydew_audio::flac_writer::flac(44_100, 16, &[sine]);
        let zone = |root, key_low, key_high| Zone {
            root,
            key_low,
            key_high,
            ..Zone::default()
        };
        let zones = [
            (zone(48, 0, 53), "C4.flac"),
            (zone(60, 54, 65), "C5.flac"),
            (zone(72, 66, 128), "C6.flac"),
        ];
        let rows: Vec<_> = zones.iter().map(|&(z, f)| (z, f, 4410, false)).collect();
        let mut members = vec![("Test Piano.dwp".to_owned(), dwp::write("Test Piano", &rows))];
        members.extend(zones.map(|(_, f)| (format!("Test Piano/{f}"), flac.clone())));
        let members = members
            .iter()
            .map(|(n, b)| (n.as_str(), b.clone()))
            .collect();
        let program = "Presets/DW Sampler/Keys/Test Piano.dwp";
        let bundle = fixture(&tmp.0, &[(Kind::Program, program, members)]);
        // Zones a preset lists in its `CSTM` (`ZONE`s: the path, then root, keys, velocities…), of user files.
        let wav = honeydew_audio::wav_writer::float32_wav(44_100, &[[0.5f32; 4410]]);
        let listed = |file: &str, root: u8, lo: u8, hi: u8| {
            let mut body = format!("@L@\0My Samples/{file}").into_bytes();
            body.resize(1024, 0);
            body.extend([root, lo, hi, 0, 127]);
            body.resize(1065, 0);
            [&b"ZONE"[..], &1065u32.to_le_bytes(), &body].concat()
        };
        let mem = MemFiles::default();
        let mut files = ProjectFiles::with_provider(Box::new(mem.clone()));
        let factory = crate::content::Factory::new(Vec::new()).with_bundle(bundle);
        files.factory = Box::leak(Box::new(factory));
        for file in ["Low.wav", "High.wav"] {
            let path = Path::new("My Samples").join(file);
            files.write_user_file(&path, wav.clone()).unwrap();
        }
        let mut song = Song::default();
        for name in ["Grand Piano", "Close Grand"] {
            song.add_channel(ChannelKind::Synth(SynthKind::DwSampler));
            let channel = song.channels.last_mut().unwrap();
            channel.name = name.into();
            gm::instrument(&mut channel.rack, SynthKind::DwSampler);
            channel.lanes[0].add_clip(0, 4.0).events = vec![Event::Note {
                pos: 0,
                len_beats: 1.0,
                key: 60,
                velocity: 200,
                pan: 127,
                slide: false,
            }];
        }
        let path = ContentPath::Shorthand {
            root: ContentRoot::App,
            relative: format!("Built-in/{program}"),
        };
        pick_dw_program(&mut song.channels[1].rack.modules[0], &path, None);
        let blob = [
            &b"10WD"[..],
            &listed("Low.wav", 48, 0, 59),
            &listed("High.wav", 72, 60, 127),
        ]
        .concat();
        song.channels[2].rack.modules[0].file.custom_data = Some(blob);

        files.export(&song, ExportFormat::Flp, "Song", false);
        let zip = (mem
            .0
            .borrow()
            .files
            .get(Path::new("My Songs/Song.zip"))
            .cloned())
        .unwrap();
        let entries = crate::zip::read(&zip, u64::MAX).unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(
            names,
            [
                "Song.flp",
                "Grand Piano C4.wav",
                "Grand Piano C5.wav",
                "Grand Piano C6.wav",
                "Close Grand C4.wav",
                "Close Grand C6.wav"
            ]
        );
        // Their sounds carry over whole: nothing to sum up.
        assert!(
            files.export_notices.is_empty(),
            "{:?}",
            files.export_notices
        );
        // Each a Layer of a Sampler for each zone, on its keys at its root.
        let flp = crate::flp::import::import(&entries[0].data, files.factory).unwrap();
        let samplers: Vec<_> = (flp.samples.iter())
            .map(|s| (s.channel, s.path.as_str(), s.root, s.zone))
            .collect();
        assert_eq!(
            samplers,
            [
                (1, "Grand Piano C4.wav", 48, Some((0, 53))),
                (1, "Grand Piano C5.wav", 60, Some((54, 65))),
                (1, "Grand Piano C6.wav", 72, Some((66, 127))),
                (2, "Close Grand C4.wav", 48, Some((0, 59))),
                (2, "Close Grand C6.wav", 72, Some((60, 127)))
            ]
        );

        // Opened again: a DW Sampler of the zones each, which sounds low, in the middle and high.
        let mut opened =
            ProjectFiles::with_provider(Box::new(MemFiles::with_file("Song.zip", &zip)));
        opened.open();
        let back = opened
            .poll(&mut Song::default())
            .expect("the project opens");
        let names: Vec<_> = back.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["MASTER", "Grand Piano", "Close Grand"]);
        let mut cache = SampleCache::default();
        cache.load(&back, &reader(&opened));
        for (channel, key) in [1, 2]
            .into_iter()
            .flat_map(|c| [(c, 30), (c, 60), (c, 100)])
        {
            let mut engine =
                crate::audio_engine::SongAudioEngine::with_samples(&back, 48_000.0, &cache)
                    .unwrap();
            engine.note_on(channel, key, 1.0);
            let mut out = vec![0.0; 2 * 4800];
            engine.render(&mut out, 2);
            assert!(
                out.iter().any(|s| s.abs() > 1e-3),
                "channel {channel} key {key} sounds"
            );
        }
    }
}
