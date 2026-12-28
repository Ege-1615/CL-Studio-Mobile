//! A plugin module's card content (`crate::plugins`): a status line (the format and vendor, the plugin's latency,
//! or why it is not running) and its params as sliders, a page at a time (the header's pop-out button opens the
//! plugin's own window). The sliders are the generic editor where the plugin has no window of its own (or it failed),
//! and each is a bound control: the recent control for REC and the CTRL menu, its moves `SetParam`s.

use eframe::egui::{
    Align, Align2, Area, Color32, Id, Order, Rect, RichText, ScrollArea, Sense, Stroke, StrokeKind,
    TextEdit, Ui, UiBuilder, pos2, vec2,
};

use crate::metrics::FontSize;
use crate::plugins::{self, State};
use crate::song::ModuleInstance;
use crate::song::plugin::PLUGIN_INSTRUMENT;
use crate::ui::UiCtx;
use crate::ui::widgets::{self, Control};

/// The status row and the page buttons, in U.
const ROW: f32 = 1.2;
/// One param slider, in U.
const SLIDER: f32 = 1.5;
/// The page buttons' width, in U.
const PAGE_W: f32 = 1.5;

/// The slide range button's width, in U.
const SLIDE_W: f32 = 4.0;

/// The slide range button's text for `range` semitones ([`plugins::SLIDE_RANGES`]).
fn slide_label(range: u8) -> String {
    match range {
        0 => "Slide: auto".into(),
        _ => format!("Slide: ±{range}"),
    }
}

/// The `All controls` button's width, and that list's inset, header and slider rows, in U.
const ALL_W: f32 = 4.0;
const INSET: f32 = 0.5;
const HEAD: f32 = 1.8;
const LIST_ROW: f32 = 2.0;

/// A plugin card's own state: its page of params.
#[derive(Debug, Default)]
pub(super) struct PluginCard {
    page: usize,
    /// `All controls` is open: every param in a list, by name.
    all: bool,
    query: String,
}

