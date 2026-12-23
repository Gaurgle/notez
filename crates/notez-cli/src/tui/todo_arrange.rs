//! Marks on the todo board and the moves on marked todos: reorder them
//! together, or put them under another todo. Pure functions of the board.

use std::collections::BTreeSet;

use notez_core::todo::{self, Task};

use super::todo_rows::parent_of;

const MAX_DEPTH: u8 = 2;

pub(super) const DIFFERENT_PARENTS: &str =
    "marked todos have different parents: S puts them under one";
pub(super) const DIFFERENT_FILES: &str = "marked todos are in different sections: S works inside one";
pub(super) const NO_PARENT: &str =
    "no todo shown can be the parent (subtasks go two levels deep, in the same section)";

pub(super) fn is_todo(task: &Task) -> bool {
    !task.is_header && !task.is_code_todo
}

/// The todos an action works on: the marked ones, or the `cursor` todo when
/// none is marked. A todo under another marked one is left out, since it
/// moves with that one.
pub(super) fn action_roots(items: &[Task], marks: &BTreeSet<usize>, cursor: usize) -> Vec<usize> {
    if marks.is_empty() {
        return items.get(cursor).filter(|t| is_todo(t)).map(|_| cursor).into_iter().collect();
    }
    let mut roots = Vec::new();
    let mut covered_to = 0;
    for &idx in marks {
        if idx >= covered_to {
            roots.push(idx);
            covered_to = todo::block_end(items, idx);
        }
    }
    roots
}

/// Move the sibling todos `roots` one step up or down, each with its
/// subtasks. Todos with gaps between them close up in their own order
/// first: next to the topmost when moving up, to the lowest when moving
/// down. Returns where each root is now.
pub(super) fn move_together(
    items: &mut Vec<Task>,
    roots: &[usize],
    up: bool,
) -> Result<Vec<usize>, &'static str> {
    let Some(&first) = roots.first() else { return Ok(Vec::new()) };
    let parent = parent_of(items, first);
    if roots.iter().any(|&r| parent_of(items, r) != parent) {
        return Err(DIFFERENT_PARENTS);
    }

    let start = parent.map_or(0, |p| p + 1);
    let mut siblings = Vec::new();
    let mut at = start;
    while at < items.len() && !items[at].is_header && parent_of(items, at) == parent {
        let end = todo::block_end(items, at);
        siblings.push(at..end);
        at = end;
    }
    let (moving, mut order): (Vec<_>, Vec<_>) =
        siblings.iter().cloned().partition(|block| roots.contains(&block.start));
    let insert_at = if up {
        order.iter().filter(|b| b.start < first).count().saturating_sub(1)
    } else {
        let last = roots[roots.len() - 1];
        (order.iter().filter(|b| b.start < last).count() + 1).min(order.len())
    };
    order.splice(insert_at..insert_at, moving);

    let mut moved_to = Vec::with_capacity(roots.len());
    let mut arranged = Vec::with_capacity(at - start);
    for block in order {
        if roots.contains(&block.start) {
            moved_to.push(start + arranged.len());
        }
        arranged.extend_from_slice(&items[block]);
    }
    items.splice(start..at, arranged);
    Ok(moved_to)
}

pub(super) fn same_file(items: &[Task], roots: &[usize]) -> bool {
    roots.windows(2).all(|pair| items[pair[0]].source == items[pair[1]].source)
}

/// Whether all of `roots`, with their subtasks, can become subtasks of
/// `parent`. False when they all are already.
pub(super) fn can_nest(items: &[Task], roots: &[usize], parent: usize) -> bool {
    let Some(target) = items.get(parent).filter(|t| is_todo(t)) else { return false };
    let fits = |&root: &usize| {
        let block = root..todo::block_end(items, root);
        let deepest = items[block.clone()].iter().map(|t| t.depth).max().unwrap_or(0);
        !block.contains(&parent)
            && items[root].source == target.source
            && target.depth + 1 + (deepest - items[root].depth) <= MAX_DEPTH
    };
    roots.iter().all(fits) && roots.iter().any(|&r| parent_of(items, r) != Some(parent))
}

