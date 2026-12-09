//! The tree browser's three panes while the editor is open: the tree, the
//! editor and the live preview, the two borders between them, and which
//! pane has focus.
//!
//! The same conventions as the two-pane model in `panes`: pure state and
//! geometry, a one-column strip between panes is the border a drag grabs,
//! with the same grip mark, grab slop and minimum widths. Session state
//! only: every editor opens at 1/5, 2/5, 2/5 with the editor focused.
//!
//! Each border is kept as its distance from the left edge in hundredths of
//! a percent of the width, so the split survives a terminal resize and a
//! drag still lands the border on the pointer's column. A border moved by a
//! key or a drag stops where a pane would fall under its minimum width; it
//! never pushes the other border.
//!
//! Narrow terminals drop panes: under 66 columns the preview goes, and
//! under 45 the tree goes too and the editor takes the whole body.

use crossterm::event::KeyCode;
use ratatui::layout::{Position, Rect};

use super::panes::{BORDER_WIDTH, GRAB_SLOP, GRIP_ROWS, MIN_LIST_WIDTH, MIN_PREVIEW_WIDTH};

/// The tree's share of the width when an editor opens and after `=`, in
/// hundredths of a percent: one fifth.
pub const DEFAULT_TREE: u16 = 2000;

/// Where the editor ends, from the left edge: three fifths, so the editor
/// and the preview get two fifths each.
pub const DEFAULT_EDITOR_END: u16 = 6000;

/// What one `<` or `>` moves a border, as `panes::SPLIT_STEP`: five percent.
pub const STEP: u16 = 500;

/// Narrowest the editor pane gets, borders included.
pub const MIN_EDITOR_WIDTH: u16 = 20;

/// The whole width in the unit the borders are kept in.
const FULL: u32 = 10_000;

/// One of the three panes. The number is the key that focuses it and the
/// number its title shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditPane {
    Tree,
    #[default]
    Editor,
    Preview,
}

impl EditPane {
    pub fn number(self) -> u8 {
        match self {
            EditPane::Tree => 1,
            EditPane::Editor => 2,
            EditPane::Preview => 3,
        }
    }
}

/// One of the two borders, named by the pane on its left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Border {
    /// Between the tree and the editor.
    Tree,
    /// Between the editor and the preview.
    Editor,
}

/// What a left press over the body hit, checked in this order: a border's
/// grab zone, then the pane under the pointer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditPress {
    Grab(Border),
    Pane(EditPane),
    Outside,
}

/// The rects of one draw. A pane dropped for lack of room is `None`, and so
/// is the border on its side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditLayout {
    pub tree: Option<Rect>,
    pub editor: Rect,
    pub preview: Option<Rect>,
    /// The border strips, indexed as `Border::Tree`, `Border::Editor`.
    pub borders: [Option<Rect>; 2],
}

/// The split and focus of the three panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditPanes {
    /// The tree's width, as asked. `layout` clamps what it yields.
    pub tree: u16,
    /// The tree's and the editor's width together, as asked.
    pub editor_end: u16,
    pub focus: EditPane,
    /// The border being dragged: its grip is lit and every mouse event goes
    /// to the drag until the button comes up.
    pub dragging: Option<Border>,
}

impl Default for EditPanes {
    fn default() -> Self {
        Self {
            tree: DEFAULT_TREE,
            editor_end: DEFAULT_EDITOR_END,
            focus: EditPane::Editor,
            dragging: None,
        }
    }
}

/// `share` of `width` in columns, rounded half up.
fn columns_of(width: u16, share: u16) -> u16 {
    ((u32::from(width) * u32::from(share) + FULL / 2) / FULL) as u16
}

/// The share `columns` is of `width`, rounded to the nearest unit.
fn share_of(width: u16, columns: u16) -> u16 {
    let width = u32::from(width.max(1));
    ((u32::from(columns) * FULL + width / 2) / width).min(FULL) as u16
}

/// Narrowest body that holds all three panes and both borders.
const fn three_pane_width() -> u16 {
    MIN_LIST_WIDTH + BORDER_WIDTH + MIN_EDITOR_WIDTH + BORDER_WIDTH + MIN_PREVIEW_WIDTH
}

