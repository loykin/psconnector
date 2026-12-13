//! The guide panel on the left of the video (ADR 0004), written for a player in the middle of a game: the
//! game (one click on a recent one) and the place when it is known, then the Guide and Notes tabs. The Guide
//! tab is a small browser: one input that opens an address or searches, a star for bookmarks and a start
//! page; its page is a system web view (`platform::guide_view`) placed over the tab's area, so drawing the
//! stream does not change. Notes are drawn here from Markdown and never run as a page.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;

use crate::guide::docs::{add_item, doc_name, edit_item, item_text, remove_item};
use crate::guide::notes::{Block, Span, Typed, blocks, site, typed};
use crate::guide::{Guide, Source, now_secs, web_address};
use crate::platform::guide_view::{Event, GuideView, Nav};
use crate::ui::theme::{self, icon};

use super::Viewer;

/// The panel's width until the player drags its edge.
const WIDTH: f32 = 420.0;
/// The narrowest page the panel keeps: phone layouts are made for 375 CSS pixels and up.
const MIN_PAGE: f32 = 375.0;
/// The most of the window the panel takes when dragged, and when expanded.
const MAX_SHARE: f32 = 0.5;
const EXPANDED_SHARE: f32 = 0.6;
/// The narrowest the video gets beside the panel: it is never hidden.
const MIN_VIDEO: f32 = 320.0;
/// The recent games offered as one-click choices.
const RECENT_GAMES: usize = 6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Guide,
    Notes,
}

/// The panel's own state, kept while the panel is closed.
pub(crate) struct GuidePanel {
    tab: Tab,
    /// The width the player chose (kept between runs), and whether the panel is expanded over it
    width: f32,
    expanded: bool,
    /// The guide is in its own window; the page is in that window; the window's builder (made once, so
    /// egui does not move the window back), and its place last seen (to keep it once it stays put)
    detached: bool,
    view_in_window: bool,
    window_builder: Option<egui::ViewportBuilder>,
    window_seen: Option<([f32; 4], Instant)>,
    view: Option<GuideView>,
    /// A web view was asked for (made once, on first showing the Guide tab)
    tried_view: bool,
    events: (Sender<Event>, Receiver<Event>),
    /// Where the page goes this frame (None: hidden)
    page_rect: Option<egui::Rect>,
    /// The one input, the page it was last filled from, whether it takes the keyboard next frame, its id,
    /// and whether its text is selected whole next frame (it just took the keyboard)
    input: String,
    input_for: Option<String>,
    focus_input: bool,
    input_id: Option<egui::Id>,
    select_input: bool,
    /// The start page is shown instead of the page
    home: bool,
    /// The bookmarks list above the page, in edit mode, a bookmark being renamed
    show_bookmarks: bool,
    edit_bookmarks: bool,
    rename: Option<(usize, String)>,
    /// The game chooser is shown though a game is chosen; the typed name ("Other game…") is shown
    choosing: bool,
    other_game: bool,
    focus_game: bool,
    new_game: String,
    other_name: String,
    place: String,
    /// The Notes tab: the documents' names, the one shown and its text (and the file state it was read
    /// at), the Markdown editor's text while editing, when the folder was last looked at, and the name fields
    doc_names: Vec<String>,
    doc: Option<String>,
    doc_text: String,
    doc_seen: Option<(String, Option<SystemTime>)>,
    editing: Option<String>,
    doc_polled: Option<Instant>,
    new_doc: String,
    rename_doc: String,
    /// A checklist item being edited in place (its number and words), and the "+ Add item" field (which
    /// checklist, by its number in the document, and the words)
    item_edit: Option<(usize, String)>,
    new_item: (usize, String),
    error: Option<String>,
}

impl Default for GuidePanel {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            width: crate::guide::panel_width().unwrap_or(WIDTH),
            expanded: false,
            detached: false,
            view_in_window: false,
            window_builder: None,
            window_seen: None,
            view: None,
            tried_view: false,
            events: channel(),
            page_rect: None,
            input: String::new(),
            input_for: None,
            focus_input: false,
            input_id: None,
            select_input: false,
            home: false,
            show_bookmarks: false,
            edit_bookmarks: false,
            rename: None,
            choosing: false,
            other_game: false,
            focus_game: false,
            new_game: String::new(),
            other_name: String::new(),
            place: String::new(),
            doc_names: Vec::new(),
            doc: None,
            doc_text: String::new(),
            doc_seen: None,
            editing: None,
            doc_polled: None,
            new_doc: String::new(),
            rename_doc: String::new(),
            item_edit: None,
            new_item: (0, String::new()),
            error: None,
        }
    }
}

/// The panel's width: `wanted`, at least `min` and at most `most` (a share of the window), and never so wide
/// that the video gets less than its minimum (`room` is what the panel may take for that); a window too
/// small for both gives each half.
fn panel_width(wanted: f32, min: f32, most: f32, room: f32) -> f32 {
    let w = wanted.min(most.max(min)).max(min);
    if w <= room { w } else { room.max(min.min((room + MIN_VIDEO) / 2.0)) }
}

/// "just now", "4 min ago", "2 h ago", "3 d ago".
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} d ago", secs / 86400),
    }
}

fn menu_config() -> egui::containers::menu::MenuConfig {
    egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
}

/// A frameless icon button that opens a menu.
fn icon_menu(ui: &mut egui::Ui, glyph: &str, tooltip: &str, body: impl FnOnce(&mut egui::Ui)) {
    let button = egui::Button::new(egui::RichText::new(glyph).size(theme::size::ICON))
        .frame_when_inactive(false)
        .min_size(egui::vec2(theme::size::CONTROL, theme::size::CONTROL))
        .corner_radius(egui::CornerRadius::same(theme::size::RADIUS));
    let (r, _) = egui::containers::menu::MenuButton::from_button(button).config(menu_config()).ui(ui, body);
    r.on_hover_text(tooltip);
}

