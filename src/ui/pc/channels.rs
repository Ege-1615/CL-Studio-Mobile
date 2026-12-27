//! The PC interface's Channel Rack: a row per channel with its mute light, pan and volume, its name (a click selects the
//! channel, a double click opens its plugins, a right click its menu), and the steps of its first clip, sixteenths: a
//! click writes a note or takes it out. A drum channel has a row under it for each of its pads. A clip whose notes are no
//! steps (another key, an odd length or place) shows them small instead, and a click opens it in the piano roll.

use eframe::egui::{Align2, Color32, Id, PointerButton, Pos2, Rect, Sense, Ui, pos2, vec2};
use honeydew_audio::device::AudioCommand;

use super::lighter;
use crate::icons::{IconId, draw_icon};
use crate::metrics::FontSize;
use crate::params::CHANNEL_PARAMS;
use crate::song::{ChannelKind, Clip, Event, LaneKind, PPQ, Song};
use crate::theme::channel_color;
use crate::ui::main_screen::MainScreen;
use crate::ui::preview::ClipKey;
use crate::ui::tooltip;
use crate::ui::views::{self, AppCtx, Nav, Overlay};
use crate::ui::widgets::{self, Control, ParamMenu};

/// A step's length, ticks: a sixteenth.
const STEP: u32 = PPQ / 4;
/// The key a step plays on a synth channel: C5 as FL's rack counts, MIDI 60.
const KEY: u8 = 60;
/// Sizes in U: a row, the light, a knob, the name, the gap before the steps, the least step, the scroll bar.
const ROW: f32 = 1.35;
const LIGHT: f32 = 0.6;
const KNOB: f32 = 1.05;
const NAME: f32 = 5.6;
const GAP: f32 = 0.35;
const STEP_W: f32 = 0.62;
const BAR: f32 = 0.3;

/// The rack's state: how far it is scrolled, in points.
#[derive(Default)]
pub struct Channels {
    scroll: f32,
}

/// What a row shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Channel(usize),
    Pad(usize, u8),
}

fn rows(song: &Song) -> Vec<Row> {
    let mut rows = Vec::new();
    for i in song.playlist() {
        let channel = &song.channels[i];
        if channel.kind == ChannelKind::Master {
            continue;
        }
        rows.push(Row::Channel(i));
        let drums = channel
            .lanes
            .first()
            .is_some_and(|l| l.kind == LaneKind::Drums);
        if let Some(kit) = channel.drum_kit.as_ref().filter(|_| drums) {
            rows.extend((0..kit.slots.len().min(256)).map(|p| Row::Pad(i, p as u8)));
        }
    }
    rows
}

/// The steps of `clip` on key or pad `on`, one per sixteenth of its loop; `None` when it holds notes that are none: on
/// another key (a synth's clip, `pads` false), off the grid, or longer than a step.
fn steps(clip: &Clip, on: u8, pads: bool) -> Option<Vec<bool>> {
    let n = (clip.loop_len_beats * 4.0).round().clamp(1.0, 256.0) as usize;
    let mut steps = vec![false; n];
    for event in &clip.events {
        let (pos, key, long) = match *event {
            Event::Note {
                pos,
                len_beats,
                key,
                slide,
                ..
            } => (pos, key, slide || len_beats > 0.26),
            Event::Drum { pos, pad, .. } => (pos, pad, false),
            _ => continue,
        };
        if key != on {
            if pads {
                continue;
            }
            return None;
        }
        let at = (pos / STEP) as usize;
        if long || pos % STEP != 0 {
            if pads {
                continue;
            }
            return None;
        }
        if let Some(step) = steps.get_mut(at) {
            *step = true;
        }
    }
    Some(steps)
}

