//! The PC interface's mixer: a narrow strip per channel, the master first, with its number, its name upright, its pan, its
//! light, its meters and its fader; and beside them the selected one's effects as slots, each with a light that turns it
//! off and how much of it is heard, and where it plays to. The mobile interface keeps the strips of [`crate::ui::mixer`].

use std::sync::Arc;

use eframe::egui::epaint::TextShape;
use eframe::egui::{
    Align2, Color32, Id, PointerButton, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2,
};
use honeydew_audio::device::AudioCommand;

use super::lighter;
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::midi::links;
use crate::params::{CHANNEL_PARAMS, MASTER_PITCH, Role, module_spec};
use crate::song::plugin::{PLUGIN_EFFECT, PLUGIN_INSTRUMENT};
use crate::song::{AutomationTarget, ChannelKind, ModuleInstance, Song};
use crate::theme::channel_color;
use crate::ui::ctrl_menu::Touch;
use crate::ui::main_screen::MainScreen;
use crate::ui::modules_browser::InsertAt;
use crate::ui::views::{AppCtx, Nav, Overlay};
use crate::ui::widgets::{self, Control, ParamMenu};
use crate::ui::{UiCtx, mini_mixer, mixer, tooltip};

/// Sizes in U: a strip, the effects' panel, a slot, the scroll bar.
const STRIP: f32 = 1.75;
const PANEL: f32 = 8.6;
const SLOT: f32 = 0.95;
const BAR: f32 = 0.35;
/// As many slots as the panel shows at least.
const SLOTS: usize = 10;

const LEVEL: usize = 0;
const PAN: usize = 1;
const MUTE: usize = 2;
const SOLO: usize = 3;

/// The mixer's state: how far the strips and the slots are scrolled, in points.
#[derive(Default)]
pub struct Mixer {
    scroll: f32,
    slots: f32,
    /// The strip the view last showed for a selection made elsewhere.
    followed: Option<usize>,
}

/// The light's green, as the Channel Rack's.
const GREEN: Color32 = Color32::from_rgb(92, 214, 130);

fn light(ui: &Ui, cx: &UiCtx, at: eframe::egui::Pos2, on: bool, ink: Color32) {
    let u = cx.m.u(1.0);
    let off = lighter(cx.theme.colors.background.to_color32(), 0.8);
    ui.painter()
        .circle_filled(at, 0.17 * u, if on { ink } else { off });
    if on {
        ui.painter()
            .circle_filled(at, 0.28 * u, ink.gamma_multiply(0.18));
    }
}

/// `text` upwards in `r`, from its foot, as much of it as fits.
fn upright(ui: &Ui, cx: &UiCtx, r: Rect, text: &str, ink: Color32) {
    let font = cx.m.font_id(FontSize::Pt8);
    let lay = |t: String| ui.painter().layout_no_wrap(t, font.clone(), ink);
    let mut galley = lay(text.to_owned());
    if galley.size().x > r.height() {
        let mut kept: Vec<char> = text.chars().collect();
        while kept.len() > 1 && galley.size().x > r.height() {
            kept.pop();
            galley = lay(kept.iter().collect::<String>() + "…");
        }
    }
    let x = r.center().x - galley.size().y / 2.0;
    let mut shape = TextShape::new(pos2(x, r.bottom()), Arc::clone(&galley), ink);
    shape.angle = -std::f32::consts::FRAC_PI_2;
    ui.painter().add(Shape::Text(shape));
}

/// The name a module goes by in a slot.
fn title(module: &ModuleInstance) -> String {
    match module.file.plugin.as_deref() {
        Some(plugin) => plugin.shown_name().to_owned(),
        None => module_spec(module.type_id)
            .map_or("?", |s| s.display_name)
            .into(),
    }
}

/// A module that is no instrument: what a slot shows.
fn is_effect(module: &ModuleInstance) -> bool {
    match module.type_id {
        PLUGIN_EFFECT => true,
        PLUGIN_INSTRUMENT => false,
        id => module_spec(id).is_some_and(|s| s.role != Role::Instrument),
    }
}