/// The guide's own window (detached): its title, by which the platform finds it to move the page in.
const WINDOW_TITLE: &str = "PsConnector Guide";

fn window_id() -> egui::ViewportId {
    egui::ViewportId::from_hash_of("guide_window")
}

/// The guide's own window as the player left it (`[x, y, width, height]` in points), or a first size.
fn window_builder() -> egui::ViewportBuilder {
    let min = MIN_PAGE + 2.0 * f32::from(theme::size::PANEL_PAD);
    let b = egui::ViewportBuilder::default().with_title(WINDOW_TITLE).with_min_inner_size([min, 360.0]);
    match crate::guide::window_rect() {
        Some([x, y, w, h]) => b.with_position([x, y]).with_inner_size([w.max(min), h.max(360.0)]),
        None => b.with_inner_size([WIDTH + 40.0, 820.0]),
    }
}

/// The guide panel's state, shared with the guide's own window (an egui viewport drawn in a callback of its
/// own, on the main thread like the main window).
pub(crate) type SharedPanel = Arc<Mutex<GuidePanel>>;

impl Viewer {
    /// Before the panels: a page asked for opens the guide on its Guide tab (not in full screen, unless the
    /// guide has its own window).
    pub(crate) fn guide_reveal(&mut self, fullscreen: bool) {
        let mut p = self.guide.lock().unwrap();
        let mut g = self.shared.guide.lock().unwrap();
        let Some(open) = g.open.as_mut().filter(|o| o.reveal) else { return };
        open.reveal = false;
        if !fullscreen || p.detached {
            self.guide_open = true;
            p.tab = Tab::Guide;
        }
    }

    /// Whether the guide is in its own window.
    pub(crate) fn guide_detached(&self) -> bool {
        self.guide.lock().unwrap().detached
    }

    /// After the side panels: the page is made (once), moved back from the guide's own window when that
    /// closes, and follows the Guide tab's area in the main window, or hides; what the page reported is
    /// taken in. While an egui popup is open the page hides, as the popup would be drawn under it.
    pub(crate) fn guide_follow(&mut self, ctx: &egui::Context, frame: &eframe::Frame, fullscreen: bool) {
        let mut p = self.guide.lock().unwrap();
        let p = &mut *p;
        let mut g = self.shared.guide.lock().unwrap();
        if self.guide_open && !p.tried_view && g.has_view {
            p.tried_view = true;
            p.view = GuideView::new(frame, p.events.0.clone());
            g.has_view = p.view.is_some();
        }
        let in_window = self.guide_open && p.detached;
        let rect = if self.guide_open && !p.detached && !fullscreen && !egui::Popup::is_any_open(ctx) {
            p.page_rect.take()
        } else {
            None
        };
        if !p.detached {
            p.page_rect = None;
        }
        let Some(view) = &mut p.view else { return };
        // the guide's window closes: the page comes back first (a window's children go with it on Windows)
        if p.view_in_window && !in_window {
            view.show(false);
            if view.move_to_window_of(frame) {
                p.view_in_window = false;
            }
        }
        if in_window && !p.view_in_window {
            // not moved into the guide's window yet: hidden in the main one meanwhile
            view.show(false);
        }
        if !in_window {
            match rect {
                Some(r) => {
                    view.place([r.min.x, r.min.y, r.width(), r.height()]);
                    view.show(true);
                }
                None => view.show(false),
            }
        }
        let mut any = false;
        while let Ok(event) = p.events.1.try_recv() {
            any = true;
            match event {
                Event::Started(url) => g.page = Some((url, String::new())),
                Event::Loaded(url) => {
                    view.loaded(&url);
                    let title = g.page.as_ref().filter(|(u, _)| *u == url).map(|(_, t)| t.clone()).unwrap_or_default();
                    g.page_loaded(&url, &title);
                }
                Event::Title(title) => g.page_title(&title),
                Event::Scroll(url, f) => g.page_scroll(&url, f),
                Event::Open(url) => {
                    if let Some(url) = web_address(&url) {
                        view.load(url, 0.0);
                    }
                }
            }
        }
        if any && in_window {
            ctx.request_repaint_of(window_id());
        }
    }

    /// A click on the video: the keyboard goes back to the game (the page in the main window gives it up;
    /// the guide's own window loses it by the click itself).
    pub(crate) fn guide_release_keyboard(&self) {
        let p = self.guide.lock().unwrap();
        if let Some(view) = &p.view
            && !p.view_in_window
        {
            view.release_keyboard();
        }
    }

    /// The guide in its own window, while it is detached.
    pub(crate) fn guide_window(&mut self, ctx: &egui::Context) {
        let panel = self.guide.clone();
        let shared = self.shared.clone();
        let builder = {
            let mut p = panel.lock().unwrap();
            p.window_builder.get_or_insert_with(window_builder).clone()
        };
        ctx.show_viewport_deferred(window_id(), builder, move |ui, _| {
            let mut p = panel.lock().unwrap();
            let mut g = shared.guide.lock().unwrap();
            guide_window_ui(ui, &mut p, &mut g);
        });
    }