/// Turns step `at` of `channel`'s first clip on key or pad `on` over, making a clip of a bar at the song's start where the
/// channel has none.
fn toggle(song: &mut Song, channel: usize, on: u8, at: usize) -> bool {
    let bar = f64::from(song.time_sig.bar_beats());
    let key = views::main_clip(song, channel);
    let Some(lane) = song
        .channels
        .get_mut(channel)
        .and_then(|c| c.lanes.first_mut())
    else {
        return false;
    };
    let drums = match lane.kind {
        LaneKind::Notes => false,
        LaneKind::Drums => true,
        _ => return false,
    };
    let clip = match key.and_then(|k| lane.clips.iter().position(|c| c.id == k.id)) {
        Some(i) => &mut lane.clips[i],
        None => {
            let id = lane.add_clip(0, bar).id;
            lane.file.current_clip_id = id;
            lane.clips.last_mut().expect("just added")
        }
    };
    let pos = at as u32 * STEP;
    let here = |e: &Event| match *e {
        Event::Note { pos: p, key, .. } => p == pos && key == on,
        Event::Drum { pos: p, pad, .. } => p == pos && pad == on,
        _ => false,
    };
    let before = clip.events.len();
    clip.events.retain(|e| !here(e));
    if clip.events.len() == before {
        let event = match drums {
            true => Event::Drum {
                pos,
                len_beats: 0.25,
                pad: on,
                velocity: Event::DEFAULT_VELOCITY,
                pan: Event::DEFAULT_PAN,
                value: Event::DEFAULT_PITCH,
                repeat: 0,
            },
            false => Event::Note {
                pos,
                len_beats: 0.25,
                key: on,
                velocity: Event::DEFAULT_VELOCITY,
                pan: Event::DEFAULT_PAN,
                slide: false,
            },
        };
        let place = (clip.events.iter()).position(|e| e.pos() > pos);
        clip.events
            .insert(place.unwrap_or(clip.events.len()), event);
    }
    true
}

