//! The viewer's design system: tokens (colours, sizes, type), icons and the few components every screen is
//! built from. Screens use only these, so the look stays consistent and is the same on macOS and Windows.
//!
//! Follows the system light / dark setting; the streaming window is dark by nature, so dark is the
//! reference palette.
//!
//! The tokens (colours, sizes, icons) are defined once in `design/tokens.json` and generated into this module
//! by build.rs; the rules for using them are in `design/README.md`.

use eframe::egui::{self, Color32, CornerRadius, Margin, Response, RichText, Stroke, Theme, Ui, Visuals};

include!(concat!(env!("OUT_DIR"), "/tokens.rs"));

/// Embeds the icon font and puts it after the text font, so icons can be mixed into any label.
pub fn add_icon_font(fonts: &mut egui::FontDefinitions) {
    fonts.font_data.insert(
        "phosphor".into(),
        std::sync::Arc::new(egui::FontData::from_static(include_bytes!("../../assets/Phosphor.ttf"))),
    );
    for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
        let keys = fonts.families.entry(family).or_default();
        // after the text font: Phosphor also has (blank) Latin glyphs that must not win
        let at = keys.len().min(1);
        keys.insert(at, "phosphor".into());
    }
}

pub fn tokens(ui: &Ui) -> &'static Tokens {
    if ui.visuals().dark_mode { &DARK } else { &LIGHT }
}

fn visuals(t: &Tokens, dark: bool) -> Visuals {
    let mut v = if dark { Visuals::dark() } else { Visuals::light() };
    let r = CornerRadius::same(size::RADIUS);
    v.panel_fill = t.bg;
    v.window_fill = t.raised;
    v.window_stroke = Stroke::new(1.0, t.border);
    v.window_corner_radius = CornerRadius::same(size::PANEL_RADIUS);
    v.menu_corner_radius = CornerRadius::same(size::PANEL_RADIUS);
    v.extreme_bg_color = t.surface; // slider rails
    // unlike the bars, panels and cards the fields are on
    v.text_edit_bg_color = Some(t.raised);
    v.faint_bg_color = t.surface;
    v.code_bg_color = t.surface;
    v.hyperlink_color = t.accent_text;
    v.weak_text_color = Some(t.muted);
    v.warn_fg_color = t.warning;
    v.error_fg_color = t.danger_text;
    v.selection.bg_fill = t.accent;
    v.selection.stroke = Stroke::new(1.0, t.accent_text);
    v.slider_trailing_fill = true;
    v.widgets.noninteractive.bg_fill = t.surface;
    v.widgets.noninteractive.weak_bg_fill = t.surface;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, t.border); // separators, frames
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, t.text);
    v.widgets.noninteractive.corner_radius = r;
    for (w, fill, stroke) in [
        (&mut v.widgets.inactive, t.raised, t.border),
        (&mut v.widgets.hovered, t.hover, t.border),
        (&mut v.widgets.active, t.hover, t.accent),
        (&mut v.widgets.open, t.hover, t.border),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, stroke);
        w.fg_stroke = Stroke::new(1.0, t.text);
        w.corner_radius = r;
        w.expansion = 0.0;
    }
    v
}

pub fn apply(ctx: &egui::Context) {
    for (theme, t, dark) in [(Theme::Light, &LIGHT, false), (Theme::Dark, &DARK, true)] {
        ctx.style_mut_of(theme, |s| {
            s.visuals = visuals(t, dark);
            s.spacing.item_spacing = egui::vec2(size::GAP, size::GAP);
            s.spacing.button_padding = egui::vec2(10.0, 4.0);
            s.spacing.interact_size.y = size::CONTROL;
            s.spacing.menu_margin = Margin::same(6);
            // A thin bar at the very edge that does not widen on hover. Panels keep a gutter for it
            // (see `side_panel`), so it never covers sliders or buttons at the right edge.
            s.spacing.scroll = egui::style::ScrollStyle {
                bar_width: size::SCROLL_BAR,
                floating_width: size::SCROLL_BAR,
                floating_allocated_width: 0.0,
                handle_min_length: 24.0,
                bar_inner_margin: 0.0,
                bar_outer_margin: 0.0,
                // the handle stays faintly visible, so it is clear the panel scrolls
                dormant_background_opacity: 0.0,
                dormant_handle_opacity: 0.35,
                active_background_opacity: 0.25,
                active_handle_opacity: 0.6,
                interact_background_opacity: 0.4,
                interact_handle_opacity: 0.9,
                ..egui::style::ScrollStyle::floating()
            };
            for (style, px) in [
                (egui::TextStyle::Body, size::BODY),
                (egui::TextStyle::Button, size::BODY),
                (egui::TextStyle::Small, size::CAPTION),
                (egui::TextStyle::Heading, size::HEADING),
            ] {
                if let Some(f) = s.text_styles.get_mut(&style) {
                    f.size = px;
                }
            }
        });
    }
    ctx.set_theme(look());
    // once, however often this runs
    ctx.add_plugin(MenusClose::default());
}

/// A mouse button went down where the app's windows get no event for it: closes what is open.
pub fn pressed_outside(ctx: &egui::Context) {
    let windows: Vec<_> = ctx.input(|i| i.raw.viewports.keys().copied().collect());
    for id in windows {
        ctx.data_mut(|d| d.insert_temp(outside_id(id), true));
        ctx.request_repaint_of(id);
    }
}

fn outside_id(window: egui::ViewportId) -> egui::Id {
    egui::Id::unique(("pressed_outside", window))
}

/// Closes an open menu or list where egui leaves it open. egui closes one on a click elsewhere, and a press that is
/// held for a moment or moves a little is not a click to it; nor does it close one when another window comes to the
/// front, or for a press on the title bar or the menu bar, which it does not hear of.
#[derive(Default)]
struct MenusClose {
    /// The button went down beside an open menu
    pressed_beside: bool,
}

