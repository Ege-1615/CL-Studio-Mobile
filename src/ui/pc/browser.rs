//! The PC interface's browser: the folders of sounds and songs as a tree, docked on the left. A click opens a folder or
//! plays a sound; a sound dragged onto the playlist becomes an audio clip where it lands, and a double click puts it at
//! the playhead; a double click on a song opens it. `VSTS` holds each plugin's presets: a click on one loads it into that
//! plugin on the current channel, a double click where there is none adds the plugin with it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;

use eframe::egui::{Align2, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};
use honeydew_audio::device::AudioCommand;

use super::{lighter, title_bar};
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::plugins;
use crate::project_files::plugin_presets::{self, PLUGIN_PRESETS, VSTS_FOLDER};
use crate::project_files::{PRESET_EXT, Replace, SAMPLES_FOLDER, is_audio, is_project};
use crate::ui::main_menu::SongEntry;
use crate::ui::views::AppCtx;
use crate::ui::views::preset_picker;
use crate::ui::views::sample_picker::{self, Decoding};
use crate::ui::{file_drag, tooltip, widgets};

/// Sizes in U: a row, how far a level goes in, the title bar.
const ROW: f32 = 0.95;
const INDENT: f32 = 0.55;
const TITLE_H: f32 = 0.9;
const BAR: f32 = 0.3;

/// The browser's state: the folders open, their listings as last read, the row last clicked, and the sound that decodes
/// to play.
#[derive(Default)]
pub struct Browser {
    open: HashSet<PathBuf>,
    listed: HashMap<PathBuf, Vec<SongEntry>>,
    selected: Option<PathBuf>,
    decoding: Option<Decoding>,
    scroll: f32,
    /// The rows of the trees with these roots, until a folder opens, closes or is read again.
    rows: Option<(Vec<(String, PathBuf)>, Rc<Vec<Row>>)>,
    /// The first frame opened the user's samples.
    started: bool,
    /// The library's changes as last read.
    changes: u64,
    /// The instrument plugin (`format:id`) to add a channel of, which the app takes, and the preset it then loads.
    pub add: Option<&'static str>,
    waiting: Option<PathBuf>,
}

/// A row as shown: its name, path and depth, and whether it is a folder.
struct Row {
    name: String,
    path: PathBuf,
    depth: usize,
    folder: bool,
}

/// A plugin's preset, in `VSTS`.
fn is_preset(path: &Path) -> bool {
    plugin_presets::is_plugin_preset(path)
        || (path.extension().is_some_and(|e| e == PRESET_EXT)
            && path.parent().is_some_and(|p| p.ends_with(PLUGIN_PRESETS)))
}

/// What is in `folder` of `VSTS`: folders and presets.
fn presets_in(folder: &Path) -> Vec<SongEntry> {
    // The list of a maker's files is a folder of them.
    if let Some(listed) = plugin_presets::listed(folder) {
        let entry = |(name, path, is_folder): (String, PathBuf, bool)| SongEntry {
            name: match is_folder {
                true => name,
                false => path
                    .file_stem()
                    .map_or(name, |n| n.to_string_lossy().into_owned()),
            },
            is_folder,
            recency: 0,
            path,
        };
        return listed.into_iter().map(entry).collect();
    }
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let entry = |path: PathBuf| {
        let is_folder = path.is_dir() || path.ends_with(plugin_presets::LIST);
        let name = if is_folder {
            path.file_name()
        } else {
            path.file_stem()
        };
        let name = match path.ends_with(plugin_presets::LIST) {
            true => path.file_stem(),
            false => name,
        };
        Some(SongEntry {
            name: name?.to_string_lossy().into_owned(),
            is_folder,
            recency: 0,
            path: path.clone(),
        })
    };
    entries.filter_map(|e| entry(e.path())).collect()
}

/// The folder of the plugin whose presets' folder, or a file in it, `path` is.
fn plugin_of(path: &Path) -> Option<String> {
    let presets = path.ancestors().find(|p| p.ends_with(PLUGIN_PRESETS))?;
    Some(
        presets
            .parent()?
            .file_name()?
            .to_string_lossy()
            .into_owned(),
    )
}

/// The entries the tree shows of a listing: folders and the files the app plays or opens, folders first, by name.
fn shown(mut entries: Vec<SongEntry>) -> Vec<SongEntry> {
    entries
        .retain(|e| e.is_folder || is_audio(&e.path) || is_project(&e.path) || is_preset(&e.path));
    entries.sort_by_key(|e| (!e.is_folder, e.name.to_lowercase()));
    entries
}