    pub(crate) fn guide_panel(&mut self, ui: &mut egui::Ui) {
        let panel = self.guide.clone();
        let mut p = panel.lock().unwrap();
        let p = &mut *p;
        let shared = self.shared.clone();
        let mut g = shared.guide.lock().unwrap();
        let window = ui.ctx().content_rect().width();
        let room = ui.available_width() - MIN_VIDEO;
        let min = MIN_PAGE + 2.0 * f32::from(theme::size::PANEL_PAD);
        let share = if p.expanded { EXPANDED_SHARE } else { MAX_SHARE };
        let wanted = if p.expanded { window * EXPANDED_SHARE } else { p.width };
        let width = panel_width(wanted, min, window * share, room);
        let (mut expanded, mut detach) = (p.expanded, false);
        let (closed, rect) = theme::left_panel_fixed(
            ui,
            "guide",
            width,
            "Guide",
            |ui| {
                if theme::toggle_button(ui, "↗", "Detach", false)
                    .on_hover_text("Move the guide into a window of its own, e.g. on another screen")
                    .clicked()
                {
                    detach = true;
                }
                let tip = if expanded { "Back to the width you set" } else { "Widen the guide; the video shrinks" };
                if theme::toggle_button(ui, "↔", "Expand", expanded).on_hover_text(tip).clicked() {
                    expanded = !expanded;
                }
            },
            |ui| guide_body(ui, p, &mut g),
        );
        p.expanded = expanded;
        if detach {
            p.detached = true;
            p.page_rect = None;
            ui.ctx().request_repaint();
        }
        if closed {
            self.guide_open = false;
        }
        // the edge between the panel and the video: drag to set the width (not while expanded)
        if !p.expanded {
            let edge = egui::Rect::from_x_y_ranges(rect.max.x - 6.0..=rect.max.x, rect.y_range());
            let r = ui.interact(edge, ui.scope_id().with("guide_edge"), egui::Sense::drag());
            if r.hovered() || r.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                let t = theme::tokens(ui);
                ui.painter().vline(rect.max.x - 1.0, rect.y_range(), egui::Stroke::new(2.0, t.accent));
            }
            if r.dragged()
                && let Some(x) = r.interact_pointer_pos().map(|p| p.x)
            {
                p.width = panel_width(x - rect.min.x, min, window * MAX_SHARE, room);
            }
            if r.drag_stopped() {
                crate::guide::set_panel_width(p.width);
            }
        }
    }
}

/// How long the guide's window must stay put before its place is written to the settings.
const WINDOW_SETTLE: Duration = Duration::from_secs(1);

/// The guide's own window: a header with Attach, the panel's body, and the page placed in this window.
fn guide_window_ui(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    let ctx = ui.ctx().clone();
    let attach = |p: &mut GuidePanel| {
        p.detached = false;
        p.page_rect = None;
        // the next window opens where this one was left (read from the settings again)
        p.window_builder = None;
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    };
    if ctx.input(|i| i.viewport().close_requested()) {
        // closing the window puts the guide back beside the video
        ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        attach(p);
    }
    let t = theme::tokens(ui);
    let pad = theme::size::PANEL_PAD;
    let frame = egui::Frame::new().fill(t.surface).inner_margin(egui::Margin::same(pad));
    frame.show(ui, |ui| {
        ui.set_min_size(ui.available_size());
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Guide").strong().size(theme::size::TITLE));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::toggle_button(ui, "↙", "Attach", false)
                    .on_hover_text("Put the guide back beside the video")
                    .clicked()
                {
                    attach(p);
                }
            });
        });
        ui.add_space(8.0);
        guide_body(ui, p, g);
    });
    if !p.detached {
        return;
    }
    // the page: moved into this window once it is open, then placed over the Guide tab's area
    let popup = egui::Popup::is_any_open(&ctx);
    let rect = p.page_rect.take();
    if let Some(view) = &mut p.view {
        if !p.view_in_window {
            if view.move_to_window_named(WINDOW_TITLE) {
                p.view_in_window = true;
            } else {
                // the window is made after this frame: look again
                ctx.request_repaint();
            }
        }
        if p.view_in_window {
            match rect.filter(|_| !popup) {
                Some(r) => {
                    view.place([r.min.x, r.min.y, r.width(), r.height()]);
                    view.show(true);
                }
                None => view.show(false),
            }
        }
    }
    // remember where the window is, once it has stayed put a moment
    let seen = ctx.input(|i| {
        let v = i.viewport();
        v.outer_rect.zip(v.inner_rect).map(|(o, r)| [o.min.x, o.min.y, r.width(), r.height()])
    });
    if let Some(rect) = seen
        && crate::guide::window_rect() != Some(rect)
    {
        match p.window_seen {
            Some((r, at)) if r == rect && at.elapsed() >= WINDOW_SETTLE => {
                crate::guide::set_window_rect(rect);
                p.window_seen = None;
            }
            Some((r, _)) if r == rect => ctx.request_repaint_after(WINDOW_SETTLE),
            _ => {
                p.window_seen = Some((rect, Instant::now()));
                ctx.request_repaint_after(WINDOW_SETTLE);
            }
        }
    }
}

/// The panel's body, in the main window or the guide's own: the game, the tabs and the tab's area.
fn guide_body(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    // ---- the game: asked for up front while there is none
    if g.context.game.is_none() || p.choosing {
        game_chooser(ui, p, g);
        ui.add_space(8.0);
    } else {
        game_line(ui, p, g);
        ui.add_space(4.0);
    }

    // ---- tabs
    let notes = if g.unread { "Notes ●" } else { "Notes" };
    theme::segmented(ui, &mut p.tab, &[(Tab::Guide, "Guide"), (Tab::Notes, notes)]);
    if p.tab == Tab::Notes {
        g.unread = false;
    }
    ui.add_space(6.0);

    // a page asked for opens once the view is there (made by the main window), or in the browser
    if (p.view.is_some() || !g.has_view)
        && let Some(open) = g.open.take()
    {
        match &mut p.view {
            Some(view) => {
                view.load(&open.url, open.scroll);
                p.home = false;
            }
            None => {
                if let Err(e) = crate::platform::desktop::open_url(&open.url) {
                    p.error = Some(format!("cannot open the browser: {e}"));
                }
            }
        }
    }

    // ---- the tab's area
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, egui::Sense::hover());
    let mut inner =
        ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
    let mut open_link = None;
    match p.tab {
        Tab::Guide => guide_tab(&mut inner, area, p, g, &mut open_link),
        Tab::Notes => {
            notes_tab(&mut inner, p, g, &mut open_link);
            if let Some(e) = &p.error {
                inner.label(theme::caption(&inner, e));
            }
        }
    }
    if let Some((url, scroll)) = open_link {
        match g.open_url(&url, scroll) {
            Ok(()) => p.error = None,
            Err(e) => p.error = Some(e),
        }
        p.tab = Tab::Guide;
        ui.ctx().request_repaint();
    }
}

