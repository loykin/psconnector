//! The guide panel on the left of the video (ADR 0004), written for a player in the middle of a game, one
//! step at a time: the game is chosen (one click on a recent one), its start page shows, a page is opened.
//! The Guide tab is a small browser: one input that opens an address or searches, a star for bookmarks and a start
//! page; its page is a system web view (`platform::guide_view`) placed over the tab's area, so drawing the
//! stream does not change. Notes are drawn here from Markdown and never run as a page.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eframe::egui;

#[cfg(feature = "ai-chat")]
mod chat;
pub(crate) mod chat_view;
mod notebook;
use crate::guide::notes::{Typed, site, typed};
use crate::guide::{Guide, Source, now_secs, web_address};
use crate::platform::guide_view::{Event, GuideView, Nav};
use crate::ui::theme::{self, TitleClick, icon};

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
    #[cfg(feature = "ai-chat")]
    Chat,
}

/// The panel's own state, kept while the panel is closed.
pub(crate) struct GuidePanel {
    #[cfg(feature = "ai-chat")]
    chat: chat::Chat,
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
    /// The bookmarks list above the page, and a bookmark being renamed
    show_bookmarks: bool,
    rename: Option<(usize, String)>,
    /// The game chooser is shown though a game is chosen; the typed name ("Other game…") is shown
    choosing: bool,
    other_game: bool,
    focus_game: bool,
    new_game: String,
    /// The game being renamed and the name typed for it; the field takes the keyboard next frame
    renaming: Option<(String, String)>,
    focus_rename: bool,
    /// The game asked about before it is deleted
    deleting: Option<String>,
    /// The player wants the settings; the viewer opens them
    pub(super) open_settings: bool,
    place: String,
    notebook: notebook::Notebook,
    compact: bool,
    error: Option<String>,
}

impl Default for GuidePanel {
    fn default() -> Self {
        Self {
            #[cfg(feature = "ai-chat")]
            chat: Default::default(),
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
            rename: None,
            choosing: false,
            other_game: false,
            focus_game: false,
            new_game: String::new(),
            renaming: None,
            focus_rename: false,
            deleting: None,
            open_settings: false,
            place: String::new(),
            notebook: Default::default(),
            compact: false,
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

/// A ⋯ menu that stays open while something in it is typed.
fn icon_menu(ui: &mut egui::Ui, glyph: &str, tooltip: &str, body: impl FnOnce(&mut egui::Ui)) {
    theme::icon_menu(ui, glyph, tooltip, egui::PopupCloseBehavior::CloseOnClickOutside, body);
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
            #[cfg(feature = "ai-chat")]
            {
                p.chat.session = Arc::downgrade(&shared);
            }
            let mut g = shared.guide.lock().unwrap();
            guide_window_ui(ui, &mut p, &mut g);
            crate::platform::text_input::follow(ui.ctx());
        });
    }

    pub(crate) fn guide_panel(&mut self, ui: &mut egui::Ui) {
        let panel = self.guide.clone();
        let mut p = panel.lock().unwrap();
        let p = &mut *p;
        let shared = self.shared.clone();
        #[cfg(feature = "ai-chat")]
        {
            p.chat.session = Arc::downgrade(&shared);
        }
        let mut g = shared.guide.lock().unwrap();
        if attached(ui, p, &mut g) {
            self.guide_open = false;
        }
    }
}

