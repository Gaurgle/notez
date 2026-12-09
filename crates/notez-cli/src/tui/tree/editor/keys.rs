//! Vim keys on or off for the editor pane, and the pane's top border: its
//! header with the file name, and the `vim` / `plain` label that a click
//! flips.
//!
//! [`EditorKeys`] is the whole setting. The event loop keeps one value of
//! it for the session and opens every editor with it, so a config key
//! would only have to seed that value.

use std::path::Path;

use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::{file_name, Editor};
use crate::tui::footer::clip_to_cols;
use crate::tui::theme;
use crate::tui::tree::render::{numbered_title, EDITOR_HEADER};

/// How the editor pane takes keys.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::tui::tree) enum EditorKeys {
    /// Modal vim keys.
    #[default]
    Vim,
    /// Plain typing: keys type, arrows move.
    Plain,
}

impl EditorKeys {
    /// The word the label in the editor's border shows.
    pub(in crate::tui::tree) fn label(self) -> &'static str {
        match self {
            EditorKeys::Vim => "vim",
            EditorKeys::Plain => "plain",
        }
    }

    fn toggled(self) -> Self {
        match self {
            EditorKeys::Vim => EditorKeys::Plain,
            EditorKeys::Plain => EditorKeys::Vim,
        }
    }
}

/// Columns of the pane number in a title: ` 2 `.
const NUMBER_COLS: usize = 3;

/// Columns of the file name the keys label leaves room for.
const NAME_FLOOR: usize = 6;

/// The marker a title carries while the buffer has unsaved changes.
const MODIFIED: &str = "modified ";

impl Editor {
    /// [`Editor::open`] with the keys the session has chosen.
    pub(in crate::tui::tree) fn open_with(path: &Path, keys: EditorKeys) -> Result<Self, String> {
        let mut editor = Self::open(path)?;
        editor.vim.set_plain(keys == EditorKeys::Plain);
        Ok(editor)
    }

    /// Whether the pane takes vim keys or plain typing.
    pub(in crate::tui::tree) fn keys(&self) -> EditorKeys {
        if self.vim.is_plain() {
            EditorKeys::Plain
        } else {
            EditorKeys::Vim
        }
    }

    /// Switch between vim keys and plain typing; the text, the cursor and
    /// the undo history stay. Returns the footer message that says which
    /// is on now.
    pub(in crate::tui::tree) fn toggle_keys(&mut self) -> String {
        let keys = self.keys().toggled();
        self.vim.set_plain(keys == EditorKeys::Plain);
        match keys {
            EditorKeys::Vim => "vim keys on".to_string(),
            EditorKeys::Plain => "plain typing: vim keys off (ctrl-w v turns them on)".to_string(),
        }
    }

