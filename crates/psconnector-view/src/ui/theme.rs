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

/// An icon-only button highlighted while what it opens is open (like `toggle_button`).
pub fn icon_toggle(ui: &mut Ui, glyph: &str, tooltip: &str, on: bool) -> Response {
    let b = icon_only(tokens(ui), glyph, on);
    unpadded(ui, |ui| ui.add(b)).on_hover_text(tooltip)
}

/// An icon-only button that opens a menu. `close` says which clicks close it.
pub fn icon_menu(
    ui: &mut Ui,
    glyph: &str,
    tooltip: &str,
    close: egui::PopupCloseBehavior,
    body: impl FnOnce(&mut Ui),
) -> Response {
    let b = icon_only(tokens(ui), glyph, false);
    unpadded(ui, |ui| menu(ui, b, close, body)).on_hover_text(tooltip)
}

fn menu(
    ui: &mut Ui,
    button: egui::Button<'_>,
    close: egui::PopupCloseBehavior,
    body: impl FnOnce(&mut Ui),
) -> Response {
    let config = egui::containers::menu::MenuConfig::new().close_behavior(close);
    egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, body).0
}

/// A known fact as a small pill (the guide's place); a click opens a menu to change it, which a click outside
/// closes.
pub fn chip_menu(ui: &mut Ui, text: &str, body: impl FnOnce(&mut Ui)) -> Response {
    let t = tokens(ui);
    let b = egui::Button::new(RichText::new(text).size(size::CAPTION).color(t.text))
        .fill(t.hover)
        .stroke(Stroke::NONE)
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS));
    menu(ui, b, egui::PopupCloseBehavior::CloseOnClickOutside, body)
}

/// The rows of a list on one card: the card holds them together, so a row needs no border of its own (an
/// outlined box is a text field). Put [`row_line`] between rows.
pub fn list_card<R>(ui: &mut Ui, body: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui);
    egui::Frame::new()
        .fill(t.raised)
        .stroke(Stroke::new(1.0, t.border))
        .corner_radius(CornerRadius::same(size::PANEL_RADIUS))
        .inner_margin(Margin::same(size::GAP_SMALL as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            body(ui)
        })
        .inner
}

/// The line between two rows of a [`list_card`].
pub fn row_line(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, tokens(ui).border));
}

/// A row of a [`list_card`] that a click chooses: what it is (`glyph`), its name and a caption at the right
/// end. It fills when hovered.
pub fn choice_row(ui: &mut Ui, selected: bool, glyph: &str, text: &str, right: &str) -> Response {
    let t = tokens(ui);
    let color = if selected { t.accent_text } else { t.text };
    let mut b = egui::Button::new(RichText::new(format!("{glyph}  {text}")).size(size::TITLE).color(color))
        .right_text(caption(ui, right))
        .truncate()
        .frame_when_inactive(selected)
        .min_size(egui::vec2(ui.available_width(), size::ROW))
        .corner_radius(CornerRadius::same(size::RADIUS));
    if selected {
        b = b.fill(t.accent_soft).stroke(Stroke::NONE);
    }
    ui.add(b).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// A [`choice_row`] with one icon button at its end: the row's only action, or a ⋯ menu when there are more.
pub fn list_row(
    ui: &mut Ui,
    selected: bool,
    glyph: &str,
    text: &str,
    right: &str,
    action: impl FnOnce(&mut Ui),
) -> Response {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
        let width = ui.available_width() - size::CONTROL - size::GAP_SMALL;
        let row = ui.allocate_ui(egui::vec2(width, size::ROW), |ui| choice_row(ui, selected, glyph, text, right)).inner;
        action(ui);
        row
    })
    .inner
}

/// The title of where the user is, with a ← before it (named by its tooltip) when there is a level above.
/// `reserve` is the width kept for what follows on the row. True when ← is clicked.
pub fn level_title(ui: &mut Ui, back: Option<&str>, title: &str, reserve: f32) -> bool {
    let room = egui::vec2((ui.available_width() - reserve).max(size::CONTROL), size::CONTROL);
    ui.allocate_ui_with_layout(room, egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = size::GAP_SMALL;
        let clicked = back.is_some_and(|tip| icon_button(ui, icon::ARROW_LEFT, tip).clicked());
        ui.add(egui::Label::new(RichText::new(title).size(size::TITLE).strong()).truncate());
        clicked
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
    let gutter = size::SCROLL_BAR + size::SCROLL_GAP;
    let space = ui.available_rect_before_wrap();
    let wide = egui::Rect::from_min_max(space.min, space.max + egui::vec2(gutter, 0.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(wide));
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(max_height.unwrap_or(f32::INFINITY))
        .auto_shrink([false, max_height.is_some()])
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