impl egui::Plugin for MenusClose {
    fn debug_name(&self) -> &'static str {
        "menus_close"
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx();
        let (pressed, released, click, pos, left) = ctx.input(|i| {
            let p = &i.pointer;
            let left = i.events.contains(&egui::Event::WindowFocused(false));
            (p.any_pressed(), p.any_released(), p.any_click(), p.press_origin(), left)
        });
        if pressed {
            // menus, and the lists that open from them, are in front of all else
            let beside = |pos| ctx.layer_id_at(pos).is_none_or(|l| l.order < egui::Order::Foreground);
            self.pressed_beside = egui::Popup::is_any_open(ctx) && pos.is_some_and(beside);
        }
        let id = outside_id(ctx.viewport_id());
        let outside = ctx.data_mut(|d| d.remove_temp::<bool>(id)).is_some();
        // a real click is left to egui: it may just have opened the next menu
        if left || outside || (released && !click && self.pressed_beside) {
            egui::Popup::close_all(ctx);
        }
        self.pressed_beside &= !released;
    }
}

const LOOK_KEY: &str = "theme";

/// Light, dark or as the system is: the player's choice for the whole app.
pub fn look() -> egui::ThemePreference {
    let chosen = if cfg!(test) { None } else { psconnector_protocol::settings::get(LOOK_KEY) };
    match chosen.as_ref().and_then(|v| v.as_str()) {
        Some("light") => egui::ThemePreference::Light,
        Some("dark") => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    }
}

/// Every window follows at once, and the next start does too.
pub fn choose_look(ctx: &egui::Context, look: egui::ThemePreference) {
    ctx.set_theme(look);
    if cfg!(test) {
        return;
    }
    match look {
        egui::ThemePreference::System => psconnector_protocol::settings::remove(LOOK_KEY),
        egui::ThemePreference::Light => psconnector_protocol::settings::set(LOOK_KEY, "light".into()),
        egui::ThemePreference::Dark => psconnector_protocol::settings::set(LOOK_KEY, "dark".into()),
    }
}

// ---- text ----

pub fn muted(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).color(tokens(ui).muted)
}

pub fn caption(ui: &Ui, text: impl Into<String>) -> RichText {
    RichText::new(text).size(size::CAPTION).color(tokens(ui).muted)
}

/// One choice in a drop-down list, the chosen one tinted as everywhere else.
pub fn menu_choice(ui: &mut Ui, selected: bool, text: &str) -> Response {
    ui.scope(|ui| {
        ui.visuals_mut().selection.bg_fill = tokens(ui).accent_soft;
        ui.selectable_label(selected, text)
    })
    .inner
}

/// The family for text whose numbers change while it shows. Its digits all have the same width; those of the system's
/// font do not (macOS: a 1 takes little more than half of a 0).
const NUMBERS: &str = "numbers";

/// Ubuntu comes with egui, so the digits look the same on every system; what it lacks comes from the other fonts.
pub fn add_number_font(fonts: &mut egui::FontDefinitions) {
    let mut family = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    if let Some(ubuntu) = fonts.font_data.get("Ubuntu-Light") {
        // it sits a little lower than the system's font beside it
        let tweak = egui::FontTweak { y_offset_factor: -0.06, ..Default::default() };
        let digits = egui::FontData::clone(ubuntu).tweak(tweak);
        fonts.font_data.insert(NUMBERS.into(), std::sync::Arc::new(digits));
        family.insert(0, NUMBERS.into());
    }
    fonts.families.insert(egui::FontFamily::Name(NUMBERS.into()), family);
}

/// The family for programs to read: letters of one width. The system's font goes before it in egui's own family for that.
const CODE: &str = "code";

pub fn add_code_font(fonts: &mut egui::FontDefinitions) {
    let mut family = fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default();
    if fonts.font_data.contains_key("Hack") {
        family.insert(0, "Hack".into());
    }
    fonts.families.insert(egui::FontFamily::Name(CODE.into()), family);
}

/// A label for text with numbers that change. Digits of one width keep its words in place, and it keeps the width of
/// `longest`, so what is beside it on the row does not move either.
pub fn steady_label(ui: &mut Ui, text: &str, longest: &str, size: f32) -> Response {
    let color = tokens(ui).muted;
    let font = egui::FontId::new(size, egui::FontFamily::Name(NUMBERS.into()));
    let width = |s: &str| ui.painter().layout_no_wrap(s.into(), font.clone(), color).size().x;
    let room = width(longest).max(width(text)).ceil().min(ui.available_width());
    ui.allocate_ui_with_layout(
        egui::vec2(room, ui.available_height().min(size::CONTROL)),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_min_width(room);
            ui.add(egui::Label::new(RichText::new(text).font(font.clone()).color(color)).truncate())
        },
    )
    .inner
}

/// Small upper-case label over a group of controls.
pub fn section_label(ui: &mut Ui, text: &str) {
    let c = tokens(ui).muted;
    ui.label(RichText::new(text.to_uppercase()).size(size::LABEL).strong().color(c));
}

/// A tinted box for a problem the user can act on.
pub fn banner(ui: &mut Ui, title: Option<&str>, body: &str) {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.danger_soft)
        .stroke(Stroke::new(1.0, t.danger.gamma_multiply(0.45)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.label(RichText::new(icon::WARNING).size(16.0).color(t.danger_text));
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    if let Some(title) = title {
                        ui.label(RichText::new(title).strong().color(t.danger_text));
                    }
                    ui.add(egui::Label::new(RichText::new(body).color(t.text)).wrap());
                });
            });
        });
}

