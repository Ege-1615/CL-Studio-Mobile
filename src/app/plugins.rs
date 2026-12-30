//! Third-party plugins in the app (desktop; `crate::plugins`): the scan's start and results, the instances kept in
//! step with the song every frame, the param changes a plugin's own editor makes, and what went wrong.
//!
//! A plugin's editor moving one of its params is a hand move on the module: the song value, a `SetParam` for the
//! engine's saved value, the song-changed flag and no undo step ([`SongEdit::ChannelParam`], as the rack's controls),
//! and it is the recent control, so REC records it and the CTRL menu automates it. A built-in plugin's knob menu's
//! `Create automation clip` adds its automation track (#113).

use eframe::egui;
use honeydew_audio::device::AudioCommand;

use super::{HoneydewApp, LastSong};
use crate::audio_link::Handover;
use crate::metrics::Metrics;
use crate::plugins;
use crate::song::AutomationTarget;
use crate::ui::UiCtx;
use crate::ui::views::{self, Answer, Nav, Overlay, SongEdit};

/// The message tag of the plugins' notices.
const NOTICE_TAG: &str = "plugin notice";
/// The question about a song whose opening did not end last time (WL Studio).
const UNFINISHED_TAG: &str = "unfinished song";
/// The message that offers to run the setup picked (WL Studio).
#[cfg(not(target_arch = "wasm32"))]
const SETUP_TAG: &str = "plugin setup";

