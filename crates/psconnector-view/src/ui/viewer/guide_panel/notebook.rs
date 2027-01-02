//! The notebook owns the selection and an index of each game's Markdown files.
//! The draft stays separate from the file until Save, including across game changes.
use super::{Edited, ago, name_row};
use crate::guide::{
    Guide,
    docs::{Docs, Draft, NotebookState, Ready, tick},
    notes::{link_addresses, markdown, tasks, web_address},
};
use crate::ui::theme::{self, TitleClick, icon};
use eframe::egui::{self, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant, SystemTime};

#[derive(Default, PartialEq)]
enum Page {
    #[default]
    List,
    Read(String),
    Edit,
}

struct Entry {
    name: String,
    modified: Option<SystemTime>,
    text: String,
    search: String,
    progress: (usize, usize),
}

impl Entry {
    fn new(name: String, modified: Option<SystemTime>, text: String) -> Self {
        let progress = tasks(&text).fold((0, 0), |(done, total), (_, on)| (done + usize::from(on), total + 1));
        let search = format!("{name}\n{text}").to_lowercase();
        Self { name, modified, text, search, progress }
    }
}

#[derive(Default)]
pub(super) struct Notebook {
    place: PathBuf,
    saved: NotebookState,
    files: Vec<Entry>,
    polled: Option<Instant>,
    page: Page,
    query: String,
    preview: bool,
    focus: bool,
    /// The new name while the note shown is renamed, and whether its field takes the keyboard next frame
    rename: Option<String>,
    focus_rename: bool,
    /// Asked whether the note shown is to be deleted
    deleting: bool,
    error: Option<String>,
    editor_id: u64,
    confirm_discard: bool,
    markdown: MarkdownView,
    /// An import or export under way: what it did
    transfer: Option<Receiver<Result<String, String>>>,
    notice: Option<String>,
}

impl Notebook {
    fn refresh(&mut self, docs: &Docs) -> Result<(), String> {
        let mut files = Vec::new();
        let mut unreadable = None;
        for name in docs.list() {
            let modified = docs.modified(&name);
            if let Some(i) =
                self.files.iter().position(|e| e.name == name && modified.is_some() && e.modified == modified)
            {
                files.push(self.files.swap_remove(i));
            } else {
                match docs.read(&name) {
                    Ok(text) => files.push(Entry::new(name, modified, text)),
                    Err(e) => unreadable = Some(e),
                }
            }
        }
        files.sort_by_key(|e| std::cmp::Reverse(e.modified));
        self.files = files;
        unreadable.map_or(Ok(()), Err)
    }

    fn persist(&mut self, docs: &Docs) {
        if let Err(e) = docs.store_notebook(&self.saved) {
            self.error = Some(e)
        }
    }

    fn edit(&mut self, draft: Option<Draft>) {
        if let Some(d) = draft {
            self.saved.draft = Some(d);
        }
        self.page = Page::Edit;
        self.preview = false;
        self.focus = true;
        self.confirm_discard = false;
        self.editor_id += 1;
        self.error = None;
    }

