//! The PC interface's toolbar: the logo (the main menu), the menus over the song's name, the song's position, the
//! transport, the tempo, a button per window, undo and redo, and the CPU and memory meter. It asks for what it does with
//! the same [`ScreenActions`] and [`Nav`]s as the mobile interface's transport bar.

use eframe::egui::{Align2, Color32, Id, Pos2, Rect, Response, Sense, Ui, pos2, vec2};
use honeydew_audio::device::AudioCommand;

use super::{Pc, Window, lighter};
use crate::history::Step;
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::midi::links;
use crate::params::MASTER_PITCH;
use crate::project_files::Replace;
use crate::song::{AutomationTarget, PPQ};
use crate::theme::{RECORD_COLOR, channel_color};
use crate::ui::buttons::gradient;
use crate::ui::ctrl_menu::Touch;
use crate::ui::main_screen::{MainScreen, ScreenActions, ScreenInput};
use crate::ui::popup::{self, PopupItem};
use crate::ui::tempo::transport_bpm_text;
use crate::ui::transport_extras;
use crate::ui::views::{AppCtx, MenuTab, Nav, Overlay, View};
use crate::ui::widgets::{Control, ParamMenu};
use crate::ui::{UiCtx, tooltip, widgets};

/// A menu of the menu bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Menu {
    File,
    Edit,
    Add,
    View,
    Options,
    Help,
}

const MENUS: [(Menu, &str); 6] = [
    (Menu::File, "FILE"),
    (Menu::Edit, "EDIT"),
    (Menu::Add, "ADD"),
    (Menu::View, "VIEW"),
    (Menu::Options, "OPTIONS"),
    (Menu::Help, "HELP"),
];

/// A menu's item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pick {
    Main(MenuTab),
    Open,
    Save,
    SaveAs,
    Undo,
    Redo,
    AddChannel,
    Toggle(Window),
    Browser,
    Keys,
    Editor,
    Rack,
    Arrange,
    Slate,
    Mobile,
    WhatsNew,
    Credits,
}

/// `menu`'s items: what each does, its label, whether it can be picked, and whether it shows a dot (a window that is
/// open).
fn items(menu: Menu, pc: &Pc, input: &ScreenInput) -> Vec<PopupItem<Pick>> {
    use Pick::*;
    let editor = !matches!(input.view, View::Playlist | View::Mixer);
    let (undo, redo) = input.history;
    let rows: Vec<(Pick, &'static str, bool, bool)> = match menu {
        Menu::File => vec![
            (Main(MenuTab::Songs), "Songs", true, false),
            (Open, "Import file", true, false),
            (Save, "Save", true, false),
            (SaveAs, "Save New", true, false),
            (Main(MenuTab::Project), "Export", true, false),
        ],
        Menu::Edit => vec![(Undo, "Undo", undo, false), (Redo, "Redo", redo, false)],
        Menu::Add => vec![(AddChannel, "Add channel", true, false)],
        Menu::View => vec![
            (
                Toggle(Window::Channels),
                "Channel Rack",
                true,
                pc.channels_open,
            ),
            (Editor, "Piano roll", true, editor),
            (Toggle(Window::Mixer), "Mixer", true, pc.mixer_open),
            (Browser, "Browser", true, pc.browser_open),
            (Keys, "Keyboard", true, pc.keys_open),
            (Rack, "Plugins of this channel", true, false),
            (Arrange, "Arrange windows", true, false),
        ],
        Menu::Options => vec![
            (Main(MenuTab::Settings), "SETTINGS", true, false),
            (Slate, "Blue-gray look", true, slate(input.settings)),
            (Mobile, "Mobile interface", true, false),
        ],
        Menu::Help => vec![
            (WhatsNew, "What's new", true, false),
            (Main(MenuTab::Updates), "UPDATES", true, false),
            (Credits, "Sound credits", true, false),
        ],
    };
    (rows.into_iter().enumerate())
        .map(|(row, (pick, label, enabled, dot))| PopupItem {
            disabled: !enabled,
            dot,
            ..PopupItem::new(pick, 0, row, label)
        })
        .collect()
}

