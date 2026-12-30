//! The PC interface (WL Studio; SETTINGS `Interface:`): the app laid out as a desktop studio, for a mouse and a big
//! screen. A toolbar runs along the top ([`toolbar`]): the menus, the song's position, the transport, the tempo and a
//! button per window. The browser ([`browser`]) is docked on the left, the playlist fills the rest, and over it lie
//! windows the user moves, sizes, stacks and closes: the Channel Rack ([`channels`]), the mixer and the clip editor (the
//! piano roll and the others).
//!
//! The views are the mobile interface's own, each drawn into a window instead of the whole screen, so both interfaces
//! edit alike; that one is not touched. Everything draws in one layer, as there: what is drawn later takes a click
//! first, and [`Pc::covers`] tells a view that the pointer is over a window above it.

pub mod browser;
pub mod channels;
pub mod mixer;
pub mod toolbar;

use eframe::egui::{
    Align2, Color32, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2,
    pos2, vec2,
};

use crate::icons::{IconId, draw_icon};
use crate::metrics::{FontSize, Metrics};
use crate::ui::buttons::gradient;
use crate::ui::{UiCtx, widgets};

/// The toolbar, a window's title bar, the browser's width, the keys and a title button, in U.
pub const TOOLBAR_H: f32 = 2.4;
/// A screen under this width, in U, has its toolbar in two rows, [`TOOLBAR_NARROW_H`] high together.
pub(crate) const NARROW: f32 = 27.0;
const TOOLBAR_NARROW_H: f32 = 3.0;
const TITLE_H: f32 = 0.9;
const BROWSER_W: f32 = 7.5;
const KEYS_H: f32 = 6.0;
/// How far a window's edges take a resize, inside and out, in U.
const GRIP: f32 = 0.22;
/// The least a window keeps in view when it is dragged off an edge, in U.
const KEEP: f32 = 3.0;

/// A window over the playlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Window {
    Channels,
    Mixer,
    /// The clip editor: open while the app shows one (`Navigation::view`).
    Editor,
}

impl Window {
    pub const ALL: [Self; 3] = [Self::Mixer, Self::Channels, Self::Editor];

    fn title(self) -> &'static str {
        match self {
            Self::Channels => "Channel Rack",
            Self::Mixer => "Mixer",
            Self::Editor => "Editor",
        }
    }

    /// Its least size, in U.
    fn least(self) -> Vec2 {
        match self {
            Self::Channels => vec2(14.0, 4.5),
            Self::Mixer => vec2(9.0, 10.0),
            Self::Editor => vec2(16.0, 8.0),
        }
    }

    /// Where it opens first in a workspace of `size` U, in U from its corner.
    fn home(self, size: Vec2) -> Rect {
        let at = |x: f32, y: f32, w: f32, h: f32| {
            Rect::from_min_size(
                pos2(x * size.x, y * size.y),
                vec2(w * size.x, h * size.y).max(self.least()),
            )
        };
        match self {
            Self::Channels => at(0.045, 0.42, 0.56, 0.5),
            Self::Mixer => at(0.18, 0.44, 0.8, 0.54),
            Self::Editor => at(0.12, 0.2, 0.84, 0.76),
        }
    }
}

/// One window's place: in U from the workspace's corner, so that it keeps to the scale.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    rect: Option<Rect>,
    full: bool,
}

/// The PC interface's state.
pub struct Pc {
    /// Open or not, for all but the editor, which follows the app's view.
    pub channels_open: bool,
    pub mixer_open: bool,
    pub browser_open: bool,
    /// The piano keyboard along the bottom.
    pub keys_open: bool,
    /// Bottom to top.
    order: [Window; 3],
    places: [Place; 3],
    /// The rects drawn this frame, bottom to top, for [`Self::covers`].
    shown: Vec<(Window, Rect)>,
    /// The window and the edges a drag moves (−1, 0 or 1 on each axis; both 0: the whole window), with its rect at the
    /// press.
    drag: Option<(Window, [i8; 2], Rect, Pos2)>,
    pub browser: browser::Browser,
    pub channels: channels::Channels,
    pub mixer: mixer::Mixer,
    pub menu: Option<(toolbar::Menu, Pos2)>,
}

impl Default for Pc {
    fn default() -> Self {
        Self {
            channels_open: true,
            mixer_open: false,
            browser_open: true,
            keys_open: false,
            order: Window::ALL,
            places: [Place {
                rect: None,
                full: false,
            }; 3],
            shown: Vec::new(),
            drag: None,
            browser: browser::Browser::default(),
            channels: channels::Channels::default(),
            mixer: mixer::Mixer::default(),
            menu: None,
        }
    }
}