    pub(super) fn show(&mut self, ui: &mut Ui, g: &mut Guide, open: &mut Option<(String, f32)>) {
        let Ok(docs) = g.docs() else {
            ui.label(theme::caption(ui, "Choose a game to see its notes."));
            return;
        };
        match docs.ready() {
            Ready::Yes => {}
            Ready::Opening => {
                ui.label(theme::caption(ui, "Opening notes…"));
                ui.ctx().request_repaint_after(Duration::from_millis(100));
                return;
            }
            Ready::No(why) => {
                theme::banner(ui, Some("Cannot open the notes"), &why);
                if theme::toggle_button(ui, icon::RELOAD, "Try again", false).clicked() {
                    docs.retry();
                }
                return;
            }
        }
        if self.place != docs.place() {
            let saved = match docs.notebook() {
                Ok(saved) => saved,
                Err(e) => {
                    ui.label(format!("Cannot load the notebook: {e}"));
                    return;
                }
            };
            *self = Self { place: docs.place(), saved, ..Default::default() };
        }
        // A note an AI writes during an edit shows in the list; it must not replace what the player opens next.
        if let Some(name) = g.unread_doc.take()
            && self.page != Page::Edit
        {
            self.page = Page::Read(name);
            self.polled = None;
        }
        if self.page != Page::Edit && self.polled.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            self.polled = Some(Instant::now());
            if let Err(e) = self.refresh(&docs) {
                self.error = Some(e);
            }
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        if let Some(e) = self.error.clone() {
            ui.horizontal_wrapped(|ui| {
                if theme::icon_button(ui, icon::CLOSE, "Dismiss").clicked() {
                    self.error = None;
                }
                ui.colored_label(theme::tokens(ui).danger_text, e);
            });
        }
        if let Some(why) = docs.unsaved() {
            theme::banner(ui, Some("Not saved"), &why);
            if theme::toggle_button(ui, icon::RELOAD, "Try again", false).clicked() {
                docs.retry();
            }
        }
        self.poll_transfer(ui);
        ui.push_id(docs.place(), |ui| match &self.page {
            Page::List => self.list(ui, &docs),
            Page::Read(name) => self.reader(ui, &docs, name.clone(), open),
            Page::Edit => self.editor(ui, &docs, open),
        });
    }

    fn list(&mut self, ui: &mut Ui, docs: &Docs) {
        let row = egui::vec2(ui.available_width(), theme::size::FORM);
        ui.allocate_ui_with_layout(row, egui::Layout::right_to_left(egui::Align::Center), |ui| {
            theme::icon_menu(ui, icon::MORE, "More", |ui| {
                if let Some(folder) = docs.folder() {
                    if theme::menu_item(ui, true, "Open notes folder").clicked() {
                        let result = std::fs::create_dir_all(folder).map_err(|e| e.to_string()).and_then(|_| {
                            crate::platform::desktop::open_url(&folder.to_string_lossy()).map_err(|e| e.to_string())
                        });
                        self.error = result.err();
                        ui.close();
                    }
                    return;
                }
                ui.set_min_width(200.0);
                if !crate::platform::desktop::FOLDER_DIALOG {
                    ui.label(theme::caption(ui, "No folder dialog on this system."));
                    return;
                }
                if theme::menu_item(ui, true, "Import .md files…").clicked() {
                    self.transfer(docs, |docs, from| {
                        docs.import(from).map(|n| match n {
                            0 => "No new notes in that folder.".into(),
                            1 => "1 note imported.".into(),
                            n => format!("{n} notes imported."),
                        })
                    });
                    ui.close();
                }
                if theme::menu_item(ui, !self.files.is_empty(), "Export all as .md…").clicked() {
                    self.transfer(docs, |docs, to| docs.export(to, None).map(|n| format!("{n} exported.")));
                    ui.close();
                }
            });
            let action =
                if self.saved.draft.is_some() { "Resume".to_owned() } else { format!("{} New note", icon::PLUS) };
            if theme::primary(ui, true, &action).clicked() {
                if self.saved.draft.is_some() {
                    self.edit(None);
                } else {
                    self.edit(Some(Draft::default()));
                }
            }
            ui.add(
                theme::field(&mut self.query, theme::size::FORM)
                    .hint_text(format!("{}  Search notes", icon::SEARCH))
                    .desired_width(ui.available_width()),
            );
        });
        let q = self.query.trim().to_lowercase();
        let mut toggle = None;
        theme::panel_scroll(ui, "notes", None, |ui| {
            if let Some(d) = &self.saved.draft {
                let title = if d.title.trim().is_empty() { d.first_line() } else { &d.title }.to_owned();
                theme::section_label(ui, "Draft");
                let row =
                    theme::Row { glyph: icon::PENCIL, name: &title, detail: "Not saved yet", ..Default::default() };
                if theme::choice_row(ui, row).clicked() {
                    self.edit(None);
                }
            }
            let mut any = false;
            for pinned in [true, false] {
                let shown: Vec<&Entry> = self
                    .files
                    .iter()
                    .filter(|e| self.saved.pins.contains(&e.name) == pinned && e.search.contains(&q))
                    .collect();
                if shown.is_empty() {
                    continue;
                }
                any = true;
                ui.add_space(theme::size::GAP);
                // one group needs no name
                if pinned || !self.saved.pins.is_empty() || self.saved.draft.is_some() {
                    theme::section_label(ui, if pinned { "Pinned" } else { "Recent" });
                }
                theme::list(ui, |ui| {
                    for e in shown {
                        let changed = e.modified.and_then(|t| t.elapsed().ok()).map(|age| ago(age.as_secs()));
                        let row = theme::Row {
                            glyph: icon::NOTE,
                            name: &e.name,
                            detail: changed.as_deref().unwrap_or_default(),
                            right: &done_of(e.progress),
                            selected: false,
                        };
                        let row = theme::list_row(ui, row, |ui| {
                            if pin(ui, pinned) {
                                toggle = Some(e.name.clone());
                            }
                        });
                        if row.clicked() {
                            self.page = Page::Read(e.name.clone());
                        }
                    }
                });
            }
            if !any {
                ui.label(theme::caption(
                    ui,
                    match (q.is_empty(), docs.folder()) {
                        (false, _) => "No matching notes.",
                        (true, Some(_)) => "Start a note or add a Markdown file to this game’s folder.",
                        (true, None) => "Start a note, or ask in AI Chat for one.",
                    },
                ));
            }
        });
        if let Some(n) = toggle {
            self.toggle_pin(docs, n)
        }
    }