impl Browser {
    /// The trees' roots: the bundled sounds, the user's folders, the songs.
    fn roots(app: &AppCtx) -> Vec<(String, PathBuf)> {
        let ours = Path::new(crate::content::ROOT).join(crate::content::SAMPLES);
        let mut roots = vec![("WL Studio".to_owned(), ours)];
        if let Some(user) = app.files.user_dir() {
            for folder in [SAMPLES_FOLDER, crate::project_files::RECORDINGS_FOLDER] {
                roots.push((folder.to_owned(), user.join(folder)));
            }
            roots.push((
                crate::ui::main_menu::SONGS_FOLDER.to_owned(),
                user.join(crate::ui::main_menu::SONGS_FOLDER),
            ));
        }
        if let Some(vsts) = app.files.vsts_dir().filter(|dir| dir.is_dir()) {
            roots.push((VSTS_FOLDER.to_owned(), vsts));
        }
        for added in &app.settings.all_library_folders() {
            let path = PathBuf::from(added);
            let name = path
                .file_name()
                .map_or(added.clone(), |n| n.to_string_lossy().into());
            roots.push((name, path));
        }
        roots
    }

    fn list(&mut self, app: &AppCtx, folder: &Path) -> &[SongEntry] {
        (self.listed.entry(folder.to_owned())).or_insert_with(|| {
            let songs = folder.ends_with(crate::ui::main_menu::SONGS_FOLDER)
                || folder
                    .components()
                    .any(|c| c.as_os_str() == crate::ui::main_menu::SONGS_FOLDER);
            let vsts = app
                .files
                .vsts_dir()
                .is_some_and(|dir| folder.starts_with(dir));
            let listed = match songs {
                _ if vsts => Ok(presets_in(folder)),
                true => app.files.library.list(Some(folder)),
                false => app.files.sample_library().list(Some(folder)),
            };
            shown(listed.unwrap_or_default())
        })
    }

    fn rows(&mut self, app: &AppCtx) -> Rc<Vec<Row>> {
        let roots = Self::roots(app);
        if let Some((of, rows)) = &self.rows
            && *of == roots
        {
            return rows.clone();
        }
        let mut rows = Vec::new();
        for (name, path) in roots.clone() {
            self.walk(app, name, path, 0, &mut rows);
        }
        let rows = Rc::new(rows);
        self.rows = Some((roots, rows.clone()));
        rows
    }

    fn walk(
        &mut self,
        app: &AppCtx,
        name: String,
        path: PathBuf,
        depth: usize,
        rows: &mut Vec<Row>,
    ) {
        let open = self.open.contains(&path);
        rows.push(Row {
            name,
            path: path.clone(),
            depth,
            folder: true,
        });
        if !open || depth > 12 {
            return;
        }
        for entry in self.list(app, &path).to_vec() {
            match entry.is_folder {
                true => self.walk(app, entry.name, entry.path, depth + 1, rows),
                false => rows.push(Row {
                    name: entry.name,
                    path: entry.path,
                    depth: depth + 1,
                    folder: false,
                }),
            }
        }
    }

