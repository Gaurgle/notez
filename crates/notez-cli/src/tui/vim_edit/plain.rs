//! Plain typing for [`VimEdit`]: the vim keys off.
//!
//! The buffer stays in insert mode for good. Keys type, the arrows, Home,
//! End, PgUp and PgDn move, Backspace and Delete delete, Ctrl-z (or Ctrl-u)
//! undoes and Ctrl-y (or Ctrl-r) redoes. Esc asks the owner to close the
//! pane, and Ctrl-w leads the same pane keys as in vim mode, since Tab
//! types here. Ctrl-s is handled before either mode sees the key.
//!
//! Undo has no insert sessions to go by, so a step is a run of typing up
//! to the next space or line break, or a run of deleting.

use crossterm::event::KeyCode;

use super::{window_key, Action, Mode, Pending, Prefix, VimEdit};

/// The kind of edit the last plain key made; a change of kind starts a new
/// undo step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Run {
    /// Not an edit: a cursor move, an undo, a pane key.
    #[default]
    None,
    Typing,
    Deleting,
}

impl VimEdit {
    /// Plain typing is on, the vim keys off.
    pub fn is_plain(&self) -> bool {
        self.plain
    }

    /// Turn plain typing on or off. The text, the cursor's place, the undo
    /// history and the register stay; a half-typed command, a selection and
    /// an open `:` line are dropped. Vim keys start in normal mode.
    pub fn set_plain(&mut self, plain: bool) {
        if self.plain == plain {
            return;
        }
        self.plain = plain;
        self.pending = Pending::default();
        self.cmdline.clear();
        self.run = Run::None;
        self.mode = if plain { Mode::Insert } else { Mode::Normal };
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// One key with plain typing on.
    pub(super) fn plain_key(&mut self, code: KeyCode, ctrl: bool) -> Action {
        let pending = std::mem::take(&mut self.pending);
        if pending.prefix == Some(Prefix::Window) {
            return window_key(code);
        }
        let run = match code {
            KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab if !ctrl => Run::Typing,
            KeyCode::Backspace | KeyCode::Delete if !ctrl => Run::Deleting,
            _ => Run::None,
        };
        let breaks = matches!(code, KeyCode::Enter | KeyCode::Char(' ') | KeyCode::Tab);
        if run != Run::None && (run != self.run || breaks) {
            self.checkpoint();
        }
        self.run = run;
        if ctrl {
            return self.plain_control_key(code);
        }
        let page = self.page as isize;
        match code {
            KeyCode::Esc => return Action::Leave,
            KeyCode::PageDown => self.scroll_lines(page),
            KeyCode::PageUp => self.scroll_lines(-page),
            _ => return self.insert_key(code, false),
        }
        Action::None
    }

    /// A Ctrl key with plain typing on.
    fn plain_control_key(&mut self, code: KeyCode) -> Action {
        match code {
            KeyCode::Char('c') => return Action::Interrupt,
            KeyCode::Char('w') => self.pending.prefix = Some(Prefix::Window),
            KeyCode::Char('z' | 'u') => {
                if !self.undo() {
                    self.message = Some("nothing to undo".to_string());
                }
            }
            KeyCode::Char('y' | 'r') => {
                if !self.redo() {
                    self.message = Some("nothing to redo".to_string());
                }
            }
            KeyCode::Char('a') => return self.insert_key(KeyCode::Home, false),
            KeyCode::Char('e') => return self.insert_key(KeyCode::End, false),
            _ => {}
        }
        Action::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyEvent, KeyModifiers};

    fn plain(text: &str) -> VimEdit {
        let mut edit = VimEdit::new(text);
        edit.set_plain(true);
        edit
    }

    fn press(edit: &mut VimEdit, code: KeyCode) -> Action {
        edit.handle_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn ctrl(edit: &mut VimEdit, c: char) -> Action {
        edit.handle_key(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL))
    }

    fn type_text(edit: &mut VimEdit, text: &str) {
        for c in text.chars() {
            let code = if c == '\n' {
                KeyCode::Enter
            } else {
                KeyCode::Char(c)
            };
            press(edit, code);
        }
    }

    #[test]
    fn keys_type_at_once_and_vim_commands_are_text() {
        let mut edit = plain("one");
        assert!(edit.is_plain());
        assert_eq!(edit.mode(), Mode::Insert);
        type_text(&mut edit, "dd:q\n");
        assert_eq!(edit.text(), "dd:q\none");
        assert_eq!(edit.mode(), Mode::Insert);
    }

    #[test]
    fn arrows_home_end_and_the_page_keys_move() {
        let mut edit = plain("abc\ndef\nghi");
        edit.set_page(2);
        press(&mut edit, KeyCode::End);
        assert_eq!(edit.cursor().col, 3, "past the last character");
        press(&mut edit, KeyCode::Down);
        press(&mut edit, KeyCode::Left);
        type_text(&mut edit, "x");
        assert_eq!(edit.text(), "abc\ndexf\nghi");
        press(&mut edit, KeyCode::Home);
        press(&mut edit, KeyCode::PageDown);
        assert_eq!(edit.cursor().row, 2);
        press(&mut edit, KeyCode::PageUp);
        assert_eq!(edit.cursor().row, 0);
        ctrl(&mut edit, 'e');
        assert_eq!(edit.cursor().col, 3);
        ctrl(&mut edit, 'a');
        assert_eq!(edit.cursor().col, 0);
    }

    #[test]
    fn backspace_and_delete_remove_text_and_join_lines() {
        let mut edit = plain("ab\ncd");
        press(&mut edit, KeyCode::Down);
        press(&mut edit, KeyCode::Backspace);
        assert_eq!(edit.text(), "abcd");
        press(&mut edit, KeyCode::Delete);
        assert_eq!(edit.text(), "abd");
    }

    #[test]
    fn undo_goes_back_a_word_at_a_time_and_redo_returns() {
        let mut edit = plain("");
        type_text(&mut edit, "hello big world");
        ctrl(&mut edit, 'z');
        assert_eq!(edit.text(), "hello big");
        ctrl(&mut edit, 'z');
        assert_eq!(edit.text(), "hello");
        ctrl(&mut edit, 'y');
        assert_eq!(edit.text(), "hello big");
        ctrl(&mut edit, 'u');
        ctrl(&mut edit, 'u');
        assert_eq!(edit.text(), "");
        ctrl(&mut edit, 'z');
        assert_eq!(edit.take_message().as_deref(), Some("nothing to undo"));
        ctrl(&mut edit, 'r');
        ctrl(&mut edit, 'r');
        ctrl(&mut edit, 'r');
        assert_eq!(edit.text(), "hello big world");
        ctrl(&mut edit, 'y');
        assert_eq!(edit.take_message().as_deref(), Some("nothing to redo"));
    }

    #[test]
    fn a_run_of_deleting_is_one_undo_step() {
        let mut edit = plain("hello");
        press(&mut edit, KeyCode::End);
        for _ in 0..3 {
            press(&mut edit, KeyCode::Backspace);
        }
        type_text(&mut edit, "p");
        assert_eq!(edit.text(), "hep");
        ctrl(&mut edit, 'z');
        assert_eq!(edit.text(), "he");
        ctrl(&mut edit, 'z');
        assert_eq!(edit.text(), "hello");
    }

    #[test]
    fn esc_asks_to_leave_ctrl_c_to_quit_and_ctrl_s_to_write() {
        let mut edit = plain("one");
        assert_eq!(press(&mut edit, KeyCode::Esc), Action::Leave);
        assert_eq!(edit.mode(), Mode::Insert, "esc never enters normal mode");
        assert_eq!(ctrl(&mut edit, 'c'), Action::Interrupt);
        assert_eq!(ctrl(&mut edit, 's'), Action::Write);
        assert_eq!(edit.text(), "one");
    }

    #[test]
    fn ctrl_w_leads_the_pane_keys_and_types_nothing() {
        use super::super::{FocusMove, Resize};
        let mut edit = plain("one");
        for (c, action) in [
            ('h', Action::Focus(FocusMove::Left)),
            ('l', Action::Focus(FocusMove::Right)),
            ('w', Action::Focus(FocusMove::Next)),
            ('>', Action::Resize(Resize::Widen)),
            ('v', Action::ToggleKeys),
            ('z', Action::None),
        ] {
            assert_eq!(ctrl(&mut edit, 'w'), Action::None);
            assert_eq!(press(&mut edit, KeyCode::Char(c)), action, "{c}");
        }
        assert_eq!(edit.text(), "one");
        // Tab types here, so it is no focus key.
        assert_eq!(press(&mut edit, KeyCode::Tab), Action::None);
        assert_eq!(edit.text(), "  one");
    }

    #[test]
    fn ctrl_w_v_is_the_toggle_in_vim_mode_too() {
        let mut edit = VimEdit::new("one");
        assert_eq!(ctrl(&mut edit, 'w'), Action::None);
        assert_eq!(press(&mut edit, KeyCode::Char('v')), Action::ToggleKeys);
        assert_eq!(edit.mode(), Mode::Normal, "not visual mode");
    }

    #[test]
    fn switching_keeps_the_text_the_cursor_and_the_undo_history() {
        let mut edit = VimEdit::new("abc def");
        for c in "wx".chars() {
            press(&mut edit, KeyCode::Char(c));
        }
        edit.set_plain(true);
        assert_eq!(edit.mode(), Mode::Insert);
        assert_eq!((edit.text().as_str(), edit.cursor().col), ("abc ef", 4));
        type_text(&mut edit, "D");
        assert_eq!(edit.text(), "abc Def");
        edit.set_plain(false);
        assert_eq!(edit.mode(), Mode::Normal);
        press(&mut edit, KeyCode::Char('u'));
        assert_eq!(edit.text(), "abc ef");
        press(&mut edit, KeyCode::Char('u'));
        assert_eq!(edit.text(), "abc def", "a step made with vim keys");
    }

    #[test]
    fn switching_drops_a_selection_and_a_half_typed_command() {
        let mut edit = VimEdit::new("abc\ndef");
        for c in "vj2d".chars() {
            press(&mut edit, KeyCode::Char(c));
        }
        edit.set_plain(true);
        assert_eq!(edit.selection(), None);
        assert_eq!(edit.pending_keys(), "");
        edit.set_plain(false);
        press(&mut edit, KeyCode::Char(':'));
        edit.set_plain(true);
        assert_eq!(edit.cmdline(), None);
    }
}