/// Song tick `tick` as `bar:beat`, bars of `bar` beats, and as minutes and seconds at `bpm`.
pub(crate) fn position(tick: u64, bar: u32, bpm: f64) -> (String, String) {
    let beat = tick / u64::from(PPQ);
    let bar = u64::from(bar.max(1));
    let cs = (tick as f64 / f64::from(PPQ) * 60.0 / bpm.max(1.0) * 100.0) as u64;
    (
        format!("{}:{}", beat / bar + 1, beat % bar + 1),
        format!("{}:{:02}.{:02}", cs / 6000, cs / 100 % 60, cs % 100),
    )
}

/// One toolbar button's look.
struct Look {
    icon: IconId,
    tip: &'static str,
    action: Option<&'static str>,
    on: bool,
    ink: Option<Color32>,
    enabled: bool,
}

impl Look {
    fn new(icon: IconId, tip: &'static str) -> Self {
        Self {
            icon,
            tip,
            action: None,
            on: false,
            ink: None,
            enabled: true,
        }
    }
    fn on(self, on: bool) -> Self {
        Self { on, ..self }
    }
    fn key(self, action: &'static str) -> Self {
        Self {
            action: Some(action),
            ..self
        }
    }
}

/// A raised button at `r`: lit while on, brighter under the pointer.
fn button(ui: &mut Ui, cx: &UiCtx, r: Rect, look: Look) -> Response {
    let (m, c) = (cx.m, &cx.theme.colors);
    let sense = if look.enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let hit = ui.interact(r, Id::new(("pc toolbar", look.tip)), sense);
    let mut fill = c.menu_fill.to_color32();
    if look.on {
        fill = c.accent.to_color32().lerp_to_gamma(fill, 0.55);
    }
    if hit.hovered() && look.enabled {
        fill = lighter(fill, 1.2);
    }
    let radius = 0.12 * m.u(1.0);
    ui.painter().rect_filled(r, radius, lighter(fill, 0.55));
    let face = r.shrink(1.0 / m.ppp());
    ui.painter().rect_filled(face, radius, fill);
    let shine = face
        .with_max_y(face.center().y)
        .shrink2(vec2(radius * 0.4, 0.0));
    gradient(
        ui.painter(),
        shine,
        Color32::from_white_alpha(20),
        Color32::TRANSPARENT,
    );
    let ink = look.ink.unwrap_or(c.text.to_color32());
    let ink = if look.enabled {
        ink
    } else {
        ink.gamma_multiply(0.3)
    };
    draw_icon(ui.painter(), r, look.icon, ink, 0.85, m);
    hit.widget_info(|| {
        eframe::egui::WidgetInfo::labeled(eframe::egui::WidgetType::Button, look.enabled, look.tip)
    });
    tooltip::tip(ui, r, look.tip, look.action);
    hit
}

/// A dark inset display at `r`.
fn display(ui: &Ui, cx: &UiCtx, r: Rect) {
    let c = &cx.theme.colors;
    let radius = 0.12 * cx.m.u(1.0);
    ui.painter()
        .rect_filled(r, radius, lighter(c.background.to_color32(), 0.55));
    let line = eframe::egui::Stroke::new(1.0 / cx.m.ppp(), Color32::from_white_alpha(22));
    ui.painter()
        .rect_stroke(r, radius, line, eframe::egui::StrokeKind::Inside);
}

/// The switch between the current clip and the song in `r`, the one that plays lit; whether it was turned.
fn clip_or_song(ui: &mut Ui, cx: &UiCtx, r: Rect, clip: bool, enabled: bool) -> bool {
    let (m, c) = (cx.m, &cx.theme.colors);
    let sense = if enabled || clip {
        Sense::click()
    } else {
        Sense::hover()
    };
    let hit = ui.interact(r, Id::new("pc clip or song"), sense);
    display(ui, cx, r);
    let (top, bottom) = r.shrink(0.12 * m.u(1.0)).split_top_bottom_at_fraction(0.5);
    for (half, label, on) in [(top, "CLIP", clip), (bottom, "SONG", !clip)] {
        if on {
            let accent = c.accent.to_color32();
            ui.painter().rect_filled(half, 0.08 * m.u(1.0), accent);
        }
        let ink = match on {
            true => c.background.to_color32(),
            false => c.text.to_color32().gamma_multiply(0.45),
        };
        let label = crate::i18n::tr(label);
        widgets::shrink(ui.painter(), m, half, Align2::CENTER_CENTER, label, 8, ink);
    }
    tooltip::tip(ui, r, "Play the clip or the song", None);
    hit.clicked()
}