// ---- fields ----

/// A single-line text field as tall as the buttons beside it, its text centred vertically.
pub fn field(text: &mut String, height: f32) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(text)
        .min_size(egui::vec2(0.0, height))
        .align(egui::Align2::LEFT_CENTER)
        .margin(Margin::symmetric(8, 0))
}

/// A text field of several lines that fills the width and at least `height`.
pub fn text_area(text: &mut String, height: f32) -> egui::TextEdit<'_> {
    egui::TextEdit::multiline(text).desired_width(f32::INFINITY).min_size(egui::vec2(0.0, height))
}

/// The player's question: a bubble at the right edge, as wide as its text needs, which reads from the left.
pub fn chat_question(ui: &mut Ui, text: &str) {
    let t = tokens(ui);
    let pad = size::GAP;
    let room = ui.available_width() * 0.85 - 2.0 * pad;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let text_size = ui.painter().layout(text.to_owned(), font, t.text, room).size().ceil() + egui::vec2(1.0, 0.0);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
        egui::Frame::new().fill(t.accent_soft).inner_margin(pad as i8).corner_radius(size::PANEL_RADIUS).show(
            ui,
            |ui| {
                ui.allocate_ui_with_layout(text_size, egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.add(egui::Label::new(text).wrap());
                });
            },
        );
    });
}

/// Something the AI did on the way to its answer (looked at the screen, read a note), as a quiet line.
pub fn chat_step(ui: &mut Ui, glyph: &str, text: &str) {
    ui.label(caption(ui, format!("{glyph}  {text}")));
}

/// Who answers below, in the accent colour.
pub fn chat_speaker(ui: &mut Ui, name: &str) {
    let t = tokens(ui);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
        ui.label(RichText::new(icon::SPARKLE).size(size::ICON).color(t.accent_text));
        ui.strong(name);
    });
}

/// Keeps the input and its action row on one raised surface.
pub fn chat_composer(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.raised)
        .stroke(Stroke::new(1., t.border))
        .inner_margin(size::GAP as i8)
        .corner_radius(size::PANEL_RADIUS)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
}

/// The enclosing composer supplies the outline. Enter is handled by the caller after IME composition.
pub fn chat_input<'a>(text: &'a mut String, hint: &str) -> egui::TextEdit<'a> {
    text_area(text, size::FORM + size::GAP)
        .frame(egui::Frame::NONE)
        .hint_text(hint.to_owned())
        .return_key(egui::KeyboardShortcut::new(egui::Modifiers::SHIFT, egui::Key::Enter))
        .desired_rows(2)
        .char_limit(4000)
}

// ---- buttons ----

fn sized(b: egui::Button<'_>, height: f32) -> egui::Button<'_> {
    b.min_size(egui::vec2(0.0, height)).corner_radius(CornerRadius::same(size::RADIUS))
}

/// The one main action of a screen or group.
pub fn primary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(t.accent).stroke(Stroke::NONE);
    ui.add_enabled(enabled, sized(b, size::FORM))
}

pub fn secondary(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, sized(egui::Button::new(text), size::FORM))
}

/// A button without a frame until hovered.
pub fn ghost(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, sized(egui::Button::new(text).frame_when_inactive(false), size::FORM))
}

pub fn destructive(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(text).color(Color32::WHITE).strong()).fill(t.danger).stroke(Stroke::NONE);
    ui.add_enabled(enabled, sized(b, size::FORM))
}

/// An outlined button as tall as the controls beside it, `width` wide at least.
pub fn compact(ui: &mut Ui, enabled: bool, text: &str, width: f32) -> Response {
    ui.add_enabled(enabled, compact_button(text, width))
}

fn compact_button(text: &str, width: f32) -> egui::Button<'_> {
    egui::Button::new(text).min_size(egui::vec2(width, size::CONTROL))
}

/// [`ghost`], as tall as the controls beside it.
pub fn compact_ghost(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, compact_button(text, 0.0).frame_when_inactive(false))
}

/// A small action in a line of text or beside a label.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(text).size(size::CAPTION).color(tokens(ui).accent_text)).frame(false))
}

// ---- controls joined in a row ----

fn end_radius(left: bool) -> CornerRadius {
    let r = size::RADIUS;
    if left { CornerRadius { nw: r, sw: r, ne: 0, se: 0 } } else { CornerRadius { nw: 0, sw: 0, ne: r, se: r } }
}

/// Draws the left part of a joined control: round at its left end only.
pub fn joined_start(ui: &mut Ui, body: impl FnOnce(&mut Ui)) {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for v in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
            v.corner_radius = end_radius(true);
        }
        body(ui);
    });
}

/// An icon on a filled square as the right end of a joined control.
pub fn end_button(ui: &mut Ui, glyph: &str, fill: Color32, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(glyph).size(14.0).color(Color32::WHITE))
        .fill(fill)
        .stroke(Stroke::NONE)
        .corner_radius(end_radius(false))
        .min_size(egui::vec2(30.0, size::CONTROL));
    ui.add_enabled(enabled, b)
}

/// Text as the right end of a joined control.
pub fn end_ghost(ui: &mut Ui, text: &str) -> Response {
    ui.add(compact_button(text, 0.0).frame_when_inactive(false).corner_radius(end_radius(false)))
}

/// A framed strip that says what is going on, with what ends it at its right end.
pub fn state_strip<R>(ui: &mut Ui, fill: Color32, stroke: Color32, body: impl FnOnce(&mut Ui) -> R) -> R {
    egui::Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, stroke))
        .corner_radius(CornerRadius::same(size::RADIUS))
        .inner_margin(Margin { left: 10, right: 0, top: 0, bottom: 0 })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = size::GAP;
                body(ui)
            })
            .inner
        })
        .inner
}

