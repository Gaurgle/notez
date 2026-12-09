//! The editor pane: `e` on a note edits it beside the tree, as pane 2, with
//! the preview showing the buffer live as pane 3.
//!
//! The text and the keys are a [`VimEdit`], a vim-style modal buffer. This
//! file owns what is around it: the file on disk, the save and leave rules,
//! the drawing (line numbers, soft wrap, selection, cursor) and the footer.
//! The three panes' geometry is `tui::edit_panes`.
//!
//! Unsaved changes are never dropped silently: `:q` refuses, and `q`,
//! Ctrl-c and opening another file ask to save, discard or keep editing.
//! A file that is not UTF-8 text is refused, since saving it back would
//! rewrite its bytes.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use crossterm::cursor::SetCursorStyle;
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Padding};
use ratatui::Frame;

use super::preview::Preview;
use crate::tui::edit_panes::{EditPane, EditPanes};
use crate::tui::theme;
use crate::tui::vim_edit::{Action, FocusMove, Mode, Pos, Resize, VimEdit};

/// Lines one wheel notch moves the editor's cursor.
const WHEEL_LINES: isize = 3;

/// Columns a tab character is drawn as.
const TAB_COLS: usize = 4;

/// Where the editor goes once the buffer is saved or given up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Leave {
    /// Close the pane.
    Close,
    /// Close the pane and quit the browser.
    Quit,
    /// Close the pane and edit this file in its place.
    Open(PathBuf),
}

/// What a key did to the editor, for the event loop to act on.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct EditorOutcome {
    /// The pane closed: drop the editor.
    pub close: bool,
    /// Quit the browser; set only with `close`.
    pub quit: bool,
    /// Edit this file next; set only with `close`.
    pub open: Option<PathBuf>,
    /// A save ran: its result, an error message on failure.
    pub saved: Option<Result<(), String>>,
    /// A message for the footer: a refused command, a failed search.
    pub message: Option<String>,
    /// Move the pane focus.
    pub focus: Option<FocusMove>,
    /// Move the editor's right border.
    pub resize: Option<Resize>,
}

impl EditorOutcome {
    /// Nothing but `message` for the footer.
    pub(super) fn message(message: &str) -> Self {
        Self {
            message: Some(message.to_string()),
            ..Default::default()
        }
    }
}

/// The terminal's cursor shape: a bar while typing in insert mode, the
/// user's own shape otherwise, and always again once the editor is gone.
#[derive(Debug, Default)]
struct BarCursor(bool);

impl BarCursor {
    fn set(&mut self, bar: bool) {
        if self.0 == bar {
            return;
        }
        self.0 = bar;
        let style = if bar {
            SetCursorStyle::SteadyBar
        } else {
            SetCursorStyle::DefaultUserShape
        };
        let mut out = std::io::stdout();
        // A terminal that ignores the request keeps its own cursor shape.
        let _ = crossterm::execute!(out, style);
        let _ = out.flush();
    }
}

impl Drop for BarCursor {
    fn drop(&mut self) {
        self.set(false);
    }
}

/// One drawn row of the text: buffer line `row`, characters `start..end`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RowSpan {
    row: usize,
    start: usize,
    end: usize,
}

/// What the last draw showed, for scrolling and for mouse clicks.
#[derive(Debug, Default)]
struct View {
    /// The first buffer line shown.
    top: usize,
    /// Wrapped rows of `top` scrolled off, for a line taller than the pane.
    skip: usize,
    /// Where the text was drawn, without the gutter.
    text: Rect,
    /// The drawn rows, top down from `text.y`.
    rows: Vec<RowSpan>,
    /// Where the `vim` / `plain` label was drawn; empty when it was not.
    keys_label: Rect,
}

mod keys;
pub(super) use keys::EditorKeys;

/// An open editor pane on one file.
pub(super) struct Editor {
    path: PathBuf,
    vim: VimEdit,
    /// The text as last read or saved, joined without a final newline, to
    /// tell whether the buffer has unsaved changes.
    saved: String,
    /// The file ended with a newline; saving keeps it that way.
    final_newline: bool,
    /// The leave prompt is showing: save, discard or keep editing, and
    /// where to go after the first two.
    confirming: Option<Leave>,
    /// The preview of the buffer, with the width and buffer revision it
    /// was built for.
    preview: Option<(u16, u64, Vec<Line<'static>>)>,
    view: View,
    /// The cursor line the preview last followed.
    followed: Option<usize>,
    bar_cursor: BarCursor,
}

impl Editor {
    /// Open `path` for editing. Refused, with the message to show, when it
    /// cannot be read as UTF-8 text.
    pub(super) fn open(path: &Path) -> Result<Self, String> {
        let content = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot edit {}: {e}", file_name(path)))?;
        let vim = VimEdit::new(&content);
        Ok(Self {
            path: path.to_path_buf(),
            saved: vim.text(),
            vim,
            final_newline: content.ends_with('\n'),
            confirming: None,
            preview: None,
            view: View::default(),
            followed: None,
            bar_cursor: BarCursor::default(),
        })
    }

    pub(super) fn path(&self) -> &Path {
        &self.path
    }

    /// The buffer differs from the file as last read or saved.
    pub(super) fn is_modified(&self) -> bool {
        self.vim.text() != self.saved
    }

    /// The leave prompt is showing.
    pub(super) fn confirming(&self) -> bool {
        self.confirming.is_some()
    }

    /// Write the buffer to the file.
    fn save(&mut self) -> Result<(), String> {
        let mut text = self.vim.text();
        if self.final_newline {
            text.push('\n');
        }
        std::fs::write(&self.path, text).map_err(|e| format!("save failed: {e}"))?;
        self.saved = self.vim.text();
        Ok(())
    }

    /// The outcome that carries out `leave`.
    fn left(leave: Leave) -> EditorOutcome {
        EditorOutcome {
            close: true,
            quit: leave == Leave::Quit,
            open: match leave {
                Leave::Open(path) => Some(path),
                _ => None,
            },
            ..Default::default()
        }
    }

    /// Leave the pane: at once when nothing is unsaved, otherwise the leave
    /// prompt asks first and `leave` waits for its answer.
    pub(super) fn request_leave(&mut self, leave: Leave) -> EditorOutcome {
        if self.is_modified() {
            self.confirming = Some(leave);
            return EditorOutcome::default();
        }
        Self::left(leave)
    }