    /// Draws the browser in `rect` and takes its input.
    pub fn show(&mut self, ui: &mut Ui, app: &mut AppCtx, rect: Rect) {
        let cx = app.cx;
        let (m, c) = (cx.m, &cx.theme.colors);
        let u = m.u(1.0);
        let base = Id::new("pc browser");
        if !std::mem::replace(&mut self.started, true) {
            self.open
                .insert(Path::new(crate::content::ROOT).join(crate::content::SAMPLES));
        }
        ui.interact(rect, base, Sense::click_and_drag());
        let back = lighter(c.background.to_color32(), 0.85);
        ui.painter().rect_filled(rect, 0.0, back);
        let (bar, body) = rect.split_top_bottom_at_y(m.round_px(rect.top() + TITLE_H * u));
        title_bar(ui, &cx, bar, false);
        let text = c.text.to_color32();
        let font = m.font_id(FontSize::Pt8);
        let title = bar.with_min_x(bar.left() + 0.35 * u);
        (ui.painter()).text(
            title.left_center(),
            Align2::LEFT_CENTER,
            crate::i18n::tr("Browser"),
            font.clone(),
            text,
        );
        // Reads the folders again.
        let again = Rect::from_min_max(pos2(bar.right() - bar.height(), bar.top()), bar.max);
        let hit = ui.interact(again, base.with("again"), Sense::click());
        let ink = if hit.hovered() {
            c.accent.to_color32()
        } else {
            text
        };
        draw_icon(ui.painter(), again, IconId::CloudSync, ink, 0.55, m);
        tooltip::tip(ui, again, "Rescan", None);
        if hit.clicked() {
            self.listed.clear();
            self.rows = None;
        }

        if self.add.is_none()
            && let Some(preset) = self.waiting.take()
        {
            self.load(app, &preset, false);
        }
        // A plugin told its presets.
        let changes = app.files.library_changes();
        if std::mem::replace(&mut self.changes, changes) != changes
            && let Some(vsts) = app.files.vsts_dir()
        {
            self.listed.retain(|folder, _| !folder.starts_with(&vsts));
            self.rows = None;
        }
        let rows = self.rows(app);
        let clip = ui.clip_rect();
        ui.set_clip_rect(body.intersect(clip));
        let content = rows.len() as f32 * ROW * u + 0.3 * u;
        let most = (content - body.height()).max(0.0);
        if !app.covered && ui.rect_contains_pointer(body) {
            self.scroll -= ui.input(|i| i.smooth_scroll_delta.y);
        }
        if most > 0.0 {
            let h = (body.height() * body.height() / content).max(u);
            let room = body.height() - h;
            let track = body.with_min_x(body.right() - BAR * u);
            let hit = ui.interact(track, base.with("bar"), Sense::drag());
            self.scroll += hit.drag_delta().y * most / room.max(1.0);
            let top = body.top() + room * (self.scroll / most).clamp(0.0, 1.0);
            let thumb = Rect::from_min_size(pos2(track.left(), top), vec2(BAR * u, h));
            let ink = text.gamma_multiply(if hit.hovered() { 0.5 } else { 0.25 });
            ui.painter()
                .rect_filled(thumb.shrink(0.06 * u), 0.1 * u, ink);
        }
        self.scroll = self.scroll.clamp(0.0, most);
        let mut clicked = None;
        // Only the rows in view are gone through.
        let first = (self.scroll / (ROW * u)) as usize;
        let shown = (body.height() / (ROW * u)) as usize + 3;
        for (n, row) in rows.iter().enumerate().skip(first).take(shown) {
            let top = m.round_px(body.top() + 0.1 * u + n as f32 * ROW * u - self.scroll);
            let line = Rect::from_min_max(
                pos2(body.left(), top),
                pos2(body.right() - BAR * u, top + ROW * u),
            );
            if line.bottom() < body.top() || line.top() > body.bottom() {
                continue;
            }
            let hit = ui.interact(line, base.with(&row.path), Sense::click_and_drag());
            let selected = self.selected.as_ref() == Some(&row.path);
            if selected || hit.hovered() {
                let a = if selected { 0.35 } else { 0.15 };
                ui.painter()
                    .rect_filled(line, 0.0, c.accent.to_color32().gamma_multiply(a));
            }
            let x = line.left() + (0.25 + row.depth as f32 * INDENT) * u;
            let icon =
                Rect::from_center_size(pos2(x + 0.35 * u, line.center().y), Vec2::splat(0.7 * u));
            let open = self.open.contains(&row.path);
            let audio = is_audio(&row.path);
            if row.folder {
                arrow(ui, icon.shrink(0.16 * u), open, text.gamma_multiply(0.8));
            } else {
                let kind = if audio {
                    IconId::AudioClip
                } else if is_preset(&row.path) {
                    IconId::RackTab
                } else {
                    IconId::Music
                };
                draw_icon(ui.painter(), icon, kind, c.accent.to_color32(), 0.45, m);
            }
            let name = line.with_min_x(icon.right() + 0.15 * u);
            let ink = if row.folder {
                text
            } else {
                text.gamma_multiply(0.8)
            };
            widgets::truncated(
                ui.painter(),
                name,
                Align2::LEFT_CENTER,
                &row.name,
                font.clone(),
                ink,
                4,
            );
            if !row.folder && audio && hit.drag_started() {
                file_drag::start(ui.ctx(), &row.path, &row.name);
            }
            if hit.clicked() || hit.double_clicked() {
                clicked = Some((row, hit.double_clicked()));
            }
        }
        ui.set_clip_rect(clip);
        if let Some((row, twice)) = clicked {
            self.selected = Some(row.path.clone());
            if row.folder {
                self.rows = None;
                if !self.open.remove(&row.path) {
                    // Read again as it opens.
                    self.listed.remove(&row.path);
                    self.open.insert(row.path.clone());
                    self.open_plugin(app, &row.path);
                }
            } else if is_preset(&row.path) {
                self.load(app, &row.path.clone(), twice);
            } else if is_audio(&row.path) {
                match twice {
                    true => file_drag::send(ui.ctx(), vec![row.path.clone()]),
                    false => self.decoding = Some(sample_picker::decode_file(app.files, &row.path)),
                }
            } else if twice && let Some(song) = app.files.replace(Replace::Open(row.path.clone())) {
                *app.song = song;
                app.song_replaced();
            }
        }
        self.play(ui, app);
    }