/// The worker of [`HoneydewApp::list_plugin_presets`] found new ones.
#[cfg(not(target_arch = "wasm32"))]
static PRESETS_LISTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl HoneydewApp {
    /// At the start: the cached scan, and a background scan of new and changed plugin files.
    pub(super) fn start_plugins(&mut self, ctx: &egui::Context) {
        let cache = self
            .storage
            .as_deref()
            .and_then(|s| s.get_string(plugins::CACHE_KEY));
        plugins::set_slide_ranges(self.settings.plugin_slides.clone());
        plugins::start(ctx, cache, &self.settings.plugin_folders);
        self.plugin_folders();
    }

    /// `VSTS/<plugin>/Presets` for each plugin installed (WL Studio).
    fn plugin_folders(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut folders: Vec<_> = plugins::available().iter().map(plugins::folder).collect();
            folders.dedup();
            if !folders.is_empty() {
                let folders = folders.iter().map(String::as_str);
                self.files.make_plugin_folders(folders);
                self.list_plugin_presets();
            }
        }
    }

    /// Looks on a worker for the preset files the plugins' makers keep in folders of their own (WL Studio), which the
    /// plugins' folders then list.
    #[cfg(not(target_arch = "wasm32"))]
    fn list_plugin_presets(&mut self) {
        use crate::project_files::{plugin_presets, preset_formats};
        let Some(vsts) = self.files.vsts_dir().filter(|_| !cfg!(test)) else {
            return;
        };
        let plugins: Vec<_> = (plugins::available().iter())
            .filter(|p| {
                crate::plugins::builtin::all()
                    .iter()
                    .all(|b| b.uid != p.uid)
            })
            .map(|p| (plugins::folder(p), p.name.clone(), p.vendor.clone()))
            .collect();
        // `Documents`, wherever the system has it: the user folder's.
        let documents = vsts.parent().and_then(|user| user.parent());
        let mut bases = preset_formats::bases(documents.map(Into::into));
        bases.extend(self.settings.plugin_folders.iter().map(Into::into));
        std::thread::spawn(move || {
            if plugin_presets::list_installed(&vsts, &plugins, &bases) {
                PRESETS_LISTED.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        });
    }

    /// Every frame, early: the scan's result kept, the instances matched to the song, the plugins' own param changes
    /// applied, and their notices shown once no other message is.
    pub(super) fn plugins_frame(&mut self, ctx: &egui::Context, tick: u64) {
        if plugins::poll_scan()
            && let Some(storage) = self.storage.as_deref_mut()
        {
            storage.set_string(plugins::CACHE_KEY, plugins::cache_json());
            self.settings_unflushed = true;
            self.plugin_folders();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if PRESETS_LISTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.files.library_changed();
        }
        #[cfg(not(target_arch = "wasm32"))]
        for presets in plugins::take_presets() {
            self.files.keep_plugin_presets(&presets);
        }
        if let Some(ranges) = plugins::take_slide_ranges() {
            self.settings.plugin_slides = ranges;
        }
        plugins::sync(&self.song);
        if plugins::adopt_params(&mut self.song) {
            self.song_edited(SongEdit::RackRebuild, tick);
        }
        let mut moved = false;
        for m in plugins::idle() {
            let Some(channel) = self.song.channels.iter().position(|c| c.id == m.channel_id) else {
                continue;
            };
            let target = AutomationTarget {
                instance_id: m.instance_id,
                param: m.param,
            };
            self.recent = Some((m.channel_id, target));
            let Some(value) = self.song.channels[channel]
                .param_mut(target)
                .filter(|_| m.gesture == 1)
            else {
                continue;
            };
            *value = m.value.clamp(0.0, 1.0);
            self.audio.send(AudioCommand::SetParam {
                channel,
                instance_id: m.instance_id,
                index: m.param,
                value: m.value.clamp(0.0, 1.0),
            });
            moved = true;
        }
        if moved {
            self.song_edited(SongEdit::ChannelParam, tick);
        }
        // Issue #113: a built-in plugin's knob menu's `Create automation clip` is `Add automation track` for its param.
        for (channel_id, instance_id, param) in plugins::take_automate() {
            if let Some(channel) = self.song.channels.iter().position(|c| c.id == channel_id) {
                let target = AutomationTarget { instance_id, param };
                self.recent = Some((channel_id, target));
                self.add_automation_track(channel, target, tick);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((name, result)) = plugins::unpack::take() {
            let lines = self.plugin_unpacked(&name, result);
            // On Windows the setup itself can always be run instead.
            let run = plugins::unpack::runnable().is_some();
            self.navigate(Nav::Open(Overlay::Message {
                tag: if run { SETUP_TAG } else { NOTICE_TAG },
                lines,
                confirm: run.then(|| ("Run the setup".into(), "OK".into())),
                extra: None,
            }));
        }
        #[cfg(not(target_arch = "wasm32"))]
        if self.nav.take_answer(SETUP_TAG) == Some(true)
            && let Some(setup) = plugins::unpack::runnable()
        {
            plugins::unpack::run(setup, ctx.clone());
        }
        #[cfg(bridged)]
        self.plugin_runtime();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(ran) = plugins::unpack::take_ran() {
            let line = match ran {
                Ok(()) => "The setup has ended: scanning for new plugins.".to_owned(),
                Err(err) => err,
            };
            plugins::rescan_folders(&self.settings.plugin_folders, false);
            self.navigate(Nav::Open(Overlay::Message {
                tag: NOTICE_TAG,
                lines: vec![line],
                confirm: None,
                extra: None,
            }));
        }
        let message = |o: &Overlay| matches!(o, Overlay::Message { .. });
        if !self.nav.overlays.iter().any(message) {
            let mut lines = plugins::take_notices();
            let left_out = crate::audio_engine::heal::take_left_out();
            if !left_out.is_empty() {
                lines.push("Some of this project can't play here and stays silent:".into());
                let more = left_out.len().saturating_sub(8);
                lines.extend(left_out.into_iter().take(8));
                if more > 0 {
                    lines.push(format!("and {more} more"));
                }
            }
            if !lines.is_empty() {
                self.navigate(Nav::Open(Overlay::Message {
                    tag: NOTICE_TAG,
                    lines,
                    confirm: None,
                    extra: None,
                }));
            }
        }
        if let Some(after) = plugins::idle_after() {
            ctx.request_repaint_after(after);
        }
        // What a built-in plugin's editor saved where there is no save dialog (Tesla's `Save`, on Android and the web).
        for (path, bytes) in os_plugkit::embed::take_saved() {
            self.files.keep_saved(&path, bytes);
        }
    }

    /// SETTINGS `Windows plugin support` on a phone: its question's answer, and how its installation ended.
    #[cfg(bridged)]
    fn plugin_runtime(&mut self) {
        use crate::plugins::bridge;
        use crate::ui::views::main_menu::PLUGIN_RUNTIME_TAG;
        use std::sync::atomic::{AtomicBool, Ordering};
        // An update of the app that needs a newer one gets it by itself, once a start.
        static LOOKED: AtomicBool = AtomicBool::new(false);
        if !LOOKED.swap(true, Ordering::Relaxed) && bridge::outdated() {
            bridge::download();
        }
        if self.nav.take_answer(PLUGIN_RUNTIME_TAG) == Some(true) {
            match bridge::installed() {
                false => bridge::download(),
                true => {
                    if let Err(err) = bridge::remove() {
                        eprintln!("the plugin runtime is not removed: {err}");
                    }
                }
            }
        }
        let Some(ended) = bridge::take_end() else {
            return;
        };
        let lines = match ended {
            Ok(()) => {
                plugins::rescan_folders(&self.settings.plugin_folders, true);
                vec![
                    "Windows plugins can run now.".into(),
                    "Add the folder of your .vst3, .dll or .clap files under Plugin folders."
                        .into(),
                ]
            }
            Err(why) => vec![
                "The Windows plugin support could not be installed.".into(),
                why,
            ],
        };
        self.navigate(Nav::Open(Overlay::Message {
            tag: NOTICE_TAG,
            lines,
            confirm: None,
            extra: None,
        }));
    }

    /// After the screens (WL Studio): while the song just opened starts its plugins, one a frame, which one is next and
    /// how many are in, with an X that leaves the rest out; once all are in, the engine that plays them.
    pub(super) fn plugins_load(&mut self, ctx: &egui::Context, m: &Metrics, tick: u64) {
        self.unfinished_answer(ctx);
        let Some((done, all, next)) = plugins::loading() else {
            if self.files.take_from_flp() {
                self.stand_in_for_missing(tick);
            }
            if std::mem::take(&mut self.plugins_loading) {
                self.settings.interrupted_loading = false;
                self.rebuild_as(tick, Handover::Edit);
            }
            return;
        };
        if !std::mem::replace(&mut self.plugins_loading, true)
            && !self.settings_saved.interrupted_loading
        {
            // Kept before the first starts: a plugin that brings the app down, or never comes back, is asked about.
            self.settings.interrupted_loading = true;
            if let Some(storage) = self.storage.as_deref_mut() {
                self.settings.save(storage);
                storage.flush();
            }
            self.settings_saved = self.settings.clone();
        }
        let cx = UiCtx {
            theme: &self.theme,
            m,
        };
        let title = crate::i18n::tr("Loading the project's plugins...");
        views::busy(ctx, &cx, title);
        let hint = crate::i18n::tr("The X opens the project without the rest.");
        let caption = format!("{} / {all}   {next}\n{hint}", done + 1);
        if views::busy_progress(ctx, &cx, title, done as f32 / all as f32, &caption) {
            plugins::skip_loading();
        } else {
            plugins::load_next();
        }
        ctx.request_repaint();
    }

    /// Once an FLP's plugins are in (WL Studio): a channel whose plugin is not here, or did not start, plays a DW Sampler of
    /// the closest sound instead of nothing. A song of our own keeps such a plugin and its settings, for where it runs.
    fn stand_in_for_missing(&mut self, tick: u64) {
        // Without sound nothing started them yet.
        plugins::sync(&self.song);
        let mut lines = Vec::new();
        for (id, instance) in plugins::silent_instruments(&self.song) {
            let Some(index) = self.song.channels.iter().position(|c| c.id == id) else {
                continue;
            };
            let channel = &self.song.channels[index];
            let module = channel.rack.get(instance);
            let Some(plugin) = module.and_then(|m| m.file.plugin.as_deref()) else {
                continue;
            };
            let (name, plugin) = (channel.name.clone(), plugin.name.clone());
            let names = [name.as_str(), plugin.as_str()];
            let sound = crate::smf::gm::stand_in_notes(
                &mut self.song,
                index,
                &names,
                Some(&plugin),
                self.files.factory,
            );
            lines.push(format!("{name}: {plugin} replaced by {sound}"));
        }
        if lines.is_empty() {
            return;
        }
        let more = lines.len().saturating_sub(8);
        lines.truncate(8);
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        self.song_edited(SongEdit::Final, tick);
        self.navigate(Nav::Open(Overlay::Message {
            tag: NOTICE_TAG,
            lines,
            confirm: None,
            extra: None,
        }));
    }

    /// Asks whether to open `last`, whose opening did not end last time (the app was closed or went down in it).
    pub(super) fn ask_unfinished(&mut self, last: LastSong) {
        let name = match &last {
            LastSong::Unsaved(state) => crate::project_files::recent_path_of(state),
            LastSong::File(path) => Some(path.clone()),
        };
        let name = name.and_then(|p| Some(p.file_stem()?.to_string_lossy().into_owned()));
        self.unfinished = Some(last);
        self.navigate(Nav::Open(Overlay::Message {
            tag: UNFINISHED_TAG,
            lines: (name.into_iter())
                .chain(["This project did not finish opening last time.".into()])
                .collect(),
            confirm: Some(("Open".into(), "Not now".into())),
            extra: Some("Without plugins".into()),
        }));
    }

    fn unfinished_answer(&mut self, ctx: &egui::Context) {
        if self.unfinished.is_none() {
            return;
        }
        let Some(answer) = self.nav.take_choice(UNFINISHED_TAG) else {
            return;
        };
        let Some(last) = self.unfinished.take() else {
            return;
        };
        match (answer, last) {
            (Answer::No, LastSong::File(_)) => {}
            // Its changes are nowhere else, and the next song's take their place.
            (Answer::No, LastSong::Unsaved(state)) => match self.files.keep_recovered(&state) {
                Ok(name) => {
                    // The next start opens what is open now.
                    self.files.autosave(self.song.clone());
                    self.files.flash(&format!("Kept in My Songs as\n{name}"));
                }
                Err(err) => eprintln!("the last project was not kept: {err}"),
            },
            (answer, last) => {
                self.skip_plugins = answer == Answer::Extra;
                self.reopen(ctx, last);
            }
        }
    }

    /// `Download Plugin` unpacked the setup `name` (WL Studio): where plugins are hosted, its folder is searched from
    /// now on; the sounds, presets and songs in it that WL Studio opens itself are offered as a picked folder's are,
    /// where it holds no plugin that runs here. Returns what the message says.
    #[cfg(not(target_arch = "wasm32"))]
    fn plugin_unpacked(
        &mut self,
        name: &str,
        result: Result<plugins::unpack::Unpacked, String>,
    ) -> Vec<String> {
        let unpacked = match result {
            Ok(unpacked) => unpacked,
            Err(err) if name.is_empty() => return vec![err],
            Err(err) if plugins::unpack::runnable().is_some() => {
                let run = "Run the setup instead: WL Studio finds its plugins once it has ended.";
                return vec![name.to_owned(), err, run.into()];
            }
            Err(err) if cfg!(target_os = "android") => {
                let hint = "Phones can't run a setup: unpack it on a PC and add its sounds with a \
                            library folder.";
                return vec![name.to_owned(), err, hint.into()];
            }
            Err(err) => return vec![name.to_owned(), err],
        };
        let (files, found) = (&unpacked.files, plugins::unpack::plugins(&unpacked.files));
        let count = |n: usize, what: &str| format!("{n} {what}{}", if n == 1 { "" } else { "s" });
        let folder = unpacked.dir.file_name().unwrap_or_default();
        let mut lines = vec![format!(
            "Unpacked {} into \"{}/{}\"",
            count(files.len(), "file"),
            plugins::unpack::FOLDER,
            folder.to_string_lossy()
        )];
        let hosted = cfg!(plugin_host) && found > 0;
        if hosted {
            if let Some(dir) = unpacked.dir.parent().map(|d| d.display().to_string())
                && !self.settings.plugin_folders.contains(&dir)
            {
                self.settings.plugin_folders.push(dir);
            }
            plugins::rescan_folders(&self.settings.plugin_folders, false);
            lines.push(format!(
                "{} in it. Once scanned, find the plugin under Add module.",
                count(found, "plugin file")
            ));
            #[cfg(bridged)]
            let hint = match plugins::bridge::installed() {
                true => "If it doesn't show, it does not run on a phone.",
                false => "Download the Windows plugin support in SETTINGS first: it runs them.",
            };
            #[cfg(not(bridged))]
            let hint =
                "If it doesn't show or asks for a licence, run its setup in Windows, then Rescan.";
            lines.push(hint.into());
        } else if found > 0 {
            lines.push(
                "It is a Windows plugin: this phone can't run it. It plays in WL Studio on Windows."
                    .into(),
            );
        }
        if !hosted {
            let sounds = self.files.offer_folder(&unpacked.dir, files);
            if sounds > 0 {
                lines.push(format!(
                    "{} WL Studio can open itself: import them next.",
                    count(sounds, "file")
                ));
            }
        }
        lines
    }
}