/// Draws the rack in `rect` and takes its input; `covered`: the pointer is over a window above it.
pub fn show(
    state: &mut Channels,
    ui: &mut Ui,
    app: &mut AppCtx,
    screen: &mut MainScreen,
    rect: Rect,
    covered: bool,
) -> Option<Nav> {
    let cx = app.cx;
    let (m, c) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let base = Id::new("pc channels");
    let clip_was = ui.clip_rect();
    ui.set_clip_rect(rect.intersect(clip_was));
    ui.painter()
        .rect_filled(rect, 0.0, c.module_fill.to_color32());
    let mut nav = None;

    let rows = rows(app.song);
    // The `+` row at the foot scrolls with the rows.
    let content = (rows.len() + 1) as f32 * ROW * u + 0.3 * u;
    let most = (content - rect.height()).max(0.0);
    let wheel = ui.input(|i| i.smooth_scroll_delta.y);
    if !covered && ui.rect_contains_pointer(rect) {
        state.scroll -= wheel;
    }
    let track = rect.with_min_x(rect.right() - BAR * u);
    if most > 0.0 {
        let h = (rect.height() * rect.height() / content).max(u);
        let room = rect.height() - h;
        let hit = ui.interact(track, base.with("bar"), Sense::drag());
        state.scroll += hit.drag_delta().y * most / room.max(1.0);
        state.scroll = state.scroll.clamp(0.0, most);
        let top = rect.top() + room * state.scroll / most;
        let thumb = Rect::from_min_size(pos2(track.left(), top), vec2(BAR * u, h));
        let ink = c
            .text
            .to_color32()
            .gamma_multiply(if hit.hovered() { 0.5 } else { 0.25 });
        ui.painter()
            .rect_filled(thumb.shrink(0.05 * u), 0.1 * u, ink);
    }
    state.scroll = state.scroll.clamp(0.0, most);

    let soft = c.text.to_color32().gamma_multiply(0.5);
    // A narrow window shortens the names, for the steps.
    let name_w = (rect.width() / u * 0.25).clamp(2.6, NAME);
    let steps_x = rect.left() + (0.3 + LIGHT + 2.0 * KNOB + name_w + GAP) * u;
    let room = track.left() - 0.1 * u - steps_x;
    let playing = app.playing;
    let tick = app.snapshot.map_or(0, |s| s.transport_tick);
    let mut toggled = None;
    let mut params: Vec<(usize, i32, f32)> = Vec::new();
    for (n, &row) in rows.iter().enumerate() {
        let top = m.round_px(rect.top() + 0.15 * u + n as f32 * ROW * u - state.scroll);
        let line = Rect::from_min_max(pos2(rect.left(), top), pos2(track.left(), top + ROW * u));
        if line.bottom() < rect.top() || line.top() > rect.bottom() {
            continue;
        }
        let (Row::Channel(i) | Row::Pad(i, _)) = row;
        let hue = channel_color(app.song.channels[i].hue, cx.theme).to_color32();
        let selected = *app.selected == i;
        let mid = line.center().y;
        let name = Rect::from_min_max(
            pos2(
                rect.left() + (0.3 + LIGHT + 2.0 * KNOB) * u + 0.1 * u,
                line.top() + 0.12 * u,
            ),
            pos2(steps_x - GAP * u, line.bottom() - 0.12 * u),
        );
        match row {
            Row::Channel(_) => {
                let mut values = app.song.channels[i].params.0;
                // The light: lit while the channel sounds; a click mutes it, a right click solos.
                let light = Rect::from_center_size(
                    pos2(rect.left() + (0.3 + LIGHT / 2.0) * u, mid),
                    vec2(LIGHT * u, ROW * u),
                );
                let hit = ui.interact(light, base.with(("light", i)), Sense::click());
                let on = values[2] <= 0.5;
                let green = Color32::from_rgb(92, 214, 130);
                let ink = if on {
                    green
                } else {
                    lighter(c.menu_fill.to_color32(), 0.7)
                };
                ui.painter().circle_filled(light.center(), 0.2 * u, ink);
                if on {
                    ui.painter()
                        .circle_filled(light.center(), 0.3 * u, green.gamma_multiply(0.18));
                }
                tooltip::tip(ui, light, "Mute", None);
                if hit.clicked() {
                    params.push((i, 2, if on { 1.0 } else { 0.0 }));
                }
                for (k, param, default) in [(0, 1, 0.5), (1, 0, widgets::UNITY)] {
                    let r = Rect::from_center_size(
                        pos2(
                            rect.left() + (0.3 + LIGHT + (k as f32 + 0.5) * KNOB) * u,
                            mid,
                        ),
                        vec2(KNOB * u, KNOB * u) * 0.94,
                    );
                    let control = Control {
                        ring_text: false,
                        menu: ParamMenu::Unbound,
                        ..Control::new(base.with(("knob", i, param)), r, "", hue, default)
                    };
                    let shown = |v| CHANNEL_PARAMS[param].display_text(v);
                    if widgets::knob(ui, &cx, &control, &mut values[param], shown).changed() {
                        params.push((i, param as i32, values[param]));
                    }
                }
                let hit = ui.interact(name, base.with(("name", i)), Sense::click());
                name_plate(ui, &cx, name, hue, selected, hit.hovered());
                let text = &app.song.channels[i].name;
                let room = name.shrink2(vec2(0.3 * u, 0.0));
                let ink = c.text.to_color32();
                let font = m.font_id(FontSize::Pt8);
                widgets::truncated(ui.painter(), room, Align2::LEFT_CENTER, text, font, ink, 5);
                if hit.clicked() {
                    *app.selected = i;
                }
                if hit.double_clicked() {
                    nav = Some(Nav::Open(Overlay::Rack(i)));
                }
                if hit.clicked_by(PointerButton::Secondary) {
                    let at: Pos2 = hit.interact_pointer_pos().unwrap_or(name.center());
                    *app.selected = i;
                    screen.track_menu = Some((i, 0, at));
                }
            }
            Row::Pad(_, pad) => {
                let kit = app.song.channels[i].drum_kit.as_ref();
                let text = kit
                    .and_then(|k| k.slots.get(usize::from(pad)))
                    .map(|s| &*s.name);
                let room = name.with_min_x(name.left() + 0.8 * u);
                let font = m.font_id(FontSize::Pt8);
                let text = text.filter(|t| !t.is_empty()).unwrap_or("-");
                widgets::truncated(ui.painter(), room, Align2::LEFT_CENTER, text, font, soft, 5);
            }
        }
        // The steps.
        let lane = app.song.channels[i].lanes.first().map(|l| l.kind);
        let (on, pads) = match (row, lane) {
            (Row::Channel(_), Some(LaneKind::Notes)) => (KEY, false),
            (Row::Pad(_, pad), _) => (pad, true),
            _ => continue,
        };
        let key = views::main_clip(app.song, i);
        let clip = key.and_then(|k| k.clip(app.song));
        let bar = app.song.time_sig.bar_beats() as usize * 4;
        let found = match clip {
            Some(clip) => steps(clip, on, pads),
            None => Some(vec![false; bar]),
        };
        let area = Rect::from_min_max(
            pos2(steps_x, line.top()),
            pos2(steps_x + room, line.bottom()),
        );
        let Some(found) = found else {
            let clip = clip.expect("notes");
            let hit = ui.interact(area, base.with(("notes", i)), Sense::click());
            small_notes(
                ui,
                &cx,
                area.shrink2(vec2(0.0, 0.14 * u)),
                clip,
                hue,
                hit.hovered(),
            );
            if hit.clicked() {
                nav = key.map(Nav::EditClip);
            }
            continue;
        };
        let fit = ((room / (STEP_W * u)) as usize).max(1);
        // Whole beats, as many as show; the first 16 steps always.
        let shown = found.len().min((fit / 4 * 4).max(16));
        let w = (room / shown as f32).min(1.1 * u);
        // The step under the playhead.
        let now = clip
            .filter(|_| playing)
            .and_then(|clip| at_playhead(clip, tick));
        for (k, &lit) in found[..shown].iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(steps_x + k as f32 * w, line.top() + 0.16 * u),
                vec2(w, line.height() - 0.32 * u),
            )
            .shrink2(vec2(0.045 * u, 0.0));
            let hit = ui.interact(r, base.with(("step", i, on, k)), Sense::click());
            let rest = match (k / 4) % 2 {
                0 => lighter(c.menu_fill.to_color32(), 1.25),
                _ => c
                    .menu_fill
                    .to_color32()
                    .lerp_to_gamma(c.accent.to_color32(), 0.22),
            };
            let mut fill = if lit { hue } else { rest };
            if hit.hovered() {
                fill = lighter(fill, 1.25);
            }
            let round = 0.1 * u;
            ui.painter().rect_filled(r, round, lighter(fill, 0.6));
            let face = r.with_max_y(r.bottom() - 0.07 * u);
            ui.painter().rect_filled(face, round, fill);
            if lit {
                let shine = face.shrink(0.12 * u).with_max_y(face.top() + 0.26 * u);
                ui.painter()
                    .rect_filled(shine, round, Color32::from_white_alpha(70));
            }
            if now == Some(k) {
                ui.painter()
                    .rect_filled(face, round, Color32::from_white_alpha(60));
            }
            if hit.clicked() {
                toggled = Some((i, on, k));
            }
        }
    }
    // The `+`.
    let top = rect.top() + 0.15 * u + rows.len() as f32 * ROW * u - state.scroll;
    let add = Rect::from_min_max(
        pos2(
            rect.left() + (0.3 + LIGHT + 2.0 * KNOB) * u + 0.1 * u,
            top + 0.12 * u,
        ),
        pos2(steps_x - GAP * u, top + (ROW - 0.12) * u),
    );
    let hit = ui.interact(add, base.with("add"), Sense::click());
    let ink = if hit.hovered() {
        c.text.to_color32()
    } else {
        soft
    };
    ui.painter().rect_stroke(
        add,
        0.12 * u,
        eframe::egui::Stroke::new(1.0 / m.ppp(), ink),
        eframe::egui::StrokeKind::Inside,
    );
    draw_icon(ui.painter(), add, IconId::AddSmall, ink, 0.7, m);
    tooltip::tip(ui, add, "Add channel", None);
    if hit.clicked() {
        screen.open_add_channel();
    }
    ui.set_clip_rect(clip_was);

    if !params.is_empty() {
        for (channel, index, value) in params {
            app.song.channels[channel].params.0[index as usize] = value;
            app.audio.send(AudioCommand::SetParam {
                channel,
                instance_id: 0,
                index,
                value,
            });
        }
        app.channel_param_edited();
    }
    if let Some((channel, on, at)) = toggled
        && toggle(app.song, channel, on, at)
    {
        *app.selected = channel;
        app.song_edited(true);
    }
    nav
}