/// Narrowest body that holds the tree, a border and the editor.
const fn two_pane_width() -> u16 {
    MIN_LIST_WIDTH + BORDER_WIDTH + MIN_EDITOR_WIDTH
}

impl EditPanes {
    /// The columns of the two borders from the left edge of a body
    /// `width` wide, each `None` when its pane is dropped. Held so every
    /// shown pane keeps its minimum width; the tree wins, then the editor.
    fn border_columns(&self, width: u16) -> (Option<u16>, Option<u16>) {
        if width < two_pane_width() {
            return (None, None);
        }
        let asked = columns_of(width, self.tree);
        if width < three_pane_width() {
            let max = width - BORDER_WIDTH - MIN_EDITOR_WIDTH;
            return (Some(asked.clamp(MIN_LIST_WIDTH, max)), None);
        }
        let max = width - 2 * BORDER_WIDTH - MIN_EDITOR_WIDTH - MIN_PREVIEW_WIDTH;
        let first = asked.clamp(MIN_LIST_WIDTH, max);
        let second = columns_of(width, self.editor_end).clamp(
            first + BORDER_WIDTH + MIN_EDITOR_WIDTH,
            width - BORDER_WIDTH - MIN_PREVIEW_WIDTH,
        );
        (Some(first), Some(second))
    }

    /// The rects of the panes and borders in `total`. Their widths add up
    /// to `total.width`.
    pub fn layout(&self, total: Rect) -> EditLayout {
        let strip = |column: u16| Rect {
            x: total.x + column,
            width: BORDER_WIDTH,
            ..total
        };
        let span = |from: u16, to: u16| Rect {
            x: total.x + from,
            width: to - from,
            ..total
        };
        match self.border_columns(total.width) {
            (Some(first), Some(second)) => EditLayout {
                tree: Some(span(0, first)),
                editor: span(first + BORDER_WIDTH, second),
                preview: Some(span(second + BORDER_WIDTH, total.width)),
                borders: [Some(strip(first)), Some(strip(second))],
            },
            (Some(first), None) => EditLayout {
                tree: Some(span(0, first)),
                editor: span(first + BORDER_WIDTH, total.width),
                preview: None,
                borders: [Some(strip(first)), None],
            },
            _ => EditLayout {
                tree: None,
                editor: total,
                preview: None,
                borders: [None, None],
            },
        }
    }

    /// Whether `pane` is drawn in a body `width` wide.
    pub fn shows(&self, pane: EditPane, width: u16) -> bool {
        match pane {
            EditPane::Editor => true,
            EditPane::Tree => width >= two_pane_width(),
            EditPane::Preview => width >= three_pane_width(),
        }
    }

    /// Called on every draw: focus falls back to the editor when the body
    /// no longer shows the focused pane, and a drag ends when its border is
    /// gone.
    pub fn fit(&mut self, width: u16) {
        if !self.shows(self.focus, width) {
            self.focus = EditPane::Editor;
        }
        let (first, second) = self.border_columns(width);
        match self.dragging {
            Some(Border::Tree) if first.is_none() => self.dragging = None,
            Some(Border::Editor) if second.is_none() => self.dragging = None,
            _ => {}
        }
    }

    /// Focus `pane`, unless the body is too narrow to show it.
    pub fn focus(&mut self, pane: EditPane, width: u16) {
        if self.shows(pane, width) {
            self.focus = pane;
        }
    }

    /// Tab (`forward`) or Shift-Tab: the next shown pane, wrapping.
    pub fn cycle_focus(&mut self, forward: bool, width: u16) {
        const ORDER: [EditPane; 3] = [EditPane::Tree, EditPane::Editor, EditPane::Preview];
        let at = ORDER.iter().position(|&p| p == self.focus).unwrap_or(1);
        let step = if forward { 1 } else { ORDER.len() - 1 };
        let mut next = at;
        for _ in 0..ORDER.len() {
            next = (next + step) % ORDER.len();
            if self.shows(ORDER[next], width) {
                break;
            }
        }
        self.focus = ORDER[next];
    }

