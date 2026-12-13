//! The guide panel on the left of the video (ADR 0004): the game and the place, then the Guide, Notes and Recent
//! tabs, and a search box. The Guide tab is a system web view (`platform::guide_view`) placed over the tab's
//! area; the window only reserves the space, so drawing the stream does not change. Notes are drawn here as
//! plain text and never run as a page.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui;

use crate::guide::docs::doc_name;
use crate::guide::notes::typed_address;
use crate::guide::notes::{Block, Span, blocks};
use crate::guide::{Guide, Source, now_secs, web_address};
use crate::platform::guide_view::{Event, GuideView, Nav};
use crate::ui::theme::{self, icon};

use super::Viewer;

const WIDTH: f32 = 420.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Guide,
    Notes,
    Recent,
}

/// The panel's own state, kept while the panel is closed.
pub(crate) struct GuidePanel {
    tab: Tab,
    view: Option<GuideView>,
    /// A web view was asked for (made once, on first showing the Guide tab)
    tried_view: bool,
    events: (Sender<Event>, Receiver<Event>),
    /// Where the page goes this frame (None: hidden)
    page_rect: Option<egui::Rect>,
    search: String,
    /// The address field, and the page it was last filled from
    address: String,
    address_for: Option<String>,
    /// The bookmarks list shown above the page, in edit mode, a bookmark being renamed
    show_bookmarks: bool,
    edit_bookmarks: bool,
    rename: Option<(usize, String)>,
    new_game: String,
    other_name: String,
    place: String,
    /// The Notes tab: the documents' names, the one shown and its text (and the file state it was read
    /// at), the editor's text while editing, when the folder was last looked at, and the name fields
    doc_names: Vec<String>,
    doc: Option<String>,
    doc_text: String,
    doc_seen: Option<(String, Option<SystemTime>)>,
    editing: Option<String>,
    doc_polled: Option<Instant>,
    new_doc: String,
    rename_doc: String,
    error: Option<String>,
}

impl Default for GuidePanel {
    fn default() -> Self {
        Self {
            tab: Tab::default(),
            view: None,
            tried_view: false,
            events: channel(),
            page_rect: None,
            search: String::new(),
            address: String::new(),
            address_for: None,
            show_bookmarks: false,
            edit_bookmarks: false,
            rename: None,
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
            error: None,
        }
    }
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

impl Viewer {
    /// Before the panels: a page asked for opens the guide on its Guide tab (not in full screen).
    pub(crate) fn guide_reveal(&mut self, fullscreen: bool) {
        let mut g = self.shared.guide.lock().unwrap();
        let Some(open) = g.open.as_mut().filter(|o| o.reveal) else { return };
        open.reveal = false;
        if !fullscreen {
            self.guide_open = true;
            self.guide.tab = Tab::Guide;
        }
    }

