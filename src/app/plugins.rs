//! Third-party plugins in the app (desktop; `crate::plugins`): the scan's start and results, the instances kept in
//! step with the song every frame, the param changes a plugin's own editor makes, and what went wrong.
//!
//! A plugin's editor moving one of its params is a hand move on the module: the song value, a `SetParam` for the
//! engine's saved value, the song-changed flag and no undo step ([`SongEdit::ChannelParam`], as the rack's controls),
//! and it is the recent control, so REC records it and the CTRL menu automates it. A built-in plugin's knob menu's
//! `Create automation clip` adds its automation track (#113).

use eframe::egui;
use honeydew_audio::device::AudioCommand;

use super::HoneydewApp;
use crate::plugins;
use crate::song::AutomationTarget;
use crate::ui::views::{Nav, Overlay, SongEdit};

/// The message tag of the plugins' notices.
const NOTICE_TAG: &str = "plugin notice";
/// The message that offers to run the setup picked (WL Studio).
#[cfg(not(target_arch = "wasm32"))]
const SETUP_TAG: &str = "plugin setup";

impl HoneydewApp {
    /// At the start: the cached scan, and a background scan of new and changed plugin files.
    pub(super) fn start_plugins(&mut self, ctx: &egui::Context) {
        let cache = self
            .storage
            .as_deref()
            .and_then(|s| s.get_string(plugins::CACHE_KEY));
        plugins::set_slide_ranges(self.settings.plugin_slides.clone());
        plugins::start(ctx, cache, &self.settings.plugin_folders);
    }

    /// Every frame, early: the scan's result kept, the instances matched to the song, the plugins' own param changes
    /// applied, and their notices shown once no other message is.
    pub(super) fn plugins_frame(&mut self, ctx: &egui::Context, tick: u64) {
        if plugins::poll_scan()
            && let Some(storage) = self.storage.as_deref_mut()
        {
            storage.set_string(plugins::CACHE_KEY, plugins::cache_json());
            self.settings_unflushed = true;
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
            Err(err) if !cfg!(plugin_host) => {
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
            lines.push(
                "If it doesn't show or asks for a licence, run its setup in Windows, then Rescan."
                    .into(),
            );
        } else if found > 0 {
            lines.push(
                "It is a Windows plugin: phones can't run those. It plays in WL Studio on Windows."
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
