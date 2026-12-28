//! The PC interface's browser: the folders of sounds and songs as a tree, docked on the left. A click opens a folder or
//! plays a sound; a sound dragged onto the playlist becomes an audio clip where it lands, and a double click puts it at
//! the playhead; a double click on a song opens it.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::TryRecvError;

use eframe::egui::{Align2, Id, Pos2, Rect, Sense, Ui, Vec2, pos2, vec2};
use honeydew_audio::device::AudioCommand;

use super::{lighter, title_bar};
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::project_files::{Replace, SAMPLES_FOLDER, is_audio, is_project};
use crate::ui::main_menu::SongEntry;
use crate::ui::views::AppCtx;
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
}

/// A row as shown: its name, path and depth, and whether it is a folder.
struct Row {
    name: String,
    path: PathBuf,
    depth: usize,
    folder: bool,
}

/// The entries the tree shows of a listing: folders and the files the app plays or opens, folders first, by name.
fn shown(mut entries: Vec<SongEntry>) -> Vec<SongEntry> {
    entries.retain(|e| e.is_folder || is_audio(&e.path) || is_project(&e.path));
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
            let listed = match songs {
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
                }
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