/// What the user changed: a channel's param, or a module's.
type Change = (usize, AutomationTarget, f32);

const fn own(param: usize) -> AutomationTarget {
    AutomationTarget {
        instance_id: 0,
        param: param as i32,
    }
}

/// Draws the mixer in `rect` and takes its input; `covered`: the pointer is over a window above it.
pub fn show(
    state: &mut Mixer,
    ui: &mut Ui,
    app: &mut AppCtx,
    screen: &mut MainScreen,
    rect: Rect,
    covered: bool,
) -> Option<Nav> {
    let cx = app.cx;
    let (m, c) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let clip_was = ui.clip_rect();
    ui.set_clip_rect(rect.intersect(clip_was));
    ui.painter()
        .rect_filled(rect, 0.0, lighter(c.background.to_color32(), 0.9));
    let panel_w = match rect.width() > (PANEL + 4.0 * STRIP) * u {
        true => PANEL * u,
        false => 0.0,
    };
    let (strips, panel) = rect.split_left_right_at_x(m.round_px(rect.right() - panel_w));
    let mut changes: Vec<Change> = Vec::new();
    strip_row(state, ui, app, screen, strips, covered, &mut changes);
    let nav = match panel_w > 0.0 {
        true => effects(state, ui, app, panel, covered, &mut changes),
        false => None,
    };
    ui.set_clip_rect(clip_was);

    let soloed: Vec<usize> = (changes.iter().filter(|c| c.1 == own(SOLO)))
        .map(|c| c.0)
        .collect();
    let mut edited = false;
    for (channel, target, value) in changes {
        let Some(param) = app.song.channels[channel].param_mut(target) else {
            continue;
        };
        *param = value;
        edited = true;
        send(app, channel, target, value);
    }
    for x in soloed {
        for (channel, value) in mixer::smart_solo(app.song, x) {
            send(app, channel, own(SOLO), value);
        }
    }
    if edited {
        app.channel_param_edited();
    }
    nav
}

fn send(app: &mut AppCtx, channel: usize, target: AutomationTarget, value: f32) {
    app.audio.send(AudioCommand::SetParam {
        channel,
        instance_id: target.instance_id,
        index: target.param,
        value,
    });
}