    /// A key on the leave prompt: `s` or `y` saves and leaves, `d` or `n`
    /// leaves without saving, Esc keeps editing. Anything else does nothing.
    fn confirm_key(&mut self, code: KeyCode) -> EditorOutcome {
        match code {
            KeyCode::Char('s' | 'y') => {
                let saved = self.save();
                let leave = self.confirming.take().expect("the prompt is showing");
                let mut outcome = if saved.is_ok() {
                    Self::left(leave)
                } else {
                    EditorOutcome::default()
                };
                outcome.saved = Some(saved);
                outcome
            }
            KeyCode::Char('d' | 'n') => {
                Self::left(self.confirming.take().expect("the prompt is showing"))
            }
            KeyCode::Esc => {
                self.confirming = None;
                EditorOutcome::default()
            }
            _ => EditorOutcome::default(),
        }
    }

    /// Handle one key press. `copy` puts a yank on the system clipboard; a
    /// failure there is ignored, since `p` still has the text.
    pub(super) fn handle_key(
        &mut self,
        key: KeyEvent,
        copy: &mut dyn FnMut(&str) -> anyhow::Result<()>,
    ) -> EditorOutcome {
        if self.confirming.is_some() {
            return self.confirm_key(key.code);
        }
        let mut outcome = match self.vim.handle_key(key) {
            Action::None => EditorOutcome::default(),
            Action::Write => EditorOutcome {
                saved: Some(self.save()),
                ..Default::default()
            },
            Action::WriteQuit => {
                let saved = self.save();
                EditorOutcome {
                    close: saved.is_ok(),
                    saved: Some(saved),
                    ..Default::default()
                }
            }
            Action::Quit if self.is_modified() => EditorOutcome {
                message: Some("unsaved changes: :w saves, :q! discards".to_string()),
                ..Default::default()
            },
            Action::Quit | Action::ForceQuit => Self::left(Leave::Close),
            Action::Leave => self.request_leave(Leave::Close),
            Action::Interrupt => self.request_leave(Leave::Quit),
            Action::Focus(focus) => EditorOutcome {
                focus: Some(focus),
                ..Default::default()
            },
            Action::Resize(resize) => EditorOutcome {
                resize: Some(resize),
                ..Default::default()
            },
            Action::ToggleKeys => EditorOutcome::message(&self.toggle_keys()),
        };
        if let Some(text) = self.vim.take_yank() {
            let _ = copy(&text);
        }
        if outcome.message.is_none() {
            outcome.message = self.vim.take_message();
        }
        outcome
    }

    /// One wheel notch over the editor: the cursor moves, and the text
    /// scrolls to keep it in sight.
    pub(super) fn scroll(&mut self, down: bool) {
        self.vim
            .scroll_lines(if down { WHEEL_LINES } else { -WHEEL_LINES });
    }

    /// A click at screen cell (`x`, `y`): the cursor goes to the character
    /// drawn there, or to the end of its row.
    pub(super) fn click(&mut self, x: u16, y: u16) {
        if self.click_keys_label(x, y) {
            return;
        }
        let text = self.view.text;
        if y < text.y {
            return;
        }
        let Some(span) = self.view.rows.get(usize::from(y - text.y)).copied() else {
            return;
        };
        let wanted = usize::from(x.saturating_sub(text.x));
        let mut col = span.start;
        let mut used = 0;
        for c in self.vim.lines()[span.row]
            .chars()
            .skip(span.start)
            .take(span.end - span.start)
        {
            used += char_cols(c);
            if used > wanted {
                break;
            }
            col += 1;
        }
        self.vim.set_cursor(Pos::new(span.row, col));
    }

    /// The preview of the buffer `width` columns wide, as the preview pane
    /// would draw the file with this content. Rebuilt only after an edit or
    /// a resize.
    pub(super) fn preview_lines(&mut self, preview: &Preview, width: u16) -> &[Line<'static>] {
        let revision = self.vim.revision();
        if self
            .preview
            .as_ref()
            .is_none_or(|(w, r, _)| *w != width || *r != revision)
        {
            let lines = preview.buffer_lines(&self.path, &self.vim.text(), width);
            self.preview = Some((width, revision, lines));
        }
        &self.preview.as_ref().expect("built above").2
    }

    /// `follow_scroll` for the preview pane as it is drawn: `width` columns
    /// and `height` rows inside its border.
    pub(super) fn follow_preview(
        &mut self,
        preview: &Preview,
        width: u16,
        height: u16,
    ) -> Option<u16> {
        let lines = self.preview_lines(preview, width).len();
        let max = u16::try_from(lines)
            .unwrap_or(u16::MAX)
            .saturating_sub(height);
        self.follow_scroll(max)
    }

    /// `e` or Enter on `path` in the tree while this editor is open: back
    /// to the editor when it is this file, a message when it cannot be
    /// edited, otherwise a leave for it that asks about unsaved changes.
    pub(super) fn switch_to(&mut self, path: PathBuf, panes: &mut EditPanes) -> EditorOutcome {
        if path == self.path {
            panes.focus = EditPane::Editor;
            return EditorOutcome::default();
        }
        match Editor::open(&path) {
            Ok(_) => self.request_leave(Leave::Open(path)),
            Err(message) => EditorOutcome::message(&message),
        }
    }

    /// Where the preview should scroll so it follows the cursor: the same
    /// share of `max` (the preview's last scroll offset) as the cursor's
    /// line is of the buffer. `None` until the cursor changes line, so a
    /// preview scrolled by hand stays put meanwhile.
    pub(super) fn follow_scroll(&mut self, max: u16) -> Option<u16> {
        let row = self.vim.cursor().row;
        if self.followed == Some(row) {
            return None;
        }
        self.followed = Some(row);
        let last = self.vim.lines().len().saturating_sub(1).max(1);
        Some(((row * usize::from(max) + last / 2) / last).min(usize::from(max)) as u16)
    }

    /// Ask the terminal for a bar cursor while typing in insert mode with
    /// the pane focused, and for its own shape otherwise. Called after each
    /// draw; the shape is also restored when the editor is dropped.
    pub(super) fn sync_cursor_shape(&mut self, focused: bool) {
        let typing = focused && self.confirming.is_none() && self.vim.mode() == Mode::Insert;
        self.bar_cursor.set(typing);
    }
}

/// The badge and cursor colour of `mode`.
fn mode_color(mode: Mode) -> Color {
    match mode {
        Mode::Normal => theme::LAVENDER,
        Mode::Insert => theme::GREEN,
        Mode::Visual | Mode::VisualLine => theme::MAUVE,
        Mode::Command => theme::PEACH,
        Mode::Search => theme::YELLOW,
    }
}

/// A status badge: `label` in bold on `color`.
fn badge(label: &str, color: Color) -> Span<'static> {
    Span::styled(
        format!(" {label} "),
        Style::default()
            .fg(theme::BASE)
            .bg(color)
            .add_modifier(Modifier::BOLD),
    )
}

/// Columns `c` takes when drawn.
fn char_cols(c: char) -> usize {
    if c == '\t' {
        TAB_COLS
    } else if c.is_ascii() {
        usize::from(!c.is_ascii_control())
    } else {
        let mut bytes = [0u8; 4];
        Span::raw(&*c.encode_utf8(&mut bytes)).width()
    }
}