/// Draw the docked panel. Returns true when the player closes it.
fn attached(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) -> bool {
    let window = ui.ctx().content_rect().width();
    let room = ui.available_width() - MIN_VIDEO;
    let notes = p.tab == Tab::Notes;
    let min = if notes { 288.0 } else { MIN_PAGE } + 2.0 * f32::from(theme::size::PANEL_PAD);
    let share = if p.expanded { EXPANDED_SHARE } else { MAX_SHARE };
    let wanted = if p.expanded {
        window * EXPANDED_SHARE
    } else if notes && p.compact {
        min
    } else {
        p.width
    };
    let width = panel_width(wanted, min, window * share, room);
    let (mut expanded, mut detach) = (p.expanded, false);
    let mut compact = p.compact;
    // the title and the body both change the panel, one after the other
    let state = std::cell::RefCell::new((p, g));
    let (closed, rect) = theme::left_panel_fixed(
        ui,
        "guide",
        width,
        |ui| {
            let (p, g) = &mut *state.borrow_mut();
            let buttons = if notes { 4.0 } else { 3.0 };
            guide_title(ui, p, g, buttons * (theme::size::CONTROL + theme::size::GAP));
        },
        |ui| {
            ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
            if theme::icon_button(ui, icon::DETACH, "Detach")
                .on_hover_text("Move the guide into a window of its own, e.g. on another screen")
                .clicked()
            {
                detach = true;
            }
            let tip = if expanded { "Back to the width you set" } else { "Widen the guide; the video shrinks" };
            if theme::icon_toggle(ui, icon::WIDEN, tip, expanded).clicked() {
                expanded = !expanded;
            }
            if notes && theme::icon_toggle(ui, icon::COMPACT, "Compact notes", compact && !expanded).clicked() {
                compact = expanded || !compact;
                expanded = false;
            }
        },
        |ui| {
            let (p, g) = &mut *state.borrow_mut();
            guide_body(ui, p, g);
        },
    );
    let (p, _) = state.into_inner();
    p.compact = compact;
    p.expanded = expanded;
    if detach {
        p.detached = true;
        p.page_rect = None;
        ui.ctx().request_repaint();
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
            p.compact = false;
            p.width = panel_width(x - rect.min.x, min, window * MAX_SHARE, room);
        }
        if r.drag_stopped() {
            crate::guide::set_panel_width(p.width);
        }
    }
    closed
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
            guide_title(ui, p, g, 110.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::toggle_button(ui, icon::ATTACH, "Attach", false)
                    .on_hover_text("Put the guide back beside the video")
                    .clicked()
                {
                    attach(p);
                }
            });
        });
        ui.add_space(theme::size::GAP);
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

/// The panel's title: the game, with ← to all games, or "Guide" over the list of games.
fn guide_title(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, reserve: f32) {
    let Some(game) = g.context.game_name().filter(|_| !p.choosing).map(str::to_string) else {
        theme::level_title(ui, None, "Guide", false, reserve);
        return;
    };
    if p.renaming.as_ref().is_some_and(|(old, _)| *old == game) {
        let room = egui::vec2(ui.available_width() - reserve, theme::size::CONTROL);
        ui.allocate_ui(room, |ui| rename_row(ui, p, g, theme::size::CONTROL));
        return;
    }
    match theme::level_title(ui, Some("All games"), &game, true, reserve) {
        Some(TitleClick::Back) => {
            p.choosing = true;
            p.error = None;
        }
        Some(TitleClick::Rename) => p.rename_game(&game),
        None => {}
    }
}