/// The game chooser: an AI's suggestion as a question, the recent games as large one-click buttons, and a
/// typed name behind "Other game…".
fn game_chooser(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    if g.context.game.is_none()
        && let Some(sug) = g.suggestion.clone()
    {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Playing {}?", sug.value)).size(15.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::ghost(ui, true, "No").clicked() {
                    g.dismiss_suggestion();
                }
                if theme::primary(ui, true, "Yes").clicked() {
                    g.use_suggestion();
                    p.choosing = false;
                }
            });
        });
        ui.add_space(8.0);
    }
    ui.horizontal(|ui| {
        theme::section_label(ui, "Which game?");
        if p.choosing && g.context.game.is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::ghost(ui, true, "Cancel").clicked() {
                    p.choosing = false;
                    p.other_game = false;
                }
            });
        }
    });
    let now = now_secs();
    let recent: Vec<(String, u64)> =
        g.profiles.recent().into_iter().take(RECENT_GAMES).map(|p| (p.name.clone(), p.last_played())).collect();
    let mut picked = None;
    for (name, last) in &recent {
        let current = g.context.game_name() == Some(name.as_str());
        let when = if *last > 0 { ago(now.saturating_sub(*last)) } else { String::new() };
        let b = egui::Button::new(egui::RichText::new(name).size(15.0))
            .right_text(theme::caption(ui, when))
            .selected(current)
            .min_size(egui::vec2(ui.available_width(), 40.0))
            .corner_radius(egui::CornerRadius::same(theme::size::RADIUS));
        if ui.add(b).clicked() {
            picked = Some(name.clone());
        }
    }
    if recent.is_empty() || p.other_game {
        ui.horizontal(|ui| {
            let r = ui.add(
                theme::field(&mut p.new_game, theme::size::CONTROL)
                    .hint_text("Game name")
                    .desired_width(ui.available_width() - 60.0),
            );
            if std::mem::take(&mut p.focus_game) {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let name = p.new_game.trim().to_string();
            if (theme::primary(ui, !name.is_empty(), "Set").clicked() || enter) && !name.is_empty() {
                picked = Some(name);
            }
        });
    } else if theme::ghost(ui, true, "Other game…").clicked() {
        p.other_game = true;
        p.focus_game = true;
    }
    if let Some(name) = picked {
        g.set_game(&name, Source::Player, 1.0);
        p.new_game.clear();
        p.choosing = false;
        p.other_game = false;
    }
}

/// The chosen game: its name, the place as a chip when it is known, and a ⋯ menu for the rare actions.
fn game_line(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    let Some(game) = g.context.game_name().map(str::to_string) else { return };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(&game).size(16.0).strong());
        if let Some(place) = g.context.place.clone() {
            let t = theme::tokens(ui);
            let chip = egui::Button::new(egui::RichText::new(&place.value).size(theme::size::CAPTION).color(t.text))
                .fill(t.hover)
                .stroke(egui::Stroke::NONE)
                .corner_radius(egui::CornerRadius::same(10))
                .min_size(egui::vec2(0.0, 22.0));
            let (r, _) = egui::containers::menu::MenuButton::from_button(chip)
                .config(menu_config())
                .ui(ui, |ui| place_editor(ui, p, g));
            r.on_hover_text(format!("Seen {}", ago(place.age().as_secs())));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icon_menu(ui, icon::MORE, "More", |ui| {
                ui.set_min_width(220.0);
                if ui.button("Change game").clicked() {
                    p.choosing = true;
                    ui.close();
                }
                ui.menu_button("Set the place", |ui| place_editor(ui, p, g));
                ui.menu_button("Another name for this game", |ui| {
                    ui.set_min_width(240.0);
                    let r = ui.add(
                        theme::field(&mut p.other_name, theme::size::CONTROL)
                            .hint_text("e.g. its name in another language")
                            .desired_width(f32::INFINITY),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let name = p.other_name.trim().to_string();
                    if (theme::primary(ui, !name.is_empty(), "Add").clicked() || enter) && !name.is_empty() {
                        match g.add_other_name(&name) {
                            Ok(()) => p.other_name.clear(),
                            Err(e) => p.error = Some(e),
                        }
                        ui.close();
                    }
                });
                ui.separator();
                ui.menu_button("Forget this game", |ui| {
                    ui.set_min_width(240.0);
                    ui.label(format!("Forget {game}?"));
                    ui.label(theme::caption(ui, "Its pages, bookmarks, notes and play time leave this computer."));
                    if theme::destructive(ui, true, "Forget").clicked() {
                        g.forget_game();
                        ui.close();
                    }
                });
            });
        });
    });
}