/// The character ranges of the rows `line` wraps into at `width` columns.
/// A row breaks after its last whitespace when it has any, so words stay
/// whole; a word wider than the row breaks where it must. Always at least
/// one row, and a row holds at least one character.
fn wrap(line: &str, width: usize) -> Vec<(usize, usize)> {
    let cells: Vec<(usize, bool)> = line
        .chars()
        .map(|c| (char_cols(c), c.is_whitespace()))
        .collect();
    let mut rows = Vec::new();
    let mut start = 0;
    let mut used = 0;
    // Just past the last whitespace of the row being filled.
    let mut after_space = None;
    for (i, &(cols, space)) in cells.iter().enumerate() {
        // One space may hang past the width, in the column kept free for
        // the cursor, so the next row does not start with it.
        let hangs = space && cols == 1 && used == width && i + 1 < cells.len();
        if used + cols > width && i > start && !hangs {
            let end = match after_space {
                Some(at) if at > start && !space => at,
                _ => i,
            };
            rows.push((start, end));
            start = end;
            used = cells[end..i].iter().map(|cell| cell.0).sum();
            after_space = None;
        }
        used += cols;
        if space {
            after_space = Some(i + 1);
        }
    }
    rows.push((start, cells.len()));
    rows
}

/// The index of the wrapped row of `rows` that holds column `col`; the
/// last row for a column at or past the end of the line.
fn row_of(rows: &[(usize, usize)], col: usize) -> usize {
    rows.iter()
        .position(|&(_, end)| col < end)
        .unwrap_or(rows.len() - 1)
}

impl Editor {
    /// Move the view so the cursor's row is one of the `height` rows drawn,
    /// with the text wrapped at `width` columns.
    fn scroll_to_cursor(&mut self, height: usize, width: usize) {
        let cursor = self.vim.cursor();
        let lines = self.vim.lines();
        let view = &mut self.view;
        view.top = view.top.min(lines.len() - 1);
        if cursor.row < view.top {
            view.top = cursor.row;
            view.skip = 0;
        }
        let counts: Vec<usize> = lines[view.top..=cursor.row]
            .iter()
            .map(|line| wrap(line, width).len())
            .collect();
        view.skip = view.skip.min(counts[0] - 1);
        let sub = row_of(&wrap(&lines[cursor.row], width), cursor.col);
        // Rows drawn above the cursor's row with the view as it is.
        let before: usize = counts[..counts.len() - 1].iter().sum();
        let mut above = (before + sub).saturating_sub(view.skip);
        let mut dropped = 0;
        while above >= height && dropped + 1 < counts.len() {
            above -= counts[dropped] - if dropped == 0 { view.skip } else { 0 };
            dropped += 1;
        }
        if dropped > 0 {
            view.top += dropped;
            view.skip = 0;
        }
        if view.top == cursor.row {
            if sub < view.skip {
                view.skip = sub;
            } else if sub - view.skip >= height {
                view.skip = sub + 1 - height;
            }
        }
    }

    /// The style of the character at `pos`: selected, a search match, or
    /// plain text.
    fn char_style(&self, pos: Pos, matches: &[(usize, usize)]) -> Style {
        let selected = self.vim.selection().is_some_and(|(from, to, lines)| {
            if lines {
                (from.row..=to.row).contains(&pos.row)
            } else {
                from <= pos && pos <= to
            }
        });
        let matched = matches.iter().any(|&(a, b)| (a..b).contains(&pos.col));
        let mut style = Style::default().fg(theme::TEXT);
        if matched {
            style = style.patch(theme::filter_match()).bg(theme::SURFACE0);
        }
        if selected {
            style = style.bg(theme::SURFACE);
        }
        style
    }