/// The step of `clip`'s loop that plays at song tick `tick`; `None` off the clip.
fn at_playhead(clip: &Clip, tick: u64) -> Option<usize> {
    let from = (tick as f64) - f64::from(clip.start_tick);
    let end = crate::ui::clips::end_tick(clip) - f64::from(clip.start_tick);
    let ppq = f64::from(PPQ);
    let lp = clip.loop_len_beats * ppq;
    let inside = from >= 0.0 && from < end && lp > 0.0;
    inside.then(|| ((from + clip.offset_beats * ppq).rem_euclid(lp) / f64::from(STEP)) as usize)
}

/// A channel's name plate: raised, its colour along the left edge, outlined while it is the selected one.
fn name_plate(ui: &Ui, cx: &crate::ui::UiCtx, r: Rect, hue: Color32, selected: bool, hover: bool) {
    let (m, c) = (cx.m, &cx.theme.colors);
    let round = 0.12 * m.u(1.0);
    let mut fill = c.menu_fill.to_color32();
    if selected {
        fill = fill.lerp_to_gamma(hue, 0.3);
    }
    if hover {
        fill = lighter(fill, 1.2);
    }
    ui.painter().rect_filled(r, round, lighter(fill, 0.6));
    let face = r.with_max_y(r.bottom() - 0.06 * m.u(1.0));
    ui.painter().rect_filled(face, round, fill);
    let edge = face.with_max_x(face.left() + 0.14 * m.u(1.0));
    ui.painter().rect_filled(edge, round, hue);
}