    /// Asks for a folder and copies notes from or to it, off the window's thread.
    fn transfer(&mut self, docs: &Docs, copy: impl FnOnce(&Docs, &Path) -> Result<String, String> + Send + 'static) {
        let (tx, rx) = channel();
        let docs = docs.clone();
        self.transfer = Some(rx);
        self.notice = None;
        crate::platform::desktop::choose_folder(&crate::cli::home(), move |folder| {
            let _ = tx.send(copy(&docs, &folder));
        });
    }

    fn poll_transfer(&mut self, ui: &mut Ui) {
        match self.transfer.as_ref().map(|rx| rx.try_recv()) {
            None | Some(Err(TryRecvError::Empty)) => {}
            Some(result) => {
                self.transfer = None;
                self.polled = None;
                match result {
                    Ok(Ok(done)) => self.notice = Some(done),
                    Ok(Err(e)) => self.error = Some(e),
                    // no folder was chosen
                    Err(_) => {}
                }
            }
        }
        if let Some(notice) = &self.notice {
            ui.label(theme::caption(ui, notice));
        }
    }

    fn toggle_pin(&mut self, docs: &Docs, name: String) {
        if !self.saved.pins.remove(&name) {
            self.saved.pins.insert(name);
        }
        self.persist(docs)
    }