fn strip_row(
    state: &mut Mixer,
    ui: &mut Ui,
    app: &mut AppCtx,
    screen: &mut MainScreen,
    rect: Rect,
    covered: bool,
    changes: &mut Vec<Change>,
) {
    let cx = app.cx;
    let (m, c) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let base = Id::new("pc mixer");
    let order = app.song.rack_order();
    let step = STRIP * u;
    let content = order.len() as f32 * step + 0.5 * u;
    let most = (content - rect.width()).max(0.0);
    let bar_h = if most > 0.0 { BAR * u } else { 0.0 };
    let (row, bar) = rect.split_top_bottom_at_y(rect.bottom() - bar_h);
    if !covered && ui.rect_contains_pointer(rect) {
        let wheel = ui.input(|i| i.smooth_scroll_delta);
        state.scroll -= wheel.x + wheel.y;
    }
    // One selected elsewhere comes into view.
    if state.followed != Some(*app.selected) {
        state.followed = Some(*app.selected);
        if let Some(p) = order.iter().position(|i| i == app.selected) {
            let left = p as f32 * step;
            let room = (rect.width() - step).max(0.0);
            state.scroll = state.scroll.clamp((left - room).max(0.0), left);
        }
    }
    if most > 0.0 {
        let w = (bar.width() * bar.width() / content).max(u);
        let room = bar.width() - w;
        let hit = ui.interact(bar, base.with("bar"), Sense::drag());
        state.scroll += hit.drag_delta().x * most / room.max(1.0);
        let left = bar.left() + room * (state.scroll / most).clamp(0.0, 1.0);
        let thumb = Rect::from_min_size(pos2(left, bar.top()), vec2(w, bar.height()));
        let ink = c.text.to_color32();
        let ink = ink.gamma_multiply(if hit.hovered() { 0.5 } else { 0.25 });
        ui.painter()
            .rect_filled(thumb.shrink(0.06 * u), 0.1 * u, ink);
    }
    state.scroll = state.scroll.clamp(0.0, most);

    let meters = (app.snapshot.filter(|s| !s.stream_failed)).map(|s| &s.module_meters[..]);
    let font = m.font_id(FontSize::Pt6);
    let text = c.text.to_color32();
    for (p, &i) in order.iter().enumerate() {
        let left = m.round_px(row.left() + p as f32 * step - state.scroll);
        // The master stands a little apart.
        let left = if p > 0 { left + 0.25 * u } else { left };
        let strip = Rect::from_min_size(pos2(left, row.top()), vec2(step - 1.0, row.height()));
        if strip.right() < row.left() || strip.left() > row.right() {
            continue;
        }
        let selected = *app.selected == i;
        let channel = &app.song.channels[i];
        let master = channel.kind == ChannelKind::Master;
        let hue = channel_color(channel.hue, cx.theme).to_color32();
        let links = links::links(&channel.file.cc_links);
        let mut values = channel.params.0;
        // The strip takes a click that no control under it does.
        let hit = ui.interact(strip, base.with(("strip", i)), Sense::click());
        if hit.clicked() || hit.clicked_by(PointerButton::Secondary) {
            *app.selected = i;
            state.followed = Some(i);
        }
        if hit.clicked_by(PointerButton::Secondary) && !master {
            let at = hit.interact_pointer_pos().unwrap_or(strip.center());
            screen.track_menu = Some((i, 0, at));
        }
        let mut fill = c.module_fill.to_color32();
        if selected {
            fill = lighter(fill, 1.45);
        } else if hit.hovered() {
            fill = lighter(fill, 1.15);
        }
        ui.painter().rect_filled(strip, 0.0, fill);
        let cap = strip.with_max_y(strip.top() + 0.16 * u);
        ui.painter().rect_filled(cap, 0.0, hue);
        let number = Rect::from_min_max(cap.left_bottom(), strip.max);
        let number = number.with_max_y(number.top() + 0.75 * u);
        let label = if master { "M".into() } else { p.to_string() };
        let ink = if selected {
            text
        } else {
            text.gamma_multiply(0.6)
        };
        ui.painter().text(
            number.center(),
            Align2::CENTER_CENTER,
            label,
            m.font_id(FontSize::Pt8),
            ink,
        );
        // From the foot up: the level, the fader; from the number down: the name, the pan, the light.
        let foot = strip.with_min_y(strip.bottom() - 0.6 * u);
        let room = foot.top() - number.bottom();
        let name_h = (0.34 * room).clamp(1.5 * u, 4.6 * u);
        let name = number
            .with_min_y(number.bottom())
            .with_max_y(number.bottom() + name_h);
        upright(
            ui,
            &cx,
            name.shrink2(vec2(0.0, 0.1 * u)),
            &channel.name,
            ink,
        );
        let mut y = name.bottom();
        let mut part = |h: f32| {
            let r = Rect::from_x_y_ranges(strip.x_range(), y..=y + h * u);
            y = r.bottom();
            r
        };
        let mut touched = None;
        let mut knob = |ui: &mut Ui, r: Rect, param: usize, values: &mut [f32]| {
            let id = base.with((i, param));
            let control = Control {
                menu: ParamMenu::bound(links::has(&links, 0, param as i32)),
                ring_text: false,
                ..Control::new(id, r.shrink(0.12 * u), "", hue, 0.5)
            };
            let shown = |v| match param {
                PAN => CHANNEL_PARAMS[PAN].display_text(v),
                _ => MASTER_PITCH.display_text(v),
            };
            if widgets::knob(ui, &cx, &control, &mut values[param], shown).changed() {
                changes.push((i, own(param), values[param]));
            }
            touched = Touch::new(own(param), widgets::signal(ui, id)).or(touched);
        };
        knob(ui, part(1.35), PAN, &mut values);
        let lamp = part(0.8);
        if master {
            // The song's pitch, where the others have their light.
            let pitch = Rect::from_center_size(lamp.center(), lamp.size() + vec2(0.0, 0.3 * u));
            let index = AutomationTarget::PITCH_BEND.param as usize;
            knob(ui, pitch, index, &mut values);
            tooltip::tip(ui, pitch, "Master pitch", None);
        } else {
            let hit = ui.interact(lamp, base.with(("light", i)), Sense::click());
            let (on, solo) = (values[MUTE] <= 0.5, values[SOLO] > 0.5);
            let ink = if solo { c.accent.to_color32() } else { GREEN };
            light(ui, &cx, lamp.center(), on, ink);
            tooltip::tip(ui, lamp, "Mute (right click: solo)", None);
            if hit.clicked() {
                changes.push((i, own(MUTE), f32::from(u8::from(on))));
            }
            if hit.clicked_by(PointerButton::Secondary) {
                changes.push((i, own(SOLO), f32::from(u8::from(!solo))));
            }
        }
        // The meters behind the fader's cap, on either side of its track.
        let slide = Rect::from_x_y_ranges(strip.x_range(), y + 0.1 * u..=foot.top());
        if slide.height() > 1.5 * u {
            let peaks = mini_mixer::meter_peaks(meters, i);
            let id = base.with((i, LEVEL));
            let track = widgets::fader_track(slide, m);
            let dark = lighter(c.background.to_color32(), 0.6);
            for (k, peak) in peaks.into_iter().enumerate() {
                let x = slide.center().x + [-0.62, 0.34][k] * u;
                let well = Rect::from_x_y_ranges(x..=x + 0.28 * u, track.y_range());
                ui.painter().rect_filled(well, 0.0, dark);
                let full = mini_mixer::meter(peak);
                let lit = well.with_min_y(well.bottom() - well.height() * full);
                let ink = match peak {
                    p if p > 1.0 => crate::theme::RECORD_COLOR.to_color32(),
                    _ => hue,
                };
                ui.painter().rect_filled(lit, 0.0, ink);
            }
            let control = Control {
                menu: ParamMenu::bound(links::has(&links, 0, LEVEL as i32)),
                ..Control::new(id, slide, "", hue, widgets::UNITY)
            };
            let shown = |v| CHANNEL_PARAMS[LEVEL].display_text(v);
            if widgets::fader(ui, &cx, &control, &mut values[LEVEL], shown).changed() {
                changes.push((i, own(LEVEL), values[LEVEL]));
            }
            touched = Touch::new(own(LEVEL), widgets::signal(ui, id)).or(touched);
        }
        if let Some(touch) = touched {
            screen.touch = Some((i, touch));
        }
        let level = CHANNEL_PARAMS[LEVEL].display_text(values[LEVEL]);
        ui.painter().text(
            foot.center(),
            Align2::CENTER_CENTER,
            level.replace(" dB", ""),
            font.clone(),
            text.gamma_multiply(0.75),
        );
    }
}