/// Draws module `module`'s plugin card in `content` (the module is on the channel with id `channel_id`); `ink` is the
/// channel colour. Returns the params the user moved (module indices, ≥ 1) and the last one pressed.
pub(super) fn show(
    ui: &mut Ui,
    cx: &UiCtx,
    content: Rect,
    channel_id: i32,
    module: &mut ModuleInstance,
    card: &mut PluginCard,
    ink: Color32,
) -> (Vec<i32>, Option<i32>) {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let text = colors.text.to_color32();
    let id = ui
        .id()
        .with(("plugin card", channel_id, module.instance_id));
    let row = Rect::from_min_size(content.min, vec2(content.width(), ROW * u));
    let state = plugins::state(channel_id, module.instance_id);
    let live = match &state {
        Some(State::Live(info)) => Some(info.clone()),
        _ => None,
    };
    // The status line, left; the page buttons, right. The plugin's own editor window opens with the card header's
    // pop-out button.
    let mut right = row.right();
    let count = module.params.len().saturating_sub(1);
    let per_page = (((content.height() - ROW * u) / (SLIDER * u)).floor() as usize).max(1);
    let pages = count.div_ceil(per_page).max(1);
    card.page = card.page.min(pages - 1);
    if pages > 1 {
        for (k, (label, step)) in [("<", -1isize), (">", 1)].into_iter().enumerate() {
            let left = right - (2 - k) as f32 * PAGE_W * u;
            let rect = Rect::from_min_size(pos2(left, row.top()), vec2(PAGE_W * u, ROW * u));
            let c = Control {
                label_font: FontSize::Pt10,
                ..Control::new(id.with(("page", k)), rect, label, ink, 0.0)
            };
            if widgets::text_button(ui, cx, &c).clicked() {
                card.page = (card.page as isize + step).rem_euclid(pages as isize) as usize;
            }
        }
        right -= 2.0 * PAGE_W * u;
    }
    let plugin = module.file.plugin.as_deref();
    // An instrument's slide range: each click takes the next one.
    if let Some(plugin) = plugin.filter(|_| module.type_id == PLUGIN_INSTRUMENT) {
        let uid = plugin.uid();
        let range = plugins::slide_range(&uid);
        let rect = Rect::from_min_size(
            pos2(right - SLIDE_W * u, row.top()),
            vec2(SLIDE_W * u, ROW * u),
        );
        let label = slide_label(range);
        let c = Control {
            label_font: FontSize::Pt10,
            ..Control::new(id.with("slide range"), rect, &label, ink, 0.0)
        };
        if widgets::text_button(ui, cx, &c).clicked() {
            let ranges = plugins::SLIDE_RANGES;
            let at = ranges.iter().position(|&r| r == range).unwrap_or(0);
            plugins::set_slide_range(&uid, ranges[(at + 1) % ranges.len()]);
        }
        right -= SLIDE_W * u;
    }
    // A phone shows no window of the plugin: all of its params are in a list to search.
    if pages > 1 && cfg!(any(bridged, target_os = "android")) {
        let left = right - ALL_W * u;
        let rect = Rect::from_min_size(pos2(left, row.top()), vec2(ALL_W * u, ROW * u));
        let c = Control {
            label_font: FontSize::Pt10,
            ..Control::new(
                id.with("all"),
                rect,
                crate::i18n::tr("All controls"),
                ink,
                0.0,
            )
        };
        if widgets::text_button(ui, cx, &c).clicked() {
            card.all = true;
        }
        right -= ALL_W * u;
    }
    let status = match (&state, plugin) {
        (_, None) => "No plugin".to_owned(),
        (Some(State::Missing(why)), _) => why.clone(),
        (_, Some(p)) => match &live {
            Some(info) if info.stopped.is_some() => info.stopped.clone().unwrap_or_default(),
            Some(info) if info.editor_failed.is_some() => {
                info.editor_failed.clone().unwrap_or_default()
            }
            Some(info) => {
                let mut s = p.format_label().to_owned();
                if !p.vendor.is_empty() {
                    s = format!("{s} · {}", p.vendor);
                }
                if info.latency > 0 {
                    s = format!("{s} · latency {} samples", info.latency);
                }
                if pages > 1 {
                    s = format!("{s} · {}/{pages}", card.page + 1);
                }
                s
            }
            None => format!("{} · not running", p.format_label()),
        },
    };
    let status_rect = row.with_max_x(right).shrink2(vec2(0.2 * u, 0.0));
    let font = m.font_id(FontSize::Pt10);
    widgets::truncated(
        ui.painter(),
        status_rect,
        Align2::LEFT_CENTER,
        &status,
        font,
        text,
        5,
    );

    let (mut changed, mut pressed) = (Vec::new(), None);
    let names: Vec<(String, f32)> = (plugin.iter())
        .flat_map(|p| p.params.iter().map(|p| (p.name.clone(), p.default)))
        .collect();
    let title = module.title().to_owned();
    let mut slider = |ui: &mut Ui, id: Id, rect: Rect, index: usize| {
        let param = index + 1;
        let (name, default) = names.get(index).cloned().unwrap_or_default();
        let c = Control {
            value_text: true,
            disabled: live.is_none(),
            ..Control::new(id.with(("param", param)), rect, &name, ink, default)
        };
        let (channel, instance) = (channel_id, module.instance_id);
        let display = |v: f32| {
            plugins::param_text(channel, instance, param, v)
                .unwrap_or_else(|| format!("{:.0}%", v * 100.0))
        };
        let Some(value) = module.params.get_mut(param) else {
            return;
        };
        let response = widgets::h_slider(ui, cx, &c, value, display);
        if response.changed() {
            changed.push(param as i32);
        }
        if response.is_pointer_button_down_on() || response.changed() {
            pressed = Some(param as i32);
        }
    };
    // The params of the page.
    let first = card.page * per_page;
    for (k, index) in (first..count.min(first + per_page)).enumerate() {
        let top = row.bottom() + k as f32 * SLIDER * u;
        let rect =
            Rect::from_min_size(pos2(content.left(), top), vec2(content.width(), SLIDER * u))
                .shrink2(vec2(0.3 * u, 0.0));
        slider(ui, id, rect, index);
    }
    if card.all {
        let query = card.query.trim().to_lowercase();
        let holds = |i: &usize| {
            (names.get(*i)).is_some_and(|(name, _)| name.to_lowercase().contains(&query))
        };
        let found: Vec<usize> = (0..count)
            .filter(|i| query.is_empty() || holds(i))
            .collect();
        all_controls(
            ui,
            cx,
            id.with("all controls"),
            &title,
            card,
            &found,
            slider,
        );
    }
    (changed, pressed)
}