/// Sets the place by hand, or says it is not known any more.
fn place_editor(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    ui.set_min_width(240.0);
    let r = ui.add(
        theme::field(&mut p.place, theme::size::CONTROL)
            .hint_text("Where you are in the game")
            .desired_width(f32::INFINITY),
    );
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let place = p.place.trim().to_string();
    ui.horizontal(|ui| {
        if (theme::primary(ui, !place.is_empty(), "Set").clicked() || enter) && !place.is_empty() {
            g.set_place(&place, Source::Player, 1.0);
            p.place.clear();
            ui.close();
        }
        if g.context.place.is_some() && theme::ghost(ui, true, "Not known").clicked() {
            g.clear_place();
            ui.close();
        }
    });
}

/// The Guide tab: history, the one input, the star and the bookmarks list, then the page or the start page.
fn guide_tab(ui: &mut egui::Ui, area: egui::Rect, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let page = g.page.as_ref().map(|(u, _)| u.clone());
    let start = p.view.is_none() || p.home || page.is_none();
    let kept =
        page.as_ref().is_some_and(|u| g.profile().is_some_and(|pr| pr.bookmarks.items.iter().any(|b| b.url == *u)));
    let mut submit = None;
    let mut input_focused = false;
    ui.horizontal(|ui| {
        let tools = theme::size::CONTROL + ui.spacing().item_spacing.x;
        if let Some(view) = &mut p.view {
            if theme::icon_button(ui, "←", "Back").clicked() {
                if !(p.home && page.is_some()) {
                    view.navigate(Nav::Back);
                }
                p.home = false;
            }
            if theme::icon_button(ui, "→", "Forward").clicked() {
                view.navigate(Nav::Forward);
                p.home = false;
            }
            if theme::icon_button(ui, icon::RELOAD, "Reload").clicked() && !start {
                view.navigate(Nav::Reload);
            }
            if theme::icon_toggle(ui, icon::HOME, "Start page", start).clicked() {
                if start && page.is_some() {
                    p.home = false;
                } else {
                    p.home = true;
                    p.focus_input = true;
                    p.input.clear();
                    p.input_for = None;
                }
            }
        }
        let right = if p.view.is_some() { 2.0 * tools } else { 0.0 };
        // like a browser: the site only, the whole address (selected) once it takes the keyboard
        let focused = p.input_id.is_some_and(|id| ui.memory(|m| m.has_focus(id)));
        if let Some(id) = p.input_id.filter(|_| focused && std::mem::take(&mut p.select_input)) {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            let all = egui::text::CCursorRange::two(
                egui::text::CCursor::new(0),
                egui::text::CCursor::new(p.input.chars().count()),
            );
            state.cursor.set_char_range(Some(all));
            state.store(ui.ctx(), id);
        }
        let mut shown_site = site(&p.input).to_string();
        let text = if focused { &mut p.input } else { &mut shown_site };
        let r = ui.add(
            theme::field(text, theme::size::CONTROL)
                .id_salt("guide_input")
                .hint_text(format!("{}  Search or enter address", icon::SEARCH))
                .desired_width(ui.available_width() - right),
        );
        if !focused && r.changed() {
            // typed in the same frame it took the keyboard
            p.input = shown_site;
        }
        p.input_id = Some(r.id);
        if std::mem::take(&mut p.focus_input) {
            r.request_focus();
        }
        if r.gained_focus() && !p.input.is_empty() {
            p.select_input = true;
            ui.ctx().request_repaint();
        }
        input_focused = r.has_focus();
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            submit = Some(p.input.trim().to_string());
        }
        if p.view.is_some() {
            let can = !start && g.context.game.is_some();
            let tip = match (g.context.game.is_some(), kept) {
                (false, _) => "Choose the game to keep pages for it",
                (true, true) => "Remove from this game's bookmarks",
                (true, false) => "Keep this page in this game's bookmarks",
            };
            let r = ui.add_enabled_ui(can, |ui| theme::icon_toggle(ui, if kept { "★" } else { "☆" }, tip, kept)).inner;
            if r.clicked() {
                let done = match (&page, kept) {
                    (Some(url), true) => g.edit_bookmarks(|b| b.remove(url)).map(|_| ()),
                    _ => g.bookmark_add("", "").map(|_| ()),
                };
                if let Err(e) = done {
                    p.error = Some(e);
                }
            }
            let shown = p.show_bookmarks && !start;
            let r = ui.add_enabled_ui(!start, |ui| theme::icon_toggle(ui, icon::LIST, "This game's bookmarks", shown));
            if r.inner.clicked() {
                p.show_bookmarks = !p.show_bookmarks;
            }
        }
    });
    // the input shows the page's address while it is not being typed in
    if !input_focused {
        let shown = if start { None } else { page.clone() };
        if shown != p.input_for {
            p.input = shown.clone().unwrap_or_default();
            p.input_for = shown;
        }
    }
    if let Some(text) = submit.filter(|t| !t.is_empty()) {
        let done = match typed(&text) {
            Ok(Typed::Address(url)) => g.open_url(&url, 0.0),
            Ok(Typed::Words(words)) => g.search(&words).map(|_| ()),
            Err(e) => Err(e),
        };
        match done {
            Ok(()) => {
                p.error = None;
                ui.ctx().request_repaint();
            }
            Err(e) => p.error = Some(e),
        }
    }
    if let Some(e) = &p.error {
        ui.label(theme::caption(ui, e));
    }
    ui.add_space(4.0);

    if start {
        if p.view.is_none() {
            ui.label(theme::caption(ui, "Pages open in your browser: this computer has no web view for the panel."));
            ui.add_space(4.0);
        }
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| start_page(ui, p, g, open));
        return;
    }
    if p.show_bookmarks && g.profile().is_some() {
        egui::ScrollArea::vertical().max_height(area.height() * 0.4).auto_shrink([false, true]).show(ui, |ui| {
            bookmarks_list(ui, g, &mut p.edit_bookmarks, &mut p.rename, open);
        });
        ui.add_space(4.0);
    }
    let top = ui.cursor().min.y;
    p.page_rect = Some(egui::Rect::from_min_max(egui::pos2(area.min.x, top), area.max));
}