// ---- values ----

/// A box that shows what is chosen and opens the list to choose from (`menu_choice` rows). Text too long for `width`
/// is cut.
pub fn select(ui: &mut Ui, id: &str, chosen: &str, width: f32, body: impl FnOnce(&mut Ui)) -> Response {
    let list = egui::ComboBox::from_id_salt(id).selected_text(chosen).width(width).truncate();
    list.show_ui(ui, body).response
}

/// A number to drag or type; `text` is how it shows, `speed` how much a point of dragging changes it.
pub fn number(
    ui: &mut Ui,
    value: &mut u32,
    range: std::ops::RangeInclusive<u32>,
    speed: f64,
    text: impl Fn(u32) -> String,
) -> Response {
    ui.add(egui::DragValue::new(value).range(range).speed(speed).custom_formatter(|v, _| text(v as u32)))
}

/// A slider over the whole width, under its name and its value. With `signed` the value has its sign.
pub fn slider(
    ui: &mut Ui,
    name: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    signed: bool,
) -> Response {
    let muted = tokens(ui).muted;
    ui.horizontal(|ui| {
        ui.label(name);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let text = if signed { format!("{value:+.2}") } else { format!("{value:.2}") };
            ui.label(RichText::new(text).color(muted));
        });
    });
    ui.spacing_mut().slider_width = ui.available_width();
    ui.add(egui::Slider::new(value, range).show_value(false))
}

/// A setting that is on or off, by its name.
pub fn checkbox(ui: &mut Ui, enabled: bool, on: &mut bool, text: &str) -> Response {
    ui.add_enabled(enabled, egui::Checkbox::new(on, text))
}

// ---- asking ----

/// Asks before something is deleted, over the whole window: one question, `action` or Cancel. Escape and a click
/// beside it cancel. Some(true) is a yes; None while it is open.
pub fn confirm(ctx: &egui::Context, question: &str, about: &str, action: &str) -> Option<bool> {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(size::PANEL_PAD);
    let modal = egui::Modal::new(egui::Id::unique("confirm")).frame(frame).show(ctx, |ui| {
        ui.set_width(300.0);
        ui.add(egui::Label::new(RichText::new(question).size(size::TITLE).strong()).wrap());
        ui.add_space(size::GAP_SMALL);
        ui.label(caption(ui, about));
        ui.add_space(size::GAP);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let yes = destructive(ui, true, action).clicked();
            let no = ghost(ui, true, "Cancel").clicked();
            if yes { Some(true) } else { no.then_some(false) }
        })
        .inner
    });
    modal.inner.or_else(|| modal.should_close().then_some(false))
}

/// Draws with no padding around a button's text, so an icon button is as wide as it is tall and rows of them
/// can be laid out from `size::CONTROL`.
fn unpadded<R>(ui: &mut Ui, draw: impl FnOnce(&mut Ui) -> R) -> R {
    let padding = std::mem::take(&mut ui.spacing_mut().button_padding);
    let r = draw(ui);
    ui.spacing_mut().button_padding = padding;
    r
}

fn icon_only(t: &Tokens, glyph: &str, on: bool) -> egui::Button<'static> {
    let b = egui::Button::new(RichText::new(glyph).size(size::ICON).color(if on { t.accent_text } else { t.text }))
        .frame_when_inactive(on)
        .min_size(egui::vec2(size::CONTROL, size::CONTROL))
        .corner_radius(CornerRadius::same(size::RADIUS));
    if on { b.fill(t.accent_soft).stroke(Stroke::NONE) } else { b }
}

/// A square icon-only button; the tooltip names it.
pub fn icon_button(ui: &mut Ui, glyph: &str, tooltip: &str) -> Response {
    icon_toggle(ui, glyph, tooltip, false)
}

/// The main action as a round icon (send); `name` is its tooltip and its name for assistive tools.
pub fn icon_primary(ui: &mut Ui, enabled: bool, glyph: &str, name: &str) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(glyph).size(size::ICON).color(Color32::WHITE))
        .fill(t.accent)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(size::FORM, size::FORM))
        .corner_radius(size::FORM / 2.0);
    let r = unpadded(ui, |ui| ui.add_enabled(enabled, b));
    named(r, name).on_hover_text(name)
}

/// Gives an icon-only control the name assistive tools and tests read, instead of its glyph.
pub fn named(r: Response, name: &str) -> Response {
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, r.enabled(), name));
    r
}

/// An icon-only button highlighted while what it opens is open (like `toggle_button`).
pub fn icon_toggle(ui: &mut Ui, glyph: &str, tooltip: &str, on: bool) -> Response {
    let b = icon_only(tokens(ui), glyph, on);
    unpadded(ui, |ui| ui.add(b)).on_hover_text(tooltip)
}

/// Like [`icon_toggle`], for what the player should not forget is on: filled with the warning colour.
pub fn icon_toggle_strong(ui: &mut Ui, glyph: &str, tooltip: &str, on: bool) -> Response {
    let t = tokens(ui);
    if !on {
        return icon_toggle(ui, glyph, tooltip, false);
    }
    let b = egui::Button::new(RichText::new(glyph).size(size::ICON).color(t.surface))
        .fill(t.warning)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(size::CONTROL, size::CONTROL))
        .corner_radius(CornerRadius::same(size::RADIUS));
    unpadded(ui, |ui| ui.add(b)).on_hover_text(tooltip)
}

/// An icon-only button that opens a menu. As with every menu here, a press beside it closes it, and a row in it with
/// `ui.close()`.
pub fn icon_menu(ui: &mut Ui, glyph: &str, tooltip: &str, body: impl FnOnce(&mut Ui)) -> Response {
    let b = icon_only(tokens(ui), glyph, false);
    unpadded(ui, |ui| menu(ui, b, body)).on_hover_text(tooltip)
}

