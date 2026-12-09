//! Keys and mouse while the editor pane is open, for `event_loop`: what a
//! key means with the tree or the preview focused, where a mouse event
//! goes, and the pane actions an editor key asked for.
//!
//! With the tree focused only navigation reaches the tree's own handling.
//! Everything that would rename, move, delete or create is refused until
//! the editor is closed, so the file being edited cannot change under it.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;

use super::editor::{Editor, EditorOutcome};
use super::input::{preview_focus_key, PreviewFocusKey};
use crate::tui::edit_panes::{Border, EditPane, EditPanes, EditPress};
use crate::tui::vim_edit::{FocusMove, Resize};

/// The footer message for a tree key that waits for the editor to close.
pub(super) const REFUSED: &str = "not while the editor is open: :q in the editor closes it";

/// What a key does while the editor is open and another pane has focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OutsideKey {
    /// A pane key, handled here.
    Done,
    /// A navigation key: the tree's own handling takes it.
    Pass,
    /// `q` or Ctrl-c: quit, asking first about unsaved changes.
    Quit,
    /// `e` or Enter on the tree: edit the selected file instead. On a
    /// folder, Enter (`or_pass`) goes on to the tree and `e` does nothing.
    Open { or_pass: bool },
    /// Scroll the preview by this many lines.
    ScrollPreview(i32),
    /// A key that waits for the editor to close.
    Refused,
}

/// The meaning of `key` with `panes.focus` on the tree or the preview. Pane
/// keys act on `panes` at once; `width` is the body's width and `page` the
/// preview's PgDn/PgUp step.
pub(super) fn outside_key(
    key: KeyEvent,
    panes: &mut EditPanes,
    width: u16,
    page: i32,
) -> OutsideKey {
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('c') => OutsideKey::Quit,
            _ => OutsideKey::Refused,
        };
    }
    if panes.handle_key(key.code, width) {
        return OutsideKey::Done;
    }
    match key.code {
        KeyCode::Esc => {
            panes.focus = EditPane::Editor;
            return OutsideKey::Done;
        }
        KeyCode::Char('q') => return OutsideKey::Quit,
        KeyCode::Char('?') => return OutsideKey::Pass,
        _ => {}
    }
    if panes.focus == EditPane::Preview {
        return match preview_focus_key(key.code, page) {
            PreviewFocusKey::Scroll(delta) => OutsideKey::ScrollPreview(delta),
            PreviewFocusKey::Inert => OutsideKey::Done,
            PreviewFocusKey::Pass => OutsideKey::Refused,
        };
    }
    match key.code {
        KeyCode::Char('e') => OutsideKey::Open { or_pass: false },
        KeyCode::Enter => OutsideKey::Open { or_pass: true },
        KeyCode::Char('j' | 'k' | 'h' | 'l' | 'i')
        | KeyCode::Down
        | KeyCode::Up
        | KeyCode::Left
        | KeyCode::Right
        | KeyCode::PageDown
        | KeyCode::PageUp => OutsideKey::Pass,
        _ => OutsideKey::Refused,
    }
}

/// What a mouse event leaves for the event loop to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EditMouse {
    /// Handled here, or nothing to do.
    Done,
    /// The wheel over the preview: scroll it down or up.
    ScrollPreview { down: bool },
    /// The wheel over the tree: move its cursor a row down or up.
    TreeWheel { down: bool },
    /// A click in the tree, now focused: select the row under it.
    TreeClick,
}

/// Route `mouse` while the editor is open: a drag moves its border, the
/// wheel scrolls the pane under the pointer, a press grabs a border or
/// focuses a pane, and a press in the editor also places its cursor.
pub(super) fn edit_mouse(
    editor: &mut Editor,
    panes: &mut EditPanes,
    body: Rect,
    mouse: MouseEvent,
) -> EditMouse {
    // A drag owns every mouse event until the button comes up. Anything
    // but a drag ends it: a release outside the terminal can be swallowed.
    if panes.dragging.is_some() {
        match mouse.kind {
            MouseEventKind::Drag(MouseButton::Left) => panes.drag_to(body, mouse.column),
            _ => panes.dragging = None,
        }
        return EditMouse::Done;
    }
    match mouse.kind {
        MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
            let down = mouse.kind == MouseEventKind::ScrollDown;
            match panes.pane_at(body, mouse.column, mouse.row) {
                Some(EditPane::Editor) => editor.scroll(down),
                Some(EditPane::Preview) => return EditMouse::ScrollPreview { down },
                Some(EditPane::Tree) => return EditMouse::TreeWheel { down },
                None => {}
            }
        }
        MouseEventKind::Down(MouseButton::Left) => {
            match panes.press(body, mouse.column, mouse.row) {
                EditPress::Pane(EditPane::Editor) => editor.click(mouse.column, mouse.row),
                EditPress::Pane(EditPane::Tree) => return EditMouse::TreeClick,
                _ => {}
            }
        }
        _ => {}
    }
    EditMouse::Done
}

