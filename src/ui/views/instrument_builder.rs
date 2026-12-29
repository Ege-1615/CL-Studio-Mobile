//! A DW Sampler's `New from samples…` (its card's ≡ menu; issue #39, §3.1 and §3.3): the instrument builder, a side
//! browser panel that maps audio files into an instrument by their names ([`crate::token_map`]).
//!
//! - Down the left edge: `Files` and `Folder` pick the audio files (several files, or a folder scanned through its
//!   folders, by the desktop's dialogs; on a phone the list shows the user's folders, WL Studio); `Split` picks the
//!   separator (`_ - . @ +` or a custom one); `Save DWP` and `Save SFZ` ask for the name, then save and load the
//!   instrument as a DirectWave program or an SFZ.
//! - Files whose names say no keys take a key each ([`crate::token_map::laid_out`]).
//! - The list: the first file's tokens, each with its role (a tap picks another from the roles menu), then each file
//!   with the keys and velocities it maps to, the flagged ones first: a file whose token does not parse is dimmed and
//!   left out; one that overlaps another says which.
//! - New files guess the separator and the roles again ([`crate::token_map::guess`]).
//! - `Save` writes `My Instruments/<name>.dwp` (or `.sfz`) and the samples into `My Instruments/<name>/`
//!   ([`ProjectFiles::save_instrument`]), then loads it as the module's program, as its picker's pick does, and
//!   closes. A failure shows its message instead.
//!
//! The X, a click outside, Escape or the module being gone close it.

use std::path::PathBuf;

use eframe::egui;

use super::{AppCtx, Nav, Overlay};
use crate::panels::cstm::pick_dw_program;
use crate::project_files::{INSTRUMENTS_FOLDER, SAVE_FILE_FAILED};
use crate::token_map::{Flag, Region, Role, SEPARATORS, guess, laid_out, map, separator, tokens};
use crate::ui::keyboard::key_name;
use crate::ui::modules_browser::{Chrome, PanelClick, PanelRow, RowKind, SideButton, SidePanel};
use crate::ui::popup::PopupItem;
use crate::ui::preset_picker::modal;

/// The panel's title.
pub const TITLE: &str = "New instrument";
/// The message's tag when the save fails.
const TAG: &str = "instrument_builder";
/// The left buttons, in order.
const FILES: usize = 0;
const FOLDER: usize = 1;
const SPLIT: usize = 2;
const SAVE: usize = 3;
const SAVE_SFZ: usize = 4;
/// The open builder, afresh on each opening.
#[derive(Default)]
pub struct State {
    panel: SidePanel,
    /// The egui pass it was last drawn in: a gap means it was closed in between.
    pass: u64,
    separator: String,
    roles: Vec<Role>,
    /// The first file the separator and the roles were guessed from.
    guessed: Option<PathBuf>,
    /// The name `Save` proposes: the picked folder's, else the first file's first token.
    folder: Option<String>,
    popup: Option<Popup>,
    /// What the name field asks for.
    asking: Option<Ask>,
    /// The save asked for is a `.dwp`.
    dwp: bool,
    /// A phone's list of folders and audio files, while it is shown.
    browse: Option<Browse>,
}

/// A phone's picking: the folder open (`None`: the roots), what is in it, and the files picked.
#[derive(Default)]
struct Browse {
    folder: Option<PathBuf>,
    rows: Vec<(PathBuf, bool)>,
    picked: Vec<PathBuf>,
}

#[derive(Clone, Copy)]
enum Popup {
    Separator(egui::Pos2),
    /// The roles menu of this token position.
    Role(usize, egui::Pos2),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    Separator,
    Name,
}

/// A list row's tap.
#[derive(Clone, Copy)]
enum Row {
    Token(usize),
    File,
    /// A phone's list: up a folder, take what is picked (or the whole folder), and an entry.
    Up,
    Take,
    Entry(usize),
}

/// A separator menu pick: one of [`SEPARATORS`], or a custom one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Split {
    Given(usize),
    Custom,
}

/// The files can be picked here.
const PICKS: bool = cfg!(not(target_arch = "wasm32"));
/// By our own list: a phone has no dialog that gives files where they are.
const LISTS: bool = cfg!(any(mobile, bridged));