/// An outlined button with text that opens a menu: what is set there, where it has to be seen. `name` is all of
/// it where `text` is cut.
pub fn text_menu(ui: &mut Ui, text: &str, name: &str, body: impl FnOnce(&mut Ui)) -> Response {
    named(compact_menu(ui, &format!("{text}  {}", icon::CARET_DOWN), 0.0, body), name)
}

/// A [`compact`] button that opens a menu.
pub fn compact_menu(ui: &mut Ui, text: &str, width: f32, body: impl FnOnce(&mut Ui)) -> Response {
    menu(ui, compact_button(text, width), body)
}

fn menu(ui: &mut Ui, button: egui::Button<'_>, body: impl FnOnce(&mut Ui)) -> Response {
    let close = egui::PopupCloseBehavior::CloseOnClickOutside;
    let config = egui::containers::menu::MenuConfig::new().close_behavior(close);
    egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, body).0
}

/// A row of a menu that does something (`menu_choice` picks one of several).
pub fn menu_item(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    ui.add_enabled(enabled, egui::Button::new(text).frame_when_inactive(false))
}

/// A row of a menu for what is lost or interrupted by it.
pub fn menu_item_danger(ui: &mut Ui, text: &str) -> Response {
    let text = RichText::new(text).color(tokens(ui).danger_text);
    ui.add(egui::Button::new(text).frame_when_inactive(false))
}

/// A suggestion as a small pill that a click takes (a question to start from).
pub fn chip(ui: &mut Ui, glyph: &str, text: &str) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(format!("{glyph}  {text}")).size(size::CAPTION).color(t.text))
        .fill(t.raised)
        .stroke(Stroke::new(1.0, t.border))
        .min_size(egui::vec2(0.0, size::CONTROL))
        .corner_radius(size::CONTROL / 2.0);
    named(ui.add(b), text)
}

/// Something attached to an input, as a pill with × at its end. True when × is clicked.
pub fn chip_removable(ui: &mut Ui, glyph: &str, text: &str, remove: &str) -> bool {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.hover)
        .corner_radius(size::CONTROL / 2.0)
        .inner_margin(Margin { left: size::GAP as i8, ..Margin::ZERO })
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
                ui.label(RichText::new(format!("{glyph}  {text}")).size(size::CAPTION).color(t.text));
                named(icon_button(ui, icon::CLOSE, remove), remove).clicked()
            })
            .inner
        })
        .inner
}

/// A known fact as a small pill (the guide's place); a click opens a menu to change it, which a click outside
/// closes.
pub fn chip_menu(ui: &mut Ui, text: &str, body: impl FnOnce(&mut Ui)) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(text).size(size::CAPTION).color(t.text))
        .fill(t.hover)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS));
    menu(ui, b, body)
}

/// What is next for the chip beside it (signing in to the chosen AI), of the same size.
pub fn chip_action(ui: &mut Ui, enabled: bool, text: &str) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(text).size(size::CAPTION).color(Color32::WHITE))
        .fill(t.accent)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS));
    ui.add_enabled(enabled, b)
}

/// Between two rows, so a hovered one does not touch the chosen one beside it
const ROW_SPACE: f32 = 2.0;

/// The rows of a list, straight on the panel: they start and end where the fields and labels around them do.
/// Space keeps rows apart, not a line: a line's square ends would not fit the round fill of a hovered row.
pub fn list<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = ROW_SPACE;
        body(ui)
    })
    .inner
}

/// One [`choice_row`] on its own among text (a note the AI wrote, in a chat): the card says it opens.
pub fn item_card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.raised)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui)
        })
        .inner
}

/// What a row of a [`list`] says.
#[derive(Clone, Copy, Default)]
pub struct Row<'a> {
    pub glyph: &'a str,
    pub name: &'a str,
    /// A second, quieter line: when, or where from. Empty for a row of one line.
    pub detail: &'a str,
    /// A short count at the right end
    pub right: &'a str,
    pub selected: bool,
}

/// A row that a click chooses. All of it fills when hovered.
pub fn choice_row(ui: &mut Ui, row: Row<'_>) -> Response {
    row_with(ui, row, 0.0, |_| {})
}

/// A [`choice_row`] with one icon button at its end: the row's only action, or a ⋯ menu when there are more
/// than two.
pub fn list_row(ui: &mut Ui, row: Row<'_>, action: impl FnOnce(&mut Ui)) -> Response {
    row_with(ui, row, size::CONTROL + size::GAP_SMALL, action)
}

/// A [`choice_row`] with its two actions as icon buttons at its end, each one click away.
pub fn list_row_two(ui: &mut Ui, row: Row<'_>, actions: impl FnOnce(&mut Ui)) -> Response {
    row_with(ui, row, 2.0 * (size::CONTROL + size::GAP_SMALL), actions)
}