/// The start page: this game's bookmarks and the pages read recently.
fn start_page(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    if g.profile().is_none() {
        ui.label(theme::caption(ui, "Choose the game above: its bookmarks and the pages you read show here."));
        return;
    }
    bookmarks_list(ui, g, &mut p.edit_bookmarks, &mut p.rename, open);
    ui.add_space(12.0);
    theme::section_label(ui, "Recently read");
    let Some(profile) = g.profile() else { return };
    if profile.memory.pages.is_empty() {
        ui.label(theme::caption(ui, "Pages you read for this game show here."));
        return;
    }
    let now = now_secs();
    let mut forget = None;
    for page in &profile.memory.pages {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - theme::size::CONTROL - 4.0);
                let title = if page.title.is_empty() { &page.url } else { &page.title };
                if ui.link(title).on_hover_text(&page.url).clicked() {
                    *open = Some((page.url.clone(), page.scroll));
                }
                ui.label(theme::caption(
                    ui,
                    format!("{}% read · {}", (page.scroll * 100.0).round(), ago(now.saturating_sub(page.when))),
                ));
            });
            if theme::icon_button(ui, icon::CLOSE, "Forget this page").clicked() {
                forget = Some(page.url.clone());
            }
        });
        ui.add_space(4.0);
    }
    if let Some(url) = forget {
        g.forget_page(&url);
    }
}

/// The current game's bookmarks: open one with a click, and in edit mode rename, move, remove or sort them.
fn bookmarks_list(
    ui: &mut egui::Ui,
    g: &mut Guide,
    editing: &mut bool,
    rename: &mut Option<(usize, String)>,
    open: &mut Option<(String, f32)>,
) {
    let Some(items) = g.profile().map(|p| p.bookmarks.items.clone()) else { return };
    ui.horizontal(|ui| {
        theme::section_label(ui, "Bookmarks");
        if items.is_empty() {
            return;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if theme::ghost(ui, true, if *editing { "Done" } else { "Edit" }).clicked() {
                *editing = !*editing;
                *rename = None;
            }
            if *editing && theme::ghost(ui, items.len() > 1, "Sort by name").clicked() {
                let _ = g.edit_bookmarks(|b| b.sort_by_name());
            }
        });
    });
    if items.is_empty() {
        ui.label(theme::caption(ui, "☆ beside the address keeps the page shown here."));
        return;
    }
    for (i, b) in items.iter().enumerate() {
        ui.horizontal(|ui| {
            if !*editing {
                if ui.link(&b.title).on_hover_text(&b.url).clicked() {
                    *open = Some((b.url.clone(), 0.0));
                }
                return;
            }
            match rename {
                Some((at, name)) if *at == i => {
                    let r = ui.add(theme::field(name, theme::size::CONTROL).desired_width(ui.available_width() - 40.0));
                    if r.lost_focus() || theme::icon_button(ui, "✓", "Rename").clicked() {
                        let name = name.clone();
                        let _ = g.edit_bookmarks(|bm| bm.rename(i, &name));
                        *rename = None;
                    }
                }
                _ => {
                    if ui.link(&b.title).on_hover_text("Rename").clicked() {
                        *rename = Some((i, b.title.clone()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::icon_button(ui, icon::TRASH, "Remove").clicked() {
                            let _ = g.edit_bookmarks(|bm| bm.remove(&b.url));
                        }
                        if theme::icon_button(ui, "↓", "Move down").clicked() {
                            let _ = g.edit_bookmarks(|bm| bm.shift(i, 1));
                        }
                        if theme::icon_button(ui, "↑", "Move up").clicked() {
                            let _ = g.edit_bookmarks(|bm| bm.shift(i, -1));
                        }
                    });
                }
            }
        });
    }
}

/// How often the Notes tab looks at the folder, to see files added or changed outside.
const DOCS_POLL: Duration = Duration::from_secs(1);

/// A change to a document's checklist, made in place.
enum ItemChange {
    Tick(usize),
    Edit(usize, String),
    Remove(usize),
    /// Words added after an item, or at the end of a document with no checklist
    Add(Option<usize>, String),
}