    /// Ctrl-w `h` (`left`) or `l`: the neighbouring pane, staying put at
    /// either end.
    pub fn focus_neighbour(&mut self, left: bool, width: u16) {
        let target = match (self.focus, left) {
            (EditPane::Editor, true) => EditPane::Tree,
            (EditPane::Preview, true) | (EditPane::Tree, false) => EditPane::Editor,
            (EditPane::Editor, false) => EditPane::Preview,
            (pane, _) => pane,
        };
        self.focus(target, width);
    }

    /// The border `<` and `>` move for the focused pane: the tree's own
    /// right border, and the one between the editor and the preview for
    /// either of those.
    pub fn focused_border(&self) -> Border {
        match self.focus {
            EditPane::Tree => Border::Tree,
            EditPane::Editor | EditPane::Preview => Border::Editor,
        }
    }

    /// Put `border` at `column` from the left edge of a body `width` wide,
    /// stopped where a pane on either side would fall under its minimum.
    /// Nothing when the body does not show that border.
    fn set_border(&mut self, border: Border, column: u16, width: u16) {
        let (first, second) = self.border_columns(width);
        match (border, first, second) {
            (Border::Tree, Some(_), second) => {
                let right = second.unwrap_or(width);
                let max = right.saturating_sub(BORDER_WIDTH + MIN_EDITOR_WIDTH);
                let column = column.clamp(MIN_LIST_WIDTH, max.max(MIN_LIST_WIDTH));
                self.tree = share_of(width, column);
            }
            (Border::Editor, Some(first), Some(_)) => {
                let min = first + BORDER_WIDTH + MIN_EDITOR_WIDTH;
                let max = width - BORDER_WIDTH - MIN_PREVIEW_WIDTH;
                self.editor_end = share_of(width, column.clamp(min, max.max(min)));
            }
            _ => {}
        }
    }

    /// `<` (`left`) or `>`: move `border` one step, from where it is drawn,
    /// so a key after a run past the limit moves at once.
    pub fn nudge(&mut self, border: Border, left: bool, width: u16) {
        let (first, second) = self.border_columns(width);
        let Some(at) = (match border {
            Border::Tree => first,
            Border::Editor => second,
        }) else {
            return;
        };
        let step = columns_of(width, STEP).max(1);
        let column = if left {
            at.saturating_sub(step)
        } else {
            at.saturating_add(step)
        };
        self.set_border(border, column, width);
    }

    /// `=`: both borders back to 1/5, 2/5, 2/5.
    pub fn reset(&mut self) {
        self.tree = DEFAULT_TREE;
        self.editor_end = DEFAULT_EDITOR_END;
    }

    /// The pane keys while the tree or the preview has focus: `<` `>` move
    /// the focused pane's border, `=` resets, `1` `2` `3` focus a pane, Tab
    /// and Shift-Tab cycle. Returns false for any other key.
    pub fn handle_key(&mut self, code: KeyCode, width: u16) -> bool {
        match code {
            KeyCode::Char('<') => self.nudge(self.focused_border(), true, width),
            KeyCode::Char('>') => self.nudge(self.focused_border(), false, width),
            KeyCode::Char('=') => self.reset(),
            KeyCode::Char('1') => self.focus(EditPane::Tree, width),
            KeyCode::Char('2') => self.focus(EditPane::Editor, width),
            KeyCode::Char('3') => self.focus(EditPane::Preview, width),
            KeyCode::Tab => self.cycle_focus(true, width),
            KeyCode::BackTab => self.cycle_focus(false, width),
            _ => return false,
        }
        true
    }

    /// The border whose strip, or `GRAB_SLOP` columns either side of it,
    /// holds (`x`, `y`).
    pub fn grab_hit(&self, total: Rect, x: u16, y: u16) -> Option<Border> {
        if y < total.y || y >= total.y + total.height {
            return None;
        }
        let layout = self.layout(total);
        [Border::Tree, Border::Editor]
            .into_iter()
            .zip(layout.borders)
            .find(|(_, strip)| strip.is_some_and(|strip| x.abs_diff(strip.x) <= GRAB_SLOP))
            .map(|(border, _)| border)
    }