/// The panel's body, in the main window or the guide's own: the games, or the game's tabs and the tab's area.
fn guide_body(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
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

    // ---- the game first: nothing else shows until it is chosen, except a page an AI client opened
    #[cfg(feature = "ai-chat")]
    {
        p.chat.bind(g.shelf());
        if let Some(profile) = g.profile() {
            p.chat.title.clone_from(&profile.name);
        }
    }
    let no_game = g.context.game.is_none();
    if no_game || p.choosing {
        game_chooser(ui, p, g);
        if p.choosing || p.tab != Tab::Guide || g.page.is_none() {
            return;
        }
    } else {
        game_line(ui, p, g);
    }
    if p.tab == Tab::Notes {
        g.unread = false;
    }
    ui.add_space(theme::size::GAP);

    // ---- the tab's area
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, egui::Sense::hover());
    let mut inner =
        ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
    let mut open_link = None;
    match p.tab {
        #[cfg(feature = "ai-chat")]
        Tab::Chat => {
            p.chat.show(&mut inner, &mut open_link);
            if let Some(name) = p.chat.take_open_note() {
                g.unread_doc = Some(name);
                p.tab = Tab::Notes;
                inner.ctx().request_repaint();
            }
        }
        Tab::Guide => guide_tab(&mut inner, area, p, g, &mut open_link),
        Tab::Notes => {
            p.notebook.show(&mut inner, g, &mut open_link);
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
            ui.label(egui::RichText::new(format!("Playing {}?", sug.value)).size(theme::size::TITLE).strong());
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
        ui.add_space(theme::size::GAP);
    }
    theme::section_label(ui, "Which game?");
    let now = now_secs();
    let recent: Vec<(String, u64)> =
        g.profiles.recent().into_iter().take(RECENT_GAMES).map(|p| (p.name.clone(), p.last_played())).collect();
    let mut picked = None;
    theme::list(ui, |ui| {
        for (name, last) in &recent {
            if p.renaming.as_ref().is_some_and(|(old, _)| old == name) {
                rename_row(ui, p, g, theme::size::ROW_DETAIL);
            } else {
                let current = g.context.game_name() == Some(name.as_str());
                let when = if *last > 0 { ago(now.saturating_sub(*last)) } else { String::new() };
                let row =
                    theme::Row { glyph: icon::GAMEPAD, name, detail: &when, selected: current, ..Default::default() };
                let row = theme::list_row_two(ui, row, |ui| {
                    if theme::icon_button(ui, icon::PENCIL, "Rename").clicked() {
                        p.rename_game(name);
                    }
                    if theme::icon_button(ui, icon::TRASH, "Delete").clicked() {
                        p.deleting = Some(name.clone());
                    }
                });
                if row.clicked() {
                    picked = Some(name.clone());
                }
            }
        }
        if recent.is_empty() || p.other_game {
            match name_row(ui, &mut p.new_game, &mut p.focus_game, !recent.is_empty(), theme::size::ROW) {
                Edited::Saved => picked = Some(p.new_game.trim().to_string()),
                Edited::Left => {
                    p.other_game = false;
                    p.new_game.clear();
                }
                Edited::Open => {}
            }
        } else if theme::choice_row(ui, theme::Row { glyph: icon::PLUS, name: "Other game…", ..Default::default() })
            .clicked()
        {
            p.other_game = true;
            p.focus_game = true;
        }
    });
    if recent.is_empty() {
        ui.label(theme::caption(ui, "Type the game's name. Its guide pages, bookmarks and notes are kept together."));
    }
    if let Some(e) = &p.error {
        ui.label(theme::caption(ui, e));
    }
    delete_game(ui, p, g);
    if let Some(name) = picked {
        g.set_game(&name, Source::Player, 1.0);
        p.new_game.clear();
        p.input.clear();
        p.renaming = None;
        p.error = None;
        p.choosing = false;
        p.other_game = false;
    }
}

/// What happened to a name being typed.
#[derive(PartialEq)]
enum Edited {
    Open,
    Saved,
    Left,
}

/// A name typed in place, in a row `height` tall: Enter or the check saves it, Escape or × (when it
/// can be left) leaves it as it was. Every name in the panel is edited this way.
fn name_row(ui: &mut egui::Ui, name: &mut String, focus: &mut bool, can_leave: bool, height: f32) -> Edited {
    ui.horizontal(|ui| {
        ui.set_min_height(height);
        ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
        let buttons = if can_leave { 2.0 } else { 1.0 } * (theme::size::CONTROL + theme::size::GAP_SMALL);
        let r = ui.add(
            theme::field(name, theme::size::CONTROL).hint_text("Name").desired_width(ui.available_width() - buttons),
        );
        if std::mem::take(focus) {
            r.request_focus();
        }
        let key = |k| r.lost_focus() && ui.input(|i| i.key_pressed(k));
        let (enter, escape) = (key(egui::Key::Enter), key(egui::Key::Escape));
        let ready = !name.trim().is_empty();
        let save = ui.add_enabled_ui(ready, |ui| theme::icon_button(ui, icon::CHECK, "Save the name").clicked()).inner;
        let leave = can_leave && (theme::icon_button(ui, icon::CLOSE, "Cancel").clicked() || escape);
        if leave {
            Edited::Left
        } else if ready && (save || enter) {
            Edited::Saved
        } else {
            Edited::Open
        }
    })
    .inner
}