/// The game's Markdown documents: pick one, read it rendered with its checklists edited in place, or (in
/// the ⋯ menu) edit it as Markdown, rename it, delete it or open the folder.
fn notes_tab(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Ok(docs) = g.docs() else {
        ui.label(theme::caption(ui, "Choose the game first: each game keeps its own notes."));
        return;
    };
    // a document an AI just wrote is the one shown
    if let Some(name) = g.unread_doc.take() {
        p.doc = Some(name);
        p.editing = None;
        p.item_edit = None;
        p.doc_polled = None;
    }
    if p.doc_polled.is_none_or(|t| t.elapsed() >= DOCS_POLL) {
        p.doc_polled = Some(Instant::now());
        p.doc_names = docs.list();
        if !p.doc.as_ref().is_some_and(|d| p.doc_names.contains(d)) {
            p.doc = p.doc_names.first().cloned();
            p.editing = None;
            p.item_edit = None;
        }
        // read again when it changed (outside too), unless it is being edited here
        if let Some(name) = &p.doc
            && p.editing.is_none()
        {
            let seen = (name.clone(), docs.modified(name));
            if p.doc_seen.as_ref() != Some(&seen) {
                p.doc_text = docs.read(name).unwrap_or_default();
                p.doc_seen = Some(seen);
            }
        }
    }
    let mut changed = false;

    // ---- the documents: pick, new, and the ⋯ menu
    ui.horizontal(|ui| {
        let tools = 2.0 * (theme::size::CONTROL + ui.spacing().item_spacing.x);
        let shown = p.doc.clone().unwrap_or_else(|| "No notes yet".into());
        egui::ComboBox::from_id_salt("guide_docs")
            .selected_text(&shown)
            .width((ui.available_width() - tools).max(80.0))
            .show_ui(ui, |ui| {
                for name in &p.doc_names {
                    if ui.selectable_label(p.doc.as_ref() == Some(name), name).clicked() && p.doc.as_ref() != Some(name)
                    {
                        p.doc = Some(name.clone());
                        p.editing = None;
                        p.item_edit = None;
                        changed = true;
                    }
                }
            });
        icon_menu(ui, icon::PLUS, "New note", |ui| {
            ui.set_min_width(220.0);
            let r = ui
                .add(theme::field(&mut p.new_doc, theme::size::CONTROL).hint_text("Name").desired_width(f32::INFINITY));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ready = !p.new_doc.trim().is_empty();
            if (theme::primary(ui, ready, "Create").clicked() || enter) && ready {
                match doc_name(&p.new_doc) {
                    Ok(name) if p.doc_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) => {
                        p.error = Some(format!("there is a note called {name} already"));
                    }
                    Ok(name) => match docs.write(&name, &format!("# {name}\n\n")) {
                        Ok(()) => {
                            p.doc = Some(name);
                            p.editing = None;
                            p.item_edit = None;
                            p.new_doc.clear();
                            changed = true;
                            ui.close();
                        }
                        Err(e) => p.error = Some(e),
                    },
                    Err(e) => p.error = Some(e),
                }
            }
        });
        icon_menu(ui, icon::MORE, "More", |ui| {
            ui.set_min_width(220.0);
            let name = p.doc.clone();
            if ui.add_enabled(name.is_some() && p.editing.is_none(), egui::Button::new("Edit as Markdown")).clicked()
                && let Some(name) = &name
            {
                p.editing = Some(docs.read(name).unwrap_or_else(|_| p.doc_text.clone()));
                p.item_edit = None;
                ui.close();
            }
            ui.add_enabled_ui(name.is_some(), |ui| {
                ui.menu_button("Rename", |ui| {
                    let Some(name) = &name else { return };
                    ui.set_min_width(220.0);
                    if p.rename_doc.is_empty() {
                        p.rename_doc = name.clone();
                    }
                    let r = ui.add(theme::field(&mut p.rename_doc, theme::size::CONTROL).desired_width(f32::INFINITY));
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if theme::primary(ui, true, "Rename").clicked() || enter {
                        match docs.rename(name, &p.rename_doc) {
                            Ok(to) => {
                                p.doc = Some(to);
                                changed = true;
                            }
                            Err(e) => p.error = Some(e),
                        }
                        p.rename_doc.clear();
                        ui.close();
                    }
                });
            });
            if ui.button("Open folder").on_hover_text("Add or edit this game's notes with any editor").clicked() {
                let _ = std::fs::create_dir_all(docs.dir());
                if let Err(e) = crate::platform::desktop::open_url(&docs.dir().to_string_lossy()) {
                    p.error = Some(format!("cannot open the folder: {e}"));
                }
                ui.close();
            }
            ui.separator();
            ui.add_enabled_ui(name.is_some(), |ui| {
                ui.menu_button("Delete", |ui| {
                    let Some(name) = &name else { return };
                    ui.label(format!("Delete \"{name}\"?"));
                    ui.label(theme::caption(ui, "It goes to the system's trash where there is one."));
                    if theme::destructive(ui, true, "Delete").clicked() {
                        let trash = std::env::home_dir().and_then(|h| crate::platform::files::trash_dir(&h));
                        match docs.delete(name, trash.as_deref()) {
                            Ok(()) => {
                                p.doc = None;
                                p.editing = None;
                                p.item_edit = None;
                                changed = true;
                            }
                            Err(e) => p.error = Some(e),
                        }
                        ui.close();
                    }
                });
            });
        });
    });
    let Some(name) = p.doc.clone() else {
        ui.label(theme::caption(
            ui,
            "Make a note with +, drop .md files into the game's folder, or let an AI write one.",
        ));
        return;
    };

    // ---- the Markdown editor (the advanced mode)
    if p.editing.is_some() {
        ui.horizontal(|ui| {
            ui.label(theme::caption(ui, "Editing as Markdown"));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::primary(ui, true, "Save").clicked() {
                    match docs.write(&name, p.editing.as_deref().unwrap_or_default()) {
                        Ok(()) => {
                            p.editing = None;
                            changed = true;
                        }
                        Err(e) => p.error = Some(e),
                    }
                }
                if theme::ghost(ui, true, "Cancel").clicked() {
                    p.editing = None;
                }
            });
        });
    }
    ui.add_space(4.0);

    // ---- the note
    let mut change = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match &mut p.editing {
        Some(text) => {
            ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(24));
        }
        None => draw_doc(ui, &p.doc_text, open, &mut p.item_edit, &mut p.new_item, &mut change),
    });
    if let Some(change) = change {
        let done = match change {
            ItemChange::Tick(item) => docs.tick(&name, item, None).map(|_| ()),
            ItemChange::Edit(item, words) if words.trim().is_empty() => docs.change(&name, |t| remove_item(t, item)),
            ItemChange::Edit(item, words) => docs.change(&name, |t| edit_item(t, item, &words)),
            ItemChange::Remove(item) => docs.change(&name, |t| remove_item(t, item)),
            ItemChange::Add(after, words) => docs.change(&name, |t| add_item(t, after, &words)),
        };
        match done {
            Ok(()) => {
                p.error = None;
                changed = true;
            }
            Err(e) => p.error = Some(e),
        }
    }
    if changed {
        p.doc_polled = None;
        p.doc_seen = None;
    }
}