    /// After the side panels: the page follows the Guide tab's area, or hides; what the page reported is
    /// taken in. While an egui popup is open the page hides, as the popup would be drawn under it.
    pub(crate) fn guide_follow(&mut self, fullscreen: bool, popup_open: bool) {
        let rect = if self.guide_open && !fullscreen && !popup_open { self.guide.page_rect.take() } else { None };
        self.guide.page_rect = None;
        let Some(view) = &mut self.guide.view else { return };
        match rect {
            Some(r) => {
                view.place([r.min.x, r.min.y, r.width(), r.height()]);
                view.show(true);
            }
            None => view.show(false),
        }
        let mut g = self.shared.guide.lock().unwrap();
        while let Ok(event) = self.guide.events.1.try_recv() {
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
    }

    /// A click on the video: the keyboard goes back to the game.
    pub(crate) fn guide_release_keyboard(&self) {
        if let Some(view) = &self.guide.view {
            view.release_keyboard();
        }
    }

    pub(crate) fn guide_panel(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let shared = self.shared.clone();
        let mut g = shared.guide.lock().unwrap();
        let closed = theme::left_panel_fixed(ui, "guide", WIDTH, "Guide", None, |ui| {
            self.guide_body(ui, frame, &mut g);
        });
        if closed {
            self.guide_open = false;
        }
    }

    fn guide_body(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame, g: &mut Guide) {
        let p = &mut self.guide;
        // ---- the game: the player's choice, asked for up front while there is none
        match g.context.game.clone() {
            None => {
                theme::section_label(ui, "Which game?");
                if let Some(sug) = g.suggestion.clone() {
                    ui.horizontal(|ui| {
                        ui.label(format!("Suggested: {}", sug.value));
                        ui.label(theme::caption(ui, format!("· {}", sug.source.name())));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::ghost(ui, true, "Dismiss").clicked() {
                                g.dismiss_suggestion();
                            }
                            if theme::primary(ui, true, "Use").clicked() {
                                g.use_suggestion();
                            }
                        });
                    });
                }
                if let Some(name) = game_picker(ui, g, &mut p.new_game) {
                    g.set_game(&name, Source::Player, 1.0);
                }
                ui.label(theme::caption(ui, "Each game keeps its own pages, notes and play time."));
            }
            Some(f) => {
                ui.horizontal(|ui| {
                    ui.label(theme::muted(ui, "Game"));
                    ui.label(egui::RichText::new(&f.value).strong());
                    ui.label(theme::caption(ui, format!("· {}", f.source.name())));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let config = egui::containers::menu::MenuConfig::new()
                            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                        let button = egui::Button::new("Change").min_size(egui::vec2(0.0, theme::size::CONTROL));
                        egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, |ui| {
                            ui.set_min_width(260.0);
                            if let Some(name) = game_picker(ui, g, &mut p.new_game) {
                                g.set_game(&name, Source::Player, 1.0);
                                ui.close();
                            }
                            ui.separator();
                            theme::section_label(ui, "Another name for this game");
                            ui.horizontal(|ui| {
                                ui.add(
                                    theme::field(&mut p.other_name, theme::size::CONTROL)
                                        .hint_text("e.g. its name in another language")
                                        .desired_width(ui.available_width() - 60.0),
                                );
                                let name = p.other_name.trim().to_string();
                                if theme::secondary(ui, !name.is_empty(), "Add").clicked() {
                                    match g.add_other_name(&name) {
                                        Ok(()) => p.other_name.clear(),
                                        Err(e) => p.error = Some(e),
                                    }
                                }
                            });
                            ui.separator();
                            if theme::ghost(ui, true, &format!("{}  Forget this game", icon::TRASH))
                                .on_hover_text("Its pages, notes and play time are removed from this computer")
                                .clicked()
                            {
                                g.forget_game();
                                ui.close();
                            }
                        });
                    });
                });
            }
        }
        // ---- the place
        ui.horizontal(|ui| {
            ui.label(theme::muted(ui, "Place"));
            match &g.context.place {
                Some(f) => {
                    ui.label(&f.value);
                    ui.label(theme::caption(ui, format!("· {} · {}", ago(f.age().as_secs()), f.source.name())));
                }
                None => {
                    ui.label(theme::muted(ui, "not known"));
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let config = egui::containers::menu::MenuConfig::new()
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
                let button = egui::Button::new("Set").min_size(egui::vec2(0.0, theme::size::CONTROL));
                egui::containers::menu::MenuButton::from_button(button).config(config).ui(ui, |ui| {
                    ui.set_min_width(240.0);
                    let r = ui.add(
                        theme::field(&mut p.place, theme::size::CONTROL)
                            .hint_text("Where you are in the game")
                            .desired_width(f32::INFINITY),
                    );
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let place = p.place.trim().to_string();
                    if (theme::primary(ui, !place.is_empty(), "Set").clicked() || enter) && !place.is_empty() {
                        g.set_place(&place, Source::Player, 1.0);
                        p.place.clear();
                        ui.close();
                    }
                });
            });
        });
        ui.add_space(6.0);

        // ---- tabs
        let notes = if g.unread { "Notes ●" } else { "Notes" };
        theme::segmented(ui, &mut p.tab, &[(Tab::Guide, "Guide"), (Tab::Notes, notes), (Tab::Recent, "Recent")]);
        if p.tab == Tab::Notes {
            g.unread = false;
        }
        ui.add_space(6.0);

        // the page view is made once, when the Guide tab first shows
        if p.tab == Tab::Guide && !p.tried_view && g.has_view {
            p.tried_view = true;
            p.view = GuideView::new(frame, p.events.0.clone());
            g.has_view = p.view.is_some();
        }
        if (p.view.is_some() || !g.has_view)
            && let Some(open) = g.open.take()
        {
            match &mut p.view {
                Some(view) => view.load(&open.url, open.scroll),
                None => {
                    if let Err(e) = crate::platform::desktop::open_url(&open.url) {
                        p.error = Some(format!("cannot open the browser: {e}"));
                    }
                }
            }
        }

        // ---- the tab's area, above the search box
        let search_h = theme::size::CONTROL + if p.error.is_some() { 30.0 } else { 10.0 };
        let avail = ui.available_rect_before_wrap();
        let area =
            egui::Rect::from_min_max(avail.min, egui::pos2(avail.max.x, (avail.max.y - search_h).max(avail.min.y)));
        ui.allocate_rect(area, egui::Sense::hover());
        let mut inner =
            ui.new_child(egui::UiBuilder::new().max_rect(area).layout(egui::Layout::top_down(egui::Align::Min)));
        let mut open_link = None;
        match p.tab {
            Tab::Guide => match &mut p.view {
                Some(view) => {
                    // ---- address, history
                    let page = g.page.as_ref().map(|(u, _)| u.clone());
                    let mut field_focused = false;
                    inner.horizontal(|ui| {
                        if theme::icon_button(ui, "←", "Back").clicked() {
                            view.navigate(Nav::Back);
                        }
                        if theme::icon_button(ui, "→", "Forward").clicked() {
                            view.navigate(Nav::Forward);
                        }
                        if theme::icon_button(ui, icon::RELOAD, "Reload").clicked() {
                            view.navigate(Nav::Reload);
                        }
                        if theme::icon_toggle(ui, "★", "This game's bookmarks", p.show_bookmarks).clicked() {
                            p.show_bookmarks = !p.show_bookmarks;
                        }
                        let r = ui.add(
                            theme::field(&mut p.address, theme::size::CONTROL)
                                .hint_text("Address (https://…)")
                                .desired_width(ui.available_width()),
                        );
                        field_focused = r.has_focus();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            match typed_address(&p.address) {
                                Ok(url) => {
                                    p.error = None;
                                    view.load(&url, 0.0);
                                    p.address = url;
                                }
                                Err(e) => p.error = Some(e),
                            }
                        }
                    });
                    if !field_focused && page != p.address_for {
                        p.address = page.clone().unwrap_or_default();
                        p.address_for = page;
                    }
                    if p.show_bookmarks {
                        inner.add_space(4.0);
                        let most = area.height() * 0.4;
                        let open =
                            bookmarks_list(&mut inner, g, most, &mut p.edit_bookmarks, &mut p.rename, &mut p.error);
                        if let Some(url) = open {
                            view.load(&url, 0.0);
                        }
                    }
                    inner.add_space(4.0);
                    let top = inner.cursor().min.y;
                    p.page_rect = Some(egui::Rect::from_min_max(egui::pos2(area.min.x, top), area.max));
                }
                None => {
                    inner.label(theme::caption(
                        &inner,
                        "This computer has no web view for the panel: guide pages open in your browser.",
                    ));
                    if let Some((url, title)) = &g.page {
                        inner.hyperlink_to(if title.is_empty() { url } else { title }, url);
                    }
                }
            },
            Tab::Notes => notes_tab(&mut inner, p, g, &mut open_link),
            Tab::Recent => recent_tab(&mut inner, g, &mut open_link),
        }
        if let Some((url, scroll)) = open_link {
            if let Err(e) = g.open_url(&url, scroll) {
                p.error = Some(e);
            }
            p.tab = Tab::Guide;
        }

        // ---- search
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let hint = match g.context.game_name() {
                Some(game) => format!("Search {game}…"),
                None => "Search…".to_string(),
            };
            let r = ui.add(
                theme::field(&mut p.search, theme::size::CONTROL)
                    .hint_text(hint)
                    .desired_width(ui.available_width() - 110.0),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if let Some(place) = g.context.place.as_ref().map(|f| f.value.clone())
                && theme::icon_button(ui, icon::FLAG, "Add the place to the search").clicked()
                && !p.search.contains(&place)
            {
                p.search = format!("{} {place}", p.search.trim()).trim().to_string();
            }
            if theme::primary(ui, true, &format!("{}  Search", icon::SEARCH)).clicked() || enter {
                match g.search(&p.search) {
                    Ok(_) => {
                        p.error = None;
                        p.tab = Tab::Guide;
                    }
                    Err(e) => p.error = Some(e),
                }
            }
        });
        if let Some(e) = &p.error {
            ui.label(theme::caption(ui, e));
        }
    }
}