/// The `All controls` list over the screen: the plugin's name, a search field and the params `found`, each drawn by
/// `slider`. Modal like the popups: its close button, a click outside it or Escape closes it.
fn all_controls(
    ui: &Ui,
    cx: &UiCtx,
    id: Id,
    title: &str,
    card: &mut PluginCard,
    found: &[usize],
    mut slider: impl FnMut(&mut Ui, Id, Rect, usize),
) {
    let (m, colors) = (cx.m, &cx.theme.colors);
    let u = m.u(1.0);
    let ctx = ui.ctx();
    if crate::ui::close_pressed(ctx) {
        card.all = false;
        return;
    }
    let backdrop = crate::ui::backdrop(ctx, id);
    if backdrop.clicked() || backdrop.secondary_clicked() {
        card.all = false;
        return;
    }
    let screen = ctx.content_rect();
    let size = vec2(
        (screen.width() - 2.0 * u).min(26.0 * u),
        screen.height() - u,
    );
    let rect = Rect::from_center_size(screen.center(), size);
    let text = colors.text.to_color32();
    Area::new(id)
        .order(Order::Foreground)
        .fixed_pos(rect.min)
        .constrain(false)
        .fade_in(false)
        .show(ctx, |ui| {
            ui.allocate_exact_size(rect.size(), Sense::hover());
            (ui.painter()).rect_filled(rect, 0.0, colors.menu_fill.to_color32());
            let inner = rect.shrink(INSET * u);
            let head = inner.with_max_y(inner.top() + HEAD * u);
            let close = head.with_min_x(head.right() - 4.0 * u);
            let c = Control {
                label_font: FontSize::Pt12,
                ..Control::new(id.with("close"), close, crate::i18n::tr("Close"), text, 0.0)
            };
            if widgets::text_button(ui, cx, &c).clicked() {
                card.all = false;
            }
            let name = head.with_max_x(head.left() + (head.width() - 4.0 * u) * 0.4);
            let font = m.font_id(FontSize::Pt12);
            widgets::truncated(
                ui.painter(),
                name,
                Align2::LEFT_CENTER,
                title,
                font.clone(),
                text,
                5,
            );
            let field = Rect::from_min_max(name.right_top(), close.left_bottom());
            let field = field.shrink2(vec2(0.3 * u, 0.2 * u));
            ui.painter().rect_stroke(
                field,
                0.0,
                Stroke::new(1.0_f32, text.gamma_multiply(0.4)),
                StrokeKind::Inside,
            );
            let hint = crate::i18n::tr("Search");
            let hint = RichText::new(hint).color(text.gamma_multiply(0.5));
            let edit = TextEdit::singleline(&mut card.query)
                .id(id.with("search"))
                .char_limit(60)
                .frame(false)
                .font(font)
                .text_color(text)
                .hint_text(hint)
                .margin(vec2(0.4 * u, 0.1 * u))
                .vertical_align(Align::Center)
                .min_size(field.size())
                .desired_width(field.width());
            let mut response = ui.put(field, edit);
            crate::android_text::edit(&mut response, &mut card.query, 60);
            let list = inner.with_min_y(head.bottom() + 0.3 * u);
            let mut ui = ui.new_child(UiBuilder::new().max_rect(list));
            ui.set_clip_rect(list);
            ui.spacing_mut().item_spacing.y = 0.0;
            let area = ScrollArea::vertical()
                .id_salt(id.with("list"))
                .auto_shrink(false);
            area.show_rows(&mut ui, LIST_ROW * u, found.len(), |ui, rows| {
                let width = ui.available_width();
                for &index in &found[rows] {
                    let (rect, _) =
                        ui.allocate_exact_size(vec2(width, LIST_ROW * u), Sense::hover());
                    slider(ui, id, rect.shrink2(vec2(u, 0.1 * u)), index);
                }
            });
        });
}