    /// The gutter of one drawn row: the line's distance from the cursor's
    /// line, the cursor's own line number on its line, blank on a wrapped
    /// continuation row.
    fn gutter(&self, span: RowSpan, width: usize, focused: bool) -> Span<'static> {
        let cursor = self.vim.cursor().row;
        if span.start > 0 {
            return Span::raw(" ".repeat(width + 1));
        }
        if span.row == cursor {
            let color = if focused {
                theme::LAVENDER
            } else {
                theme::OVERLAY
            };
            return Span::styled(
                format!("{:>width$} ", span.row + 1),
                Style::default().fg(color).add_modifier(Modifier::BOLD),
            );
        }
        Span::styled(
            format!("{:>width$} ", span.row.abs_diff(cursor)),
            Style::default().fg(theme::SURFACE2),
        )
    }

    /// One drawn row as a line: the gutter, then each character in its
    /// style. A selected line break shows as one selected cell.
    fn row_line(&self, span: RowSpan, gutter: usize, focused: bool) -> Line<'static> {
        let matches = self.vim.search_matches(span.row);
        let line = &self.vim.lines()[span.row];
        let mut spans = vec![self.gutter(span, gutter, focused)];
        for (offset, c) in line
            .chars()
            .skip(span.start)
            .take(span.end - span.start)
            .enumerate()
        {
            let style = self.char_style(Pos::new(span.row, span.start + offset), &matches);
            let text = if c == '\t' {
                " ".repeat(TAB_COLS)
            } else {
                c.to_string()
            };
            spans.push(Span::styled(text, style));
        }
        let at_end = span.end == line.chars().count();
        let break_selected = self.vim.selection().is_some_and(|(from, to, lines)| {
            if lines {
                (from.row..=to.row).contains(&span.row)
            } else {
                (from.row..to.row).contains(&span.row)
            }
        });
        if at_end && break_selected {
            spans.push(Span::styled(" ", Style::default().bg(theme::SURFACE)));
        }
        Line::from(spans)
    }

    /// The pane's block: its number, the file name, the `modified` marker,
    /// and the cursor's place on the bottom border.
    fn block(&self, focused: bool, area: Rect) -> Block<'static> {
        let mode = self.vim.mode();
        let label = usize::from(self.keys_label_rect(area).width);
        let title = self.title(focused, usize::from(area.width.saturating_sub(2)), label);
        let border = if !focused {
            theme::border()
        } else if matches!(mode, Mode::Insert | Mode::Command | Mode::Search) {
            theme::border_editing()
        } else {
            theme::border_focused()
        };
        let cursor = self.vim.cursor();
        let lines = self.vim.lines().len();
        let place = format!(
            " {}:{} \u{b7} {lines} {} ",
            cursor.row + 1,
            cursor.col + 1,
            if lines == 1 { "line" } else { "lines" },
        );
        let mut block = Block::default().title(title);
        if label > 0 {
            block = block.title(self.keys_label().right_aligned());
        }
        block
            .title_bottom(Line::from(Span::styled(place, theme::dimmed())).right_aligned())
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border)
            .padding(Padding::new(1, 1, 0, 0))
    }

    /// Draw the pane into `area`, over anything already there. `focused`
    /// lights its border and cursor.
    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect, focused: bool) {
        let block = self.block(focused, area);
        self.view.keys_label = self.keys_label_rect(area);
        let inner = block.inner(area);
        frame.render_widget(Clear, area);
        frame.render_widget(block, area);
        let gutter = self.vim.lines().len().to_string().len().max(2);
        let text_width = usize::from(inner.width).saturating_sub(gutter + 1);
        if text_width < 2 || inner.height == 0 {
            self.view.rows.clear();
            return;
        }
        // One column stays free for a cursor past the end of a full row.
        let wrap_width = text_width - 1;
        let height = usize::from(inner.height);
        self.vim.set_page(height);
        self.scroll_to_cursor(height, wrap_width);

        let mut rows = Vec::with_capacity(height);
        let mut skip = self.view.skip;
        for (row, line) in self.vim.lines().iter().enumerate().skip(self.view.top) {
            for (start, end) in wrap(line, wrap_width).into_iter().skip(skip) {
                rows.push(RowSpan { row, start, end });
            }
            skip = 0;
            if rows.len() >= height {
                break;
            }
        }
        rows.truncate(height);
        for (offset, span) in rows.iter().enumerate() {
            let line = self.row_line(*span, gutter, focused);
            let y = inner.y + offset as u16;
            frame.buffer_mut().set_line(inner.x, y, &line, inner.width);
        }
        // Past the last line, as vim marks it.
        for offset in rows.len()..height {
            let tilde = Span::styled("~", Style::default().fg(theme::SURFACE2));
            let y = inner.y + offset as u16;
            frame.buffer_mut().set_span(inner.x, y, &tilde, 1);
        }
        self.view.text = Rect {
            x: inner.x + gutter as u16 + 1,
            width: text_width as u16,
            ..inner
        };
        self.view.rows = rows;
        self.draw_cursor(frame, focused);
    }

    /// The screen cell of the cursor, when its row is drawn.
    fn cursor_cell(&self) -> Option<Position> {
        let cursor = self.vim.cursor();
        let line = &self.vim.lines()[cursor.row];
        let last = line.chars().count();
        let (offset, span) = self.view.rows.iter().enumerate().find(|(_, span)| {
            span.row == cursor.row
                && cursor.col >= span.start
                && (cursor.col < span.end || span.end == last)
        })?;
        let cols: usize = line
            .chars()
            .skip(span.start)
            .take(cursor.col - span.start)
            .map(char_cols)
            .sum();
        Some(Position {
            x: self.view.text.x + cols as u16,
            y: self.view.text.y + offset as u16,
        })
    }

    /// The cursor: the terminal's own (a bar, see `sync_cursor_shape`) in
    /// insert mode, a block in the mode's colour otherwise, and a grey
    /// block while the pane is not focused or a command is being typed.
    fn draw_cursor(&self, frame: &mut Frame, focused: bool) {
        let Some(at) = self.cursor_cell() else {
            return;
        };
        let mode = self.vim.mode();
        let active = focused && self.confirming.is_none();
        if active && mode == Mode::Insert {
            frame.set_cursor_position(at);
            return;
        }
        let style = if active && !matches!(mode, Mode::Command | Mode::Search) {
            Style::default().fg(theme::BASE).bg(mode_color(mode))
        } else {
            Style::default().fg(theme::TEXT).bg(theme::SURFACE2)
        };
        if let Some(cell) = frame.buffer_mut().cell_mut(at) {
            cell.set_style(style);
        }
    }
}

/// One footer hint: the key in `color`, bold, then its word.
type Hint = (&'static str, &'static str, Color);

const NORMAL_HINTS: &[Hint] = &[
    ("i", "insert", theme::GREEN),
    ("v", "visual", theme::MAUVE),
    ("/", "search", theme::YELLOW),
    (":w", "save", theme::GREEN),
    (":q", "close", theme::PEACH),
    ("u", "undo", theme::TEXT),
    ("tab", "pane", theme::LAVENDER),
    ("ctrl-w v", "plain", theme::LAVENDER),
    ("ctrl-w </>", "resize", theme::LAVENDER),
];
const PLAIN_HINTS: &[Hint] = &[
    ("ctrl-s", "save", theme::GREEN),
    ("esc", "close", theme::PEACH),
    ("ctrl-z", "undo", theme::TEXT),
    ("ctrl-y", "redo", theme::TEXT),
    ("ctrl-w w", "pane", theme::LAVENDER),
    ("ctrl-w v", "vim keys", theme::LAVENDER),
];
const INSERT_HINTS: &[Hint] = &[
    ("esc", "normal", theme::PEACH),
    ("ctrl-s", "save", theme::GREEN),
    ("ctrl-w", "delete word", theme::TEXT),
];
const VISUAL_HINTS: &[Hint] = &[
    ("y", "yank", theme::SAPPHIRE),
    ("d", "delete", theme::RED),
    ("c", "change", theme::GREEN),
    (">/<", "indent", theme::TEXT),
    ("o", "other end", theme::TEXT),
    ("esc", "normal", theme::PEACH),
];
const COMMAND_HINTS: &[Hint] = &[
    ("enter", "run", theme::GREEN),
    ("esc", "cancel", theme::PEACH),
];
const SEARCH_HINTS: &[Hint] = &[
    ("enter", "find", theme::GREEN),
    ("esc", "cancel", theme::PEACH),
];
const TREE_HINTS: &[Hint] = &[
    ("j/k", "move", theme::TEXT),
    ("e", "edit this file", theme::GREEN),
    ("</>", "resize", theme::LAVENDER),
    ("=", "reset", theme::LAVENDER),
    ("2/esc", "editor", theme::LAVENDER),
    ("tab", "pane", theme::LAVENDER),
    ("q", "quit", theme::PEACH),
];
const PREVIEW_HINTS: &[Hint] = &[
    ("j/k", "scroll", theme::TEXT),
    ("</>", "resize", theme::LAVENDER),
    ("=", "reset", theme::LAVENDER),
    ("2/esc", "editor", theme::LAVENDER),
    ("tab", "pane", theme::LAVENDER),
    ("q", "quit", theme::PEACH),
];