    /// The pane containing (`x`, `y`). A border strip belongs to no pane.
    pub fn pane_at(&self, total: Rect, x: u16, y: u16) -> Option<EditPane> {
        let layout = self.layout(total);
        let at = Position { x, y };
        if layout.tree.is_some_and(|tree| tree.contains(at)) {
            Some(EditPane::Tree)
        } else if layout.preview.is_some_and(|preview| preview.contains(at)) {
            Some(EditPane::Preview)
        } else if layout.editor.contains(at) {
            Some(EditPane::Editor)
        } else {
            None
        }
    }

    /// A left press at (`x`, `y`): grabbing a border starts a drag and
    /// leaves focus alone; otherwise the pane under the pointer is focused.
    pub fn press(&mut self, total: Rect, x: u16, y: u16) -> EditPress {
        if let Some(border) = self.grab_hit(total, x, y) {
            self.dragging = Some(border);
            return EditPress::Grab(border);
        }
        match self.pane_at(total, x, y) {
            Some(pane) => {
                self.focus = pane;
                EditPress::Pane(pane)
            }
            None => EditPress::Outside,
        }
    }

    /// While dragging, the pointer is at column `x`: the dragged border
    /// goes under it, stopped at its limits.
    pub fn drag_to(&mut self, total: Rect, x: u16) {
        if let Some(border) = self.dragging {
            self.set_border(border, x.saturating_sub(total.x), total.width);
        }
    }