/// The song's volume in `r`: the master's level.
fn volume(ui: &mut Ui, app: &mut AppCtx, screen: &mut MainScreen, r: Rect) {
    let cx = app.cx;
    let Some(master) = app.song.channels.first_mut() else {
        return;
    };
    let id = Id::new("pc volume");
    let links = links::links(&master.file.cc_links);
    let color = channel_color(master.hue, cx.theme).to_color32();
    let control = Control {
        menu: ParamMenu::bound(links::has(&links, 0, 0)),
        ring_text: false,
        ..Control::new(id, r.shrink(0.1 * cx.m.u(1.0)), "", color, widgets::UNITY)
    };
    let text = |v| crate::params::CHANNEL_PARAMS[0].display_text(v);
    let changed = widgets::knob(ui, &cx, &control, &mut master.params.0[0], text).changed();
    let value = master.params.0[0];
    tooltip::tip(ui, r, "Main volume", None);
    let target = AutomationTarget {
        instance_id: 0,
        param: 0,
    };
    if let Some(touch) = Touch::new(target, widgets::signal(ui, id)) {
        screen.touch = Some((0, touch));
    }
    if changed {
        app.channel_param_edited();
        app.audio.send(AudioCommand::SetParam {
            channel: 0,
            instance_id: 0,
            index: 0,
            value,
        });
    }
}

/// The song's pitch in `r`: its knob (the master's Pitch Bend, as on its mixer strip) and the semitones beside it. Its
/// menu adds its automation track.
fn pitch(ui: &mut Ui, app: &mut AppCtx, screen: &mut MainScreen, r: Rect) {
    let (cx, target) = (app.cx, AutomationTarget::PITCH_BEND);
    let index = target.param as usize;
    let Some(master) = app.song.channels.first_mut() else {
        return;
    };
    display(ui, &cx, r);
    let id = Id::new("pc pitch");
    let (dial, label) = r.split_left_right_at_x(r.left() + r.height());
    let links = links::links(&master.file.cc_links);
    let color = channel_color(master.hue, cx.theme).to_color32();
    let control = Control {
        menu: ParamMenu::bound(links::has(&links, 0, target.param)),
        ring_text: false,
        ..Control::new(id, dial.shrink(0.1 * cx.m.u(1.0)), "", color, 0.5)
    };
    let text = |v| MASTER_PITCH.display_text(v);
    let mut value = master.params.0[index];
    let changed = widgets::knob(ui, &cx, &control, &mut value, text).changed();
    master.params.0[index] = value;
    widgets::shrink(
        ui.painter(),
        cx.m,
        label.shrink(0.12 * cx.m.u(1.0)),
        Align2::CENTER_CENTER,
        &text(value),
        10,
        cx.theme.colors.text.to_color32(),
    );
    tooltip::tip(ui, label, "Master pitch", None);
    if let Some(touch) = Touch::new(target, widgets::signal(ui, id)) {
        screen.touch = Some((0, touch));
    }
    if changed {
        app.channel_param_edited();
        app.audio.send(AudioCommand::SetParam {
            channel: 0,
            instance_id: 0,
            index: target.param,
            value,
        });
    }
}