/// `lead`, then the `hints` that fit in `width` columns after it, in the
/// footer's style; hints drop from the end.
fn with_hints(mut lead: Vec<Span<'static>>, hints: &[Hint], width: usize) -> Line<'static> {
    let mut used: usize = lead.iter().map(Span::width).sum();
    for &(key, word, color) in hints {
        let cols = 2 + key.chars().count() + 1 + word.chars().count();
        if used + cols > width {
            break;
        }
        used += cols;
        lead.push(Span::raw("  "));
        lead.push(Span::styled(
            key,
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        lead.push(Span::styled(
            format!(" {word}"),
            Style::default().fg(theme::OVERLAY),
        ));
    }
    Line::from(lead)
}

impl Editor {
    /// The footer while the pane is open, `width` columns wide: the leave
    /// prompt; with the editor focused the mode badge, then the `:` or `/`
    /// line or the half-typed command and the mode's keys; with another
    /// pane focused that pane's badge and keys.
    pub(super) fn footer(&self, focus: EditPane, width: usize) -> Line<'static> {
        if let Some(leave) = &self.confirming {
            let then = match leave {
                Leave::Close => None,
                Leave::Quit => Some("then quit"),
                Leave::Open(_) => Some("then open the other file"),
            };
            let lead = vec![
                badge("UNSAVED", theme::PEACH),
                Span::styled(
                    format!(" {}", file_name(&self.path)),
                    Style::default().fg(theme::PEACH),
                ),
            ];
            let hints: [Hint; 3] = [
                ("s", "save", theme::GREEN),
                ("d", "discard", theme::RED),
                ("esc", "keep editing", theme::PEACH),
            ];
            let mut line = with_hints(lead, &hints, width);
            if let Some(then) = then {
                line.spans.push(Span::styled(
                    format!("  ({then})"),
                    Style::default().fg(theme::OVERLAY),
                ));
            }
            return line;
        }
        let dim_badge = |label: &str| {
            Span::styled(
                format!(" {label} "),
                Style::default()
                    .fg(theme::TEXT)
                    .bg(theme::SURFACE)
                    .add_modifier(Modifier::BOLD),
            )
        };
        match focus {
            EditPane::Tree => return with_hints(vec![dim_badge("TREE")], TREE_HINTS, width),
            EditPane::Preview => {
                return with_hints(vec![dim_badge("PREVIEW")], PREVIEW_HINTS, width)
            }
            EditPane::Editor => {}
        }
        let mode = self.vim.mode();
        let plain = self.vim.is_plain();
        let mut lead = vec![if plain {
            badge("PLAIN", theme::SAPPHIRE)
        } else {
            badge(mode.label(), mode_color(mode))
        }];
        if let Some(typed) = self.vim.cmdline() {
            lead.push(Span::styled(format!(" {typed}"), theme::command_line()));
            lead.push(Span::styled(" ", Style::default().bg(theme::TEXT)));
        } else {
            let pending = self.vim.pending_keys();
            if !pending.is_empty() {
                lead.push(Span::styled(
                    format!(" {pending}"),
                    Style::default().fg(theme::YELLOW),
                ));
            }
        }
        let hints = match mode {
            _ if plain => PLAIN_HINTS,
            Mode::Normal => NORMAL_HINTS,
            Mode::Insert => INSERT_HINTS,
            Mode::Visual | Mode::VisualLine => VISUAL_HINTS,
            Mode::Command => COMMAND_HINTS,
            Mode::Search => SEARCH_HINTS,
        };
        with_hints(lead, hints, width)
    }
}

/// The border style of a tree or preview pane while the editor is open.
pub(super) fn edit_pane_border(pane: EditPane, focus: EditPane) -> Style {
    if pane == focus {
        theme::border_focused()
    } else {
        theme::border()
    }
}

/// Draw a border's grip mark into `grip`, lit while it is dragged.
pub(super) fn draw_grip(frame: &mut Frame, grip: Rect, dragging: bool) {
    for y in grip.y..grip.y + grip.height {
        if let Some(cell) = frame.buffer_mut().cell_mut((grip.x, y)) {
            cell.set_symbol(crate::tui::panes::GRIP);
            cell.set_style(theme::grip(dragging));
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyModifiers;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn note(name: &str, content: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    /// Send one key with a clipboard that takes anything.
    fn key(editor: &mut Editor, key: KeyEvent) -> EditorOutcome {
        editor.handle_key(key, &mut |_| Ok(()))
    }

    /// Type `text` as plain character keys, Enter for a newline and Esc
    /// for `\u{1b}`; returns the last key's outcome.
    fn type_keys(editor: &mut Editor, text: &str) -> EditorOutcome {
        let mut outcome = EditorOutcome::default();
        for c in text.chars() {
            let code = match c {
                '\n' => KeyCode::Enter,
                '\u{1b}' => KeyCode::Esc,
                c => KeyCode::Char(c),
            };
            outcome = key(editor, press(code));
        }
        outcome
    }

    /// Draw the editor alone into a `width` by `height` screen; the rows as
    /// text, and the terminal for a closer look.
    fn draw(
        editor: &mut Editor,
        width: u16,
        height: u16,
        focused: bool,
    ) -> (Vec<String>, Terminal<TestBackend>) {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| editor.render(frame, frame.area(), focused))
            .unwrap();
        let buffer = terminal.backend().buffer().clone();
        let rows = (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect();
        (rows, terminal)
    }

    #[test]
    fn ctrl_s_writes_the_buffer_and_keeps_the_final_newline() {
        let (_dir, path) = note("a.md", "one\ntwo\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix");
        assert!(editor.is_modified());
        let outcome = key(&mut editor, ctrl('s'));
        assert_eq!(outcome.saved, Some(Ok(())));
        assert!(!outcome.close);
        assert!(!editor.is_modified());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\ntwo\n");
    }

    #[test]
    fn a_file_without_a_final_newline_is_saved_without_one() {
        let (_dir, path) = note("a.md", "one");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}:w\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone");
    }

    #[test]
    fn the_editor_opens_in_normal_mode_and_keys_are_commands_until_i() {
        let (_dir, path) = note("a.md", "one\ntwo\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "dd");
        assert_eq!(editor.vim.text(), "two");
        type_keys(&mut editor, "idd\u{1b}");
        assert_eq!(editor.vim.text(), "ddtwo");
    }

    #[test]
    fn q_on_an_unchanged_buffer_closes_at_once() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let outcome = type_keys(&mut editor, "q");
        assert!(outcome.close);
        assert!(!outcome.quit);
    }

    #[test]
    fn esc_in_normal_mode_never_closes_the_pane() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        assert_eq!(
            key(&mut editor, press(KeyCode::Esc)),
            EditorOutcome::default()
        );
        type_keys(&mut editor, "ix\u{1b}\u{1b}\u{1b}");
        assert!(!editor.confirming());
        assert!(editor.is_modified());
    }

    #[test]
    fn q_on_unsaved_changes_asks_and_esc_keeps_editing() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        assert_eq!(type_keys(&mut editor, "q"), EditorOutcome::default());
        assert!(editor.confirming());
        // Keys other than the answers do nothing, and edit nothing.
        type_keys(&mut editor, "qxi");
        assert!(editor.confirming());
        key(&mut editor, press(KeyCode::Esc));
        assert!(!editor.confirming());
        assert_eq!(editor.vim.text(), "xone");
    }

    #[test]
    fn the_leave_prompt_saves_on_s_and_discards_on_d() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}q");
        let outcome = type_keys(&mut editor, "s");
        assert!(outcome.close);
        assert_eq!(outcome.saved, Some(Ok(())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\n");

        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "iy\u{1b}q");
        let outcome = type_keys(&mut editor, "d");
        assert!(outcome.close);
        assert_eq!(outcome.saved, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\n");
    }

    #[test]
    fn ctrl_c_quits_only_when_nothing_is_unsaved() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let outcome = key(&mut editor, ctrl('c'));
        assert!(outcome.close && outcome.quit);

        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix");
        // The first Ctrl-c only leaves insert mode, as in vim.
        assert_eq!(key(&mut editor, ctrl('c')), EditorOutcome::default());
        assert!(!editor.confirming());
        let outcome = key(&mut editor, ctrl('c'));
        assert!(!outcome.close && !outcome.quit);
        assert!(editor.confirming());
        // Saved from the prompt, the quit goes through.
        let outcome = type_keys(&mut editor, "s");
        assert!(outcome.close && outcome.quit);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\n");
    }

    #[test]
    fn colon_q_refuses_unsaved_changes_and_colon_q_bang_drops_them() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        assert!(
            type_keys(&mut editor, ":q\n").close,
            "nothing unsaved: closes"
        );

        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        let outcome = type_keys(&mut editor, ":q\n");
        assert!(!outcome.close);
        assert!(!editor.confirming(), "refused as vim does, not asked");
        assert_eq!(
            outcome.message.as_deref(),
            Some("unsaved changes: :w saves, :q! discards")
        );
        let outcome = type_keys(&mut editor, ":q!\n");
        assert!(outcome.close && outcome.saved.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
    }

    #[test]
    fn colon_w_saves_and_colon_wq_x_and_zz_save_and_close() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        let outcome = type_keys(&mut editor, ":w\n");
        assert_eq!(outcome.saved, Some(Ok(())));
        assert!(!outcome.close && !editor.is_modified());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\n");
        for (keys, text) in [
            (":wq\n", "axone\n"),
            (":x\n", "aaxone\n"),
            ("ZZ", "aaaxone\n"),
        ] {
            let mut editor = Editor::open(&path).unwrap();
            type_keys(&mut editor, "ia\u{1b}");
            let outcome = type_keys(&mut editor, keys);
            assert!(outcome.close, "{keys}");
            assert_eq!(outcome.saved, Some(Ok(())), "{keys}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text, "{keys}");
        }
    }

    #[test]
    fn a_failed_save_keeps_the_pane_open() {
        let (dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        // The file's folder is gone: the write fails.
        drop(dir);
        let outcome = type_keys(&mut editor, ":wq\n");
        assert!(!outcome.close);
        assert!(matches!(&outcome.saved, Some(Err(m)) if m.starts_with("save failed")));
        type_keys(&mut editor, "q");
        let outcome = type_keys(&mut editor, "s");
        assert!(
            !outcome.close,
            "the leave prompt does not close on a failed save"
        );
        assert!(editor.is_modified());
    }

    #[test]
    fn switching_files_asks_first_when_there_are_unsaved_changes() {
        let (_dir, path) = note("a.md", "one\n");
        let other = PathBuf::from("/tmp/other.md");
        let mut editor = Editor::open(&path).unwrap();
        let outcome = editor.request_leave(Leave::Open(other.clone()));
        assert!(outcome.close);
        assert_eq!(outcome.open.as_deref(), Some(other.as_path()));

        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        let outcome = editor.request_leave(Leave::Open(other.clone()));
        assert_eq!(outcome, EditorOutcome::default());
        assert!(editor.confirming());
        let outcome = type_keys(&mut editor, "s");
        assert!(outcome.close && !outcome.quit);
        assert_eq!(outcome.open.as_deref(), Some(other.as_path()));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "xone\n");
    }

    #[test]
    fn switch_to_refocuses_on_the_same_file_and_refuses_one_it_cannot_edit() {
        let (dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let mut panes = EditPanes {
            focus: EditPane::Tree,
            ..EditPanes::default()
        };
        assert_eq!(
            editor.switch_to(path.clone(), &mut panes),
            EditorOutcome::default()
        );
        assert_eq!(panes.focus, EditPane::Editor);

        let blob = dir.path().join("blob.bin");
        std::fs::write(&blob, [0xff, 0xfe]).unwrap();
        type_keys(&mut editor, "ix\u{1b}");
        let outcome = editor.switch_to(blob, &mut panes);
        assert!(outcome
            .message
            .is_some_and(|m| m.starts_with("cannot edit blob.bin")));
        assert!(
            !outcome.close && !editor.confirming(),
            "the buffer is not touched"
        );

        let other = dir.path().join("b.md");
        std::fs::write(&other, "two\n").unwrap();
        assert_eq!(
            editor.switch_to(other, &mut panes),
            EditorOutcome::default()
        );
        assert!(editor.confirming(), "unsaved changes: asks first");
    }

    #[test]
    fn a_yank_goes_to_the_clipboard_and_a_clipboard_failure_is_ignored() {
        let (_dir, path) = note("a.md", "one two\n");
        let mut editor = Editor::open(&path).unwrap();
        let mut copied = Vec::new();
        for c in "yiw".chars() {
            editor.handle_key(press(KeyCode::Char(c)), &mut |text| {
                copied.push(text.to_string());
                Ok(())
            });
        }
        assert_eq!(copied, ["one"]);
        for c in "yyp".chars() {
            editor.handle_key(press(KeyCode::Char(c)), &mut |_| {
                Err(anyhow::anyhow!("no clipboard tool"))
            });
        }
        assert_eq!(
            editor.vim.text(),
            "one two\none two",
            "p still has the text"
        );
    }

    #[test]
    fn pane_keys_and_messages_pass_through_to_the_event_loop() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        assert_eq!(
            key(&mut editor, press(KeyCode::Tab)).focus,
            Some(FocusMove::Next)
        );
        key(&mut editor, ctrl('w'));
        assert_eq!(type_keys(&mut editor, "h").focus, Some(FocusMove::Left));
        key(&mut editor, ctrl('w'));
        assert_eq!(type_keys(&mut editor, ">").resize, Some(Resize::Widen));
        assert_eq!(
            type_keys(&mut editor, ":frob\n").message.as_deref(),
            Some("not an editor command: frob")
        );
    }

    #[test]
    fn a_file_that_is_not_utf8_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blob.bin");
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        let refused = Editor::open(&path).err().unwrap();
        assert!(refused.starts_with("cannot edit blob.bin"), "{refused}");
    }

    #[test]
    fn the_preview_follows_the_buffer() {
        let (_dir, path) = note("a.txt", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let preview = Preview::default();
        let before: Vec<String> = editor
            .preview_lines(&preview, 40)
            .iter()
            .map(|l| l.to_string())
            .collect();
        type_keys(&mut editor, "ix");
        let after: Vec<String> = editor
            .preview_lines(&preview, 40)
            .iter()
            .map(|l| l.to_string())
            .collect();
        assert_ne!(before, after);
        assert!(after.concat().contains("xone"), "{after:?}");
    }

    #[test]
    fn the_preview_scroll_follows_the_cursor_line_in_proportion() {
        let text: String = (0..101).map(|n| format!("{n}\n")).collect();
        let (_dir, path) = note("a.txt", &text);
        let mut editor = Editor::open(&path).unwrap();
        assert_eq!(editor.follow_scroll(40), Some(0));
        assert_eq!(editor.follow_scroll(40), None, "only when the line changes");
        type_keys(&mut editor, "50j");
        assert_eq!(editor.follow_scroll(40), Some(20));
        type_keys(&mut editor, "l");
        assert_eq!(editor.follow_scroll(40), None);
        type_keys(&mut editor, "G");
        assert_eq!(editor.follow_scroll(40), Some(40));
    }

    #[test]
    fn wrap_breaks_at_the_width_and_counts_wide_characters() {
        assert_eq!(wrap("", 5), [(0, 0)]);
        assert_eq!(wrap("abc", 5), [(0, 3)]);
        assert_eq!(wrap("abcdefgh", 3), [(0, 3), (3, 6), (6, 8)]);
        assert_eq!(wrap("abcdef", 3), [(0, 3), (3, 6)]);
        // Words stay whole: the row breaks after its last space.
        assert_eq!(wrap("one two three", 8), [(0, 8), (8, 13)]);
        assert_eq!(wrap("one two three", 6), [(0, 4), (4, 8), (8, 13)]);
        assert_eq!(
            wrap("ab abcdefgh", 4),
            [(0, 3), (3, 7), (7, 11)],
            "a long word"
        );
        assert_eq!(
            wrap("one two three", 7),
            [(0, 8), (8, 13)],
            "the space hangs"
        );
        assert_eq!(wrap("one two  three", 7), [(0, 8), (8, 14)]);
        assert_eq!(
            wrap("one two ", 7),
            [(0, 7), (7, 8)],
            "not at the end of the line"
        );
        // Each of these is two columns wide.
        assert_eq!(wrap("\u{65e5}\u{672c}\u{8a9e}", 4), [(0, 2), (2, 3)]);
        assert_eq!(
            wrap("a\tb", 4),
            [(0, 1), (1, 2), (2, 3)],
            "a tab is four columns"
        );
        assert_eq!(wrap("\u{65e5}", 1), [(0, 1)], "never an empty row");
    }

    #[test]
    fn the_pane_shows_the_name_relative_line_numbers_and_the_end_of_the_buffer() {
        let (_dir, path) = note("a.md", "one\ntwo\nthree\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "j");
        let (rows, _) = draw(&mut editor, 30, 7, true);
        assert!(rows[0].contains(" 2 editor \u{b7} a.md "), "{rows:?}");
        assert!(!rows[0].contains("modified"));
        assert!(rows[1].contains("  1 one"), "{rows:?}");
        assert!(
            rows[2].contains("  2 two"),
            "the cursor line shows its number"
        );
        assert!(rows[3].contains("  1 three"), "{rows:?}");
        assert!(rows[4].contains(" ~"), "{rows:?}");
        assert!(rows[6].contains(" 2:1 \u{b7} 3 lines "), "{rows:?}");
        type_keys(&mut editor, "x");
        let (rows, _) = draw(&mut editor, 30, 7, true);
        // Too narrow for the header word beside the marker.
        assert!(rows[0].contains(" 2 a.md modified "), "{rows:?}");
    }

    #[test]
    fn the_cursor_is_a_block_in_the_modes_colour_and_the_terminals_own_in_insert() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let cursor_bg = |editor: &mut Editor, focused| {
            let (_, terminal) = draw(editor, 30, 5, focused);
            let at = editor.cursor_cell().unwrap();
            terminal.backend().buffer()[(at.x, at.y)].style().bg
        };
        assert_eq!(cursor_bg(&mut editor, true), Some(theme::LAVENDER));
        assert_eq!(cursor_bg(&mut editor, false), Some(theme::SURFACE2));
        type_keys(&mut editor, "v");
        assert_eq!(cursor_bg(&mut editor, true), Some(theme::MAUVE));
        type_keys(&mut editor, "\u{1b}:");
        assert_eq!(cursor_bg(&mut editor, true), Some(theme::SURFACE2));
        type_keys(&mut editor, "\u{1b}A");
        let (_, mut terminal) = draw(&mut editor, 30, 5, true);
        let at = editor.cursor_cell().unwrap();
        assert_ne!(
            terminal.backend().buffer()[(at.x, at.y)].style().bg,
            Some(theme::GREEN),
            "no painted block in insert mode"
        );
        // Border, padding, a two-digit gutter and its space, then `one`.
        assert_eq!(terminal.get_cursor_position().unwrap(), Position::new(8, 1));
    }

    #[test]
    fn a_long_line_wraps_and_the_view_scrolls_to_keep_the_cursor_in_sight() {
        let text = format!(
            "{}\n{}",
            "a".repeat(30),
            (0..40).map(|n| format!("l{n}\n")).collect::<String>()
        );
        let (_dir, path) = note("a.md", &text);
        let mut editor = Editor::open(&path).unwrap();
        // 22 wide: borders, padding, gutter and a spare column leave 14.
        let (rows, _) = draw(&mut editor, 22, 8, true);
        assert!(
            rows[1].contains(&format!(" 1 {} ", "a".repeat(14))),
            "{rows:?}"
        );
        assert!(
            rows[2].contains(&format!("    {} ", "a".repeat(14))),
            "{rows:?}"
        );
        assert!(rows[3].contains("    aa "), "{rows:?}");
        assert!(rows[4].contains(" 1 l0"), "{rows:?}");
        type_keys(&mut editor, "20j");
        let (rows, _) = draw(&mut editor, 22, 8, true);
        assert!(
            rows[6].contains("21 l19"),
            "the cursor line is the last row: {rows:?}"
        );
        assert!(rows[1].contains(" 5 l14"), "{rows:?}");
        type_keys(&mut editor, "gg");
        let (rows, _) = draw(&mut editor, 22, 8, true);
        assert!(rows[1].contains(" 1 aaa"), "{rows:?}");
        // On the wrapped line's last row the cursor is still drawn.
        type_keys(&mut editor, "$");
        draw(&mut editor, 22, 4, true);
        assert_eq!(editor.cursor_cell().map(|at| at.y), Some(2));
        assert_eq!(editor.view.skip, 1, "one wrapped row scrolled off");
    }

    #[test]
    fn the_selection_and_search_matches_are_highlighted() {
        let (_dir, path) = note("a.md", "foo bar\n\nbaz\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "/bar\n");
        let (_, terminal) = draw(&mut editor, 30, 6, true);
        let text = editor.view.text;
        let bg = |terminal: &Terminal<TestBackend>, x: u16, y: u16| {
            terminal.backend().buffer()[(text.x + x, text.y + y)]
                .style()
                .bg
        };
        assert_eq!(bg(&terminal, 5, 0), Some(theme::SURFACE0), "a match");
        assert_eq!(bg(&terminal, 0, 0), Some(Color::Reset));
        type_keys(&mut editor, "ggVj");
        let (_, terminal) = draw(&mut editor, 30, 6, true);
        assert_eq!(bg(&terminal, 0, 0), Some(theme::SURFACE));
        assert_eq!(bg(&terminal, 7, 0), Some(theme::SURFACE), "the line break");
        assert_eq!(
            bg(&terminal, 0, 2),
            Some(Color::Reset),
            "past the selection"
        );
    }

    #[test]
    fn a_click_puts_the_cursor_on_the_character_under_it() {
        let (_dir, path) = note("a.md", &format!("{}\nshort\n", "a".repeat(30)));
        let mut editor = Editor::open(&path).unwrap();
        draw(&mut editor, 22, 8, true);
        let text = editor.view.text;
        editor.click(text.x + 2, text.y + 3);
        assert_eq!(editor.vim.cursor(), Pos::new(1, 2));
        editor.click(text.x + 4, text.y + 1);
        assert_eq!(editor.vim.cursor(), Pos::new(0, 18), "a wrapped row");
        editor.click(text.x + 12, text.y + 3);
        assert_eq!(
            editor.vim.cursor(),
            Pos::new(1, 4),
            "past the end: the last character"
        );
        editor.click(text.x, text.y + 6);
        assert_eq!(
            editor.vim.cursor(),
            Pos::new(1, 4),
            "below the text: nothing"
        );
    }

    #[test]
    fn the_wheel_moves_the_cursor_three_lines() {
        let (_dir, path) = note("a.md", "1\n2\n3\n4\n5\n");
        let mut editor = Editor::open(&path).unwrap();
        editor.scroll(true);
        assert_eq!(editor.vim.cursor().row, 3);
        editor.scroll(false);
        assert_eq!(editor.vim.cursor().row, 0);
    }

    fn footer_text(editor: &Editor, focus: EditPane, width: usize) -> String {
        editor.footer(focus, width).to_string()
    }

    #[test]
    fn the_footer_leads_with_a_badge_for_the_mode_in_its_colour() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        for (keys, label, color) in [
            ("", " NORMAL ", theme::LAVENDER),
            ("i", " INSERT ", theme::GREEN),
            ("\u{1b}v", " VISUAL ", theme::MAUVE),
            ("V", " V-LINE ", theme::MAUVE),
            ("\u{1b}:", " COMMAND ", theme::PEACH),
            ("\u{1b}/", " SEARCH ", theme::YELLOW),
        ] {
            type_keys(&mut editor, keys);
            let footer = editor.footer(EditPane::Editor, 120);
            assert_eq!(footer.spans[0].content, label);
            assert_eq!(footer.spans[0].style.bg, Some(color), "{label}");
            assert_eq!(footer.spans[0].style.fg, Some(theme::BASE), "{label}");
        }
    }

    #[test]
    fn the_footer_hints_follow_the_mode_and_drop_from_the_end_when_narrow() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let normal = footer_text(&editor, EditPane::Editor, 120);
        assert!(
            normal.starts_with(" NORMAL   i insert  v visual  / search  :w save  :q close"),
            "{normal}"
        );
        let narrow = footer_text(&editor, EditPane::Editor, 30);
        assert_eq!(narrow, " NORMAL   i insert  v visual");
        type_keys(&mut editor, "i");
        let insert = footer_text(&editor, EditPane::Editor, 120);
        assert!(
            insert.starts_with(" INSERT   esc normal  ctrl-s save"),
            "{insert}"
        );
        type_keys(&mut editor, "\u{1b}v");
        let visual = footer_text(&editor, EditPane::Editor, 120);
        assert!(
            visual.contains("y yank  d delete  c change  >/< indent"),
            "{visual}"
        );
    }

    #[test]
    fn the_footer_shows_the_command_line_and_a_half_typed_command() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "2d");
        assert!(footer_text(&editor, EditPane::Editor, 120).starts_with(" NORMAL  2d  i insert"));
        type_keys(&mut editor, "\u{1b}:wq");
        let footer = footer_text(&editor, EditPane::Editor, 120);
        assert!(
            footer.starts_with(" COMMAND  :wq   enter run  esc cancel"),
            "{footer}"
        );
        type_keys(&mut editor, "\u{1b}/on");
        let footer = footer_text(&editor, EditPane::Editor, 120);
        assert!(
            footer.starts_with(" SEARCH  /on   enter find  esc cancel"),
            "{footer}"
        );
    }

    #[test]
    fn the_footer_names_the_other_pane_and_its_keys_when_that_has_focus() {
        let (_dir, path) = note("a.md", "one\n");
        let editor = Editor::open(&path).unwrap();
        let tree = footer_text(&editor, EditPane::Tree, 120);
        assert!(
            tree.starts_with(
                " TREE   j/k move  e edit this file  </> resize  = reset  2/esc editor"
            ),
            "{tree}"
        );
        let preview = footer_text(&editor, EditPane::Preview, 120);
        assert!(
            preview.starts_with(" PREVIEW   j/k scroll  </> resize  = reset  2/esc editor"),
            "{preview}"
        );
    }

    #[test]
    fn the_leave_prompt_takes_the_footer_and_says_what_follows() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_keys(&mut editor, "ix\u{1b}q");
        assert_eq!(
            footer_text(&editor, EditPane::Tree, 120),
            " UNSAVED  a.md  s save  d discard  esc keep editing"
        );
        key(&mut editor, press(KeyCode::Esc));
        editor.request_leave(Leave::Quit);
        assert!(footer_text(&editor, EditPane::Editor, 120).ends_with("keep editing  (then quit)"));
        key(&mut editor, press(KeyCode::Esc));
        editor.request_leave(Leave::Open(PathBuf::from("/tmp/b.md")));
        assert!(footer_text(&editor, EditPane::Editor, 120).ends_with("(then open the other file)"));
    }
}