    fn reader(&mut self, ui: &mut Ui, docs: &Docs, name: String, open: &mut Option<(String, f32)>) {
        let Some(index) = self.files.iter().position(|e| e.name == name) else {
            self.page = Page::List;
            return;
        };
        let mut renamed = Edited::Open;
        ui.horizontal(|ui| {
            if let Some(to) = &mut self.rename {
                renamed = name_row(ui, to, &mut self.focus_rename, true, theme::size::CONTROL);
                return;
            }
            match theme::level_title(ui, Some("All notes"), &name, true, 160.0) {
                Some(TitleClick::Back) => self.page = Page::List,
                Some(TitleClick::Rename) => {
                    self.rename = Some(name.clone());
                    self.focus_rename = true;
                }
                None => {}
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                theme::icon_menu(ui, icon::MORE, "More", |ui| {
                    ui.set_min_width(180.0);
                    if docs.folder().is_none()
                        && crate::platform::desktop::FOLDER_DIALOG
                        && theme::menu_item(ui, true, "Export as .md…").clicked()
                    {
                        let name = name.clone();
                        self.transfer(docs, move |docs, to| {
                            docs.export(to, Some(&name)).map(|_| format!("{name} exported."))
                        });
                        ui.close();
                    }
                    if theme::menu_item(ui, true, "Delete").clicked() {
                        self.deleting = true;
                        ui.close();
                    }
                });
                if theme::ghost(ui, true, "Edit").clicked() {
                    if self.saved.draft.is_some() {
                        self.error = Some("Resume or discard your draft in Notes first.".into());
                    } else {
                        let body = self.files[index].text.clone();
                        self.edit(Some(Draft {
                            original: Some((name.clone(), body.clone())),
                            title: name.clone(),
                            body,
                        }));
                    }
                }
                if pin(ui, self.saved.pins.contains(&name)) {
                    self.toggle_pin(docs, name.clone())
                }
            });
        });
        if self.deleting
            && let Some(yes) = theme::confirm(
                ui.ctx(),
                &format!("Delete “{name}”?"),
                &crate::platform::files::deleted_goes(),
                "Delete",
            )
        {
            self.deleting = false;
            if yes {
                match docs.delete(&name) {
                    Ok(()) => {
                        self.saved.pins.remove(&name);
                        self.persist(docs);
                        self.page = Page::List;
                        self.polled = None;
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        if self.page != Page::Read(name.clone()) {
            self.rename = None;
            self.deleting = false;
            return;
        }
        if let Some(to) = &mut self.rename {
            if renamed == Edited::Saved {
                match docs.rename(&name, to) {
                    Ok(to) => {
                        if self.saved.pins.remove(&name) {
                            self.saved.pins.insert(to.clone());
                            self.persist(docs);
                        }
                        self.rename = None;
                        self.error = None;
                        self.page = Page::Read(to);
                        self.polled = None;
                        return;
                    }
                    Err(e) => {
                        self.error = Some(e);
                        self.focus_rename = true;
                    }
                }
            } else if renamed == Edited::Left {
                self.rename = None;
                self.error = None;
            }
        }
        let entry = &self.files[index];
        theme::panel_scroll(ui, ("read", &name), None, |ui| {
            let first = entry.text.lines().next().unwrap_or_default();
            let heading = first.trim_start_matches('#');
            let body = if (1..=6).contains(&(first.len() - heading.len()))
                && heading.starts_with(' ')
                && heading.trim() == name
            {
                entry.text[first.len()..].trim_start_matches(['\r', '\n'])
            } else {
                &entry.text
            };
            progress(ui, entry.progress);
            if let Some(updated) = self.markdown.render(ui, body, true, open) {
                let prefix = &entry.text[..entry.text.len() - body.len()];
                if let Err(e) = docs.replace_unchanged(&name, &entry.text, &format!("{prefix}{updated}")) {
                    self.error = Some(e);
                }
                self.polled = None;
            }
        });
    }

    fn editor(&mut self, ui: &mut Ui, docs: &Docs, open: &mut Option<(String, f32)>) {
        let Some(d) = &mut self.saved.draft else {
            self.page = Page::List;
            return;
        };
        let mut changed = false;
        let mut leave = false;
        let mut discard = false;
        let mut save = false;
        let existing = d.original.is_some();
        ui.horizontal(|ui| {
            let title = if existing { d.title.as_str() } else { "New note" };
            leave = theme::level_title(ui, Some("All notes; the draft is kept"), title, false, 190.0).is_some();
            if self.confirm_discard {
                discard = theme::destructive(ui, true, "Discard draft").clicked();
                if theme::ghost(ui, true, "Keep").clicked() {
                    self.confirm_discard = false
                }
            } else {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let ready = !d.title.trim().is_empty() || !d.body.trim().is_empty();
                    save = theme::primary(ui, ready, "Save").clicked()
                        || (ready && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)));
                    if theme::ghost(ui, true, "Cancel").clicked() {
                        self.confirm_discard = true;
                    }
                });
            }
        });
        if existing {
            ui.horizontal(|ui| {
                if theme::ghost(ui, true, "Save as copy").clicked() {
                    d.original = None;
                    d.title = docs.free_name(&d.title);
                    changed = true;
                }
            });
        } else {
            let title = ui.add(
                theme::field(&mut d.title, theme::size::FORM)
                    .hint_text("Title (optional)")
                    .desired_width(f32::INFINITY)
                    .id_salt(("title", self.editor_id)),
            );
            changed |= title.changed();
            if title.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                self.preview = false;
                self.focus = true;
            }
        }
        ui.horizontal(|ui| {
            if theme::segmented(ui, &mut self.preview, &[(false, "Write"), (true, "Preview")]) {
                self.focus = !self.preview;
            }
            if self.error.is_none() && (!d.body.is_empty() || !d.title.is_empty()) {
                ui.label(theme::caption(ui, "Draft"));
            }
        });
        if self.preview {
            theme::panel_scroll(ui, ("preview", self.editor_id), None, |ui| {
                self.markdown.render(ui, &d.body, false, open);
            });
        } else {
            changed |= write(ui, &mut d.body, self.editor_id, &mut self.focus);
        }
        let blank = d.original.is_none() && d.title.trim().is_empty() && d.body.trim().is_empty();
        if save {
            match d.save(docs) {
                Ok(name) => {
                    self.page = Page::Read(name);
                    self.polled = None;
                    self.error = None;
                    self.saved.draft = None;
                    changed = true;
                }
                Err(e) => self.error = Some(e),
            }
        } else if leave || discard {
            if discard || blank || d.original.as_ref().is_some_and(|(_, text)| text == &d.body) {
                self.saved.draft = None;
            }
            self.error = None;
            self.page = Page::List;
            changed = true;
        }
        if changed {
            self.persist(docs)
        }
    }
}

