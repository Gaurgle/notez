//! The quit question that `q` opens in the tree browser and on the todo
//! board: `quit? y/n`. `y` or a second `q` quits, `n` or Esc closes it,
//! and every other key is inert while it shows. The `:q` family and Ctrl-c
//! never open it. The loops own the quit itself; this module holds the open
//! state, the key rule and the box.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::prelude::*;

use super::prompt::Confirm;

/// The dialog's question.
const QUESTION: &str = "quit? y/n";
/// The second line while a sync runs.
const SYNC_RUNNING: &str = "a sync is running; quitting waits for it";

/// What a key means to the quit dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum QuitKey {
    /// `q` with the dialog closed: it opens.
    Open,
    /// The loop quits now, through its usual quit path. The dialog closed.
    Quit,
    /// The dialog closed without a quit.
    Close,
    /// With the dialog open: an inert key, the loop drops it. With the
    /// dialog closed: not the dialog's key, the loop handles it.
    Ignore,
}

/// The quit dialog: open or closed.
#[derive(Debug, Default)]
pub(super) struct QuitDialog {
    open: bool,
}

impl QuitDialog {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    /// Answer `key` and update the dialog. The loop calls this for every
    /// key while the dialog is open, and for `q` where `q` used to quit.
    pub(super) fn press(&mut self, key: KeyEvent) -> QuitKey {
        let answer = rule(self.open, key);
        match answer {
            QuitKey::Open => self.open = true,
            QuitKey::Quit | QuitKey::Close => self.open = false,
            QuitKey::Ignore => {}
        }
        answer
    }

    /// Draw the box over the bordered pane `pane`, with the sync line when
    /// `sync_running`. Nothing while the dialog is closed.
    pub(super) fn render(&self, frame: &mut Frame, pane: Rect, sync_running: bool) {
        if self.open {
            popup(sync_running).render(frame, pane);
        }
    }
}

/// The key rule. A closed dialog opens on `q` with any modifier, as `q`
/// quit before it. Ctrl-c quits as it always does, so it quits from the
/// dialog too.
fn rule(open: bool, key: KeyEvent) -> QuitKey {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    let plain = !ctrl && !key.modifiers.contains(KeyModifiers::ALT);
    match (open, key.code) {
        (false, KeyCode::Char('q')) => QuitKey::Open,
        (true, KeyCode::Char('c')) if ctrl => QuitKey::Quit,
        (true, KeyCode::Char('y' | 'q')) if plain => QuitKey::Quit,
        (true, KeyCode::Char('n')) if plain => QuitKey::Close,
        (true, KeyCode::Esc) => QuitKey::Close,
        _ => QuitKey::Ignore,
    }
}

/// The box: the question, and the sync line while a sync runs.
fn popup(sync_running: bool) -> Confirm<'static> {
    Confirm {
        title: "quit",
        body: QUESTION,
        hint: if sync_running { SYNC_RUNNING } else { "" },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{VimCommandMode, VimKey};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ch(c: char) -> KeyEvent {
        key(KeyCode::Char(c))
    }

    /// The dialog after `q`.
    fn asked() -> QuitDialog {
        let mut dialog = QuitDialog::default();
        assert_eq!(dialog.press(ch('q')), QuitKey::Open);
        assert!(dialog.is_open());
        dialog
    }

    #[test]
    fn q_then_y_quits() {
        let mut dialog = asked();
        assert_eq!(dialog.press(ch('y')), QuitKey::Quit);
        assert!(!dialog.is_open());
    }

    #[test]
    fn q_then_q_quits() {
        let mut dialog = asked();
        assert_eq!(dialog.press(ch('q')), QuitKey::Quit);
        assert!(!dialog.is_open());
    }

    #[test]
    fn q_then_n_or_esc_stays_and_the_next_q_asks_again() {
        for close in [ch('n'), key(KeyCode::Esc)] {
            let mut dialog = asked();
            assert_eq!(dialog.press(close), QuitKey::Close, "{close:?}");
            assert!(!dialog.is_open(), "{close:?}");
            assert_eq!(dialog.press(ch('q')), QuitKey::Open, "{close:?}");
            assert!(dialog.is_open(), "{close:?}");
        }
    }

    #[test]
    fn another_key_in_the_dialog_does_nothing() {
        let others = [
            ch('j'),
            ch('Y'),
            ch('Q'),
            ch(':'),
            ch('?'),
            key(KeyCode::Enter),
            key(KeyCode::Down),
            key(KeyCode::Tab),
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT),
            KeyEvent::new(KeyCode::Char('y'), KeyModifiers::CONTROL),
        ];
        let mut dialog = asked();
        for other in others {
            assert_eq!(dialog.press(other), QuitKey::Ignore, "{other:?}");
            assert!(dialog.is_open(), "{other:?}");
        }
        assert_eq!(dialog.press(ch('y')), QuitKey::Quit, "still answers after them");
    }

    #[test]
    fn only_q_opens_it_and_ctrl_c_quits_from_it() {
        let mut dialog = QuitDialog::default();
        for other in [ch('y'), ch('n'), key(KeyCode::Esc), ch('Q'), KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL)] {
            assert_eq!(dialog.press(other), QuitKey::Ignore, "{other:?}");
            assert!(!dialog.is_open(), "{other:?}");
        }
        let mut dialog = asked();
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(dialog.press(ctrl_c), QuitKey::Quit);
    }

    /// `:q` reaches the loops as a finished command from the `:` line, not
    /// as a `q` key, so it quits without the dialog.
    #[test]
    fn colon_q_commands_quit_without_the_dialog() {
        for cmd in [":q", ":wq", ":qa", ":q!"] {
            let mut vim = VimCommandMode::new();
            let mut last = VimKey::NotConsumed;
            for c in cmd.chars() {
                last = vim.handle_key(ch(c));
                assert_ne!(last, VimKey::NotConsumed, "{cmd}: {c} goes to the : line");
            }
            assert_eq!(last, VimKey::Consumed, "{cmd}");
            let done = vim.handle_key(key(KeyCode::Enter));
            assert_eq!(done, VimKey::Command(cmd.to_string()));
            assert!(VimCommandMode::is_quit(cmd), "{cmd}");
        }
    }

    fn drawn(dialog: &QuitDialog, sync_running: bool) -> String {
        let mut terminal = Terminal::new(TestBackend::new(60, 12)).unwrap();
        terminal
            .draw(|frame| dialog.render(frame, Rect::new(0, 0, 60, 12), sync_running))
            .unwrap();
        let buf = terminal.backend().buffer().clone();
        (0..buf.area.height)
            .map(|y| (0..buf.area.width).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_sync_line_shows_only_while_a_sync_runs() {
        let dialog = asked();
        let idle = drawn(&dialog, false);
        assert!(idle.contains(QUESTION), "{idle}");
        assert!(!idle.contains("sync"), "{idle}");
        let syncing = drawn(&dialog, true);
        assert!(syncing.contains(QUESTION), "{syncing}");
        assert!(syncing.contains("a sync is running; quitting waits for it"), "{syncing}");
    }

    #[test]
    fn a_closed_dialog_draws_nothing_and_the_box_never_names_qq() {
        let closed = drawn(&QuitDialog::default(), true);
        assert!(closed.trim().is_empty(), "{closed}");
        for sync_running in [false, true] {
            let text = drawn(&asked(), sync_running);
            assert!(!text.contains("qq"), "{text}");
        }
    }
}