impl GuidePanel {
    /// Turns the game's name into a field, where it is.
    fn rename_game(&mut self, game: &str) {
        self.renaming = Some((game.to_string(), game.to_string()));
        self.focus_rename = true;
        self.error = None;
    }
}

/// The game being renamed, edited in place.
fn rename_row(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, height: f32) {
    let Some((old, mut name)) = p.renaming.take() else { return };
    let done = match name_row(ui, &mut name, &mut p.focus_rename, true, height) {
        Edited::Open => {
            p.renaming = Some((old, name));
            return;
        }
        Edited::Saved => g.rename_game(&old, &name),
        Edited::Left => Ok(()),
    };
    p.error = done.err();
    if p.error.is_some() {
        p.focus_rename = true;
        p.renaming = Some((old, name));
    }
}

/// The question before a game is deleted.
fn delete_game(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    let Some(game) = p.deleting.clone() else { return };
    let about = "Its pages, bookmarks, notes and play time leave this computer.";
    let Some(yes) = theme::confirm(ui.ctx(), &format!("Delete “{game}”?"), about, "Delete") else { return };
    p.deleting = None;
    if yes {
        if g.context.game_name() == Some(game.as_str()) {
            p.notebook = Default::default();
        }
        g.forget_game(&game);
    }
}

/// Under the game's name: its Guide and Notes tabs, the place as a chip when it is known, and a ⋯ menu for
/// the rare actions.
fn game_line(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide) {
    if g.context.game.is_none() {
        return;
    }
    ui.horizontal(|ui| {
        tabs(ui, &mut p.tab, g.unread);
        if let Some(place) = g.context.place.clone() {
            let r = theme::chip_menu(ui, &place.value, |ui| place_editor(ui, p, g));
            r.on_hover_text(format!("Seen {}", ago(place.age().as_secs())));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            icon_menu(ui, icon::MORE, "More", |ui| {
                ui.set_min_width(220.0);
                #[cfg(feature = "ai-chat")]
                if p.tab == Tab::Chat {
                    p.chat.menu(ui);
                }
                if p.tab == Tab::Guide
                    && let Some(view) = p.view.as_mut().filter(|_| !p.home && g.page.is_some())
                {
                    if ui.button("Reload page").clicked() {
                        view.navigate(Nav::Reload);
                        ui.close();
                    }
                    ui.separator();
                }
                if ui.button("Settings…").clicked() {
                    p.open_settings = true;
                    ui.ctx().request_repaint_of(egui::ViewportId::ROOT);
                    ui.close();
                }
            });
        });
    });
}

/// Corrects the place an AI reported, or says it is not known any more.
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