fn pin(ui: &mut Ui, pinned: bool) -> bool {
    theme::icon_toggle(ui, icon::STAR, if pinned { "Unpin" } else { "Pin" }, pinned).clicked()
}

/// "1 / 3" for a checklist, nothing for other notes.
pub(crate) fn done_of((done, total): (usize, usize)) -> String {
    if total > 0 { format!("{done} / {total}") } else { String::new() }
}

fn progress(ui: &mut Ui, (done, total): (usize, usize)) {
    if total > 0 {
        theme::progress(ui, done, total);
    }
}

#[derive(Default)]
pub(crate) struct MarkdownView {
    source: String,
    /// The source with its bare addresses as links: what is drawn
    shown: String,
    cache: CommonMarkCache,
}
impl MarkdownView {
    pub(super) fn render(
        &mut self,
        ui: &mut Ui,
        text: &str,
        interactive: bool,
        open: &mut Option<(String, f32)>,
    ) -> Option<String> {
        // Intercept every destination, including references and disallowed schemes. The viewer
        // must never fall through to the operating system's URL handler for document links.
        if self.source != text {
            self.source = text.to_owned();
            self.shown = link_addresses(text);
            self.cache.link_hooks_clear();
            for event in markdown(&self.shown) {
                if let pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. }) = event {
                    self.cache.add_link_hook(dest_url.into_string());
                }
            }
        }
        let cache = &mut self.cache;
        ui.style_mut().text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(theme::size::TITLE));
        // The checkbox is as tall as the text, so a line's bullet, checkbox, words and links line up.
        ui.spacing_mut().interact_size.y = ui.text_style_height(&egui::TextStyle::Body);
        let before = interactive.then(|| self.shown.clone());
        let previous = ui.ctx().output(|o| o.commands.len());

        let viewer = CommonMarkViewer::new().indentation_spaces(2);
        if interactive {
            viewer.show_mut(ui, cache, &mut self.shown);
        } else {
            viewer.show(ui, cache, &self.shown);
        }
        ui.ctx().output_mut(|o| {
            let mut index = 0;
            o.commands.retain(|c| {
                index += 1;
                index <= previous || !matches!(c, egui::OutputCommand::OpenUrl(_))
            });
        });
        for (url, clicked) in cache.link_hooks() {
            if *clicked && let Some(url) = web_address(url) {
                *open = Some((url.to_owned(), 0.));
            }
        }
        // The drawn text has the source's tasks in the same order, so a tick is carried over by its number.
        let before = before.filter(|b| *b != self.shown)?;
        let item = tasks(&before).zip(tasks(&self.shown)).position(|((_, was), (_, now))| was != now)?;
        self.source.clear();
        tick(text, item, None).map(|(text, _)| text)
    }
}