/// Spans as one line of plain text, when they have no links.
fn plain(spans: &[Span]) -> Option<String> {
    spans
        .iter()
        .map(|s| match s {
            Span::Text(t) => Some(t.as_str()),
            Span::Link { .. } => None,
        })
        .collect()
}

/// A document as headings, list items, checklist items and lines; a link opens in the Guide tab. A
/// checklist item ticks with its box, is edited with a click on its words (or the pencil, when it has
/// links) and removed with ×; "+ Add item" under each checklist adds one. The change is put in `change`.
fn draw_doc(
    ui: &mut egui::Ui,
    text: &str,
    open: &mut Option<(String, f32)>,
    item_edit: &mut Option<(usize, String)>,
    new_item: &mut (usize, String),
    change: &mut Option<ItemChange>,
) {
    let spans = |ui: &mut egui::Ui, spans: &[Span], size: Option<f32>, open: &mut Option<(String, f32)>| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            for s in spans {
                match s {
                    Span::Text(t) => {
                        let mut r = egui::RichText::new(t);
                        if let Some(size) = size {
                            r = r.size(size).strong();
                        }
                        ui.label(r);
                    }
                    Span::Link { text, url } => {
                        if ui.link(text).on_hover_text(url).clicked() {
                            *open = Some((url.clone(), 0.0));
                        }
                    }
                }
            }
        });
    };
    // "+ Add item" for checklist `list` (its number in the document), after item `after`
    let mut add_field = |ui: &mut egui::Ui, list: usize, after: Option<usize>, change: &mut Option<ItemChange>| {
        let mut words = if new_item.0 == list { std::mem::take(&mut new_item.1) } else { String::new() };
        let r = ui.add(
            theme::field(&mut words, theme::size::CONTROL)
                .id_salt(("guide_add_item", list))
                .hint_text("+ Add item")
                .desired_width(ui.available_width()),
        );
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !words.trim().is_empty() {
            *change = Some(ItemChange::Add(after, std::mem::take(&mut words)));
            r.request_focus();
        }
        if r.has_focus() || !words.is_empty() {
            *new_item = (list, words);
        }
    };
    let all = blocks(text);
    let mut lists = 0;
    for (i, block) in all.iter().enumerate() {
        match block {
            Block::Heading(level, s) => {
                spans(ui, s, Some(if *level == 1 { theme::size::TITLE } else { 15.0 }), open);
            }
            Block::Item(s) => {
                ui.horizontal_top(|ui| {
                    ui.label("•");
                    spans(ui, s, None, open);
                });
            }
            Block::Check { ticked, item, spans: s } => {
                let item = *item;
                ui.horizontal_top(|ui| {
                    let mut on = *ticked;
                    if ui.checkbox(&mut on, "").changed() {
                        *change = Some(ItemChange::Tick(item));
                    }
                    match item_edit {
                        Some((at, words)) if *at == item => {
                            let r = ui.add(
                                theme::field(words, theme::size::CONTROL)
                                    .id_salt(("guide_edit_item", item))
                                    .desired_width(ui.available_width()),
                            );
                            if !r.has_focus() && !r.lost_focus() {
                                r.request_focus();
                            }
                            if r.lost_focus() {
                                if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                    *change = Some(ItemChange::Edit(item, std::mem::take(words)));
                                }
                                *item_edit = None;
                            }
                        }
                        _ => {
                            let w = (ui.available_width() - 2.0 * (theme::size::CONTROL + 2.0)).max(40.0);
                            let words = plain(s);
                            ui.allocate_ui_with_layout(
                                egui::vec2(w, 0.0),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_width(w);
                                    match &words {
                                        Some(words) => {
                                            let mut t = egui::RichText::new(words);
                                            if *ticked {
                                                t = t.strikethrough().color(theme::tokens(ui).muted);
                                            }
                                            let r = ui
                                                .add(egui::Label::new(t).sense(egui::Sense::click()).wrap())
                                                .on_hover_text("Click to edit");
                                            if r.clicked() {
                                                *item_edit = Some((item, words.clone()));
                                            }
                                        }
                                        None => spans(ui, s, None, open),
                                    }
                                },
                            );
                            if words.is_none() && theme::icon_button(ui, icon::PENCIL, "Edit").clicked() {
                                *item_edit = Some((item, item_text(text, item).unwrap_or_default()));
                            }
                            if theme::icon_button(ui, icon::CLOSE, "Remove").clicked() {
                                *change = Some(ItemChange::Remove(item));
                            }
                        }
                    }
                });
                // the end of a checklist: a field to add to it
                if !matches!(all.get(i + 1), Some(Block::Check { .. })) {
                    add_field(ui, lists, Some(item), change);
                    lists += 1;
                }
            }
            Block::Line(s) => spans(ui, s, None, open),
            Block::Blank => ui.add_space(4.0),
        }
    }
    // a note with no checklist can start one (as checklist 0, so the field keeps the keyboard after)
    if lists == 0 {
        ui.add_space(4.0);
        add_field(ui, 0, None, change);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_panel_width_keeps_pages_and_the_video() {
        // within bounds as wanted; clamped to the minimum and to half the window
        assert_eq!(panel_width(500.0, 407.0, 960.0, 1400.0), 500.0);
        assert_eq!(panel_width(300.0, 407.0, 960.0, 1400.0), 407.0);
        assert_eq!(panel_width(1200.0, 407.0, 960.0, 1400.0), 960.0);
        // the video keeps its minimum
        assert_eq!(panel_width(900.0, 407.0, 960.0, 600.0), 600.0);
        // a window too small for both: neither disappears
        let w = panel_width(500.0, 407.0, 300.0, 280.0);
        assert!((280.0..280.0 + MIN_VIDEO).contains(&w));
    }
}