/// Draws the toolbar in `rect` and takes its clicks. `title` is the song's name.
#[allow(clippy::too_many_arguments)]
pub fn show(
    pc: &mut Pc,
    ui: &mut Ui,
    app: &mut AppCtx,
    screen: &mut MainScreen,
    rect: Rect,
    input: ScreenInput,
    title: &str,
    actions: &mut ScreenActions,
    navs: &mut Vec<Nav>,
) {
    let cx = app.cx;
    let (m, c) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let text = c.text.to_color32();
    // Nothing under it takes a click on the empty bar.
    ui.interact(rect, Id::new("pc toolbar"), Sense::click_and_drag());
    let fill = c.module_fill.to_color32();
    gradient(ui.painter(), rect, lighter(fill, 1.25), fill);
    let edge = rect.with_min_y(rect.bottom() - 1.0 / m.ppp());
    ui.painter()
        .rect_filled(edge, 0.0, Color32::from_black_alpha(120));

    // The logo, then the menus over the song's name.
    let logo = Rect::from_min_size(rect.min, vec2(1.9 * u, rect.height()));
    let hit = ui.interact(logo, Id::new("app_logo"), Sense::click());
    let ink = if hit.hovered() {
        c.accent.to_color32()
    } else {
        text
    };
    draw_icon(ui.painter(), logo, IconId::AppLogo, ink, 1.0, m);
    tooltip::tip(ui, logo, "Main menu", None);
    if hit.clicked() {
        navs.push(Nav::Toggle(Overlay::MainMenu(MenuTab::Songs)));
    }
    let font = m.font_id(FontSize::Pt8);
    let mut x = logo.right();
    // On a narrow screen the transport goes under the menus, over the song's name.
    let narrow = rect.width() < super::NARROW * u;
    let row = rect
        .with_max_y(rect.center().y)
        .translate(vec2(0.0, 0.08 * u));
    let row = if narrow {
        rect.with_max_y(rect.top() + 1.1 * u)
    } else {
        row
    };
    for (menu, label) in MENUS {
        let label = crate::i18n::tr(label);
        let w = (ui.painter())
            .layout_no_wrap(label.to_owned(), font.clone(), text)
            .size()
            .x;
        let r = Rect::from_min_max(pos2(x, row.top()), pos2(x + w + 0.7 * u, row.bottom()));
        let hit = ui.interact(r, Id::new(("pc menu", menu)), Sense::click());
        let open = pc.menu.is_some_and(|o| o.0 == menu);
        if hit.hovered() || open {
            ui.painter().rect_filled(
                r.shrink2(vec2(0.05 * u, 0.12 * u)),
                0.1 * u,
                c.menu_fill.to_color32(),
            );
        }
        ui.painter()
            .text(r.center(), Align2::CENTER_CENTER, label, font.clone(), text);
        if hit.clicked() {
            pc.menu = Some((menu, r.left_bottom()));
        }
        x = r.right();
    }
    let left = if narrow {
        logo.right()
    } else {
        x.max(logo.right() + 9.0 * u)
    };
    let name = Rect::from_min_max(
        pos2(logo.right() + 0.35 * u, rect.center().y),
        pos2(left - 0.3 * u, rect.bottom() - 0.15 * u),
    );
    let dim = text.gamma_multiply(0.7);
    if !narrow {
        // What the control under the pointer does, else the song's name.
        let panel = name.expand2(vec2(0.15 * u, 0.0));
        display(ui, &cx, panel);
        let hint = tooltip::hint(ui.ctx()).map(crate::i18n::tr);
        let (words, ink) = match hint {
            Some(hint) => (hint, c.accent.to_color32()),
            None => (title, dim),
        };
        widgets::truncated(
            ui.painter(),
            name.shrink2(vec2(0.15 * u, 0.0)),
            Align2::LEFT_CENTER,
            words,
            font.clone(),
            ink,
            5,
        );
    }

    // The transport: the position, song or clip, stop, play, record, the tempo.
    let h = 1.65 * u;
    let y = match narrow {
        true => rect.bottom() - h - 0.12 * u,
        false => rect.center().y - h / 2.0,
    };
    let mut x = left + 0.2 * u;
    // All of it shows: the slots narrow together where the full ones do not fit.
    let all = 10.6 * u + 14.6 * h + 20.0 * 0.12 * u;
    let fit = ((rect.right() - 0.1 * u - x) / all).clamp(0.3, 1.0);
    let pad = 0.12 * u * fit;
    let mut slot = |w: f32| {
        let r = Rect::from_min_size(pos2(m.round_px(x), m.round_px(y)), vec2(w * fit, h));
        x = r.right() + pad;
        r
    };
    let gap = 0.35 * u;
    let clock = slot(5.0 * u);
    display(ui, &cx, clock);
    let tick = app.snapshot.map_or(0, |s| s.transport_tick);
    let (bars, time) = position(tick, app.song.time_sig.bar_beats(), input.bpm);
    let (a, b) = clock.split_left_right_at_fraction(0.42);
    let accent = c.accent.to_color32();
    widgets::shrink(
        ui.painter(),
        m,
        a.shrink(0.2 * u),
        Align2::CENTER_CENTER,
        &bars,
        14,
        accent,
    );
    widgets::shrink(
        ui.painter(),
        m,
        b.shrink(0.2 * u),
        Align2::CENTER_CENTER,
        &time,
        10,
        text,
    );
    // The clip alone, or the song: the desktop studios' switch.
    let switch = slot(h * 1.45);
    let can = input.can_preview || input.preview.is_some();
    actions.preview |= clip_or_song(ui, &cx, switch, input.preview.is_some(), can);
    if button(
        ui,
        &cx,
        slot(h),
        Look::new(IconId::Rewind, "Rewind").key("rewind"),
    )
    .clicked()
    {
        actions.rewind = true;
    }
    let (icon, tip) = match screen.playing {
        true => (IconId::Stop, "Stop"),
        false => (IconId::Play, "Play"),
    };
    let play = Look::new(icon, tip).on(screen.playing).key("play");
    if button(ui, &cx, slot(h * 1.15), play).clicked() {
        screen.playing = !screen.playing;
    }
    let rec = Look {
        ink: Some(RECORD_COLOR.to_color32()),
        ..Look::new(IconId::Record, "Record")
            .on(screen.armed)
            .key("armRecord")
    };
    if button(ui, &cx, slot(h), rec).clicked() {
        screen.armed = !screen.armed;
    }
    let tempo = slot(3.0 * u);
    display(ui, &cx, tempo);
    let hit = ui.interact(tempo, Id::new("pc tempo"), Sense::click());
    let bpm = transport_bpm_text(input.bpm);
    let ink = if hit.hovered() { accent } else { text };
    widgets::shrink(
        ui.painter(),
        m,
        tempo.shrink(0.2 * u),
        Align2::CENTER_CENTER,
        &bpm,
        14,
        ink,
    );
    tooltip::tip(ui, tempo, "Tempo", Some("showTempo"));
    if hit.clicked() {
        navs.push(Nav::Toggle(Overlay::TempoEditor));
    }
    volume(ui, app, screen, slot(h));
    pitch(ui, app, screen, slot(h + 1.9 * u));

    // The windows.
    slot(gap);
    let editor = !matches!(input.view, View::Playlist | View::Mixer);
    let rack = regions_rack_open(app);
    let windows = [
        (Pick::Editor, IconId::Piano, "Piano roll (F7)", editor, None),
        (
            Pick::Toggle(Window::Channels),
            IconId::StepSeq,
            "Channel Rack (F6)",
            pc.channels_open,
            None,
        ),
        (
            Pick::Toggle(Window::Mixer),
            IconId::Mixer,
            "Mixer (F9)",
            pc.mixer_open,
            None,
        ),
        (
            Pick::Browser,
            IconId::Browser,
            "Browser (Alt+F8)",
            pc.browser_open,
            None,
        ),
        (
            Pick::Rack,
            IconId::RackTab,
            "Plugins of this channel",
            rack,
            None,
        ),
        (
            Pick::Keys,
            IconId::KeyboardSettings,
            "Keyboard",
            pc.keys_open,
            None,
        ),
    ];
    let mut picked = None;
    for (pick, icon, tip, on, key) in windows {
        let look = Look {
            action: key,
            ..Look::new(icon, tip).on(on)
        };
        if button(ui, &cx, slot(h), look).clicked() {
            picked = Some(pick);
        }
    }
    slot(gap);
    let (can_undo, can_redo) = input.history;
    for (pick, icon, tip, can) in [
        (Pick::Undo, IconId::Undo, "Undo", can_undo),
        (Pick::Redo, IconId::Redo, "Redo", can_redo),
    ] {
        let look = Look {
            enabled: can,
            ..Look::new(icon, tip)
        };
        if button(ui, &cx, slot(h), look).clicked() {
            picked = Some(pick);
        }
    }
    let end = slot(0.0).left();
    // The meter at the right end, where there is room.
    let meter = Rect::from_min_size(
        pos2(rect.right() - 2.6 * u, m.round_px(y)),
        vec2(2.4 * u, h),
    );
    if meter.left() > end && input.settings.hardware_meters {
        display(ui, &cx, meter);
        screen.poll_memory(ui);
        transport_extras::meters(
            ui.painter(),
            &cx,
            meter,
            screen.meter.smoothed,
            screen.ram_text(),
        );
        let hit = ui.interact(meter, Id::new(("transport", "meters")), Sense::click());
        if hit.clicked() {
            screen.performance_tap = true;
            navs.push(Nav::Open(Overlay::MainMenu(MenuTab::Project)));
        }
    }

    // The open menu.
    if let Some((menu, at)) = pc.menu {
        let items = items(menu, pc, &input);
        let bounds = Rect::from_min_max(at, app.regions.screen.max);
        let size = popup::popup_rect(ui.ctx(), &items, at, bounds, m).size();
        let center: Pos2 = at + size / 2.0;
        let result = popup::show(
            ui.ctx(),
            Id::new("pc menu popup"),
            center,
            bounds,
            &items,
            &cx,
        );
        if result.close {
            pc.menu = None;
            ui.ctx().request_repaint();
        }
        picked = result.selected.or(picked);
    }
    if let Some(pick) = picked {
        apply(pick, pc, app, screen, input, actions, navs);
    }
}