/// The Guide tab: the start page under the one input, or a page under the browser's buttons and the input.
fn guide_tab(ui: &mut egui::Ui, area: egui::Rect, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let page = g.page.as_ref().map(|(u, _)| u.clone());
    let start = p.view.is_none() || p.home || page.is_none();
    let kept =
        page.as_ref().is_some_and(|u| g.profile().is_some_and(|pr| pr.bookmarks.items.iter().any(|b| b.url == *u)));
    let mut submit = None;
    let mut input_focused = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::size::GAP_SMALL;
        let tools = theme::size::CONTROL + ui.spacing().item_spacing.x;
        if start {
            if p.view.is_some()
                && page.is_some()
                && theme::icon_button(ui, icon::ARROW_RIGHT, "The page you were reading").clicked()
            {
                p.home = false;
            }
        } else if let Some(view) = &mut p.view {
            if theme::icon_button(ui, icon::ARROW_LEFT, "Back").clicked() {
                view.navigate(Nav::Back);
            }
            if theme::icon_button(ui, icon::ARROW_RIGHT, "Forward").clicked() {
                view.navigate(Nav::Forward);
            }
            if theme::icon_button(ui, icon::HOME, "This game's start page").clicked() {
                p.home = true;
                p.focus_input = true;
                p.input.clear();
                p.input_for = None;
            }
        }
        let right = if start { 0.0 } else { 2.0 * tools };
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
        if !start {
            let can = g.context.game.is_some();
            let tip = match (g.context.game.is_some(), kept) {
                (false, _) => "Choose the game to keep pages for it",
                (true, true) => "Remove from this game's bookmarks",
                (true, false) => "Keep this page in this game's bookmarks",
            };
            let r = ui.add_enabled_ui(can, |ui| theme::icon_toggle(ui, icon::STAR, tip, kept)).inner;
            if r.clicked() {
                let done = match (&page, kept) {
                    (Some(url), true) => g.edit_bookmarks(|b| b.remove(url)).map(|_| ()),
                    _ => g.bookmark_add("", "").map(|_| ()),
                };
                if let Err(e) = done {
                    p.error = Some(e);
                }
            }
            if theme::icon_toggle(ui, icon::LIST, "This game's bookmarks", p.show_bookmarks).clicked() {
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
    ui.add_space(theme::size::GAP_SMALL);

    if start {
        if p.view.is_none() {
            ui.label(theme::caption(ui, "Pages open in your browser: this computer has no web view for the panel."));
            ui.add_space(theme::size::GAP_SMALL);
        }
        theme::panel_scroll(ui, "start_page", None, |ui| start_page(ui, p, g, open));
        return;
    }
    if p.show_bookmarks && g.profile().is_some() {
        theme::panel_scroll(ui, "bookmarks", Some(area.height() * 0.4), |ui| {
            bookmarks_list(ui, p, g, open);
        });
        ui.add_space(theme::size::GAP_SMALL);
    }
    #[cfg(feature = "ai-chat")]
    let area = {
        let mut rect = area;
        if let (Some(view), Some(url), Some(_)) =
            (&p.view, page.filter(|u| web_address(u).is_some()), g.context.game_name())
        {
            let height = theme::size::CONTROL;
            if rect.bottom() - ui.cursor().min.y > height * 2.0 {
                let button = egui::Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - height), rect.max);
                if ui
                    .new_child(egui::UiBuilder::new().max_rect(button))
                    .add_sized(button.size(), egui::Button::new("Ask AI"))
                    .clicked()
                {
                    p.chat.attach(url, view.excerpt());
                    p.tab = Tab::Chat;
                    p.page_rect = None;
                    ui.ctx().request_repaint();
                    return;
                }
                rect.max.y -= height + theme::size::GAP_SMALL;
            }
        }
        rect
    };
    let top = ui.cursor().min.y;
    p.page_rect = Some(egui::Rect::from_min_max(egui::pos2(area.min.x, top), area.max));
}

/// The start page: the pages read recently and this game's bookmarks, or for a game with neither, one button
/// that searches for its guides.
fn start_page(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Some(profile) = g.profile() else { return };
    let (no_pages, no_bookmarks) = (profile.memory.pages.is_empty(), profile.bookmarks.items.is_empty());
    if no_pages && no_bookmarks {
        ui.label(theme::caption(ui, "No pages for this game yet. Those you read and bookmark show here."));
        ui.add_space(theme::size::GAP);
        if theme::primary(ui, true, "Search for guides").clicked() {
            p.error = g.search("guide").err();
            ui.ctx().request_repaint();
        }
        return;
    }
    if !no_pages {
        recent_pages(ui, g, open);
        ui.add_space(theme::size::GAP);
    }
    bookmarks_list(ui, p, g, open);
}

/// The pages read recently, newest first: a click opens one where it was left.
fn recent_pages(ui: &mut egui::Ui, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Some(profile) = g.profile() else { return };
    theme::section_label(ui, "Recently read");
    let now = now_secs();
    let mut forget = None;
    theme::list(ui, |ui| {
        for page in profile.memory.pages.iter() {
            let title = if page.title.is_empty() { &page.url } else { &page.title };
            let from = format!("{} · {}", site(&page.url), ago(now.saturating_sub(page.when)));
            let read = format!("{}%", (page.scroll * 100.0).round());
            let row = theme::Row { glyph: icon::PAGE, name: title, detail: &from, right: &read, selected: false };
            let row = theme::list_row(ui, row, |ui| {
                if theme::icon_button(ui, icon::CLOSE, "Remove from this list").clicked() {
                    forget = Some(page.url.clone());
                }
            });
            if row.on_hover_text(format!("{title}\n{}", page.url)).clicked() {
                *open = Some((page.url.clone(), page.scroll));
            }
        }
    });
    if let Some(url) = forget {
        g.forget_page(&url);
    }
}