/// Where the PC interface's parts go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub toolbar: Rect,
    pub browser: Rect,
    /// The playlist and the windows over it.
    pub work: Rect,
    pub keys: Rect,
}

impl Pc {
    /// The layout of `screen`; the browser gives way on a narrow one.
    pub fn layout(&self, screen: Rect, m: &Metrics) -> Layout {
        let narrow = screen.width() < m.u(NARROW);
        let bar = m.u(if narrow { TOOLBAR_NARROW_H } else { TOOLBAR_H });
        let (toolbar, rest) = screen.split_top_bottom_at_y(m.round_px(screen.top() + bar));
        let keys_h = if self.keys_open {
            m.u(KEYS_H).min(rest.height() / 3.0)
        } else {
            0.0
        };
        let (rest, keys) = rest.split_top_bottom_at_y(m.round_px(rest.bottom() - keys_h));
        let room = rest.width() > m.u(3.0 * BROWSER_W);
        let w = if self.browser_open && room {
            m.u(BROWSER_W)
        } else {
            0.0
        };
        let (browser, work) = rest.split_left_right_at_x(m.round_px(rest.left() + w));
        Layout {
            toolbar,
            browser,
            work,
            keys,
        }
    }

    fn place(&mut self, window: Window) -> &mut Place {
        &mut self.places[window as usize]
    }

    /// Opens or closes `window` (not the editor), an open one that lies under another coming to the top instead.
    pub fn toggle(&mut self, window: Window) {
        let top = self.top();
        let open = match window {
            Window::Channels => &mut self.channels_open,
            Window::Mixer => &mut self.mixer_open,
            Window::Editor => return self.raise(window),
        };
        let raised = *open && top != Some(window);
        *open = !*open || raised;
        self.raise(window);
    }

    /// The desktop studios' keys: F5 the playlist alone, F6 the Channel Rack, F9 the mixer, Alt+F8 the browser; F7, the
    /// piano roll, is the caller's (`true`).
    pub fn keys(&mut self, ctx: &eframe::egui::Context) -> bool {
        use eframe::egui::{Key, Modifiers};
        let pressed = |key, with| ctx.input_mut(|i| i.consume_key(with, key));
        if pressed(Key::F5, Modifiers::NONE) {
            (self.channels_open, self.mixer_open) = (false, false);
        }
        if pressed(Key::F6, Modifiers::NONE) {
            self.toggle(Window::Channels);
        }
        if pressed(Key::F9, Modifiers::NONE) {
            self.toggle(Window::Mixer);
        }
        if pressed(Key::F8, Modifiers::ALT) {
            self.browser_open = !self.browser_open;
        }
        pressed(Key::F7, Modifiers::NONE)
    }

    /// The topmost window as last drawn.
    pub fn top(&self) -> Option<Window> {
        self.shown.last().map(|s| s.0)
    }

    pub fn raise(&mut self, window: Window) {
        let at = self
            .order
            .iter()
            .position(|&w| w == window)
            .expect("every window");
        self.order[at..].rotate_left(1);
    }

    /// Every window back where it opens first.
    pub fn arrange(&mut self) {
        for place in &mut self.places {
            *place = Place {
                rect: None,
                full: false,
            };
        }
    }

    /// The open windows, bottom to top, with their rects in the workspace `work`; `editor`: the app shows a clip editor.
    /// Takes the frame's presses first: one on a window raises it. Call it before anything draws.
    pub fn windows(
        &mut self,
        ui: &Ui,
        work: Rect,
        editor: bool,
        m: &Metrics,
    ) -> Vec<(Window, Rect)> {
        let u = m.u(1.0);
        let size = work.size() / u;
        let open = |pc: &Self, w: Window| match w {
            Window::Channels => pc.channels_open,
            Window::Mixer => pc.mixer_open,
            Window::Editor => editor,
        };
        let press = ui.input(|i| {
            i.pointer
                .any_pressed()
                .then(|| i.pointer.interact_pos())
                .flatten()
        });
        if let Some(at) = press
            && ui.ctx().layer_id_at(at).is_none_or(|l| l == ui.layer_id())
            && let Some(&(window, _)) = self.shown.iter().rfind(|s| s.1.contains(at))
        {
            self.raise(window);
        }
        let order = self.order;
        let mut shown = Vec::new();
        for window in order {
            if !open(self, window) {
                continue;
            }
            let place = self.place(window);
            // Until it is moved, its first place follows the workspace's size.
            let rect = place.rect.unwrap_or_else(|| window.home(size));
            let rect = match place.full {
                true => work,
                false => {
                    let least = window.least().min(size);
                    let size_u = rect.size().clamp(least, size.max(least));
                    // Its title bar stays reachable.
                    let x = rect
                        .left()
                        .clamp(KEEP - size_u.x, (size.x - KEEP).max(KEEP - size_u.x));
                    let y = rect.top().clamp(0.0, (size.y - TITLE_H).max(0.0));
                    let r = Rect::from_min_size(pos2(x, y), size_u);
                    let px = |v: f32| m.round_px(v * u);
                    Rect::from_min_max(
                        work.min + vec2(px(r.left()), px(r.top())),
                        work.min + vec2(px(r.right()), px(r.bottom())),
                    )
                    .intersect(work)
                }
            };
            shown.push((window, rect));
        }
        self.shown.clone_from(&shown);
        shown
    }