/// Draws the builder for the DW Sampler `module` on `channel`, over `files` (the overlay's, which `Files` and `Folder`
/// replace).
pub fn show(
    state: &mut State,
    ui: &mut egui::Ui,
    app: &mut AppCtx,
    (channel, module): (usize, i32),
    files: &mut Vec<PathBuf>,
) -> Option<Nav> {
    if app
        .song
        .find_module(channel, module)
        .is_none_or(|m| m.type_id != 1)
    {
        return Some(Nav::Close);
    }
    let ctx = ui.ctx().clone();
    let pass = ctx.cumulative_pass_nr();
    if state.pass + 1 != pass {
        *state = State::default();
    }
    state.pass = pass;
    let c4 = app.middle_c_is_c4;
    let names: Vec<String> = (files.iter())
        .map(|f| {
            f.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    if state.guessed.as_ref() != files.first()
        && let Some(first) = names.first()
    {
        state.separator = separator(first).to_owned();
        state.roles = guess(&tokens(first, &state.separator));
        state.guessed = files.first().cloned();
    }
    let first: Vec<&str> = names
        .first()
        .map_or_else(Vec::new, |n| tokens(n, &state.separator));
    let mut regions = map(&names, &state.separator, &state.roles);
    if regions.iter().all(unparsed) || !state.roles.iter().any(|r| *r != Role::Ignore) {
        regions = laid_out(&names);
    }
    let id = egui::Id::new(TAG);
    let cx = &app.cx;

    // Before the panel, which would take Escape.
    match state.popup {
        Some(Popup::Separator(at)) => {
            let items = split_items(&state.separator);
            let result = modal(&ctx, cx, id.with("separator"), at, &items);
            match result.selected {
                Some(Split::Given(i)) => state.set_separator(SEPARATORS[i], &first_of(&names)),
                Some(Split::Custom) => {
                    state.asking = Some(Ask::Separator);
                    state.panel.ask("Enter separator", state.separator.clone());
                }
                None => {}
            }
            if result.close {
                state.popup = None;
            }
        }
        Some(Popup::Role(at, pos)) => {
            let current = state.roles.get(at).copied().unwrap_or(Role::Ignore);
            let result = modal(&ctx, cx, id.with("roles"), pos, &role_items(current));
            if let Some(role) = result.selected {
                state
                    .roles
                    .resize(state.roles.len().max(at + 1), Role::Ignore);
                state.roles[at] = role;
            }
            if result.close {
                state.popup = None;
            }
        }
        None => {}
    }

    let saving = regions.iter().any(|r| !unparsed(r));
    let buttons = [
        SideButton::Plain("Files", PICKS),
        SideButton::Plain("Folder", PICKS),
        SideButton::Plain("Split", !first.is_empty()),
        SideButton::Plain("Save DWP", saving),
        SideButton::Plain("Save SFZ", saving),
    ];
    let chrome = Chrome {
        id,
        title: TITLE,
        back: false,
        buttons: &buttons,
        popup: state.popup.is_some(),
    };
    let sections = [
        format!("Tokens, split at {}", quoted(&state.separator)),
        format!("Mapping: {} files", files.len()),
    ];
    let roles: Vec<String> = (0..first.len())
        .map(|i| {
            let role = state.roles.get(i).copied().unwrap_or(Role::Ignore);
            format!("Token {} · {}", i + 1, role.label())
        })
        .collect();
    let subs: Vec<String> = (regions.iter().zip(&names))
        .map(|(r, name)| {
            describe(
                r,
                &regions,
                &tokens(name, &state.separator),
                &state.roles,
                c4,
            )
        })
        .collect();
    let listed: Option<Vec<(String, Option<String>)>> = state.browse.as_ref().map(|b| {
        let name = |p: &PathBuf| {
            let name = p.file_name().unwrap_or(p.as_os_str());
            name.to_string_lossy().into_owned()
        };
        (b.rows.iter())
            .map(|(p, folder)| (name(p), folder.then(String::new)))
            .collect()
    });
    let take = state
        .browse
        .as_ref()
        .map_or_else(String::new, |b| match b.picked.len() {
            0 => "Use every sound in this folder".to_owned(),
            n => format!("Use the {n} picked"),
        });
    let browse = state.browse.as_ref();
    let click = state.panel.show(&ctx, cx, &chrome, |_| {
        if let (Some(browse), Some(listed)) = (browse, &listed) {
            let plain = |name, row| PanelRow {
                name,
                folder: false,
                sub: None,
                kind: RowKind::Enabled(row),
                picked: false,
                mark: None,
            };
            let mut rows = Vec::new();
            if browse.folder.is_some() {
                rows.push(plain("..", Row::Up));
                if browse.rows.iter().any(|r| !r.1) {
                    rows.push(plain(take.as_str(), Row::Take));
                }
            } else {
                rows.push(section("Pick a folder of audio files"));
            }
            rows.extend(listed.iter().zip(&browse.rows).enumerate().map(
                |(i, ((name, _), (path, folder)))| PanelRow {
                    folder: *folder,
                    picked: browse.picked.contains(path),
                    ..plain(name.as_str(), Row::Entry(i))
                },
            ));
            return rows;
        }
        if files.is_empty() {
            let hint = "Pick audio files, or a folder";
            return vec![section(hint)];
        }
        let tokens = (first.iter().zip(&roles).enumerate()).map(|(i, (token, role))| PanelRow {
            name: token,
            folder: false,
            sub: Some(role.as_str()),
            kind: RowKind::Enabled(Row::Token(i)),
            picked: false,
            mark: None,
        });
        // The flagged files first, so that a long list shows what to fix.
        let mut mapped: Vec<_> = regions.iter().zip(&subs).collect();
        mapped.sort_by_key(|(r, _)| r.flag.is_none());
        let mapped = mapped.into_iter().map(|(r, sub)| PanelRow {
            name: &r.file,
            folder: false,
            sub: Some(sub.as_str()),
            kind: match unparsed(r) {
                true => RowKind::Disabled,
                false => RowKind::Enabled(Row::File),
            },
            picked: false,
            mark: None,
        });
        std::iter::once(section(&sections[0]))
            .chain(tokens)
            .chain(std::iter::once(section(&sections[1])))
            .chain(mapped)
            .collect()
    });
    let pointer = ctx
        .input(|i| i.pointer.interact_pos())
        .unwrap_or(ctx.content_rect().center());
    match click? {
        PanelClick::Close => return Some(Nav::Close),
        PanelClick::Button(FILES | FOLDER) if LISTS => {
            state.browse = match state.browse.take() {
                Some(_) => None,
                None => Some(open(app, None)),
            };
        }
        PanelClick::Row(Row::Up) => {
            let folder = state.browse.take().and_then(|b| b.folder);
            let roots = roots(app);
            let up = folder
                .filter(|f| !roots.contains(f))
                .and_then(|f| Some(f.parent()?.to_owned()));
            state.browse = Some(open(app, up));
        }
        PanelClick::Row(Row::Entry(i)) => {
            let Some(browse) = &mut state.browse else {
                return None;
            };
            let Some((path, folder)) = browse.rows.get(i).cloned() else {
                return None;
            };
            if folder {
                state.browse = Some(open(app, Some(path)));
            } else if let Some(at) = browse.picked.iter().position(|p| *p == path) {
                browse.picked.remove(at);
            } else {
                browse.picked.push(path);
            }
        }
        PanelClick::Row(Row::Take) => {
            let browse = state.browse.take()?;
            let mut picked = browse.picked;
            if picked.is_empty() {
                picked = (browse.rows.into_iter())
                    .filter(|r| !r.1)
                    .map(|r| r.0)
                    .collect();
                let name = browse.folder.as_ref().and_then(|f| f.file_name());
                state.folder = name.map(|n| n.to_string_lossy().into_owned());
            } else {
                state.folder = None;
            }
            if !picked.is_empty() {
                *files = picked;
            }
        }
        PanelClick::Button(FILES) => {
            if let Some(picked) = pick_files() {
                state.folder = None;
                *files = picked;
            }
        }
        PanelClick::Button(FOLDER) => {
            if let Some((folder, picked)) = pick_folder() {
                state.folder = Some(folder);
                *files = picked;
            }
        }
        PanelClick::Button(SPLIT) => state.popup = Some(Popup::Separator(pointer)),
        PanelClick::Button(save @ (SAVE | SAVE_SFZ)) => {
            state.dwp = save == SAVE;
            let name = (state.folder.clone())
                .or_else(|| first.first().map(|t| t.to_string()))
                .unwrap_or_default();
            state.asking = Some(Ask::Name);
            state.panel.ask("Enter instrument name", name);
        }
        PanelClick::Row(Row::Token(at)) => state.popup = Some(Popup::Role(at, pointer)),
        PanelClick::Enter => {
            let text = state.panel.take_prompt().unwrap_or_default();
            match state.asking.take() {
                Some(Ask::Separator) if !text.is_empty() => {
                    state.set_separator(&text, &first_of(&names))
                }
                Some(Ask::Name) if !text.trim().is_empty() => {
                    return Some(save(
                        app,
                        (channel, module),
                        &text,
                        (&regions, state.dwp),
                        files,
                    ));
                }
                _ => {}
            }
        }
        _ => {}
    }
    None
}

/// The folders a phone's list starts with: the user's samples, recordings and unpacked projects, and the folders added
/// under SETTINGS.
fn roots(app: &AppCtx) -> Vec<PathBuf> {
    use crate::project_files::{RECORDINGS_FOLDER, SAMPLES_FOLDER, UNZIPPED_FOLDER};
    let user = app.files.user_dir();
    let own = [
        SAMPLES_FOLDER,
        RECORDINGS_FOLDER,
        INSTRUMENTS_FOLDER,
        UNZIPPED_FOLDER,
    ];
    let own = own.iter().filter_map(|f| Some(user?.join(f)));
    let added = app.settings.all_library_folders();
    let all = own.chain(added.into_iter().map(PathBuf::from));
    all.filter(|f| f.is_dir()).collect()
}

/// The list of `folder`: its folders, then its audio files, each by name; the roots for `None`.
fn open(app: &AppCtx, folder: Option<PathBuf>) -> Browse {
    let Some(folder) = folder else {
        return Browse {
            rows: roots(app).into_iter().map(|f| (f, true)).collect(),
            ..Browse::default()
        };
    };
    let entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
    let mut rows: Vec<(PathBuf, bool)> = entries
        .map(|e| e.path())
        .filter(|p| {
            !p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
        })
        .map(|p| (p.is_dir(), p))
        .filter(|(dir, p)| *dir || crate::project_files::is_audio(p))
        .map(|(dir, p)| (p, dir))
        .collect();
    let name = |p: &PathBuf| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    rows.sort_by(|a, b| {
        (b.1.cmp(&a.1)).then_with(|| crate::ui::preset_picker::natural(&name(&a.0), &name(&b.0)))
    });
    Browse {
        folder: Some(folder),
        rows,
        picked: Vec::new(),
    }
}

impl State {
    /// A new separator: the roles are guessed again for the first file's new tokens.
    fn set_separator(&mut self, separator: &str, first: &str) {
        self.separator = separator.to_owned();
        self.roles = guess(&tokens(first, separator));
    }
}

fn first_of(names: &[String]) -> String {
    names.first().cloned().unwrap_or_default()
}

fn section(name: &str) -> PanelRow<'_, Row> {
    PanelRow {
        name,
        folder: false,
        sub: None,
        kind: RowKind::Section,
        picked: false,
        mark: None,
    }
}

fn unparsed(region: &Region) -> bool {
    matches!(region.flag, Some(Flag::Unparsed(_)))
}

/// `"_"` as the list shows a separator: in quotes, so that a space shows.
fn quoted(separator: &str) -> String {
    format!("\u{201C}{separator}\u{201D}")
}

/// What a file maps to, under its name: `Root C4 · C3–F#4 · Vel 1–100`, its round robin, group and overlap; or the token
/// that did not parse.
fn describe(r: &Region, all: &[Region], tokens: &[&str], roles: &[Role], c4: bool) -> String {
    if let Some(Flag::Unparsed(at)) = r.flag {
        let token = tokens
            .get(at)
            .map_or_else(|| "(none)".to_owned(), |t| quoted(t));
        let role = roles.get(at).map_or("", |r| r.label());
        return format!("Not parsed: token {} {token} as {role}", at + 1);
    }
    let key = |k: u8| key_name(k, true, c4);
    let mut text = format!(
        "Root {} · {}–{} · Vel {}–{}",
        key(r.root),
        key(r.keys[0]),
        key(r.keys[1]),
        r.vels[0],
        r.vels[1]
    );
    if let Some((position, length)) = r.seq {
        text += &format!(" · RR {position}/{length}");
    }
    if !r.group.is_empty() {
        text += &format!(" · {}", r.group);
    }
    if let Some(Flag::Overlaps(other)) = r.flag {
        text += &format!(" · Overlaps {}", all[other].file);
    }
    text
}

/// The separator menu: [`SEPARATORS`], then `Custom…`; the current one marked.
fn split_items(current: &str) -> Vec<PopupItem<Split>> {
    let given = SEPARATORS.iter().enumerate().map(|(i, s)| PopupItem {
        current: *s == current,
        ..PopupItem::new(Split::Given(i), 0, i, quoted(s))
    });
    let custom = PopupItem {
        current: !SEPARATORS.contains(&current),
        ..PopupItem::new(Split::Custom, 0, SEPARATORS.len(), "Custom…")
    };
    given.chain(std::iter::once(custom)).collect()
}

/// The roles menu, two columns, `current` marked.
fn role_items(current: Role) -> Vec<PopupItem<Role>> {
    let half = Role::ALL.len().div_ceil(2);
    (Role::ALL.iter().enumerate())
        .map(|(i, &role)| PopupItem {
            current: role == current,
            ..PopupItem::new(role, i / half, i % half, role.label())
        })
        .collect()
}

/// Saves the instrument and loads it into the module, as its picker's pick of the file would: its program, its name,
/// the channel's name, a new engine.
fn save(
    app: &mut AppCtx,
    (channel, module): (usize, i32),
    name: &str,
    (regions, dwp): (&[Region], bool),
    files: &[PathBuf],
) -> Nav {
    let saved = app.files.save_instrument(name, regions, files, dwp);
    let failed = |err: String| {
        Nav::Swap(Overlay::Message {
            tag: TAG,
            lines: vec![SAVE_FILE_FAILED.into(), err],
            confirm: None,
            extra: None,
        })
    };
    let path = match saved {
        Ok(path) => path,
        Err(err) => return failed(err.to_string()),
    };
    let shorthand = app.files.shorthand(&path);
    let module = (app.song.channels.get_mut(channel)).and_then(|c| c.rack.get_mut(module));
    let (Some(shorthand), Some(module)) = (shorthand, module) else {
        return Nav::Close;
    };
    let mut picked = module.clone();
    super::preset_picker::renew_close_grand(app.files, &mut picked);
    if !pick_dw_program(&mut picked, &shorthand, None) {
        return failed(path.display().to_string());
    }
    *module = picked;
    app.files.name_module(module, &path);
    let name = module.file.preset_name.clone();
    crate::ui::rack::name_song_channel(app.song, channel, name);
    app.audio.samples.forget_missing();
    app.files.song_changed();
    app.pick_loaded();
    Nav::Close
}

/// The desktop's dialogs. Elsewhere nothing is picked: the card's menu offers no builder there.
#[cfg(any(target_arch = "wasm32", mobile))]
fn pick_files() -> Option<Vec<PathBuf>> {
    None
}

#[cfg(any(target_arch = "wasm32", mobile))]
fn pick_folder() -> Option<(String, Vec<PathBuf>)> {
    None
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
use desktop::{pick_files, pick_folder};

#[cfg(not(any(target_arch = "wasm32", mobile)))]
mod desktop {
    use std::path::{Path, PathBuf};

    use crate::project_files::{SAMPLE_EXTS, is_audio};

    /// The most files a folder scan takes, and the folders it goes down.
    const MAX_FILES: usize = 2000;
    const MAX_DEPTH: usize = 8;

    /// Several audio files, by the desktop's dialog, in name order. `None` when none is picked.
    pub fn pick_files() -> Option<Vec<PathBuf>> {
        let mut files = rfd::FileDialog::new()
            .add_filter("Audio", &SAMPLE_EXTS)
            .pick_files()?;
        files.retain(|f| is_audio(f));
        sort(&mut files);
        (!files.is_empty()).then_some(files)
    }

    /// A folder, by the desktop's dialog: its name and its audio files, its folders' too ([`scan`]). `None` when none
    /// is picked.
    pub fn pick_folder() -> Option<(String, Vec<PathBuf>)> {
        let dir = rfd::FileDialog::new().pick_folder()?;
        let mut files = Vec::new();
        scan(&dir, 0, &mut files);
        sort(&mut files);
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        Some((name.into_owned(), files))
    }

    /// The audio files in `dir` and its folders, [`MAX_DEPTH`] down, at most [`MAX_FILES`]; hidden entries and links
    /// left out.
    fn scan(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let (path, kind) = (entry.path(), entry.file_type());
            let hidden = entry.file_name().to_string_lossy().starts_with('.');
            match kind {
                _ if hidden || out.len() >= MAX_FILES => {}
                Ok(k) if k.is_dir() && depth < MAX_DEPTH => scan(&path, depth + 1, out),
                Ok(k) if k.is_file() && is_audio(&path) => out.push(path),
                _ => {}
            }
        }
    }

    /// By file name, natural (`C2` before `C10`), then path.
    fn sort(files: &mut [PathBuf]) {
        let name = |p: &PathBuf| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned()
        };
        files.sort_by(|a, b| {
            crate::ui::preset_picker::natural(&name(a), &name(b)).then_with(|| a.cmp(b))
        });
    }
}