/// The current game's bookmarks: a click opens one; its ⋯ menu renames, moves or removes it.
fn bookmarks_list(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Some(items) = g.profile().map(|p| p.bookmarks.items.clone()) else { return };
    theme::section_label(ui, "Bookmarks");
    if items.is_empty() {
        ui.label(theme::caption(ui, format!("{} beside the address keeps the page shown here.", icon::STAR)));
        return;
    }
    theme::list(ui, |ui| {
        for (i, b) in items.iter().enumerate() {
            if let Some((at, name)) = p.rename.as_mut().filter(|(at, _)| *at == i) {
                match name_row(ui, name, &mut p.focus_rename, true, theme::size::ROW_DETAIL) {
                    Edited::Open => continue,
                    Edited::Saved => {
                        let _ = g.edit_bookmarks(|bm| bm.rename(*at, name));
                    }
                    Edited::Left => {}
                }
                p.rename = None;
                continue;
            }
            let row = theme::Row { glyph: icon::STAR, name: &b.title, detail: site(&b.url), ..Default::default() };
            let row = theme::list_row(ui, row, |ui| {
                icon_menu(ui, icon::MORE, "Rename, move or remove", |ui| {
                    ui.set_min_width(180.0);
                    let mut change = None;
                    if ui.button("Rename").clicked() {
                        p.rename = Some((i, b.title.clone()));
                        p.focus_rename = true;
                        ui.close();
                    }
                    if ui.add_enabled(i > 0, egui::Button::new("Move up")).clicked() {
                        change = Some(-1);
                    }
                    if ui.add_enabled(i + 1 < items.len(), egui::Button::new("Move down")).clicked() {
                        change = Some(1);
                    }
                    if let Some(by) = change {
                        let _ = g.edit_bookmarks(|bm| bm.shift(i, by));
                        ui.close();
                    }
                    if ui.add_enabled(items.len() > 1, egui::Button::new("Sort all by name")).clicked() {
                        let _ = g.edit_bookmarks(|bm| bm.sort_by_name());
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Remove").clicked() {
                        let _ = g.edit_bookmarks(|bm| bm.remove(&b.url));
                        ui.close();
                    }
                });
            });
            if row.on_hover_text(format!("{}\n{}", b.title, b.url)).clicked() {
                *open = Some((b.url.clone(), 0.0));
            }
        }
    });
}