    /// Loads preset `path` into its plugin on the current channel; where that has none, a double click (`add`) adds it:
    /// an effect there, an instrument on a channel of its own ([`Self::add`]).
    fn load(&mut self, app: &mut AppCtx, path: &Path, add: bool) {
        let Some(folder) = plugin_of(path) else {
            return;
        };
        let current = *app.selected;
        let Some(channel) = app.song.channels.get_mut(current) else {
            return;
        };
        let its = |m: &&crate::song::ModuleInstance| {
            let plugin = m.file.plugin.as_deref();
            plugin.is_some_and(|p| plugins::folder_of(p).eq_ignore_ascii_case(&folder))
        };
        let mut id = channel.rack.modules.iter().find(its).map(|m| m.instance_id);
        if id.is_none() && add {
            let found = plugins::available()
                .into_iter()
                .find(|p| plugins::folder(p).eq_ignore_ascii_case(&folder));
            let Some(plugin) = found else {
                return app.files.flash("The plugin is not installed.");
            };
            if plugin.kind == plugins::PluginKind::Instrument {
                self.add = Some(crate::song::plugin::intern(&plugin.uid));
                self.waiting = Some(path.to_owned());
                return;
            }
            let last = channel.rack.modules.len();
            match plugins::add(&mut channel.rack, channel.id, &plugin.uid, last) {
                Ok(new) => id = Some(new),
                Err(why) => return app.files.flash(why),
            }
            app.song_edited(true);
        }
        let Some(id) = id else {
            return app
                .files
                .flash("Double-click: adds the plugin with this preset.");
        };
        let file = plugin_presets::real(path).unwrap_or_else(|| path.to_owned());
        let loaded = (std::fs::read(file).map_err(|e| e.to_string())).and_then(|bytes| {
            preset_picker::load_module(app, current, id, Some((path, &bytes)), None)
        });
        if let Err(why) = loaded {
            app.files.flash(why);
        }
    }

    /// A plugin's folder opens with its presets', which the plugin is asked for where it never ran.
    fn open_plugin(&mut self, app: &mut AppCtx, folder: &Path) {
        let Some(vsts) = app.files.vsts_dir() else {
            return;
        };
        let presets = match folder.parent() {
            Some(parent) if parent == vsts => folder.join(PLUGIN_PRESETS),
            _ if folder.ends_with(PLUGIN_PRESETS) && folder.starts_with(&vsts) => folder.to_owned(),
            _ => return,
        };
        if let Some(plugin) = plugin_of(&presets)
            && presets_in(&presets).is_empty()
            && crate::plugins::presets_of(&plugin)
        {
            for told in crate::plugins::take_presets() {
                app.files.keep_plugin_presets(&told);
            }
        }
        self.listed.remove(&presets);
        self.open.insert(presets);
    }

    /// Plays the sound last clicked once it is decoded.
    fn play(&mut self, ui: &Ui, app: &mut AppCtx) {
        match self.decoding.as_ref().map(Decoding::done) {
            None => {}
            Some(Err(TryRecvError::Empty)) => ui.ctx().request_repaint(),
            Some(done) => {
                self.decoding = None;
                if let Some(wave) = done.ok().and_then(|d| d.wave) {
                    app.audio
                        .send(AudioCommand::Preview(Some((wave.data.clone(), 0))));
                }
            }
        }
    }
}

/// A folder's arrow in `r`: down while it is open.
fn arrow(ui: &Ui, r: Rect, open: bool, ink: eframe::egui::Color32) {
    let c = r.center();
    let h = r.width() / 2.0;
    let points: Vec<Pos2> = match open {
        true => vec![
            c + vec2(-h, -h * 0.5),
            c + vec2(h, -h * 0.5),
            c + vec2(0.0, h * 0.7),
        ],
        false => vec![
            c + vec2(-h * 0.5, -h),
            c + vec2(h * 0.7, 0.0),
            c + vec2(-h * 0.5, h),
        ],
    };
    ui.painter().add(eframe::egui::Shape::convex_polygon(
        points,
        ink,
        eframe::egui::Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_lists_its_folders_then_what_the_app_plays_or_opens() {
        let entry = |name: &str, is_folder| SongEntry {
            name: name.into(),
            path: name.into(),
            is_folder,
            recency: 0,
        };
        let names = shown(vec![
            entry("b.wav", false),
            entry("Read me.txt", false),
            entry("Snares", true),
            entry("A.mp3", false),
            entry("kicks", true),
            entry("Song.flm", false),
        ]);
        let names: Vec<_> = names.iter().map(|e| &*e.name).collect();
        assert_eq!(names, ["kicks", "Snares", "A.mp3", "b.wav", "Song.flm"]);
    }
}