const TOOLS: [(&str, &str, &str, &str); 9] = [
    (icon::TEXT_H, "Heading", "## ", ""),
    (icon::TEXT_B, "Bold", "**", "**"),
    (icon::TEXT_I, "Italic", "*", "*"),
    (icon::TASKS, "Task", "- [ ] ", ""),
    (icon::LIST_NUMBERS, "List", "1. ", ""),
    (icon::QUOTES, "Quote", "> ", ""),
    (icon::TABLE, "Table", "\n| Item | Count |\n| --- | --- |\n| ", " | 1 |\n"),
    (icon::LINK, "Link", "[", "](https://)"),
    (icon::CODE, "Code", "`", "`"),
];

/// egui cursor offsets count characters, including for non-ASCII selections.
fn format_selection(text: &mut String, range: std::ops::Range<usize>, tool: usize) -> egui::text::CCursorRange {
    let (_, label, pre, post) = TOOLS[tool];
    let byte = |i| text.char_indices().nth(i).map_or(text.len(), |(offset, _)| offset);
    let start = byte(range.start);
    let end = byte(range.end);
    let words = if start == end { label } else { &text[start..end] };
    let line = post.is_empty() && start != 0 && !text[..start].ends_with('\n');
    let first = text[..start].chars().count() + usize::from(line) + pre.chars().count();
    let last = first + words.chars().count();
    text.replace_range(start..end, &format!("{}{pre}{words}{post}", if line { "\n" } else { "" }));
    egui::text::CCursorRange::two(egui::text::CCursor::new(first), egui::text::CCursor::new(last))
}