fn row_with(ui: &mut Ui, row: Row<'_>, reserve: f32, action: impl FnOnce(&mut Ui)) -> Response {
    let t = tokens(ui);
    let height = if row.detail.is_empty() { size::ROW } else { size::ROW_DETAIL };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click());
    let label = [row.name, row.detail, row.right].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), row.selected, &label));
    let fill = if row.selected {
        t.accent_soft
    } else if ui.rect_contains_pointer(rect) || response.has_focus() {
        t.hover
    } else {
        Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, size::RADIUS, fill);
    let line = |text: RichText, width: f32| {
        egui::WidgetText::from(text).into_galley(
            ui,
            Some(egui::TextWrapMode::Truncate),
            width.max(0.0),
            egui::TextStyle::Body,
        )
    };
    let color = if row.selected { t.accent_text } else { t.text };
    let inner = rect.shrink2(egui::vec2(size::GAP, 0.0));
    let glyph = line(RichText::new(row.glyph).size(size::ICON).color(color), inner.width());
    let left = inner.min.x + size::ICON + size::GAP;
    let mut end = rect.max.x - reserve - size::GAP;
    let right = line(caption(ui, row.right), inner.width());
    let right_x = end - right.size().x;
    if !row.right.is_empty() {
        end = right_x - size::GAP;
    }
    let name = line(RichText::new(row.name).size(size::TITLE).color(color), end - left);
    let detail = line(caption(ui, row.detail), end - left);
    let centred = |g: &egui::Galley| rect.center().y - g.size().y / 2.0;
    let paint = |x: f32, y: f32, g: std::sync::Arc<egui::Galley>| ui.painter().galley(egui::pos2(x, y), g, t.text);
    paint(inner.min.x, centred(&glyph), glyph);
    paint(right_x, centred(&right), right);
    if row.detail.is_empty() {
        paint(left, centred(&name), name);
    } else {
        let gap = 2.0;
        let top = rect.center().y - (name.size().y + gap + detail.size().y) / 2.0;
        let below = top + name.size().y + gap;
        paint(left, top, name);
        paint(left, below, detail);
    }
    if reserve > 0.0 {
        let place = egui::Rect::from_min_max(egui::pos2(rect.max.x - reserve, rect.min.y), rect.max);
        let mut end = ui
            .new_child(egui::UiBuilder::new().max_rect(place).layout(egui::Layout::left_to_right(egui::Align::Center)));
        end.spacing_mut().item_spacing.x = size::GAP_SMALL;
        action(&mut end);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What was clicked in a [`level_title`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TitleClick {
    Back,
    Rename,
}

/// The title of where the user is, with a ← before it (named by its tooltip) when there is a level above, and a
/// pencil right after a name the user gave (`renames`), to change it in place. `reserve` is the width kept for
/// what follows on the row.
pub fn level_title(ui: &mut Ui, back: Option<&str>, title: &str, renames: bool, reserve: f32) -> Option<TitleClick> {
    let room = egui::vec2((ui.available_width() - reserve).max(size::CONTROL), size::CONTROL);
    ui.allocate_ui_with_layout(room, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
        let back = back.is_some_and(|tip| icon_button(ui, icon::ARROW_LEFT, tip).clicked());
        let pencil = if renames { size::CONTROL + size::GAP_SMALL } else { 0.0 };
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - pencil).max(0.0));
            ui.add(egui::Label::new(RichText::new(title).size(size::TITLE).strong()).truncate());
        });
        let rename = renames && icon_button(ui, icon::PENCIL, "Rename").clicked();
        if back { Some(TitleClick::Back) } else { rename.then_some(TitleClick::Rename) }
    })
    .inner
}

/// Icon and label, highlighted while what it opens is open.
pub fn toggle_button(ui: &mut Ui, glyph: &str, text: &str, on: bool) -> Response {
    let t = tokens(ui);
    let color = if on { t.accent_text } else { t.text };
    let mut b = egui::Button::new(RichText::new(format!("{glyph}  {text}")).color(color))
        .frame_when_inactive(on)
        .min_size(egui::vec2(0.0, size::CONTROL))
        .corner_radius(CornerRadius::same(size::RADIUS));
    if on {
        b = b.fill(t.accent_soft).stroke(Stroke::NONE);
    }
    ui.add(b)
}

/// An item of a section list (a settings panel's left column): left-aligned, the chosen one on a soft fill.
pub fn nav_item(ui: &mut Ui, selected: bool, text: &str, width: f32) -> Response {
    let t = tokens(ui);
    let label = RichText::new(text).color(if selected { t.accent_text } else { t.muted });
    let mut b = egui::Button::new(label)
        .frame_when_inactive(selected)
        .min_size(egui::vec2(width, size::CONTROL))
        .corner_radius(CornerRadius::same(size::RADIUS));
    if selected {
        b = b.fill(t.accent_soft).stroke(Stroke::NONE);
    }
    ui.scope(|ui| {
        ui.style_mut().spacing.button_padding.x = 10.0;
        ui.with_layout(egui::Layout::top_down_justified(egui::Align::LEFT), |ui| {
            ui.set_width(width);
            ui.add(b)
        })
        .inner
    })
    .inner
}

/// One of a few options, as joined buttons. True when the value changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let t = tokens(ui);
    let before = *value;
    let n = options.len();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for (i, (v, label)) in options.iter().enumerate() {
            let on = *value == *v;
            let r = size::RADIUS;
            let radius = CornerRadius {
                nw: if i == 0 { r } else { 0 },
                sw: if i == 0 { r } else { 0 },
                ne: if i + 1 == n { r } else { 0 },
                se: if i + 1 == n { r } else { 0 },
            };
            let text = RichText::new(*label).size(size::CAPTION).color(if on { t.text } else { t.muted });
            let b = egui::Button::new(text)
                .fill(if on { t.hover } else { t.surface })
                .stroke(Stroke::new(1.0, t.border))
                .corner_radius(radius)
                .min_size(egui::vec2(0.0, size::CONTROL));
            if ui.add(b).clicked() {
                *value = *v;
            }
        }
    });
    *value != before
}