    /// The label at the right end of the top border: the keys in use.
    pub(super) fn keys_label(&self) -> Line<'static> {
        Line::from(Span::styled(
            format!(" {} ", self.keys().label()),
            Style::default().fg(theme::TEXT).bg(theme::SURFACE),
        ))
    }

    /// Where `keys_label` is drawn in a pane at `area`: right-aligned on
    /// the top border, inside the corner. Empty when the pane is too
    /// narrow to show it beside the number, `NAME_FLOOR` columns of the
    /// file name (all of a shorter name) and the `modified` marker.
    pub(super) fn keys_label_rect(&self, area: Rect) -> Rect {
        let width = self.keys_label().width() as u16;
        let modified = if self.is_modified() {
            MODIFIED.len()
        } else {
            0
        };
        let name = Span::raw(file_name(&self.path)).width().min(NAME_FLOOR);
        let needed = NUMBER_COLS + name + 1 + modified + 1 + usize::from(width);
        if usize::from(area.width.saturating_sub(2)) < needed {
            return Rect::default();
        }
        Rect {
            x: area.x + area.width - 1 - width,
            y: area.y,
            width,
            height: 1,
        }
    }

    /// A click at (`x`, `y`) on the keys label flips the keys. Returns
    /// whether the click was on it.
    pub(super) fn click_keys_label(&mut self, x: u16, y: u16) -> bool {
        let hit = self.view.keys_label.contains(Position { x, y });
        if hit {
            self.toggle_keys();
        }
        hit
    }

    /// The title on the left of the top border, `width` columns of border
    /// wide with `label` of them taken by the keys label: the pane number,
    /// the `editor` header, the file name and the `modified` marker. The
    /// header drops first, then the name is cut; the marker always shows.
    pub(super) fn title(&self, focused: bool, width: usize, label: usize) -> Line<'static> {
        let modified = if self.is_modified() { MODIFIED } else { "" };
        let room = width.saturating_sub(label + usize::from(label > 0));
        let name_room = room.saturating_sub(NUMBER_COLS + modified.len() + 1);
        let name = clip_to_cols(&file_name(&self.path), name_room);
        let mut rest = vec![Span::styled(
            format!("{name} "),
            Style::default().fg(theme::TEXT),
        )];
        if !modified.is_empty() {
            rest.push(Span::styled(
                modified,
                Style::default()
                    .fg(theme::PEACH)
                    .add_modifier(Modifier::BOLD),
            ));
        }
        numbered_title(2, EDITOR_HEADER, focused, rest, room)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::vim_edit::Mode;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;
    use std::path::PathBuf;

    fn note(name: &str, content: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, content).unwrap();
        (dir, path)
    }

    fn key(
        editor: &mut Editor,
        code: KeyCode,
        modifiers: KeyModifiers,
    ) -> super::super::EditorOutcome {
        editor.handle_key(KeyEvent::new(code, modifiers), &mut |_| Ok(()))
    }

    fn type_text(editor: &mut Editor, text: &str) {
        for c in text.chars() {
            key(editor, KeyCode::Char(c), KeyModifiers::NONE);
        }
    }

    /// The top border row of the editor drawn `width` columns wide.
    fn top_border(editor: &mut Editor, width: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, 6)).unwrap();
        terminal
            .draw(|frame| editor.render(frame, frame.area(), true))
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..width).map(|x| buffer[(x, 0)].symbol()).collect()
    }

    #[test]
    fn vim_keys_are_the_default_and_open_with_seeds_the_choice() {
        assert_eq!(EditorKeys::default(), EditorKeys::Vim);
        let (_dir, path) = note("a.md", "one\n");
        let editor = Editor::open(&path).unwrap();
        assert_eq!(editor.keys(), EditorKeys::Vim);
        let editor = Editor::open_with(&path, EditorKeys::Vim).unwrap();
        assert_eq!(editor.vim.mode(), Mode::Normal);
        let editor = Editor::open_with(&path, EditorKeys::Plain).unwrap();
        assert_eq!(editor.keys(), EditorKeys::Plain);
        assert_eq!(editor.vim.mode(), Mode::Insert);
    }

    #[test]
    fn plain_typing_types_saves_with_ctrl_s_and_esc_asks_before_it_leaves() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open_with(&path, EditorKeys::Plain).unwrap();
        type_text(&mut editor, "dd");
        assert_eq!(editor.vim.text(), "ddone", "no vim commands");
        let outcome = key(&mut editor, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!outcome.close && editor.confirming(), "unsaved: asks first");
        key(&mut editor, KeyCode::Esc, KeyModifiers::NONE);
        assert!(!editor.confirming());
        let outcome = key(&mut editor, KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(outcome.saved, Some(Ok(())));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "ddone\n");
        let outcome = key(&mut editor, KeyCode::Esc, KeyModifiers::NONE);
        assert!(outcome.close && !outcome.quit, "saved: esc closes at once");
    }

    #[test]
    fn plain_typing_ctrl_c_quits_only_when_nothing_is_unsaved() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open_with(&path, EditorKeys::Plain).unwrap();
        type_text(&mut editor, "x");
        let outcome = key(&mut editor, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(!outcome.close && editor.confirming());
        type_text(&mut editor, "d");
        let mut editor = Editor::open_with(&path, EditorKeys::Plain).unwrap();
        let outcome = key(&mut editor, KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(outcome.close && outcome.quit);
    }

    #[test]
    fn ctrl_w_v_flips_the_keys_in_both_directions_and_says_so() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        key(&mut editor, KeyCode::Char('w'), KeyModifiers::CONTROL);
        let outcome = key(&mut editor, KeyCode::Char('v'), KeyModifiers::NONE);
        assert_eq!(editor.keys(), EditorKeys::Plain);
        assert!(outcome
            .message
            .is_some_and(|m| m.starts_with("plain typing")));
        type_text(&mut editor, "v");
        assert_eq!(editor.vim.text(), "vone", "typing again is text");
        key(&mut editor, KeyCode::Char('w'), KeyModifiers::CONTROL);
        let outcome = key(&mut editor, KeyCode::Char('v'), KeyModifiers::NONE);
        assert_eq!(editor.keys(), EditorKeys::Vim);
        assert_eq!(outcome.message.as_deref(), Some("vim keys on"));
        assert_eq!(editor.vim.text(), "vone", "the toggle typed nothing");
        assert_eq!(editor.vim.mode(), Mode::Normal);
    }

    #[test]
    fn the_top_border_carries_the_header_the_name_and_the_keys_label() {
        let (_dir, path) = note("a.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        let border = top_border(&mut editor, 40);
        assert!(
            border.starts_with("\u{256d} 2 editor \u{b7} a.md \u{2500}"),
            "{border}"
        );
        assert!(border.ends_with("\u{2500} vim \u{256e}"), "{border}");
        type_text(&mut editor, "x");
        let border = top_border(&mut editor, 40);
        assert!(
            border.starts_with("\u{256d} 2 editor \u{b7} a.md modified \u{2500}"),
            "{border}"
        );
        editor.toggle_keys();
        assert!(top_border(&mut editor, 40).ends_with("\u{2500} plain \u{256e}"));
    }

    #[test]
    fn a_narrow_pane_drops_the_header_then_cuts_the_name_and_keeps_modified() {
        let (_dir, path) = note("a-rather-long-name.md", "one\n");
        let mut editor = Editor::open(&path).unwrap();
        type_text(&mut editor, "x");
        let wide = top_border(&mut editor, 60);
        assert!(
            wide.contains(" 2 editor \u{b7} a-rather-long-name.md modified "),
            "{wide}"
        );
        // No room for the header word: the number, the name, the marker.
        let mid = top_border(&mut editor, 44);
        assert!(
            mid.starts_with("\u{256d} 2 a-rather-long-name.md modified "),
            "{mid}"
        );
        assert!(mid.ends_with(" vim \u{256e}"), "{mid}");
        let narrow = top_border(&mut editor, 30);
        assert!(
            narrow.starts_with("\u{256d} 2 a-rather- modified "),
            "{narrow}"
        );
        assert!(narrow.ends_with(" vim \u{256e}"), "{narrow}");
        // Narrower still, the label goes, so the name keeps some room, and
        // nothing can be clicked.
        let tiny = top_border(&mut editor, 26);
        assert_eq!(tiny, "\u{256d} 2 a-rather-lo modified \u{256e}");
        assert_eq!(editor.view.keys_label, Rect::default());
        editor.click(22, 0);
        assert_eq!(editor.keys(), EditorKeys::Vim);
    }

    #[test]
    fn a_click_on_the_keys_label_flips_the_keys_and_one_beside_it_does_not() {
        let (_dir, path) = note("a.md", "one\ntwo\n");
        let mut editor = Editor::open(&path).unwrap();
        top_border(&mut editor, 40);
        let label = editor.view.keys_label;
        assert_eq!((label.y, label.width, label.x + label.width), (0, 5, 39));
        editor.click(label.x - 1, 0);
        assert_eq!(editor.keys(), EditorKeys::Vim);
        editor.click(label.x + 1, 0);
        assert_eq!(editor.keys(), EditorKeys::Plain);
        // The label is redrawn wider (` plain `) and still takes the click.
        top_border(&mut editor, 40);
        let label = editor.view.keys_label;
        assert_eq!(label.width, 7);
        editor.click(label.x, 0);
        assert_eq!(editor.keys(), EditorKeys::Vim);
        assert_eq!(editor.vim.cursor().row, 0, "a label click moves no cursor");
    }
}