/// The current game's bookmarks above the page: open one, keep the page shown, and in edit mode rename,
/// move, remove or sort them. Returns an address to open.
fn bookmarks_list(
    ui: &mut egui::Ui,
    g: &mut Guide,
    most: f32,
    editing: &mut bool,
    rename: &mut Option<(usize, String)>,
    error: &mut Option<String>,
) -> Option<String> {
    let Some(items) = g.profile().map(|p| p.bookmarks.items.clone()) else {
        ui.label(theme::caption(ui, "Choose the game first: each game keeps its own bookmarks."));
        return None;
    };
    let mut open = None;
    ui.horizontal(|ui| {
        if theme::secondary(ui, g.page.is_some(), "★ Keep this page").clicked()
            && let Err(e) = g.bookmark_add("", "")
        {
            *error = Some(e);
        }
        if theme::ghost(ui, !items.is_empty(), if *editing { "Done" } else { "Edit" }).clicked() {
            *editing = !*editing;
            *rename = None;
        }
        if *editing && theme::ghost(ui, items.len() > 1, "Sort by name").clicked() {
            let _ = g.edit_bookmarks(|b| b.sort_by_name());
        }
    });
    if items.is_empty() {
        ui.label(theme::caption(ui, "No bookmarks for this game yet."));
        return None;
    }
    egui::ScrollArea::vertical().max_height(most).auto_shrink([false, true]).show(ui, |ui| {
        for (i, b) in items.iter().enumerate() {
            ui.horizontal(|ui| {
                if !*editing {
                    if ui.link(&b.title).on_hover_text(&b.url).clicked() {
                        open = Some(b.url.clone());
                    }
                    return;
                }
                match rename {
                    Some((at, name)) if *at == i => {
                        let r =
                            ui.add(theme::field(name, theme::size::CONTROL).desired_width(ui.available_width() - 40.0));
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
    });
    open
}

/// The games played last first, and a box for a new name. Returns the game picked.
fn game_picker(ui: &mut egui::Ui, g: &Guide, new_game: &mut String) -> Option<String> {
    let mut picked = None;
    let now = now_secs();
    for p in g.profiles.recent().into_iter().take(8) {
        let current = g.context.game_name() == Some(p.name.as_str());
        ui.horizontal(|ui| {
            if ui.selectable_label(current, &p.name).clicked() {
                picked = Some(p.name.clone());
            }
            if p.last_played() > 0 {
                ui.label(theme::caption(ui, ago(now.saturating_sub(p.last_played()))));
            }
        });
    }
    ui.horizontal(|ui| {
        let r = ui.add(
            theme::field(new_game, theme::size::CONTROL)
                .hint_text("New game name")
                .desired_width(ui.available_width() - 60.0),
        );
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        let name = new_game.trim().to_string();
        if (theme::primary(ui, !name.is_empty(), "Set").clicked() || enter) && !name.is_empty() {
            picked = Some(name);
            new_game.clear();
        }
    });
    picked
}

/// How often the Notes tab looks at the folder, to see files added or changed outside.
const DOCS_POLL: Duration = Duration::from_secs(1);

/// The game's Markdown documents: pick one, read it rendered (checklist items tick on click), edit it as
/// text, make, rename and delete them, or open their folder.
fn notes_tab(ui: &mut egui::Ui, p: &mut GuidePanel, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Ok(docs) = g.docs() else {
        ui.label(theme::caption(ui, "Choose the game first: each game keeps its own documents."));
        return;
    };
    // a document an AI just wrote is the one shown
    if let Some(name) = g.unread_doc.take() {
        p.doc = Some(name);
        p.editing = None;
        p.doc_polled = None;
    }
    if p.doc_polled.is_none_or(|t| t.elapsed() >= DOCS_POLL) {
        p.doc_polled = Some(Instant::now());
        p.doc_names = docs.list();
        if !p.doc.as_ref().is_some_and(|d| p.doc_names.contains(d)) {
            p.doc = p.doc_names.first().cloned();
            p.editing = None;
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

    // ---- the documents: pick, new, folder
    ui.horizontal(|ui| {
        let shown = p.doc.clone().unwrap_or_else(|| "No documents".into());
        egui::ComboBox::from_id_salt("guide_docs").selected_text(&shown).width(170.0).show_ui(ui, |ui| {
            for name in &p.doc_names {
                if ui.selectable_label(p.doc.as_ref() == Some(name), name).clicked() && p.doc.as_ref() != Some(name) {
                    p.doc = Some(name.clone());
                    p.editing = None;
                    changed = true;
                }
            }
        });
        let config =
            egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let new = egui::Button::new("New").min_size(egui::vec2(0.0, theme::size::CONTROL));
        egui::containers::menu::MenuButton::from_button(new).config(config).ui(ui, |ui| {
            ui.set_min_width(220.0);
            let r = ui.add(
                theme::field(&mut p.new_doc, theme::size::CONTROL)
                    .hint_text("Document name")
                    .desired_width(f32::INFINITY),
            );
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let ready = !p.new_doc.trim().is_empty();
            if (theme::primary(ui, ready, "Create").clicked() || enter) && ready {
                match doc_name(&p.new_doc) {
                    Ok(name) if p.doc_names.iter().any(|n| n.eq_ignore_ascii_case(&name)) => {
                        p.error = Some(format!("there is a document called {name} already"));
                    }
                    Ok(name) => match docs.write(&name, &format!("# {name}\n\n")) {
                        Ok(()) => {
                            p.editing = Some(format!("# {name}\n\n"));
                            p.doc = Some(name);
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
        if theme::ghost(ui, true, "Folder")
            .on_hover_text("Open this game's folder, to add or edit files with any editor")
            .clicked()
        {
            let _ = std::fs::create_dir_all(docs.dir());
            if let Err(e) = crate::platform::desktop::open_url(&docs.dir().to_string_lossy()) {
                p.error = Some(format!("cannot open the folder: {e}"));
            }
        }
    });
    let Some(name) = p.doc.clone() else {
        ui.label(theme::caption(
            ui,
            "No documents yet. Make one, drop .md files into the folder, or let an AI write one (guide_doc_write).",
        ));
        return;
    };

    // ---- this document: edit or view, rename, delete
    ui.horizontal(|ui| {
        match &p.editing {
            Some(text) => {
                if theme::primary(ui, true, "Save").clicked() {
                    match docs.write(&name, text) {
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
            }
            None => {
                if theme::secondary(ui, true, "Edit").clicked() {
                    p.editing = Some(docs.read(&name).unwrap_or_else(|_| p.doc_text.clone()));
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let config =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let delete =
                egui::Button::new(icon::TRASH).min_size(egui::vec2(theme::size::CONTROL, theme::size::CONTROL));
            egui::containers::menu::MenuButton::from_button(delete).config(config).ui(ui, |ui| {
                ui.label(format!("Delete \"{name}\"?"));
                ui.label(theme::caption(ui, "It goes to the system's trash where there is one."));
                if theme::destructive(ui, true, "Delete").clicked() {
                    let trash = std::env::home_dir().and_then(|h| crate::platform::files::trash_dir(&h));
                    match docs.delete(&name, trash.as_deref()) {
                        Ok(()) => {
                            p.doc = None;
                            p.editing = None;
                            changed = true;
                        }
                        Err(e) => p.error = Some(e),
                    }
                    ui.close();
                }
            });
            let config =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let rename = egui::Button::new("Rename").min_size(egui::vec2(0.0, theme::size::CONTROL));
            egui::containers::menu::MenuButton::from_button(rename).config(config).ui(ui, |ui| {
                ui.set_min_width(220.0);
                if p.rename_doc.is_empty() {
                    p.rename_doc = name.clone();
                }
                ui.add(theme::field(&mut p.rename_doc, theme::size::CONTROL).desired_width(f32::INFINITY));
                if theme::primary(ui, true, "Rename").clicked() {
                    match docs.rename(&name, &p.rename_doc) {
                        Ok(to) => {
                            p.doc = Some(to);
                            changed = true;
                            ui.close();
                        }
                        Err(e) => p.error = Some(e),
                    }
                    p.rename_doc.clear();
                }
            });
        });
    });
    ui.add_space(4.0);

    // ---- the document
    let mut tick = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match &mut p.editing {
        Some(text) => {
            ui.add(egui::TextEdit::multiline(text).desired_width(f32::INFINITY).desired_rows(24));
        }
        None => draw_doc(ui, &p.doc_text, open, &mut tick),
    });
    if let Some(item) = tick {
        match docs.tick(&name, item, None) {
            Ok(_) => changed = true,
            Err(e) => p.error = Some(e),
        }
    }
    if changed {
        p.doc_polled = None;
        p.doc_seen = None;
    }
}

/// A document as headings, list items, checklist items and lines; a link opens in the Guide tab, and a
/// clicked checklist item is put in `tick`.
fn draw_doc(ui: &mut egui::Ui, text: &str, open: &mut Option<(String, f32)>, tick: &mut Option<usize>) {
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
    for block in blocks(text) {
        match block {
            Block::Heading(level, s) => spans(ui, &s, Some(if level == 1 { theme::size::TITLE } else { 15.0 }), open),
            Block::Item(s) => {
                ui.horizontal_top(|ui| {
                    ui.label("•");
                    spans(ui, &s, None, open);
                });
            }
            Block::Check { ticked, item, spans: s } => {
                ui.horizontal_top(|ui| {
                    let mut on = ticked;
                    if ui.checkbox(&mut on, "").changed() {
                        *tick = Some(item);
                    }
                    spans(ui, &s, None, open);
                });
            }
            Block::Line(s) => spans(ui, &s, None, open),
            Block::Blank => ui.add_space(4.0),
        }
    }
}

/// The game's remembered pages, newest first.
fn recent_tab(ui: &mut egui::Ui, g: &mut Guide, open: &mut Option<(String, f32)>) {
    let Some(profile) = g.profile() else {
        ui.label(theme::caption(ui, "Pick the game above: the pages read for it are kept here."));
        return;
    };
    if profile.memory.pages.is_empty() {
        ui.label(theme::caption(ui, "No pages read for this game yet."));
        return;
    }
    let now = now_secs();
    let mut forget = None;
    for page in &profile.memory.pages {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 32.0);
                let title = if page.title.is_empty() { &page.url } else { &page.title };
                if ui.link(title).on_hover_text(&page.url).clicked() {
                    *open = Some((page.url.clone(), page.scroll));
                }
                ui.label(theme::caption(
                    ui,
                    format!("{} · {}% read", ago(now.saturating_sub(page.when)), (page.scroll * 100.0).round()),
                ));
            });
            if theme::icon_button(ui, icon::TRASH, "Forget this page").clicked() {
                forget = Some(page.url.clone());
            }
        });
        ui.add_space(4.0);
    }
    if let Some(url) = forget {
        g.forget_page(&url);
    }
}