/// `clip`'s notes small in `r`.
fn small_notes(ui: &Ui, cx: &crate::ui::UiCtx, r: Rect, clip: &Clip, hue: Color32, hover: bool) {
    let c = &cx.theme.colors;
    let fill = lighter(c.background.to_color32(), if hover { 1.5 } else { 1.0 });
    ui.painter().rect_filled(r, 0.1 * cx.m.u(1.0), fill);
    let notes = || {
        clip.events.iter().filter_map(|e| match *e {
            Event::Note {
                pos,
                len_beats,
                key,
                ..
            } => Some((f64::from(pos), len_beats, key)),
            _ => None,
        })
    };
    let (lo, hi) = notes().fold((127, 0), |(lo, hi), n| (n.2.min(lo), n.2.max(hi)));
    let span = f32::from(hi.max(lo) - lo) + 1.0;
    let r = r.shrink(0.12 * cx.m.u(1.0));
    let h = (r.height() / span).max(1.0 / cx.m.ppp());
    let lp = (clip.loop_len_beats * f64::from(PPQ)).max(1.0);
    for (pos, len, key) in notes().take(2000) {
        let x = |t: f64| r.left() + (t / lp).clamp(0.0, 1.0) as f32 * r.width();
        let y = r.top() + f32::from(hi - key) / span * r.height();
        let note = Rect::from_min_max(
            pos2(x(pos), y),
            pos2(
                x(pos + len * f64::from(PPQ)).max(x(pos) + 1.0 / cx.m.ppp()),
                y + h,
            ),
        );
        ui.painter().rect_filled(note, 0.0, hue);
    }
}

/// The clip a channel's row edits.
pub fn clip_of(song: &Song, channel: usize) -> Option<ClipKey> {
    views::main_clip(song, channel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::song::SynthKind;

    #[test]
    fn a_step_writes_a_note_and_takes_it_out_again() {
        let mut song = Song::default();
        let synth = 1;
        song.add_channel(ChannelKind::Synth(SynthKind::MiniSynth));
        assert!(toggle(&mut song, synth, KEY, 4));
        assert!(toggle(&mut song, synth, KEY, 0));
        let clip = |song: &Song| song.channels[synth].lanes[0].clips[0].clone();
        assert_eq!(song.channels[synth].lanes[0].clips.len(), 1);
        let on = steps(&clip(&song), KEY, false).unwrap();
        assert_eq!(on.len(), 16);
        assert_eq!((on[0], on[1], on[4]), (true, false, true));
        assert_eq!(clip(&song).events[0].pos(), 0, "in order");
        assert!(toggle(&mut song, synth, KEY, 0));
        assert_eq!(
            steps(&clip(&song), KEY, false)
                .unwrap()
                .iter()
                .filter(|s| **s)
                .count(),
            1
        );
        // A chord or a held note is no step: the notes show instead.
        song.channels[synth].lanes[0].clips[0]
            .events
            .push(Event::Note {
                pos: 0,
                len_beats: 1.0,
                key: 64,
                velocity: 200,
                pan: 127,
                slide: false,
            });
        assert_eq!(steps(&clip(&song), KEY, false), None);
    }

    #[test]
    fn a_drum_channel_has_a_row_per_pad_each_with_its_own_steps() {
        let mut song = Song::default();
        let drums = 1;
        song.add_channel(ChannelKind::Drums);
        let pads = song.channels[drums].drum_kit.as_ref().unwrap().slots.len();
        assert_eq!(rows(&song).len(), 1 + pads);
        assert!(toggle(&mut song, drums, 1, 4));
        let clip = &song.channels[drums].lanes[0].clips[0];
        assert!(steps(clip, 1, true).unwrap()[4]);
        assert!(!steps(clip, 0, true).unwrap()[4]);
    }
}
