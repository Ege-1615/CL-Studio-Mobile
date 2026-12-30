//! The PC interface (SETTINGS `Interface:`): its windows over the playlist, and the mobile one left as it was.

use super::*;
use crate::ui::pc::Window;

const MIXER_BUTTON: (&str, &str) = ("pc toolbar", "Mixer (F9)");
const ROLL_BUTTON: (&str, &str) = ("pc toolbar", "Piano roll (F7)");

fn pc_rig() -> Rig {
    let mut rig = Rig::with_drums_and_synth();
    rig.app.settings.pc_interface = true;
    rig.frame(vec![]);
    rig.frame(vec![]);
    rig
}

fn shown(rig: &Rig, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    let pass = rig.ctx.cumulative_pass_nr();
    (rig.ctx.read_response(egui::Id::new(id))).is_some() && pass > 0
}

#[test]
fn the_mobile_interface_is_the_default_and_comes_back_as_it_was() {
    let mut rig = Rig::with_drums_and_synth();
    assert!(!rig.app.settings.pc_interface);
    let logo = |rig: &Rig| {
        rig.ctx
            .read_response(egui::Id::new("app_logo"))
            .map(|r| r.rect)
    };
    let before = logo(&rig);
    rig.app.settings.pc_interface = true;
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert_ne!(logo(&rig), before);
    rig.app.settings.pc_interface = false;
    rig.frame(vec![]);
    rig.frame(vec![]);
    assert_eq!(logo(&rig), before);
}

#[test]
fn the_toolbars_mixer_button_opens_a_window_and_leaves_the_playlist() {
    let mut rig = pc_rig();
    assert!(rig.app.pc.channels_open && !rig.app.pc.mixer_open);
    rig.click_id(egui::Id::new(MIXER_BUTTON));
    assert!(rig.app.pc.mixer_open);
    assert_eq!(rig.app.nav.view, View::Playlist);
    rig.frame(vec![]);
    assert_eq!(rig.app.pc.top(), Some(Window::Mixer));
    assert!(shown(&rig, ("pc window", Window::Mixer)));
    // On top, a second click closes it.
    rig.click_id(egui::Id::new(MIXER_BUTTON));
    assert!(!rig.app.pc.mixer_open);
    // The key that shows the mixer does the same.
    rig.app.navigate(Nav::Show(View::Mixer));
    rig.frame(vec![]);
    assert!(rig.app.pc.mixer_open);
    assert_eq!(rig.app.nav.view, View::Playlist);
}

#[test]
fn the_clip_editor_opens_in_a_window_and_its_button_closes_it() {
    let mut rig = pc_rig();
    rig.app.song.channels[2].lanes[0].add_clip(0, 4.0);
    rig.app.selected_channel = 2;
    rig.frame(vec![]);
    rig.click_id(egui::Id::new(ROLL_BUTTON));
    rig.frame(vec![]);
    assert_eq!(rig.app.nav.view, View::PianoRoll(2));
    assert_eq!(rig.app.pc.top(), Some(Window::Editor));
    rig.click_id(egui::Id::new(("pc window", Window::Editor)).with(("button", 0_usize)));
    rig.frame(vec![]);
    assert_eq!(rig.app.nav.view, View::Playlist);
}

#[test]
fn a_step_of_the_channel_rack_writes_and_takes_back_a_note() {
    let mut rig = pc_rig();
    let step = egui::Id::new("pc channels").with(("step", 1_usize, 0_u8, 4_usize));
    let hits = |rig: &Rig| -> usize {
        let clips = &rig.app.song.channels[1].lanes[0].clips;
        clips.iter().map(|c| c.events.len()).sum()
    };
    let before = hits(&rig);
    rig.click_id(step);
    assert_eq!(hits(&rig), before + 1);
    rig.frame(vec![]);
    rig.click_id(step);
    assert_eq!(hits(&rig), before);
}

#[test]
fn a_double_click_on_a_title_bar_fills_the_workspace_and_the_next_click_works() {
    let mut rig = pc_rig();
    let window = egui::Id::new(("pc window", Window::Channels));
    let width = |rig: &Rig| {
        rig.ctx
            .read_response(window)
            .expect("the rack")
            .rect
            .width()
    };
    let step = egui::Id::new("pc channels").with(("step", 1_usize, 0_u8, 4_usize));
    let before = width(&rig);
    rig.click_id(window.with("bar"));
    rig.click_id(window.with("bar"));
    rig.frame(vec![]);
    rig.frame(vec![]);
    let after = width(&rig);
    rig.click_id(step);
    let clips = rig.app.song.channels[1].lanes[0].clips.len();
    assert!(after > before && clips == 1, "{before} {after} {clips}");
}