    /// The pointer is over a window above `window` (`None`: the playlist, under them all).
    pub fn covers(&self, ui: &Ui, window: Option<Window>) -> bool {
        // A press goes on where it began.
        let at = ui.input(|i| i.pointer.press_origin().or(i.pointer.latest_pos()));
        let above = window.map_or(0, |w| {
            self.shown
                .iter()
                .position(|s| s.0 == w)
                .map_or(0, |i| i + 1)
        });
        at.is_some_and(|p| {
            self.shown[above.min(self.shown.len())..]
                .iter()
                .any(|s| s.1.contains(p))
        })
    }

    /// Draws `window`'s frame at `rect` in the workspace `work`, titled `title`, takes its buttons and its drags, and
    /// returns where its contents go, or `None` once its close button was clicked.
    pub fn frame(
        &mut self,
        ui: &mut Ui,
        cx: &UiCtx,
        work: Rect,
        (window, rect): (Window, Rect),
        title: Option<&str>,
    ) -> Option<Rect> {
        let (m, c) = (cx.m, &cx.theme.colors);
        let u = m.u(1.0);
        let id = Id::new(("pc window", window));
        let full = self.place(window).full;
        let active = self.top() == Some(window);
        // Under everything in it: no click goes through to what lies below.
        ui.interact(rect, id, Sense::click_and_drag());
        let clip = ui.clip_rect();
        ui.set_clip_rect(work);
        if !full {
            for k in 1..=4 {
                let r = rect
                    .expand(k as f32 * 0.06 * u)
                    .translate(vec2(0.0, 0.05 * u));
                ui.painter()
                    .rect_filled(r, 0.12 * u, Color32::from_black_alpha(22));
            }
        }
        let bar = rect.with_max_y(m.round_px(rect.top() + TITLE_H * u));
        let round = CornerRadius {
            nw: (0.12 * u) as u8,
            ne: (0.12 * u) as u8,
            sw: 0,
            se: 0,
        };
        ui.painter()
            .rect_filled(rect, round, c.module_fill.to_color32());
        title_bar(ui, cx, bar, active);
        // The bar moves the window; a double click fills the workspace.
        let moved = ui.interact(bar, id.with("bar"), Sense::click_and_drag());
        if moved.double_clicked() {
            self.place(window).full = !full;
        }
        if moved.drag_started() && !full {
            self.drag = press(ui).map(|p| (window, [0, 0], rect, p));
        }
        let text = c.text.to_color32();
        let mut left = bar.left() + 0.35 * u;
        let icon = Rect::from_min_size(pos2(left, bar.top()), Vec2::splat(bar.height()));
        let kind = match window {
            Window::Channels => IconId::StepSeq,
            Window::Mixer => IconId::Mixer,
            Window::Editor => IconId::Piano,
        };
        draw_icon(ui.painter(), icon.shrink(0.06 * u), kind, text, 0.9, m);
        left = icon.right() + 0.2 * u;
        let mut right = bar.right() - 0.1 * u;
        let mut closed = false;
        for (k, (icon, tip)) in [
            (IconId::Close, "Close"),
            (IconId::Expand, if full { "Restore" } else { "Maximize" }),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_max(
                pos2(right - bar.height(), bar.top()),
                pos2(right, bar.bottom()),
            );
            right = r.left();
            let hit = ui.interact(r, id.with(("button", k)), Sense::click());
            let ink = if hit.hovered() {
                c.accent.to_color32()
            } else {
                text
            };
            draw_icon(ui.painter(), r.shrink(0.12 * u), icon, ink, 0.8, m);
            crate::ui::tooltip::tip(ui, r, tip, None);
            if hit.clicked() {
                match k {
                    0 => closed = true,
                    _ => self.place(window).full = !full,
                }
            }
        }
        let room = Rect::from_min_max(pos2(left, bar.top()), pos2(right, bar.bottom()));
        let name = match title {
            Some(title) => format!("{} - {title}", crate::i18n::tr(window.title())),
            None => crate::i18n::tr(window.title()).to_owned(),
        };
        let font = m.font_id(FontSize::Pt8);
        widgets::truncated(
            ui.painter(),
            room,
            Align2::LEFT_CENTER,
            &name,
            font,
            text,
            0,
        );
        ui.set_clip_rect(clip);
        if closed {
            match window {
                Window::Channels => self.channels_open = false,
                Window::Mixer => self.mixer_open = false,
                Window::Editor => {}
            }
            return None;
        }
        let line = 1.0 / m.ppp();
        Some(Rect::from_min_max(bar.left_bottom(), rect.max).shrink2(vec2(line, 0.0)))
    }