    /// The cells of each border's grip mark: `GRIP_ROWS` tall, centred on
    /// the body, as `Panes::grip`. `None` for a dropped border, or when the
    /// body is shorter than the grip.
    pub fn grips(&self, total: Rect) -> [Option<Rect>; 2] {
        if total.height < GRIP_ROWS {
            return [None, None];
        }
        let y = total.y + (total.height - GRIP_ROWS) / 2;
        self.layout(total).borders.map(|strip| {
            strip.map(|strip| Rect {
                y,
                height: GRIP_ROWS,
                ..strip
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(width: u16) -> Rect {
        Rect::new(2, 1, width, 30)
    }

    /// The widths of the tree, the editor and the preview, 0 when dropped.
    fn widths(panes: &EditPanes, width: u16) -> (u16, u16, u16) {
        let layout = panes.layout(area(width));
        (
            layout.tree.map_or(0, |r| r.width),
            layout.editor.width,
            layout.preview.map_or(0, |r| r.width),
        )
    }

    #[test]
    fn the_default_split_is_one_fifth_two_fifths_two_fifths() {
        let panes = EditPanes::default();
        assert_eq!(panes.focus, EditPane::Editor);
        // 200 columns: 40, a border, 79, a border, 79.
        assert_eq!(widths(&panes, 200), (40, 79, 79));
        let layout = panes.layout(area(200));
        let [first, second] = layout.borders.map(|b| b.unwrap());
        assert_eq!(first.x, 2 + 40);
        assert_eq!(second.x, 2 + 120);
        assert_eq!(layout.editor.x, first.x + 1);
        assert_eq!(layout.preview.unwrap().x, second.x + 1);
    }

    #[test]
    fn layout_widths_add_up_and_every_pane_keeps_its_minimum() {
        for width in [66u16, 67, 80, 100, 121, 200, 333] {
            for tree in [0u16, 1000, 2000, 5000, 9000, 10_000] {
                for editor_end in [0u16, 3000, 6000, 10_000] {
                    let panes = EditPanes {
                        tree,
                        editor_end,
                        ..EditPanes::default()
                    };
                    let (t, e, p) = widths(&panes, width);
                    let at = format!("width {width} tree {tree} end {editor_end}");
                    assert_eq!(t + 1 + e + 1 + p, width, "{at}");
                    assert!(t >= MIN_LIST_WIDTH, "{at}: tree {t}");
                    assert!(e >= MIN_EDITOR_WIDTH, "{at}: editor {e}");
                    assert!(p >= MIN_PREVIEW_WIDTH, "{at}: preview {p}");
                }
            }
        }
    }

    #[test]
    fn a_narrow_body_drops_the_preview_and_then_the_tree() {
        let panes = EditPanes::default();
        assert_eq!(widths(&panes, 66), (24, 20, 20));
        // One column short of three panes: the editor takes the preview's room.
        let (tree, editor, preview) = widths(&panes, 65);
        assert_eq!((tree, preview), (24, 0));
        assert_eq!(tree + 1 + editor, 65);
        let layout = panes.layout(area(65));
        assert!(layout.borders[0].is_some() && layout.borders[1].is_none());
        assert_eq!(widths(&panes, 45), (24, 20, 0));
        // Too narrow for the tree as well: the editor takes the body.
        let layout = panes.layout(area(44));
        assert_eq!(layout.tree, None);
        assert_eq!(layout.editor, area(44));
        assert_eq!(layout.borders, [None, None]);
    }

    #[test]
    fn focus_keys_pick_a_pane_and_tab_cycles() {
        let mut panes = EditPanes::default();
        assert!(panes.handle_key(KeyCode::Char('1'), 120));
        assert_eq!(panes.focus, EditPane::Tree);
        panes.handle_key(KeyCode::Char('3'), 120);
        assert_eq!(panes.focus, EditPane::Preview);
        panes.handle_key(KeyCode::Char('2'), 120);
        assert_eq!(panes.focus, EditPane::Editor);
        panes.handle_key(KeyCode::Tab, 120);
        assert_eq!(panes.focus, EditPane::Preview);
        panes.handle_key(KeyCode::Tab, 120);
        assert_eq!(panes.focus, EditPane::Tree);
        panes.handle_key(KeyCode::BackTab, 120);
        assert_eq!(panes.focus, EditPane::Preview);
        assert!(!panes.handle_key(KeyCode::Char('j'), 120));
    }

    #[test]
    fn a_dropped_pane_cannot_take_focus_and_loses_it() {
        let mut panes = EditPanes::default();
        panes.handle_key(KeyCode::Char('3'), 60);
        assert_eq!(panes.focus, EditPane::Editor, "no preview at 60 columns");
        panes.handle_key(KeyCode::Tab, 60);
        assert_eq!(panes.focus, EditPane::Tree, "tab skips the dropped preview");
        panes.handle_key(KeyCode::Tab, 60);
        assert_eq!(panes.focus, EditPane::Editor);
        panes.handle_key(KeyCode::Tab, 40);
        assert_eq!(
            panes.focus,
            EditPane::Editor,
            "alone, the editor keeps focus"
        );
        panes.focus = EditPane::Preview;
        panes.fit(60);
        assert_eq!(panes.focus, EditPane::Editor);
        panes.focus = EditPane::Tree;
        panes.fit(60);
        assert_eq!(panes.focus, EditPane::Tree);
        panes.fit(40);
        assert_eq!(panes.focus, EditPane::Editor);
    }

    #[test]
    fn focus_neighbour_steps_one_pane_and_stops_at_the_ends() {
        let mut panes = EditPanes::default();
        panes.focus_neighbour(true, 120);
        assert_eq!(panes.focus, EditPane::Tree);
        panes.focus_neighbour(true, 120);
        assert_eq!(panes.focus, EditPane::Tree);
        panes.focus_neighbour(false, 120);
        panes.focus_neighbour(false, 120);
        assert_eq!(panes.focus, EditPane::Preview);
        panes.focus_neighbour(false, 120);
        assert_eq!(panes.focus, EditPane::Preview);
    }

    #[test]
    fn the_split_keys_move_the_focused_panes_border() {
        // Tree focused: its own right border; the preview keeps its width.
        let mut panes = EditPanes {
            focus: EditPane::Tree,
            ..EditPanes::default()
        };
        panes.handle_key(KeyCode::Char('>'), 200);
        assert_eq!(widths(&panes, 200), (50, 69, 79));
        panes.handle_key(KeyCode::Char('<'), 200);
        assert_eq!(widths(&panes, 200), (40, 79, 79));
        // Preview focused: the border on its left; the tree keeps its width.
        panes.focus = EditPane::Preview;
        panes.handle_key(KeyCode::Char('<'), 200);
        assert_eq!(widths(&panes, 200), (40, 69, 89));
        panes.handle_key(KeyCode::Char('>'), 200);
        panes.handle_key(KeyCode::Char('>'), 200);
        assert_eq!(widths(&panes, 200), (40, 89, 69));
        panes.handle_key(KeyCode::Char('='), 200);
        assert_eq!(widths(&panes, 200), (40, 79, 79));
        assert_eq!(panes.focus, EditPane::Preview, "reset keeps the focus");
    }

    #[test]
    fn a_border_stops_at_the_minimum_widths_and_never_pushes_the_other() {
        let mut panes = EditPanes {
            focus: EditPane::Tree,
            ..EditPanes::default()
        };
        for _ in 0..30 {
            panes.handle_key(KeyCode::Char('>'), 200);
        }
        assert_eq!(
            widths(&panes, 200),
            (99, 20, 79),
            "the editor at its minimum"
        );
        for _ in 0..30 {
            panes.handle_key(KeyCode::Char('<'), 200);
        }
        assert_eq!(widths(&panes, 200), (24, 95, 79), "the tree at its minimum");
        // One key back moves at once: the kept share was snapped.
        panes.handle_key(KeyCode::Char('>'), 200);
        assert_eq!(widths(&panes, 200).0, 34);

        panes.focus = EditPane::Preview;
        for _ in 0..30 {
            panes.handle_key(KeyCode::Char('>'), 200);
        }
        assert_eq!(
            widths(&panes, 200),
            (34, 144, 20),
            "the preview at its minimum"
        );
        for _ in 0..30 {
            panes.handle_key(KeyCode::Char('<'), 200);
        }
        assert_eq!(widths(&panes, 200), (34, 20, 144));
    }

    #[test]
    fn a_default_tree_under_its_minimum_still_moves_on_the_first_key() {
        // 100 columns: a fifth is 20, held at 24.
        let mut panes = EditPanes {
            focus: EditPane::Tree,
            ..EditPanes::default()
        };
        assert_eq!(widths(&panes, 100).0, 24);
        panes.handle_key(KeyCode::Char('>'), 100);
        assert_eq!(widths(&panes, 100).0, 29);
    }

    #[test]
    fn the_split_keys_do_nothing_for_a_dropped_border() {
        let mut panes = EditPanes::default();
        let before = panes;
        // No preview at 60 columns, so no border on the editor's right.
        panes.nudge(Border::Editor, true, 60);
        assert_eq!(panes, before);
        panes.nudge(Border::Tree, false, 60);
        assert_eq!(widths(&panes, 60), (27, 32, 0));
        panes.nudge(Border::Tree, false, 40);
        assert_eq!(widths(&panes, 60), (27, 32, 0));
    }

    #[test]
    fn grips_sit_centred_on_each_border_and_grab_it() {
        let total = Rect::new(2, 1, 120, 30);
        let panes = EditPanes::default();
        let layout = panes.layout(total);
        let grips = panes.grips(total);
        for (border, grip) in [Border::Tree, Border::Editor].into_iter().zip(grips) {
            let grip = grip.unwrap();
            assert_eq!((grip.width, grip.height), (1, GRIP_ROWS));
            assert_eq!(grip.y, 1 + (30 - GRIP_ROWS) / 2);
            for y in grip.y..grip.y + grip.height {
                assert_eq!(panes.grab_hit(total, grip.x, y), Some(border));
                assert_eq!(panes.pane_at(total, grip.x, y), None);
            }
        }
        assert_eq!(grips[0].unwrap().x, layout.borders[0].unwrap().x);
        assert_eq!(panes.grips(Rect::new(0, 0, 120, 2)), [None, None]);
        assert_eq!(panes.grips(Rect::new(0, 0, 60, 30))[1], None);
        assert_eq!(panes.grips(Rect::new(0, 0, 40, 30)), [None, None]);
    }

    #[test]
    fn grab_hit_is_each_strip_with_one_column_of_slop() {
        let total = area(120);
        let panes = EditPanes::default();
        let layout = panes.layout(total);
        let y = total.y + 4;
        for (border, strip) in [Border::Tree, Border::Editor]
            .into_iter()
            .zip(layout.borders)
        {
            let x = strip.unwrap().x;
            for hit in [x - 1, x, x + 1] {
                assert_eq!(panes.grab_hit(total, hit, y), Some(border), "x {hit}");
            }
            assert_eq!(panes.grab_hit(total, x - 2, y), None);
            assert_eq!(panes.grab_hit(total, x + 2, y), None);
            assert_eq!(panes.grab_hit(total, x, total.y - 1), None);
            assert_eq!(panes.grab_hit(total, x, total.y + total.height), None);
        }
    }

    #[test]
    fn a_press_grabs_a_border_or_focuses_the_pane_under_it() {
        let total = area(120);
        let mut panes = EditPanes::default();
        let layout = panes.layout(total);
        let y = total.y + 4;
        let second = layout.borders[1].unwrap().x;
        assert_eq!(
            panes.press(total, second, y),
            EditPress::Grab(Border::Editor)
        );
        assert_eq!(panes.dragging, Some(Border::Editor));
        assert_eq!(panes.focus, EditPane::Editor, "a grab leaves focus alone");
        panes.dragging = None;
        assert_eq!(
            panes.press(total, total.x + 3, y),
            EditPress::Pane(EditPane::Tree)
        );
        assert_eq!(panes.focus, EditPane::Tree);
        assert_eq!(
            panes.press(total, second + 5, y),
            EditPress::Pane(EditPane::Preview)
        );
        assert_eq!(panes.focus, EditPane::Preview);
        assert_eq!(
            panes.press(total, second - 5, y),
            EditPress::Pane(EditPane::Editor)
        );
        assert_eq!(panes.focus, EditPane::Editor);
        assert_eq!(panes.press(total, 0, 0), EditPress::Outside);
        assert!(panes.dragging.is_none());
    }

    #[test]
    fn dragging_puts_the_border_under_the_pointer_and_stops_at_its_limits() {
        let total = Rect::new(2, 1, 123, 30);
        let mut panes = EditPanes {
            dragging: Some(Border::Tree),
            ..EditPanes::default()
        };
        for x in [30u16, 41, 47, 52] {
            panes.drag_to(total, x);
            assert_eq!(panes.layout(total).borders[0].unwrap().x, x, "x {x}");
        }
        let second = panes.layout(total).borders[1].unwrap().x;
        for x in [0u16, 2, 10] {
            panes.drag_to(total, x);
            assert_eq!(panes.layout(total).tree.unwrap().width, MIN_LIST_WIDTH);
        }
        for x in [second, 200, u16::MAX] {
            panes.drag_to(total, x);
            assert_eq!(panes.layout(total).editor.width, MIN_EDITOR_WIDTH, "x {x}");
        }
        assert_eq!(
            panes.layout(total).borders[1].unwrap().x,
            second,
            "not pushed"
        );

        panes.dragging = Some(Border::Editor);
        for x in [80u16, 91, 100] {
            panes.drag_to(total, x);
            assert_eq!(panes.layout(total).borders[1].unwrap().x, x, "x {x}");
        }
        panes.drag_to(total, u16::MAX);
        assert_eq!(
            panes.layout(total).preview.unwrap().width,
            MIN_PREVIEW_WIDTH
        );
        panes.drag_to(total, 0);
        assert_eq!(panes.layout(total).editor.width, MIN_EDITOR_WIDTH);
    }

    #[test]
    fn a_drag_ends_when_its_border_is_dropped() {
        let mut panes = EditPanes {
            dragging: Some(Border::Editor),
            ..EditPanes::default()
        };
        panes.fit(120);
        assert_eq!(panes.dragging, Some(Border::Editor));
        panes.fit(60);
        assert_eq!(panes.dragging, None);
        panes.dragging = Some(Border::Tree);
        panes.fit(60);
        assert_eq!(panes.dragging, Some(Border::Tree));
        panes.fit(40);
        assert_eq!(panes.dragging, None);
    }

    #[test]
    fn the_split_survives_a_resize_in_proportion() {
        let mut panes = EditPanes {
            focus: EditPane::Tree,
            ..EditPanes::default()
        };
        panes.handle_key(KeyCode::Char('>'), 200);
        assert_eq!(widths(&panes, 200).0, 50);
        assert_eq!(widths(&panes, 400).0, 100);
    }
}