fn tabs(ui: &mut egui::Ui, tab: &mut Tab, unread: bool) {
    let notes = if unread { "Notes ●" } else { "Notes" };
    theme::segmented(
        ui,
        tab,
        &[
            (Tab::Guide, "Guide"),
            (Tab::Notes, notes),
            #[cfg(feature = "ai-chat")]
            (Tab::Chat, "AI Chat"),
        ],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every row of the start page keeps its button inside the panel (each once pushed the next further out).
    #[test]
    fn the_start_page_stays_inside_the_panel() {
        use crate::guide::Profiles;
        use egui_kittest::{Harness, kittest::Queryable};
        let root = std::env::temp_dir().join(format!("psconnector-start-page-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut g = Guide::new(Profiles::at(root.clone()), false);
        g.set_game("Game", Source::Player, 1.0);
        for i in 0..5 {
            g.page_loaded(&format!("https://example.com/{i}"), &format!("{i} {}", "a long title ".repeat(8)));
        }
        let mut h = Harness::builder()
            .with_size(egui::vec2(940.0, 740.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, (p, g): &mut (GuidePanel, Guide)| {
                    attached(ui, p, g);
                },
                (GuidePanel { width: 420.0, ..Default::default() }, g),
            );
        h.run_steps(4);
        // the panel's own close button first, then one per page: on one line, just inside the row's edge
        let edges: Vec<f32> = h.get_all_by_label(icon::CLOSE).map(|n| n.rect().max.x).collect();
        assert_eq!(edges.len(), 6);
        assert!(edges[1..].iter().all(|x| (x - edges[1]).abs() < 1.0 && *x <= edges[0]), "{edges:?}");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// One step at a time: only the games, then the chosen game's start page, with nothing loaded unasked.
    #[test]
    fn the_game_comes_first_and_nothing_loads_unasked() {
        use crate::guide::Profiles;
        use egui_kittest::{Harness, kittest::Queryable};
        let root = std::env::temp_dir().join(format!("psconnector-guide-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut profiles = Profiles::at(root.clone());
        profiles.named("Game A");
        let mut h = Harness::builder()
            .with_size(egui::vec2(940.0, 740.0))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, (p, g): &mut (GuidePanel, Guide)| {
                    attached(ui, p, g);
                },
                (GuidePanel { width: 420.0, ..Default::default() }, Guide::new(profiles, true)),
            );
        h.run_steps(4);
        assert!(h.query_by_label("WHICH GAME?").is_some());
        assert!(h.query_by_role(egui::accesskit::Role::TextInput).is_none(), "no search before the game");

        h.get_by_label_contains("Game A").click();
        h.run_steps(4);
        assert_eq!(h.state().1.context.game_name(), Some("Game A"));
        assert!(h.state().1.open.is_none(), "choosing a game loads nothing");
        assert!(h.query_by_label("WHICH GAME?").is_none());
        assert!(h.query_by_label("Search for guides").is_some());

        // the game is above its tabs, and ← goes up to the games, which have none
        let (game, tab) = (h.get_by_label("Game A").rect(), h.get_by_label("Notes").rect());
        assert!(game.max.y < tab.min.y, "the game {game:?} is above its tabs {tab:?}");
        h.get_by_label(icon::ARROW_LEFT).click();
        h.run_steps(4);
        assert!(h.query_by_label("WHICH GAME?").is_some());
        assert!(h.query_by_label("Search for guides").is_none(), "only the games while choosing");
        assert!(h.query_by_label("Notes").is_none(), "the tabs belong to a game");
        h.get_by_label_contains("Game A").click();
        h.run_steps(4);
        assert!(h.query_by_label("Search for guides").is_some());

        // its ⋯ menu has actions only, and the way to the settings
        h.get_by_label(icon::MORE).click();
        h.run_steps(4);
        for setting in ["Rename", "Delete", "Light panel", "Dark panel", "Set the place", "Another name for this game"]
        {
            assert!(h.query_by_label_contains(setting).is_none(), "{setting}");
        }
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT") {
            h.render().unwrap().save(to).unwrap();
        }
        h.get_by_label("Settings…").click();
        h.run_steps(4);
        assert!(std::mem::take(&mut h.state_mut().0.open_settings));

        // renamed in place, by the pencil beside its name
        h.get_by_label(icon::PENCIL).click();
        h.run_steps(4);
        h.key_press(egui::Key::End);
        h.event(egui::Event::Text(" 2".into()));
        h.run_steps(4);
        h.get_by_label(icon::CHECK).click();
        h.run_steps(4);
        assert_eq!(h.state().1.context.game_name(), Some("Game A 2"));
        assert!(h.query_by_label_contains("Game A 2").is_some());

        // in the list its actions are one click away, and deleting asks once
        h.get_by_label(icon::ARROW_LEFT).click();
        h.run_steps(4);
        assert!(h.query_by_label(icon::PENCIL).is_some());
        h.get_by_label(icon::TRASH).click();
        h.run_steps(4);
        if let Ok(to) = std::env::var("PSCONNECTOR_TEST_SHOT") {
            h.render().unwrap().save(to.replace(".png", "-delete.png")).unwrap();
        }
        h.get_by_label("Cancel").click();
        h.run_steps(4);
        assert!(h.query_by_label("Cancel").is_none());
        assert_eq!(h.state().1.profiles.recent().len(), 1);
        h.get_by_label(icon::TRASH).click();
        h.run_steps(4);
        h.get_by_label("Delete").click();
        h.run_steps(4);
        assert!(h.state().1.profiles.recent().is_empty());
        assert!(h.query_by_label("Cancel").is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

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