/// Carry out the pane focus move or resize an editor key asked for.
/// Ctrl-w `<` `>` move the editor's right border, as in vim.
pub(super) fn apply_pane_action(outcome: &EditorOutcome, panes: &mut EditPanes, width: u16) {
    match outcome.focus {
        Some(FocusMove::Left) => panes.focus_neighbour(true, width),
        Some(FocusMove::Right) => panes.focus_neighbour(false, width),
        Some(FocusMove::Next) => panes.cycle_focus(true, width),
        Some(FocusMove::Prev) => panes.cycle_focus(false, width),
        None => {}
    }
    match outcome.resize {
        Some(Resize::Narrow) => panes.nudge(Border::Editor, true, width),
        Some(Resize::Widen) => panes.nudge(Border::Editor, false, width),
        Some(Resize::Reset) => panes.reset(),
        None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn focused(focus: EditPane) -> EditPanes {
        EditPanes {
            focus,
            ..EditPanes::default()
        }
    }

    fn open(content: &str) -> (tempfile::TempDir, Editor) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.md");
        std::fs::write(&path, content).unwrap();
        let editor = Editor::open(&path).unwrap();
        (dir, editor)
    }

    fn mouse(kind: MouseEventKind, column: u16, row: u16) -> MouseEvent {
        MouseEvent {
            kind,
            column,
            row,
            modifiers: KeyModifiers::NONE,
        }
    }

    #[test]
    fn with_the_tree_focused_navigation_passes_and_e_or_enter_switch_files() {
        let mut panes = focused(EditPane::Tree);
        for code in [
            KeyCode::Char('j'),
            KeyCode::Char('k'),
            KeyCode::Char('h'),
            KeyCode::Char('l'),
            KeyCode::Char('i'),
            KeyCode::Down,
            KeyCode::Up,
            KeyCode::PageDown,
            KeyCode::Char('?'),
        ] {
            assert_eq!(
                outside_key(press(code), &mut panes, 120, 10),
                OutsideKey::Pass,
                "{code:?}"
            );
        }
        assert_eq!(
            outside_key(press(KeyCode::Char('e')), &mut panes, 120, 10),
            OutsideKey::Open { or_pass: false }
        );
        assert_eq!(
            outside_key(press(KeyCode::Enter), &mut panes, 120, 10),
            OutsideKey::Open { or_pass: true }
        );
        assert_eq!(panes, focused(EditPane::Tree));
    }

    #[test]
    fn keys_that_change_files_are_refused_while_the_editor_is_open() {
        for focus in [EditPane::Tree, EditPane::Preview] {
            let mut panes = focused(focus);
            for c in [
                'd', 'r', 'm', 'n', 'N', 'S', 'o', 't', ' ', ':', '/', 'y', 'R', 'g',
            ] {
                let got = outside_key(press(KeyCode::Char(c)), &mut panes, 120, 10);
                if focus == EditPane::Preview && matches!(c, 'o' | ' ') {
                    assert_eq!(got, OutsideKey::Done, "{c:?}: inert on the preview");
                } else {
                    assert_eq!(got, OutsideKey::Refused, "{focus:?} {c:?}");
                }
            }
            let ctrl_r = KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL);
            assert_eq!(
                outside_key(ctrl_r, &mut panes, 120, 10),
                OutsideKey::Refused
            );
        }
    }

    #[test]
    fn q_and_ctrl_c_ask_to_quit_and_esc_returns_to_the_editor() {
        for focus in [EditPane::Tree, EditPane::Preview] {
            let mut panes = focused(focus);
            assert_eq!(
                outside_key(press(KeyCode::Char('q')), &mut panes, 120, 10),
                OutsideKey::Quit
            );
            let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
            assert_eq!(outside_key(ctrl_c, &mut panes, 120, 10), OutsideKey::Quit);
            assert_eq!(panes.focus, focus);
            assert_eq!(
                outside_key(press(KeyCode::Esc), &mut panes, 120, 10),
                OutsideKey::Done
            );
            assert_eq!(panes.focus, EditPane::Editor);
        }
    }

    #[test]
    fn pane_keys_resize_and_refocus_from_the_tree_and_the_preview() {
        let mut panes = focused(EditPane::Tree);
        let before = panes.layout(Rect::new(0, 0, 200, 30)).tree.unwrap().width;
        assert_eq!(
            outside_key(press(KeyCode::Char('>')), &mut panes, 200, 10),
            OutsideKey::Done
        );
        assert!(panes.layout(Rect::new(0, 0, 200, 30)).tree.unwrap().width > before);
        assert_eq!(
            outside_key(press(KeyCode::Char('3')), &mut panes, 200, 10),
            OutsideKey::Done
        );
        assert_eq!(panes.focus, EditPane::Preview);
        assert_eq!(
            outside_key(press(KeyCode::Tab), &mut panes, 200, 10),
            OutsideKey::Done
        );
        assert_eq!(panes.focus, EditPane::Tree);
    }

    #[test]
    fn with_the_preview_focused_j_k_and_the_page_keys_scroll_it() {
        let mut panes = focused(EditPane::Preview);
        let key = |panes: &mut EditPanes, code| outside_key(press(code), panes, 120, 10);
        assert_eq!(
            key(&mut panes, KeyCode::Char('j')),
            OutsideKey::ScrollPreview(1)
        );
        assert_eq!(key(&mut panes, KeyCode::Up), OutsideKey::ScrollPreview(-1));
        assert_eq!(
            key(&mut panes, KeyCode::PageDown),
            OutsideKey::ScrollPreview(10)
        );
        assert_eq!(key(&mut panes, KeyCode::Char('e')), OutsideKey::Refused);
        assert_eq!(key(&mut panes, KeyCode::Enter), OutsideKey::Done, "inert");
    }

    #[test]
    fn the_wheel_goes_to_the_pane_under_the_pointer() {
        let (_dir, mut editor) = open("1\n2\n3\n4\n5\n");
        let mut panes = EditPanes::default();
        let body = Rect::new(0, 1, 200, 30);
        let wheel = MouseEventKind::ScrollDown;
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(wheel, 5, 5)),
            EditMouse::TreeWheel { down: true }
        );
        assert_eq!(
            edit_mouse(
                &mut editor,
                &mut panes,
                body,
                mouse(MouseEventKind::ScrollUp, 150, 5)
            ),
            EditMouse::ScrollPreview { down: false }
        );
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(wheel, 80, 5)),
            EditMouse::Done
        );
        assert_eq!(panes.focus, EditPane::Editor, "the wheel moves no focus");
    }

    #[test]
    fn a_press_focuses_a_pane_and_a_grab_drags_its_border_until_release() {
        let (_dir, mut editor) = open("one\n");
        let mut panes = EditPanes::default();
        let body = Rect::new(0, 1, 200, 30);
        let down = MouseEventKind::Down(MouseButton::Left);
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(down, 5, 5)),
            EditMouse::TreeClick
        );
        assert_eq!(panes.focus, EditPane::Tree);
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(down, 150, 5)),
            EditMouse::Done
        );
        assert_eq!(panes.focus, EditPane::Preview);
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(down, 80, 5)),
            EditMouse::Done
        );
        assert_eq!(panes.focus, EditPane::Editor);

        // The first border is at column 40.
        edit_mouse(&mut editor, &mut panes, body, mouse(down, 40, 5));
        assert_eq!(panes.dragging, Some(Border::Tree));
        let drag = MouseEventKind::Drag(MouseButton::Left);
        edit_mouse(&mut editor, &mut panes, body, mouse(drag, 55, 9));
        assert_eq!(panes.layout(body).tree.unwrap().width, 55);
        // While dragging, the wheel is not routed anywhere.
        let up = MouseEventKind::Up(MouseButton::Left);
        assert_eq!(
            edit_mouse(&mut editor, &mut panes, body, mouse(up, 55, 9)),
            EditMouse::Done
        );
        assert_eq!(panes.dragging, None);
        assert_eq!(panes.focus, EditPane::Editor, "a drag leaves focus alone");
    }

    #[test]
    fn an_editor_keys_focus_move_and_resize_are_applied() {
        let mut panes = EditPanes::default();
        let outcome = |focus, resize| EditorOutcome {
            focus,
            resize,
            ..EditorOutcome::default()
        };
        apply_pane_action(&outcome(Some(FocusMove::Left), None), &mut panes, 200);
        assert_eq!(panes.focus, EditPane::Tree);
        apply_pane_action(&outcome(Some(FocusMove::Prev), None), &mut panes, 200);
        assert_eq!(panes.focus, EditPane::Preview);
        apply_pane_action(&outcome(Some(FocusMove::Next), None), &mut panes, 200);
        apply_pane_action(&outcome(Some(FocusMove::Right), None), &mut panes, 200);
        assert_eq!(panes.focus, EditPane::Editor);

        let editor_width = |panes: &EditPanes| panes.layout(Rect::new(0, 0, 200, 30)).editor.width;
        let before = editor_width(&panes);
        apply_pane_action(&outcome(None, Some(Resize::Widen)), &mut panes, 200);
        assert_eq!(editor_width(&panes), before + 10);
        apply_pane_action(&outcome(None, Some(Resize::Narrow)), &mut panes, 200);
        apply_pane_action(&outcome(None, Some(Resize::Narrow)), &mut panes, 200);
        assert_eq!(editor_width(&panes), before - 10);
        apply_pane_action(&outcome(None, Some(Resize::Reset)), &mut panes, 200);
        assert_eq!(editor_width(&panes), before);
    }
}