fn write(ui: &mut Ui, body: &mut String, serial: u64, focus: &mut bool) -> bool {
    let id = ui.make_persistent_id(("markdown", serial));
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 1.;
        for (i, (glyph, tip, _, _)) in TOOLS.iter().enumerate() {
            if theme::icon_button(ui, glyph, tip).clicked() {
                let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
                let end = body.chars().count();
                let range = state.cursor.char_range().map_or(end..end, |c| {
                    let r = c.as_sorted_char_range();
                    r.start.0..r.end.0
                });
                state.cursor.set_char_range(Some(format_selection(body, range, i)));
                state.store(ui.ctx(), id);
                *focus = true;
                changed = true;
            }
        }
    });
    let height = ui.available_height().max(48.);
    egui::ScrollArea::vertical().id_salt(("write", serial)).show(ui, |ui| {
        let r = ui.add(theme::text_area(body, height - theme::size::GAP).id(id).hint_text("Write a note…"));
        if std::mem::take(focus) {
            r.request_focus();
        }
        changed |= r.changed();
    });
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toolbar_wraps_korean_selection() {
        let mut s = "보스 공략!".to_string();
        let range = format_selection(&mut s, 3..5, 1);
        assert_eq!(s, "보스 **공략**!");
        assert_eq!(range.as_sorted_char_range().start.0, 5);
        format_selection(&mut s, 10..10, 3);
        assert!(s.ends_with("\n- [ ] Task"));
    }

    #[test]
    fn note_links_stay_in_the_guide() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h = Harness::builder().with_accessibility_check(false).build_ui_state(
            |ui, (view, open): &mut (MarkdownView, Option<(String, f32)>)| {
                view.render(ui, "[unsafe](file:///tmp/local) [guide](https://example.com/)", true, open);
                assert!(!ui.ctx().output(|o| o.commands.iter().any(|c| matches!(c, egui::OutputCommand::OpenUrl(_)))));
            },
            (MarkdownView::default(), None),
        );
        h.run_steps(3);
        h.get_by_label("unsafe").click();
        h.run_steps(3);
        assert!(h.state().1.is_none());
        h.get_by_label("guide").click();
        h.run_steps(3);
        assert_eq!(h.state().1.as_ref().unwrap().0, "https://example.com/");
    }

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("psconnector-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        root
    }

    fn panel(root: PathBuf) -> egui_kittest::Harness<'static, (super::super::GuidePanel, Guide)> {
        use super::super::{GuidePanel, Tab, attached};
        use crate::guide::{Profiles, Source};
        let mut g = Guide::new(Profiles::at(root), false);
        g.set_game("Game", Source::Player, 1.);
        egui_kittest::Harness::builder()
            .with_size(egui::vec2(940., 740.))
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, (panel, g): &mut (GuidePanel, Guide)| {
                    attached(ui, panel, g);
                },
                (GuidePanel { tab: Tab::Notes, ..Default::default() }, g),
            )
    }

    #[test]
    fn an_ai_write_during_an_edit_does_not_change_the_note_shown_after_it() {
        use egui_kittest::kittest::Queryable;
        let root = root("ai-write");
        let mut h = panel(root.clone());
        let docs = h.state().1.docs().unwrap();
        for (leave, shown) in
            [("Save".to_owned(), Page::Read("Mine".into())), (icon::ARROW_LEFT.to_owned(), Page::List)]
        {
            h.state_mut().0.notebook = Notebook::default();
            h.run_steps(3);
            h.get_by_label(&format!("{} New note", icon::PLUS)).click();
            h.run_steps(4);
            h.event(egui::Event::Text("Mine".into()));
            h.run_steps(3);
            docs.write("AI", "other").unwrap();
            h.state_mut().1.written_by_ai("AI");
            h.run_steps(2);
            h.get_all_by_label(&leave).last().unwrap().click();
            h.run_steps(6);
            assert!(h.state().0.notebook.page == shown, "after {leave}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_name_can_be_cleared_while_renaming() {
        use egui_kittest::kittest::Queryable;
        let root = root("rename");
        let mut h = panel(root.clone());
        let docs = h.state().1.docs().unwrap();
        docs.write("Old", "text").unwrap();
        h.state_mut().0.notebook = Notebook::default();
        h.run_steps(3);
        h.get_by_label_contains("Old").click();
        h.run_steps(4);
        assert!(h.state().0.notebook.page == Page::Read("Old".into()));
        h.get_all_by_label(icon::PENCIL).last().unwrap().click();
        h.run_steps(4);
        for _ in 0..3 {
            h.key_press(egui::Key::End);
            h.key_press(egui::Key::Backspace);
            h.run_steps(2);
        }
        h.event(egui::Event::Text("New".into()));
        h.run_steps(2);
        h.get_by_label(icon::CHECK).click();
        h.run_steps(4);
        assert_eq!(docs.list(), ["New"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn bare_addresses_are_links_and_ticks_reach_the_source() {
        use egui_kittest::{Harness, kittest::Queryable};
        type State = (MarkdownView, Option<(String, f32)>, String);
        let text = "참고: https://a.test/영웅_하늘의_궤적.\n\n- [ ] one\n- [ ] two https://b.test/x\n";
        let fonts = |ctx: &egui::Context| {
            crate::app::setup_fonts(ctx);
            theme::apply(ctx);
        };
        let mut h = Harness::builder().with_accessibility_check(false).with_context_setup(fonts).build_ui_state(
            |ui, (view, open, text): &mut State| {
                if let Some(new) = view.render(ui, &text.clone(), true, open) {
                    *text = new;
                }
            },
            (MarkdownView::default(), None, text.to_owned()),
        );
        h.run_steps(3);
        h.get_by_label("https://a.test/영웅_하늘의_궤적").click();
        h.run_steps(3);
        assert_eq!(h.state().1.as_ref().unwrap().0, "https://a.test/영웅_하늘의_궤적");
        h.get_all_by_role(egui::accesskit::Role::CheckBox).nth(1).unwrap().click();
        h.run_steps(3);
        assert_eq!(h.state().2, text.replace("[ ] two", "[x] two"));
        // one line: the text, the checkbox and the link share their centre
        let y = |r: egui::Rect| r.center().y;
        let link = y(h.get_by_label("https://b.test/x").rect());
        let tick = y(h.get_all_by_role(egui::accesskit::Role::CheckBox).nth(1).unwrap().rect());
        assert!((link - tick).abs() < 2., "link {link}, checkbox {tick}");
    }

    #[test]
    fn notebook_flow() {
        use super::super::{GuidePanel, Tab, attached};
        use crate::guide::{Profiles, Source};
        use egui_kittest::{Harness, kittest::Queryable};
        let root = std::env::temp_dir().join(format!("psconnector-flow-{}", std::process::id()));
        let mut g = Guide::new(Profiles::at(root.clone()), false);
        g.set_game("하늘의 궤적 the 1st", Source::Player, 1.);
        let docs = g.docs().unwrap();
        let mut h = Harness::builder()
            .with_size(egui::vec2(940., 740.))
            .with_theme(egui::Theme::Dark)
            .with_accessibility_check(false)
            .with_context_setup(|ctx| {
                crate::app::setup_fonts(ctx);
                theme::apply(ctx);
            })
            .build_ui_state(
                |ui, (panel, g): &mut (GuidePanel, Guide)| {
                    attached(ui, panel, g);
                },
                (GuidePanel { tab: Tab::Notes, compact: true, ..Default::default() }, g),
            );
        h.run_steps(3);
        h.get_by_label(&format!("{} New note", icon::PLUS)).click();
        h.run_steps(4);
        let body = "## 진행 순서\n\n- [x] 장비 정비\n- [ ] **회복약** 구입\n\n> 출발하기 전에 장비를 확인하세요.\n\n| 아이템 | 수량 |\n|---|---|\n|회복약|5개|";
        h.event(egui::Event::Text(body.into()));
        h.run_steps(3);
        assert_eq!(docs.notebook().unwrap().draft.unwrap().body, body);
        assert!(docs.list().is_empty());
        shot(&mut h, "write");
        h.get_all_by_label(icon::ARROW_LEFT).last().unwrap().click();
        h.run_steps(4);
        h.state_mut().0.notebook = Notebook::default();
        h.run_steps(4);
        h.get_by_label("Resume").click();
        h.run_steps(4);
        assert_eq!(h.state().0.notebook.saved.draft.as_ref().unwrap().body, body);
        h.get_by_label("Preview").click();
        h.run_steps(4);
        assert!(h.state().0.notebook.preview);
        shot(&mut h, "preview");
        h.get_by_label("Save").click();
        h.run_steps(4);
        assert_eq!(docs.read("진행 순서").unwrap(), body);
        assert!(docs.notebook().unwrap().draft.is_none());
        assert_eq!(h.state().0.notebook.files[0].progress, (1, 2));
        shot(&mut h, "read");
        h.get_all_by_role(egui::accesskit::Role::CheckBox).nth(1).unwrap().click();
        h.run_steps(4);
        assert_eq!(docs.read("진행 순서").unwrap(), body.replace("[ ]", "[x]"));
        assert_eq!(h.state().0.notebook.files[0].progress, (2, 2));
        h.get_by_label(icon::STAR).click();
        h.run_steps(4);
        assert!(docs.notebook().unwrap().pins.contains("진행 순서"));
        h.get_all_by_label(icon::ARROW_LEFT).last().unwrap().click();
        h.run_steps(4);
        assert!(h.state().0.notebook.page == Page::List);
        shot(&mut h, "list");
        h.ctx.set_theme(egui::ThemePreference::Light);
        h.state_mut().0.compact = false;
        h.state_mut().0.width = 420.;
        h.run_steps(4);
        h.get_by_label_contains("진행 순서").click();
        h.run_steps(4);
        shot(&mut h, "light");
        h.get_by_label("Edit").click();
        h.run_steps(4);
        docs.write("AI", "Another document").unwrap();
        h.state_mut().1.written_by_ai("AI");
        h.run_steps(4);
        assert!(h.state().0.notebook.page == Page::Edit);
        std::fs::remove_dir_all(root).unwrap();
    }

    fn shot(h: &mut egui_kittest::Harness<'_, (super::super::GuidePanel, Guide)>, name: &str) {
        if std::env::var_os("NOTES_SHOTS").is_some() {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.working/native-notes");
            std::fs::create_dir_all(&dir).unwrap();
            h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
        }
    }
}