    /// After `window`'s contents: its outline and the edges that size it, over them.
    pub fn edges(&mut self, ui: &mut Ui, cx: &UiCtx, work: Rect, (window, rect): (Window, Rect)) {
        let (m, c) = (cx.m, &cx.theme.colors);
        let line = Stroke::new(1.0 / m.ppp(), c.text.to_color32().gamma_multiply(0.25));
        let painter = ui.painter().with_clip_rect(work);
        painter.rect_stroke(rect, 0.12 * m.u(1.0), line, StrokeKind::Inside);
        if self.place(window).full {
            return;
        }
        let (g, id) = (m.u(GRIP), Id::new(("pc window", window)));
        for (dx, dy) in [(-1, 0), (1, 0), (0, 1), (-1, 1), (1, 1)] {
            let along = |d: i8, lo: f32, hi: f32| match d {
                -1 => (lo - g, lo + g * 0.5),
                1 => (hi - g * 0.5, hi + g),
                _ => (lo + g, hi - g),
            };
            let ((x0, x1), (y0, y1)) = (
                along(dx, rect.left(), rect.right()),
                along(dy, rect.top() + m.u(TITLE_H), rect.bottom()),
            );
            let edge = Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)).intersect(work);
            if !edge.is_positive() {
                continue;
            }
            let hit = ui.interact(edge, id.with((dx, dy)), Sense::drag());
            if hit.hovered() || hit.dragged() {
                ui.ctx().set_cursor_icon(match (dx, dy) {
                    (_, 0) => CursorIcon::ResizeHorizontal,
                    (0, _) => CursorIcon::ResizeVertical,
                    (1, _) => CursorIcon::ResizeNwSe,
                    _ => CursorIcon::ResizeNeSw,
                });
            }
            if hit.drag_started() {
                self.drag = press(ui).map(|p| (window, [dx, dy], rect, p));
            }
        }
    }

    /// The frame's end: the drag under way moves or sizes its window for the next one.
    pub fn end_frame(&mut self, ui: &Ui, work: Rect, m: &Metrics) {
        let Some((window, [dx, dy], from, origin)) = self.drag else {
            return;
        };
        let (down, at) = ui.input(|i| (i.pointer.primary_down(), i.pointer.interact_pos()));
        let (Some(at), true) = (at, down) else {
            self.drag = None;
            return;
        };
        let (u, by) = (m.u(1.0), at - origin);
        let least = window.least() * u;
        let mut rect = from;
        match (dx, dy) {
            (0, 0) => rect = rect.translate(by),
            _ => {
                match dx {
                    -1 => rect.min.x = (from.left() + by.x).min(from.right() - least.x),
                    1 => rect.max.x = (from.right() + by.x).max(from.left() + least.x),
                    _ => {}
                }
                if dy == 1 {
                    rect.max.y = (from.bottom() + by.y).max(from.top() + least.y);
                }
            }
        }
        let to_u = |p: Pos2| ((p - work.min) / u).to_pos2();
        self.place(window).rect = Some(Rect::from_min_max(to_u(rect.min), to_u(rect.max)));
        ui.ctx().request_repaint();
    }
}

fn press(ui: &Ui) -> Option<Pos2> {
    ui.input(|i| i.pointer.press_origin())
}

/// A window's or a panel's title bar: lit along its top, brighter while `active`.
pub fn title_bar(ui: &Ui, cx: &UiCtx, bar: Rect, active: bool) {
    let c = &cx.theme.colors;
    let fill = c.menu_fill.to_color32();
    let top = if active {
        lighter(fill, 1.35)
    } else {
        lighter(fill, 1.1)
    };
    gradient(ui.painter(), bar, top, fill);
    let line = bar.with_max_y(bar.top() + 1.0 / cx.m.ppp());
    ui.painter().rect_filled(
        line,
        0.0,
        Color32::from_white_alpha(if active { 40 } else { 18 }),
    );
}

/// `color` × `k`, kept in range.
pub(crate) fn lighter(color: Color32, k: f32) -> Color32 {
    let up = |v: u8| (f32::from(v) * k + if k > 1.0 { 4.0 } else { 0.0 }).clamp(0.0, 255.0) as u8;
    Color32::from_rgba_premultiplied(up(color.r()), up(color.g()), up(color.b()), color.a())
}