/// The names of the channels that `channel` plays into.
fn outputs(song: &Song, channel: usize) -> String {
    let c = &song.channels[channel];
    if c.kind == ChannelKind::Master {
        return crate::i18n::tr("Speakers").into();
    }
    let sends = c.file.sends.iter().filter(|s| s.enabled > 0.5);
    let names = sends.filter_map(|s| {
        let to = song.channels.iter().find(|c| c.id == s.target_channel_id)?;
        Some(to.name.as_str())
    });
    names.collect::<Vec<_>>().join(", ")
}

/// The selected channel's effects in `rect`.
fn effects(
    state: &mut Mixer,
    ui: &mut Ui,
    app: &mut AppCtx,
    rect: Rect,
    covered: bool,
    changes: &mut Vec<Change>,
) -> Option<Nav> {
    let cx = app.cx;
    let (m, c) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let base = Id::new("pc mixer effects");
    let index = (*app.selected).min(app.song.channels.len() - 1);
    let (id, hue) = {
        let channel = &app.song.channels[index];
        let hue = channel_color(channel.hue, cx.theme).to_color32();
        (channel.id, hue)
    };
    let text = c.text.to_color32();
    let font = m.font_id(FontSize::Pt8);
    let fill = c.module_fill.to_color32();
    ui.painter().rect_filled(rect, 0.0, lighter(fill, 0.92));
    let edge = rect.with_max_x(rect.left() + 1.0 / m.ppp());
    ui.painter()
        .rect_filled(edge, 0.0, Color32::from_black_alpha(140));
    let inner = rect.shrink2(vec2(0.25 * u, 0.15 * u));
    let (head, rest) = inner.split_top_bottom_at_y(inner.top() + 1.0 * u);
    let mark = head.with_max_x(head.left() + 0.16 * u);
    ui.painter()
        .rect_filled(mark.shrink2(vec2(0.0, 0.12 * u)), 0.0, hue);
    let name = head.with_min_x(mark.right() + 0.25 * u);
    let shown = &app.song.channels[index].name;
    let painter = ui.painter().clone();
    widgets::truncated(
        &painter,
        name,
        Align2::LEFT_CENTER,
        shown,
        font.clone(),
        text,
        5,
    );
    let (list, foot) = rest.split_top_bottom_at_y(rest.bottom() - 0.9 * u);

    let mut nav = None;
    let modules: Vec<(usize, i32, String, bool, f32)> =
        (app.song.channels[index].rack.modules.iter().enumerate())
            .filter(|(_, module)| is_effect(module))
            .map(|(at, module)| {
                let on = module.params.first().is_none_or(|&v| v > 0.5);
                (
                    at,
                    module.instance_id,
                    title(module),
                    on,
                    module.common.mix(),
                )
            })
            .collect();
    let shown = SLOTS.max(modules.len() + 1);
    let most = (shown as f32 * SLOT * u - list.height()).max(0.0);
    if !covered && ui.rect_contains_pointer(list) {
        state.slots -= ui.input(|i| i.smooth_scroll_delta.y);
    }
    state.slots = state.slots.clamp(0.0, most);
    let clip = ui.clip_rect();
    ui.set_clip_rect(clip.intersect(list));
    for k in 0..shown {
        let top = m.round_px(list.top() + k as f32 * SLOT * u - state.slots);
        let slot = Rect::from_min_size(pos2(list.left(), top), vec2(list.width(), SLOT * u));
        if slot.bottom() < list.top() || slot.top() > list.bottom() {
            continue;
        }
        let slot = slot.shrink2(vec2(0.0, 0.05 * u));
        let (name, side) = slot.split_left_right_at_x(slot.right() - 2.6 * u);
        let hit = ui.interact(name, base.with((id, "slot", k)), Sense::click());
        let module = modules.get(k);
        let mut face = c.menu_fill.to_color32();
        if module.is_none() {
            face = lighter(fill, 0.8);
        }
        if hit.hovered() {
            face = lighter(face, 1.25);
        }
        let round = 0.1 * u;
        ui.painter().rect_filled(slot, round, face);
        let label = name.shrink2(vec2(0.3 * u, 0.0));
        let Some((at, instance, title, on, mix)) = module else {
            let ink = text.gamma_multiply(if hit.hovered() { 0.9 } else { 0.3 });
            let first = k == modules.len();
            let hint = crate::i18n::tr(if first { "Add an effect" } else { "" });
            let words = format!("{}   {hint}", k + 1);
            let painter = ui.painter().clone();
            widgets::truncated(
                &painter,
                label,
                Align2::LEFT_CENTER,
                &words,
                font.clone(),
                ink,
                0,
            );
            if hit.clicked() {
                let at = InsertAt::End;
                nav = Some(Nav::Open(Overlay::ModulesBrowser { channel: index, at }));
            }
            continue;
        };
        let ink = if *on { text } else { text.gamma_multiply(0.45) };
        let painter = ui.painter().clone();
        widgets::truncated(
            &painter,
            label,
            Align2::LEFT_CENTER,
            title,
            font.clone(),
            ink,
            5,
        );
        tooltip::tip(ui, name, "Open the plugin", None);
        let module = &app.song.channels[index].rack.modules[*at];
        let window = module.file.plugin.as_deref();
        let window = window.is_some_and(|p| crate::plugins::builtin::of(p).is_none());
        if hit.clicked() {
            // One with a window of its own shows it; any other its card.
            let opened = window && crate::plugins::show_editor(id, *instance, true).is_ok();
            if !opened {
                nav = Some(Nav::Open(Overlay::Rack(index)));
            }
        }
        if hit.clicked_by(PointerButton::Secondary) {
            nav = Some(Nav::Open(Overlay::Rack(index)));
        }
        // How much of it is heard: a small bar to drag; and its light.
        let (amount, lamp) = side.split_left_right_at_x(side.right() - 0.8 * u);
        let amount = amount.shrink2(vec2(0.1 * u, 0.27 * u));
        let wide = amount.expand2(vec2(0.0, 0.2 * u));
        let drag = ui.interact(
            wide,
            base.with((id, "mix", *instance)),
            Sense::click_and_drag(),
        );
        let dark = lighter(c.background.to_color32(), 0.7);
        ui.painter().rect_filled(amount, 0.05 * u, dark);
        let lit = amount.with_max_x(amount.left() + amount.width() * mix);
        let ink = if *on { hue } else { hue.gamma_multiply(0.4) };
        ui.painter().rect_filled(lit, 0.05 * u, ink);
        let line = Stroke::new(1.0 / m.ppp(), Color32::from_white_alpha(24));
        ui.painter()
            .rect_stroke(amount, 0.05 * u, line, StrokeKind::Inside);
        tooltip::tip(ui, wide, "Mix", None);
        let target = |param| AutomationTarget {
            instance_id: *instance,
            param,
        };
        let at = drag.interact_pointer_pos();
        if let Some(at) = at.filter(|_| drag.dragged() || drag.clicked()) {
            let value = ((at.x - amount.left()) / amount.width()).clamp(0.0, 1.0);
            changes.push((index, target(AutomationTarget::MIX), value));
        }
        if drag.double_clicked() || drag.clicked_by(PointerButton::Secondary) {
            changes.push((index, target(AutomationTarget::MIX), 1.0));
        }
        let hit = ui.interact(lamp, base.with((id, "on", *instance)), Sense::click());
        light(ui, &cx, lamp.center(), *on, GREEN);
        tooltip::tip(ui, lamp, "On / off", None);
        if hit.clicked() {
            changes.push((index, target(0), f32::from(u8::from(!on))));
        }
    }
    ui.set_clip_rect(clip);
    // Where it plays to; a click opens its rack, which has the sends.
    let hit = ui.interact(foot, base.with("out"), Sense::click());
    let ink = text.gamma_multiply(if hit.hovered() { 1.0 } else { 0.65 });
    let icon = Rect::from_min_size(foot.min, vec2(foot.height(), foot.height()));
    draw_icon(ui.painter(), icon, IconId::Routing, ink, 0.7, m);
    let to = outputs(app.song, index);
    let room = foot.with_min_x(icon.right() + 0.2 * u);
    let painter = ui.painter().clone();
    widgets::truncated(&painter, room, Align2::LEFT_CENTER, &to, font, ink, 0);
    tooltip::tip(ui, foot, "Where it plays to", None);
    if hit.clicked() {
        nav = Some(Nav::Open(Overlay::Rack(index)));
    }
    nav
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::SynthKind;

    #[test]
    fn a_slot_shows_effects_only_and_the_foot_where_a_channel_plays_to() {
        let mut song = Song::default();
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        song.channels[1].rack.add(8);
        let slots: Vec<String> = (song.channels[1].rack.modules.iter())
            .filter(|m| is_effect(m))
            .map(title)
            .collect();
        assert_eq!(slots, ["Compressor"]);
        assert_eq!(outputs(&song, 1), song.channels[0].name);
        song.channels[1].file.sends[0].enabled = 0.0;
        assert_eq!(outputs(&song, 1), "");
    }
}