/// The built-in theme closest to a desktop studio's look.
const SLATE: u32 = 2;

fn slate(settings: &crate::settings::Settings) -> bool {
    settings.theme == SLATE && settings.custom_theme.is_empty()
}

fn regions_rack_open(app: &AppCtx) -> bool {
    app.regions.rack.left() < app.regions.area.right()
}

fn apply(
    pick: Pick,
    pc: &mut Pc,
    app: &mut AppCtx,
    screen: &mut MainScreen,
    input: ScreenInput,
    actions: &mut ScreenActions,
    navs: &mut Vec<Nav>,
) {
    match pick {
        Pick::Main(tab) => navs.push(Nav::Open(Overlay::MainMenu(tab))),
        Pick::Open => {
            if let Some(song) = app.files.replace(Replace::Pick) {
                *app.song = song;
                app.song_replaced();
            }
        }
        Pick::Save => app.files.save(app.song),
        Pick::SaveAs => app.files.save_as(app.song),
        Pick::Undo => actions.step = Some(Step::Undo),
        Pick::Redo => actions.step = Some(Step::Redo),
        Pick::AddChannel => screen.open_add_channel(),
        Pick::Toggle(window) => pc.toggle(window),
        Pick::Browser => pc.browser_open = !pc.browser_open,
        Pick::Keys => pc.keys_open = !pc.keys_open,
        // Open, it closes unless it lies under another window; closed, it opens on the current clip.
        Pick::Editor => match input.view {
            View::Playlist | View::Mixer => {
                let current = screen.clips.current_clip(app);
                match current {
                    Some(clip) => navs.push(Nav::EditClip(clip.into())),
                    None => navs.push(Nav::Edit(*app.selected)),
                }
                pc.raise(Window::Editor);
            }
            _ if pc.top() == Some(Window::Editor) => navs.push(Nav::Collapse),
            _ => pc.raise(Window::Editor),
        },
        Pick::Rack => navs.push(Nav::Toggle(Overlay::Rack(*app.selected))),
        Pick::Arrange => pc.arrange(),
        Pick::Slate => {
            let on = slate(app.settings);
            app.settings.theme = if on { 0 } else { SLATE };
            app.settings.custom_theme.clear();
        }
        Pick::Mobile => app.settings.pc_interface = false,
        Pick::WhatsNew => navs.push(Nav::Open(Overlay::WhatsNew)),
        Pick::Credits => navs.push(Nav::Open(Overlay::Credits)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_position_counts_bars_and_beats_from_one_and_time_at_the_tempo() {
        let at = |tick| position(tick, 4, 120.0);
        assert_eq!(at(0), ("1:1".into(), "0:00.00".into()));
        assert_eq!(at(u64::from(PPQ) * 5), ("2:2".into(), "0:02.50".into()));
        assert_eq!(at(u64::from(PPQ) * 240), ("61:1".into(), "2:00.00".into()));
    }
}