/// Make `roots` the last subtasks of `parent`, in their order, and unfold
/// it. Assumes [`can_nest`]. Returns the first one's new index.
pub(super) fn nest(items: &mut Vec<Task>, roots: &[usize], parent: usize) -> usize {
    let depth = items[parent].depth + 1;
    let mut parent = parent;
    let mut taken: Vec<Task> = Vec::new();
    for &root in roots.iter().rev() {
        let end = todo::block_end(items, root);
        let old_depth = items[root].depth;
        if root < parent {
            parent -= end - root;
        }
        let mut block: Vec<Task> = items.drain(root..end).collect();
        for task in &mut block {
            task.depth = task.depth - old_depth + depth;
        }
        taken.splice(0..0, block);
    }
    let at = todo::block_end(items, parent);
    items.splice(at..at, taken);
    items[parent].collapsed = false;
    todo::derive_parent_states(items);
    at
}

/// The position in `visible` of the nearest row that can be the parent of
/// `roots`, from `from` (exclusive) going up or down.
pub(super) fn next_parent(
    items: &[Task],
    visible: &[usize],
    roots: &[usize],
    from: usize,
    up: bool,
) -> Option<usize> {
    let fits = |&pos: &usize| can_nest(items, roots, visible[pos]);
    if up {
        (0..from.min(visible.len())).rev().find(fits)
    } else {
        (from + 1..visible.len()).find(fits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use notez_core::todo::CheckState;
    use std::path::PathBuf;

    /// A board from lines indented two spaces per level; `# x` is a section
    /// header in a file of its own.
    fn board(lines: &[&str]) -> Vec<Task> {
        let mut section = String::new();
        let mut items: Vec<Task> = lines
            .iter()
            .map(|line| {
                let is_header = line.starts_with("# ");
                if is_header {
                    section = line[2..].to_string();
                }
                let text = line.trim_start_matches([' ', '#']);
                let depth = if is_header { 0 } else { (line.len() - text.len()) / 2 };
                Task {
                    text: text.to_string(),
                    state: CheckState::Unchecked,
                    source: PathBuf::from(format!("/{section}/TODO.md")),
                    section: section.clone(),
                    is_header,
                    depth: depth as u8,
                    has_subtasks: false,
                    collapsed: false,
                    is_code_todo: false,
                    flags: 0,
                    due: None,
                }
            })
            .collect();
        todo::derive_parent_states(&mut items);
        items
    }

    fn lines(items: &[Task]) -> Vec<String> {
        items
            .iter()
            .map(|t| {
                let lead = if t.is_header { "# ".to_string() } else { "  ".repeat(t.depth.into()) };
                format!("{lead}{}", t.text)
            })
            .collect()
    }

    fn at(items: &[Task], text: &str) -> usize {
        items.iter().position(|t| t.text == text).unwrap()
    }

    fn all(items: &[Task], texts: &[&str]) -> Vec<usize> {
        texts.iter().map(|t| at(items, t)).collect()
    }

    #[test]
    fn scattered_todos_close_up_in_order_and_step_down_with_their_subtasks() {
        let mut items = board(&["# w", "a", "  a1", "b", "c", "d", "e", "# z", "other"]);
        let roots = all(&items, &["a", "c"]);
        let moved = move_together(&mut items, &roots, false).unwrap();
        assert_eq!(lines(&items), ["# w", "b", "d", "a", "  a1", "c", "e", "# z", "other"]);
        assert_eq!(moved, all(&items, &["a", "c"]));
        let moved = move_together(&mut items, &moved, false).unwrap();
        assert_eq!(lines(&items), ["# w", "b", "d", "e", "a", "  a1", "c", "# z", "other"]);
        move_together(&mut items, &moved, false).unwrap();
        assert_eq!(lines(&items)[6..], ["c", "# z", "other"], "the section's end stops them");
    }

    #[test]
    fn scattered_todos_close_up_in_order_and_step_up() {
        let mut items = board(&["# w", "a", "b", "c", "d", "e"]);
        let roots = all(&items, &["c", "e"]);
        let moved = move_together(&mut items, &roots, true).unwrap();
        assert_eq!(lines(&items), ["# w", "a", "c", "e", "b", "d"]);
        assert_eq!(moved, vec![2, 3]);
    }

    #[test]
    fn a_gap_closes_even_when_the_first_todo_is_already_at_the_edge() {
        let mut items = board(&["# w", "a", "b", "c"]);
        move_together(&mut items, &[1, 3], true).unwrap();
        assert_eq!(lines(&items), ["# w", "a", "c", "b"]);
    }

    #[test]
    fn subtasks_reorder_inside_their_parent_and_mixed_parents_are_refused() {
        let mut items = board(&["# w", "a", "  a1", "  a2", "  a3", "b", "  b1"]);
        let roots = all(&items, &["a1", "a2"]);
        move_together(&mut items, &roots, false).unwrap();
        assert_eq!(lines(&items), ["# w", "a", "  a3", "  a1", "  a2", "b", "  b1"]);
        let before = lines(&items);
        let mixed = all(&items, &["a1", "b1"]);
        assert_eq!(move_together(&mut items, &mixed, true), Err(DIFFERENT_PARENTS));
        assert_eq!(lines(&items), before);
    }

    #[test]
    fn a_board_without_a_header_row_moves_too() {
        let mut items = board(&["a", "b", "c"]);
        assert_eq!(move_together(&mut items, &[0, 1], false), Ok(vec![1, 2]));
        assert_eq!(lines(&items), ["c", "a", "b"]);
    }

    #[test]
    fn a_marked_todo_carries_its_marked_subtasks_once() {
        let items = board(&["# w", "a", "  a1", "b"]);
        assert_eq!(action_roots(&items, &BTreeSet::from([1, 2, 3]), 0), vec![1, 3]);
        assert_eq!(action_roots(&items, &BTreeSet::new(), 2), vec![2], "no marks: the cursor");
        assert!(action_roots(&items, &BTreeSet::new(), 0).is_empty(), "never a header");
    }

    #[test]
    fn a_todo_becomes_a_subtask_at_either_level() {
        let mut items = board(&["# w", "a", "b", "  b1", "c"]);
        items[2].collapsed = true;
        let new = nest(&mut items, &[1], 2);
        assert_eq!(lines(&items), ["# w", "b", "  b1", "  a", "c"]);
        assert_eq!(items[new].text, "a");
        assert!(!items[1].collapsed, "the parent unfolds to show it");
        let roots = all(&items, &["c"]);
        let b1 = at(&items, "b1");
        nest(&mut items, &roots, b1);
        assert_eq!(lines(&items), ["# w", "b", "  b1", "    c", "  a"]);
        assert!(items[at(&items, "b1")].has_subtasks);
    }

    #[test]
    fn several_todos_nest_in_order_from_both_sides_of_the_parent() {
        let mut items = board(&["# w", "a", "  a1", "p", "b", "c"]);
        let roots = all(&items, &["a", "c"]);
        nest(&mut items, &roots, 3);
        assert_eq!(lines(&items), ["# w", "p", "  a", "    a1", "  c", "b"]);
    }

    #[test]
    fn a_parent_must_fit_the_depth_the_file_and_not_be_the_todo_itself() {
        let items = board(&["# w", "a", "  a1", "b", "  b1", "    b2", "# z", "other"]);
        let can = |root: &str, parent: &str| can_nest(&items, &[at(&items, root)], at(&items, parent));
        assert!(can("a", "b"));
        assert!(!can("a", "b1"), "a1 would be a third level");
        assert!(can("a1", "b1"));
        assert!(!can("a1", "b2"));
        assert!(!can("b", "a"), "b has two levels already");
        assert!(!can("a", "a") && !can("a", "a1"), "not itself or its own subtask");
        assert!(!can("a1", "a"), "already there");
        assert!(!can("a", "other") && !can("a", "w"), "not another file or a header");
        assert!(!same_file(&items, &all(&items, &["a", "other"])));
    }

    #[test]
    fn the_parent_cursor_skips_rows_that_cannot_be_the_parent() {
        let items = board(&["# w", "a", "  a1", "b", "c", "  c1"]);
        let visible = todo::get_visible_indices(&items);
        let roots = [at(&items, "b")];
        assert_eq!(next_parent(&items, &visible, &roots, 3, true), Some(2));
        assert_eq!(next_parent(&items, &visible, &roots, 3, false), Some(4));
        assert_eq!(next_parent(&items, &visible, &roots, 1, true), None);
    }
}