/// A whole number to set by clicks: the number, which can also be dragged or typed, − and +, +10 where there is room
/// for it, and back to the lowest. `name` tells its buttons from those of another.
pub fn stepper(ui: &mut Ui, name: &str, value: &mut i64, min: i64, max: i64) -> bool {
    let t = tokens(ui);
    let before = *value;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
        let number = egui::DragValue::new(value).range(min..=max).speed(0.2);
        ui.add_sized([size::CONTROL * 1.6, size::CONTROL], number).on_hover_text("Drag or type");
        let mut button = |text: &str, to: i64, about: &str| {
            let b = sized(egui::Button::new(text), size::CONTROL)
                .fill(t.surface)
                .stroke(Stroke::new(1.0, t.border))
                .min_size(egui::vec2(size::CONTROL, size::CONTROL));
            if named(ui.add(b), &format!("{name}: {about}")).clicked() {
                *value = to.clamp(min, max);
            }
        };
        button("-", before - 1, "one less");
        button("+", before + 1, "one more");
        if max - min >= 20 {
            button("+10", before + 10, "ten more");
        }
        button(&min.to_string(), min, &format!("back to {min}"));
    });
    *value != before
}

// ---- small pieces ----

pub enum Tone {
    Neutral,
    Success,
}

pub fn badge(ui: &mut Ui, text: &str, tone: Tone) {
    let t = tokens(ui);
    let (fill, fg, dot) = match tone {
        Tone::Neutral => (t.hover, t.muted, None),
        Tone::Success => (t.success_soft, t.success_text, Some(t.success)),
    };
    egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(8, 2)).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if let Some(c) = dot {
                    status_dot(ui, c);
                }
                ui.label(RichText::new(text).size(size::LABEL).color(fg));
            });
        },
    );
}

pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(7.0, 7.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

/// How much of a list is done: a thin bar and "2 / 5".
pub fn progress(ui: &mut Ui, done: usize, total: usize) {
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(caption(ui, format!("{done} / {total}")));
            ui.add(
                egui::ProgressBar::new(done as f32 / total.max(1) as f32)
                    .desired_width(ui.available_width())
                    .desired_height(5.0),
            );
        });
    });
}

/// A thin vertical divider between groups in a bar.
pub fn vsep(ui: &mut Ui) {
    let t = tokens(ui);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 20.0), egui::Sense::hover());
    ui.painter().vline(rect.center().x, rect.y_range(), Stroke::new(1.0, t.border));
}

/// A side panel: fixed title row with a close button, then content that scrolls when the window is short.
/// The panel's right padding holds the scroll bar, so the content and the title end at the same edge
/// whether or not it scrolls. Returns true when the close button was pressed.
pub fn side_panel(
    ui: &mut Ui,
    id: &str,
    width: f32,
    title: &str,
    description: Option<&str>,
    body: impl FnOnce(&mut Ui),
) -> bool {
    side_panel_with(
        ui,
        egui::Panel::right(id.to_string()),
        width,
        |ui| {
            ui.label(RichText::new(title).strong().size(size::TITLE));
        },
        description,
        true,
        |_| {},
        body,
    )
    .0
}

/// A [`side_panel`] on the left of the video whose body fills the panel's height without scrolling, for a
/// panel that lays out its own areas (the guide: a web page over one of them). `header` adds controls left
/// of the close button. Returns whether the close button was pressed, and the panel's rectangle.
pub fn left_panel_fixed(
    ui: &mut Ui,
    id: &str,
    width: f32,
    title: impl FnOnce(&mut Ui),
    header: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) -> (bool, egui::Rect) {
    side_panel_with(ui, egui::Panel::left(id.to_string()), width, title, None, false, header, body)
}

#[allow(clippy::too_many_arguments)] // the two panel helpers above give the common sets
fn side_panel_with(
    ui: &mut Ui,
    panel: egui::Panel,
    width: f32,
    title: impl FnOnce(&mut Ui),
    description: Option<&str>,
    scroll: bool,
    header: impl FnOnce(&mut Ui),
    body: impl FnOnce(&mut Ui),
) -> (bool, egui::Rect) {
    let t = tokens(ui);
    let pad = size::PANEL_PAD;
    let gutter = (size::SCROLL_BAR + size::SCROLL_GAP) as i8;
    let frame = egui::Frame::new().fill(t.surface).inner_margin(Margin {
        left: pad,
        right: pad - gutter,
        top: pad,
        bottom: pad,
    });
    let mut closed = false;
    let shown = panel.exact_size(width).resizable(false).frame(frame).show(ui, |ui| {
        egui::Frame::new().inner_margin(Margin { right: gutter, ..Margin::ZERO }).show(ui, |ui| {
            ui.horizontal(|ui| {
                title(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    closed = icon_button(ui, icon::CLOSE, "Close").clicked();
                    header(ui);
                });
            });
            if let Some(d) = description {
                ui.label(caption(ui, d));
            }
        });
        ui.add_space(8.0);
        // the gutter is kept whether or not the bar shows, so the right edge never moves
        let inner = egui::Frame::new().inner_margin(Margin { right: gutter, ..Margin::ZERO });
        if scroll {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                inner.show(ui, body);
            });
        } else {
            inner.show(ui, body);
        }
    });
    (closed, shown.response.rect)
}

/// A scrolling area inside [`left_panel_fixed`]: its bar is in the panel's gutter, so it covers no button and
/// the content ends where the rest of the panel's does. At most `max_height` tall, else all there is.
pub fn panel_scroll(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    max_height: Option<f32>,
    body: impl FnOnce(&mut Ui),
) {
    gutter_scroll(ui, id, max_height, false, body)
}

/// A [`panel_scroll`] that stays at its end as the content grows, until the player scrolls up (a chat).
pub fn chat_scroll(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, body: impl FnOnce(&mut Ui)) {
    gutter_scroll(ui, id, None, true, body)
}

fn gutter_scroll(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    max_height: Option<f32>,
    follow: bool,
    body: impl FnOnce(&mut Ui),
) {
    let gutter = size::SCROLL_BAR + size::SCROLL_GAP;
    let space = ui.available_rect_before_wrap();
    let wide = egui::Rect::from_min_max(space.min, space.max + egui::vec2(gutter, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(wide));
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(max_height.unwrap_or(f32::INFINITY))
        .auto_shrink([false, max_height.is_some()])
        .stick_to_bottom(follow)
        .show(&mut child, |ui| {
            egui::Frame::new().inner_margin(Margin { right: gutter as i8, ..Margin::ZERO }).show(ui, |ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
        });
    let used = egui::Rect::from_min_max(space.min, egui::pos2(space.max.x, child.min_rect().max.y));
    ui.advance_cursor_after_rect(used);
}

/// A bordered panel with a title, used for the groups of the start screen.
pub fn card<R>(ui: &mut Ui, title: &str, description: Option<&str>, body: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.surface)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS))
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).strong().size(size::TITLE));
            if let Some(d) = description {
                ui.label(muted(ui, d));
            }
            ui.add_space(4.0);
            body(ui)
        })
        .inner
}

/// A program to read, in its own scroll area: long lines wrap, as panels are narrow.
pub fn code_view(ui: &mut Ui, id: &str, text: &str) {
    const HEIGHT: f32 = 220.0;
    const BESIDE_BAR: i8 = (size::SCROLL_BAR + size::SCROLL_GAP) as i8;
    let t = tokens(ui);
    let font = egui::FontId::new(size::CAPTION, egui::FontFamily::Name(CODE.into()));
    egui::Frame::new()
        .fill(t.raised)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(size::RADIUS))
        .inner_margin(Margin::same(size::GAP as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::ScrollArea::vertical().id_salt(id).max_height(HEIGHT).auto_shrink([false, true]).show(ui, |ui| {
                egui::Frame::new().inner_margin(Margin { right: BESIDE_BAR, ..Margin::ZERO }).show(ui, |ui| {
                    ui.add(egui::Label::new(RichText::new(text).font(font)).wrap().selectable(true));
                });
            });
        });
}

/// Where a step of a guided setup stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Done,
    Now,
    Later,
}

/// One step of a guided setup: its number (a check once it is done) and title; `body` shows only while it is the
/// one to do.
pub fn step(ui: &mut Ui, number: usize, title: &str, state: Step, body: impl FnOnce(&mut Ui)) {
    const MARK: f32 = 24.0;
    let t = tokens(ui);
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 12.0;
        let (rect, _) = ui.allocate_exact_size(egui::vec2(MARK, MARK), egui::Sense::hover());
        let (fill, text, colour) = match state {
            Step::Done => (t.success_soft, icon::CHECK.to_string(), t.success_text),
            Step::Now => (t.accent, number.to_string(), Color32::WHITE),
            Step::Later => (t.raised, number.to_string(), t.muted),
        };
        ui.painter().circle_filled(rect.center(), MARK / 2.0, fill);
        let font = egui::FontId::proportional(size::BODY);
        ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, text, font, colour);
        ui.vertical(|ui| {
            ui.add_space(3.0);
            let title = RichText::new(title);
            ui.label(if state == Step::Now { title.strong() } else { title.color(t.muted) });
            if state == Step::Now {
                ui.add_space(2.0);
                body(ui);
            }
        });
    });
    ui.add_space(8.0);
}

#[cfg(test)]
mod tests {
    /// Each control is made once, here: a screen that builds its own is missed by the next change to all of them.
    #[test]
    fn screens_use_the_shared_controls() {
        const OWN: [&str; 12] = [
            "Button::new",
            "ComboBox::",
            "DragValue::",
            "Slider::new",
            "Checkbox::",
            "MenuButton::",
            "TextEdit::singleline",
            "TextEdit::multiline",
            "ui.button(",
            "ui.small_button(",
            "ui.checkbox(",
            "ui.selectable_label(",
        ];
        let mut folders = vec![std::path::PathBuf::from("src")];
        let mut found = Vec::new();
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("ui/theme.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    let lines = text.lines().enumerate().filter(|(_, l)| OWN.iter().any(|own| l.contains(own)));
                    found.extend(lines.map(|(n, l)| format!("{}:{}: {}", path.display(), n + 1, l.trim())));
                }
            }
        }
        assert!(found.is_empty(), "use ui/theme.rs, or add what is missing there:\n{}", found.join("\n"));
    }

    /// A clock beside counts, with the system's font loaded as in the app.
    #[test]
    fn numbers_that_change_keep_their_width() {
        use super::egui;
        let ctx = egui::Context::default();
        crate::app::setup_fonts(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let font = egui::FontId::new(super::size::BODY, egui::FontFamily::Name(super::NUMBERS.into()));
            let width = |s: &str| ui.painter().layout_no_wrap(s.into(), font.clone(), egui::Color32::WHITE).size().x;
            for (a, b) in [("1080p60", "1080p61"), ("00:00:00", "11:11:11"), ("23 · 45 · 67", "11 · 88 · 90")] {
                assert!((width(a) - width(b)).abs() < 0.1, "{a} {} {b} {}", width(a), width(b));
            }
        });
        out.textures_delta.clear();
    }

    /// Web pages use design/tokens.css; it must be the CSS generated from design/tokens.json.
    /// `UPDATE_DESIGN_TOKENS=1 cargo test -p psconnector-view tokens` rewrites it.
    #[test]
    fn web_tokens_are_generated_from_the_same_file() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../design/tokens.css");
        if std::env::var_os("UPDATE_DESIGN_TOKENS").is_some() {
            std::fs::write(&path, super::TOKENS_CSS).unwrap();
        }
        // a Windows checkout may turn the line endings into CRLF
        let on_disk = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            on_disk == super::TOKENS_CSS,
            "design/tokens.css is out of date: run UPDATE_DESIGN_TOKENS=1 cargo test -p psconnector-view tokens"
        );
    }
}
