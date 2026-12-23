//! The todoz board TUI, ported from notez-cli.
//!
//! Only the terminal layer lives here: rendering, key and mouse handling,
//! filter state, and the help overlay. All board semantics (parsing,
//! hierarchy, drag rules, mutation, saving) come from [`notez_core::todo`],
//! and filter parsing from [`notez_core::filter`]. The caller assembles the
//! board (see `commands::todo`) and persists only the sources reported
//! dirty in the returned [`BoardOutcome`]; files the user never touched are
//! never rewritten (rewriting drops any non-todo text in them).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use anyhow::{Context, Result};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::prelude::*;
use ratatui::widgets::{Block, Borders, List, ListItem, ListState, Padding, Paragraph};

use notez_core::config::{Config, ProjectRegistry};
use notez_core::core::{NoteDate, Scope, resolve};
use notez_core::filter::{self, Filter};
use notez_core::tags::FLAG_DEFS;
use notez_core::todo::{self, CheckState, Task};
use notez_core::util::tilde;

use super::footer::{self, Group, KeyHint, Mode, QUIT_HINT_RESERVED_COLS, Slot, Toggle, span_cols};
use super::header::{self, SyncState};
use super::help::{self, HelpState};
use super::line_edit::{self, Edit};
use super::panes::{self, Pane, Panes, Press};
use super::notice::Notice;
use super::prompt::{Confirm, Prompt};
use super::quit::{QuitDialog, QuitKey};
use super::sync::VaultSync;
use super::sync_wave::SyncWave;
use super::preview_motion::{self, Band, PreviewMotion};
use super::todo_arrange;
use super::todo_card;
use super::tree::bulk::{mark_row, marked_lead};
use super::yank::{ends_yank_flash, paint_sweep_over, show_yank, YankFlash};
use super::{VimCommandMode, VimKey, text, theme, todo_rows};
#[cfg(test)]
use super::todo_rows::{branch_prefix, flags_slots, later_siblings};

const BOARD: &[Mode] = &[Mode::Normal, Mode::Focus];
const BOARD_AND_TAG: &[Mode] = &[Mode::Normal, Mode::Focus, Mode::Tag];
const TAGGING: &[Mode] = &[Mode::Tag];
const FILTERING: &[Mode] = &[Mode::Filter];
const TEXT_ENTRY: &[Mode] = &[Mode::NewItem, Mode::NewCategory, Mode::AddSubtask, Mode::EditText];
const COMMAND: &[Mode] = &[Mode::VimCommand];
const CONFIRMING: &[Mode] = &[Mode::ConfirmDelete];
const PICKING: &[Mode] = &[Mode::PickParent];

/// Not the tree's `footer::SYNC_KEY`: here `S` sets a parent.
const SYNC_KEY: char = 'r';

const fn key(
    key: &'static str,
    desc: &'static str,
    help: &'static str,
    color: Color,
    group: Group,
    modes: &'static [Mode],
    slot: Slot,
    toggle: Option<Toggle>,
) -> KeyHint {
    KeyHint { key, desc, help, color, group, modes, slot, toggle }
}

/// Every key, mouse action and command the todo board handles, in footer
/// order. Kept in step with `event_loop`.
const TODO_KEYS: &[KeyHint] = &[
    key("j/k", "move", "move down / up (also Down / Up); with the preview focused, scroll it", theme::TEXT, Group::Navigate, BOARD_AND_TAG, Slot::HelpOnly, None),
    key("PgDn/PgUp", "page", "with the preview focused, scroll it a page", theme::TEXT, Group::Navigate, BOARD, Slot::HelpOnly, None),
    key("h/l", "fold", "collapse / expand (also Left / Right); h on a child goes to its parent", theme::TEXT, Group::Navigate, BOARD_AND_TAG, Slot::HelpOnly, None),
    key("J/K", "reorder", "move the todo down / up among its siblings, with its subtasks; with marks, all marked todos (gaps between them close first)", theme::TEXT, Group::Navigate, BOARD, Slot::HelpOnly, None),
    key("wheel", "move", "mouse wheel moves the selection; over the preview, scrolls it", theme::TEXT, Group::Navigate, BOARD, Slot::HelpOnly, None),
    key("click", "select", "click a row to select it and fold a header or parent; click the preview to focus it", theme::TEXT, Group::Navigate, BOARD, Slot::HelpOnly, None),
    key("drag", "reorder", "mouse drag to reorder", theme::TEXT, Group::Navigate, BOARD, Slot::HelpOnly, None),
    key("x", "x-check", "check / uncheck (also Space, Enter)", theme::SAPPHIRE, Group::Edit, BOARD, Slot::Priority(1), None),
    key("n", "new", "new todo", theme::GREEN, Group::Edit, BOARD, Slot::Priority(2), None),
    key("e", "edit", "edit text", theme::MAUVE, Group::Edit, BOARD, Slot::Priority(3), None),
    key("t", "tags", "tag mode on / off", theme::PEACH, Group::Edit, BOARD_AND_TAG, Slot::Priority(4), Some(Toggle::Tag)),
    key("s", "subtask", "add subtask", theme::LAVENDER, Group::Edit, BOARD, Slot::Priority(7), None),
    key("S", "set parent", "make the todo, or all marked todos, a subtask of another todo: j/k to the parent, enter", theme::LAVENDER, Group::Edit, BOARD, Slot::Priority(11), None),
    key("m", "mark", "mark / unmark the todo and step down; J/K and S then act on all marked todos (esc clears the marks)", theme::LAVENDER, Group::Edit, BOARD, Slot::Priority(11), None),
    key("d", "delete", "delete (asks to confirm)", theme::RED, Group::Edit, BOARD, Slot::Priority(8), None),
    key("a", "almost", "almost done [/]", theme::YELLOW, Group::Edit, BOARD, Slot::Priority(9), None),
    key("N", "new category", "new category (global board only)", theme::GREEN, Group::Edit, BOARD, Slot::HelpOnly, None),
    key("D", "due", "set or clear the due date: 2026-10-20, +3d (days from today, +1w weeks, +2m months, +1y years) or clear", theme::MAUVE, Group::Edit, BOARD, Slot::HelpOnly, None),
    key("yy", "yank", "copy the row to the clipboard: a todo its line, a section header its whole TODO.md, a code todo its source line", theme::SAPPHIRE, Group::Edit, BOARD, Slot::HelpOnly, None),
    key("yp", "yank path", "copy the absolute path of the row's TODO.md (a code todo's source file) to the clipboard", theme::SAPPHIRE, Group::Edit, BOARD, Slot::HelpOnly, None),
    key("1-5", "toggle", "tag mode: toggle tag 1 to 5 on the todo", theme::PEACH, Group::Edit, TAGGING, Slot::Priority(12), None),
    key("esc", "close", "tag mode: close", theme::PEACH, Group::Edit, TAGGING, Slot::Priority(3), None),
    key("click dot", "tag", "click a todo's tag dot to toggle that tag", theme::PEACH, Group::Edit, BOARD, Slot::HelpOnly, None),
    key("y", "yes", "delete: yes, delete it", theme::RED, Group::Edit, CONFIRMING, Slot::Priority(1), None),
    key("n", "no", "delete: cancel (any other key)", theme::SAPPHIRE, Group::Edit, CONFIRMING, Slot::Priority(2), None),
    key("enter", "save", "new / subtask / edit / due / category: save", theme::GREEN, Group::Edit, TEXT_ENTRY, Slot::Priority(1), None),
    key("esc", "cancel", "new / subtask / edit / due / category: cancel", theme::PEACH, Group::Edit, TEXT_ENTRY, Slot::Priority(2), None),
    key("\u{2190}/\u{2192}", "cursor", "text input: move the cursor", theme::TEXT, Group::Edit, TEXT_ENTRY, Slot::Priority(3), None),
    key("bksp", "delete", "text input: delete the char before the cursor", theme::TEXT, Group::Edit, TEXT_ENTRY, Slot::Priority(4), None),
    key("enter", "choose", "set parent: this todo is the parent", theme::GREEN, Group::Edit, PICKING, Slot::Priority(1), None),
    key("esc", "cancel", "set parent: cancel, nothing moves", theme::PEACH, Group::Edit, PICKING, Slot::Priority(2), None),
    key("j/k", "next", "set parent: next / previous todo that can be the parent (h/l fold and unfold)", theme::TEXT, Group::Edit, PICKING, Slot::Priority(3), None),
    key("/", "filter", "filter: fuzzy text + #tagname (reopens the active one to add to it; esc clears)", theme::SAPPHIRE, Group::Filter, BOARD_AND_TAG, Slot::Priority(6), Some(Toggle::Filter)),
    key("enter", "keep", "filter: keep the filter, back to the list", theme::GREEN, Group::Filter, FILTERING, Slot::Priority(1), None),
    key("esc", "clear", "filter: clear it and close", theme::PEACH, Group::Filter, FILTERING, Slot::Priority(2), None),
    key("\u{2190}/\u{2192}", "cursor", "filter: move the cursor", theme::TEXT, Group::Filter, FILTERING, Slot::Priority(3), None),
    key("bksp", "delete", "filter: delete the char before the cursor; at the start, clear the filter and close", theme::TEXT, Group::Filter, FILTERING, Slot::Priority(4), None),
    key("esc", "clear", "clear the marks; with none, clear the filter", theme::PEACH, Group::Filter, BOARD, Slot::HelpOnly, None),
    key("click bar", "filter", "click the filter bar to filter, a dot to filter by that tag", theme::SAPPHIRE, Group::Filter, BOARD, Slot::HelpOnly, None),
    key("f", "focus", "focus the current section (again to leave)", theme::GREEN, Group::View, BOARD, Slot::Priority(5), Some(Toggle::Focus)),
    key("v", "view all", "expand all / collapse all", theme::SAPPHIRE, Group::View, BOARD, Slot::Priority(10), Some(Toggle::ExpandAll)),
    key("R", "reload", "reload the board from disk, saving unsaved edits first (it also reloads by itself, within 2 s of idle, when a shown TODO.md changes, unless it has unsaved edits here)", theme::SAPPHIRE, Group::View, BOARD, Slot::HelpOnly, None),
    key("r", "resync", "sync the vault now, as quitting does: save edits, commit, pull, push (in the background; the header shows syncing, then the result, and the board reloads if a shown TODO.md changed)", theme::SAPPHIRE, Group::View, BOARD, Slot::HelpOnly, None),
    // The pane keys; in the footer only while the preview is open, see
    // `todo_keys`.
    key(PREVIEW_KEY, "preview", "show / hide the preview of the selected todo's TODO.md (open at start from 120 columns)", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key(PANE_FOCUS_KEY, "focus", "focus the list / the preview; 2 on the focused preview folds it, 2 on a folded one unfolds and focuses it", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key(PANE_CYCLE_KEY, "pane", "focus the other pane", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key("</>", "split", "narrow / widen the list by 5 points (both panes keep a usable width)", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key("=", "reset", "reset the split to 50/50", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key("drag grip", "split", "drag the grip on the border between the panes to resize them", theme::LAVENDER, Group::View, BOARD, Slot::HelpOnly, None),
    key("?", "help", "this help (? or esc closes)", theme::MAUVE, Group::View, BOARD, Slot::Pinned, Some(Toggle::Help)),
    key(":q", "quit", "vim-style quit (also :wq, :qa, :q!)", theme::MAUVE, Group::View, BOARD, Slot::HelpOnly, None),
    key("enter", "run", ":command: run it", theme::GREEN, Group::View, COMMAND, Slot::Priority(1), None),
    key("esc", "cancel", ":command: close the command line, nothing else", theme::PEACH, Group::View, COMMAND, Slot::Priority(2), None),
    key("bksp", "delete", ":command: delete the last char; deleting the : closes it", theme::TEXT, Group::View, COMMAND, Slot::Priority(3), None),
    key("q", "quit", "quit: asks quit? y/n first (:q quits at once)", theme::PEACH, Group::View, BOARD, Slot::Quit, None),
];

/// The board's input flags, read each frame to pick the footer mode.
#[derive(Debug, Default, Clone, Copy)]
struct InputFlags {
    confirm_quit: bool,
    confirm_delete: bool,
    flag_mode: bool,
    search_mode: bool,
    edit_mode: bool,
    subtask_mode: bool,
    picking_parent: bool,
    category_mode: bool,
    input_mode: bool,
    vim_active: bool,
    focus_active: bool,
}

impl InputFlags {
    /// The footer mode, most specific first, in the order `event_loop`
    /// checks the flags when handling a key.
    fn footer_mode(&self) -> Mode {
        if self.confirm_quit {
            Mode::ConfirmQuit
        } else if self.confirm_delete {
            Mode::ConfirmDelete
        } else if self.flag_mode {
            Mode::Tag
        } else if self.search_mode {
            Mode::Filter
        } else if self.category_mode {
            Mode::NewCategory
        } else if self.input_mode {
            Mode::NewItem
        } else if self.subtask_mode {
            Mode::AddSubtask
        } else if self.picking_parent {
            Mode::PickParent
        } else if self.edit_mode {
            Mode::EditText
        } else if self.vim_active {
            Mode::VimCommand
        } else if self.focus_active {
            Mode::Focus
        } else {
            Mode::Normal
        }
    }
}

/// Toggles that are on; their keys are lit in the footer.
fn footer_toggles(
    focus_active: bool,
    filter_on: bool,
    flag_mode: bool,
    all_expanded: bool,
    help_open: bool,
) -> Vec<Toggle> {
    [
        (focus_active, Toggle::Focus),
        (filter_on, Toggle::Filter),
        (flag_mode, Toggle::Tag),
        (all_expanded, Toggle::ExpandAll),
        (help_open, Toggle::Help),
    ]
    .into_iter()
    .filter_map(|(on, toggle)| on.then_some(toggle))
    .collect()
}

/// What `h` does on a row.
#[derive(Debug, PartialEq)]
enum HKey {
    /// Fold this row: it is an open header or parent.
    Fold(usize),
    /// Move the cursor to this row: the parent of a leaf or folded row.
    GoTo(usize),
}

/// `h` on row `idx`, as in the tree browser: an open header or parent
/// folds; any other row moves the cursor one level up, to the row it hangs
/// under, and folds nothing. `None` when there is nothing above.
fn h_key(items: &[Task], idx: usize) -> Option<HKey> {
    let item = items.get(idx)?;
    if !item.collapsed && (item.has_subtasks || item.is_header) {
        Some(HKey::Fold(idx))
    } else {
        super::todo_rows::parent_of(items, idx).map(HKey::GoTo)
    }
}

/// True when any header or parent is collapsed: the condition `v` uses to
/// choose between expanding and collapsing everything.
fn any_collapsed(items: &[Task]) -> bool {
    items
        .iter()
        .any(|i| (i.is_header || i.has_subtasks) && i.collapsed)
}

/// Whether `v` is lit: at least one header or parent exists and none is
/// collapsed. The `v` key itself only checks `any_collapsed`.
fn view_all_lit(items: &[Task]) -> bool {
    items.iter().any(|i| i.is_header || i.has_subtasks) && !any_collapsed(items)
}

/// The board's footer line with the preview folded: `footer::status_line`
/// over `TODO_KEYS`. The event loop passes [`todo_keys`] instead.
#[cfg(test)]
fn status_line(
    lead: Vec<Span<'static>>,
    hints: bool,
    mode: Mode,
    on: &[Toggle],
    right: Vec<Span<'static>>,
    width: usize,
) -> Line<'static> {
    footer::status_line(TODO_KEYS, lead, hints, mode, on, right, width)
}

/// The warning prefix (" ! ") and the warning text, truncated so the right
/// part and the quit hint still fit with at least one space before them.
fn warning_lead(warning: &str, right_cols: usize, width: usize) -> Vec<Span<'static>> {
    let max_cols =
        width.saturating_sub(WARNING_PREFIX.len() + right_cols + QUIT_HINT_RESERVED_COLS + 1);
    let text = footer::clip_to_cols(warning, max_cols);
    vec![
        Span::styled(
            WARNING_PREFIX,
            Style::default().fg(theme::RED).add_modifier(Modifier::BOLD),
        ),
        Span::styled(text, Style::default().fg(theme::YELLOW)),
    ]
}

const WARNING_PREFIX: &str = " ! ";

/// The right part (scroll info) to show beside `warning`: dropped when the
/// whole warning would not fit with it, since the warning matters more.
fn warning_right(warning: &str, right: Vec<Span<'static>>, width: usize) -> Vec<Span<'static>> {
    let needed = WARNING_PREFIX.len()
        + Span::raw(warning).width()
        + span_cols(&right)
        + QUIT_HINT_RESERVED_COLS
        + 1;
    if needed > width { Vec::new() } else { right }
}

/// What the header shows and which global-only features are enabled.
pub struct BoardContext {
    /// Global board: category creation (`N`) and reload-after-create work.
    pub global: bool,
    pub title: String,
    pub path_display: String,
    /// Shown in the footer's warning slot for the whole session, ahead of
    /// the prose warning when both apply.
    pub warning: Option<String>,
    /// The vault's sync state as the session opened, for the header.
    pub sync: SyncState,
}

/// The edited board plus the source files whose persisted state actually
/// changed. Only those files should be written back.
pub struct BoardOutcome {
    pub items: Vec<Task>,
    pub dirty: HashSet<PathBuf>,
}

/// Run the board TUI to completion. The caller persists the outcome's dirty
/// sources; this function never writes TODO.md itself except when creating
/// a new category file (global board only).
pub fn run_board(
    items: Vec<Task>,
    ctx: &BoardContext,
    config: &Config,
) -> Result<BoardOutcome> {
    let prose_sources = detect_prose_sources(&items);
    // The in-session sync (`r`). It is waited for only after the TUI has
    // left, on every path out, so a hung network never freezes raw mode.
    let mut vault_sync = VaultSync::new(config.notez_root_path(), ctx.sync);
    let mut terminal = super::enter().context("failed to enter TUI")?;
    let result = event_loop(&mut terminal, items, ctx, config, prose_sources, &mut vault_sync);
    // A quit that waited for a sync has already left the TUI.
    let left = if crossterm::terminal::is_raw_mode_enabled().unwrap_or(true) {
        super::leave().context("failed to leave TUI")
    } else {
        Ok(())
    };
    vault_sync.finish();
    left?;
    result
}

/// Whether quit may go ahead, or the footer message to go back to the board
/// with. A running sync is waited for outside the TUI (so a hung network
/// leaves a usable terminal, not raw mode); if this sync or one that ended
/// unprobed (`sync_pulled`) moved `HEAD` and changed a file with unsaved
/// edits here, see [`pulled_over_edits`], the TUI is entered again.
fn quit_after_sync(
    terminal: &mut super::TuiTerminal,
    vault_sync: &mut VaultSync,
    sync_pulled: &mut bool,
    probe: &mut ProbeSnapshot,
    dirty: &HashSet<PathBuf>,
    held: &mut HashSet<PathBuf>,
) -> Result<Option<String>> {
    let left = vault_sync.running();
    if left {
        super::leave().context("failed to leave TUI")?;
        if let Some(done) = vault_sync.finish() {
            *sync_pulled |= done.moved;
        }
    }
    let moved = std::mem::take(sync_pulled);
    let paths: Vec<PathBuf> = dirty.iter().cloned().collect();
    let reading = if moved { probe_snapshot(&paths) } else { ProbeSnapshot::new() };
    let newly = pulled_over_edits(moved, probe, reading, dirty, held);
    if newly.is_empty() {
        return Ok(None);
    }
    if left {
        *terminal = super::enter().context("failed to re-enter TUI")?;
    }
    Ok(Some(held_message(&newly)))
}

/// Source files whose current on-disk content contains lines the parser
/// does not model (prose, extra headers). Saving over them is lossy, so
/// the TUI warns when one of them becomes dirty.
fn detect_prose_sources(items: &[Task]) -> HashSet<PathBuf> {
    let mut checked: HashSet<PathBuf> = HashSet::new();
    let mut prose: HashSet<PathBuf> = HashSet::new();
    for item in items {
        if item.is_code_todo || !checked.insert(item.source.clone()) {
            continue;
        }
        if let Ok(content) = std::fs::read_to_string(&item.source) {
            if todo::has_non_todo_content(&content) {
                prose.insert(item.source.clone());
            }
        }
    }
    prose
}

/// Section names (header labels) of dirty files that carry non-todo text,
/// for the footer warning. Falls back to the file path when a source has
/// no header row.
fn prose_warning_sections(
    items: &[Task],
    dirty: &HashSet<PathBuf>,
    prose_sources: &HashSet<PathBuf>,
) -> Vec<String> {
    let mut out = Vec::new();
    for src in dirty.intersection(prose_sources) {
        let label = items
            .iter()
            .find(|i| i.is_header && !i.is_code_todo && &i.source == src)
            .map(|h| h.text.clone())
            .unwrap_or_else(|| tilde::contract(src));
        if !out.contains(&label) {
            out.push(label);
        }
    }
    out.sort();
    out
}

/// The footer's warning text: the session warning (a stopped pull) first,
/// then the prose loss warning for `prose_sections`. When both apply they
/// share the line, so neither hides the other.
fn footer_warning(session: Option<&str>, prose_sections: &[String]) -> Option<String> {
    let prose = (!prose_sections.is_empty()).then(|| {
        format!(
            "non-todo text in {} will be dropped on save",
            prose_sections.join(", ")
        )
    });
    match (session, prose) {
        (Some(session), Some(prose)) => Some(format!("{session}; {prose}")),
        (Some(session), None) => Some(session.to_string()),
        (None, prose) => prose,
    }
}

/// `Esc` in browse mode: clear the marks if there are any, otherwise the
/// filter. `Esc` never quits; `q` and `:q` are the ways out.
fn browse_escape(marks: &mut BTreeSet<usize>, search_buffer: &mut String) {
    if marks.is_empty() {
        search_buffer.clear();
    } else {
        marks.clear();
    }
}

/// Filter-aware visible indices: collapse-aware order, then the filter's
/// keep-mask applied on top. Must stay in sync with the render pass so
/// keyboard navigation always matches what is on screen.
fn compute_visible(items: &[Task], search_buffer: &str) -> Vec<usize> {
    let f = filter::parse(search_buffer);
    let mut v = todo::get_visible_indices(items);
    if f.is_empty() {
        return v;
    }
    let keep = compute_filter_keep(items, &f);
    v.retain(|&i| keep[i]);
    v
}

/// The single row the board shows instead of an empty list when the filter
/// `search_buffer` hides every item: [`text::NO_MATCHES`]. `None` while a
/// row is visible, with no filter, or on a board with no items.
fn no_matches_row(items: &[Task], visible: &[usize], search_buffer: &str) -> Option<&'static str> {
    (!items.is_empty() && visible.is_empty() && !filter::parse(search_buffer).is_empty())
        .then_some(text::NO_MATCHES)
}

/// Per-item keep mask: an item is kept when it matches directly or any
/// descendant matches, and every match pulls in its ancestor chain (parent
/// todos and the section header) so results keep their context. Text
/// tokens match as fuzzy subsequences (see [`text::filter_matches`]).
fn compute_filter_keep(items: &[Task], f: &Filter) -> Vec<bool> {
    let n = items.len();
    let mut keep = vec![false; n];
    for (i, item) in items.iter().enumerate() {
        if !item.is_header && text::filter_matches(f, &item.text, item.flags) {
            keep[i] = true;
        }
    }
    for i in 0..n {
        if !keep[i] {
            continue;
        }
        let mut needed_depth = items[i].depth;
        let mut j = i;
        while j > 0 {
            j -= 1;
            if items[j].is_header {
                keep[j] = true;
                break;
            }
            if items[j].depth < needed_depth {
                keep[j] = true;
                needed_depth = items[j].depth;
                if needed_depth == 0 {
                    for k in (0..j).rev() {
                        if items[k].is_header {
                            keep[k] = true;
                            break;
                        }
                    }
                    break;
                }
            }
        }
    }
    keep
}

/// The column of a list row's first tag dot, relative to the list: rows
/// start with the one-column gutter drawn by [`todo_rows::flags_slots`], and the list
/// draws no highlight symbol.
const FIRST_DOT_COL: u16 = 1;

/// What the filter strip draws before its five dots, as wide as
/// [`FIRST_DOT_COL`] so the strip's dots sit over the rows' dots.
const FILTER_STRIP_LEAD: &str = " ";

/// Map a mouse column onto a tag-dot index (0..=4) on a list row or the
/// filter strip, which share the geometry: dot 0 sits at
/// `area_x + FIRST_DOT_COL` and the dots are contiguous.
fn mouse_x_to_dot(mouse_col: u16, area_x: u16) -> Option<u8> {
    let dot_start = area_x.saturating_add(FIRST_DOT_COL);
    let dot_end = dot_start + 4;
    if mouse_col >= dot_start && mouse_col <= dot_end {
        Some((mouse_col - dot_start) as u8)
    } else {
        None
    }
}

/// Map a mouse row onto the real item index under it, accounting for the
/// list scroll offset and wrapped rows.
fn mouse_y_to_real_idx(
    mouse_row: u16,
    list_area: Rect,
    state_offset: usize,
    visible: &[usize],
    row_counts: &[u16],
) -> Option<usize> {
    if mouse_row < list_area.y || mouse_row >= list_area.y.saturating_add(list_area.height) {
        return None;
    }
    let mut list_row = (mouse_row - list_area.y) as usize;
    for vis_idx in state_offset..visible.len() {
        let rows = row_counts.get(vis_idx).copied().unwrap_or(1) as usize;
        if list_row < rows {
            return Some(visible[vis_idx]);
        }
        list_row -= rows;
    }
    None
}

/// Every row of `visible` drawn for a list `list_width` columns wide:
/// the dot field (with the hover preview of `hover_flag`), the tree
/// drawing in the tree's dim colour, then the header label, or the
/// checkbox and text of a todo, wrapping long todos under their text.
/// Nothing is highlighted: the rows as drawn with no filter.
fn board_rows(
    items: &[Task],
    visible: &[usize],
    hover_flag: Option<(usize, u8)>,
    list_width: u16,
) -> Vec<Text<'static>> {
    board_rows_matching(items, visible, hover_flag, list_width, "")
}

/// [`board_rows`] with the characters of each todo's text that the text
/// tokens of the filter `search_buffer` matched in [`theme::filter_match`],
/// on every line of a wrapped todo. Section headers are never matched, so
/// they are never lit.
fn board_rows_matching(
    items: &[Task],
    visible: &[usize],
    hover_flag: Option<(usize, u8)>,
    list_width: u16,
    search_buffer: &str,
) -> Vec<Text<'static>> {
    todo_rows::rows(items, visible, hover_flag, list_width, search_buffer)
}

/// The board's rows as list items. The `selected` row (clamped to the last
/// row, as the list clamps it) gets [`theme::selected_row`] as its item
/// style, under the spans, so tag and check-mark colours survive on the
/// cursor row, as in the tree browser. While dragging, the dragged row
/// (`drag_start`) is dimmed and the drop target (`drag_target`) brighter;
/// the cursor row's style goes over either, as the list highlight did.
fn board_items(
    rows: Vec<Text<'static>>,
    visible: &[usize],
    selected: Option<usize>,
    drag_start: Option<usize>,
    drag_target: Option<usize>,
) -> Vec<ListItem<'static>> {
    board_items_styled(rows, visible, selected, drag_start, drag_target, theme::selected_row())
}

/// [`board_items`] with the `selected` row in `cursor` instead, for the
/// copy flash's fade (see [`YankFlash::row_style`]).
fn board_items_styled(
    rows: Vec<Text<'static>>,
    visible: &[usize],
    selected: Option<usize>,
    drag_start: Option<usize>,
    drag_target: Option<usize>,
    cursor: Style,
) -> Vec<ListItem<'static>> {
    let selected = selected.map(|s| s.min(rows.len().saturating_sub(1)));
    rows.into_iter()
        .enumerate()
        .map(|(pos, row)| {
            let real_idx = visible.get(pos).copied();
            let mut style = Style::default();
            if real_idx.is_some() && real_idx == drag_start {
                style = style.bg(theme::SURFACE);
            } else if real_idx.is_some() && real_idx == drag_target {
                style = style.bg(theme::OVERLAY);
            }
            if Some(pos) == selected {
                style = style.patch(cursor);
            }
            ListItem::new(row).style(style)
        })
        .collect()
}

/// The lines the cursor row took in a list just drawn into `area` with
/// `state`, each row `heights[i]` lines tall; `None` with no cursor row
/// or one scrolled out of `area`. The copy flash sweeps over them.
fn cursor_row_rect(area: Rect, state: &ListState, heights: &[u16]) -> Option<Rect> {
    let selected = state.selected()?.min(heights.len().checked_sub(1)?);
    let above: u16 = heights.get(state.offset()..selected)?.iter().sum();
    let height = heights[selected].min(area.height.checked_sub(above)?);
    (height > 0).then(|| Rect::new(area.x, area.y + above, area.width, height))
}

/// The key after `y` on the board's row `row`: `y` copies the row, `p`
/// the path of its file. A section header copies its whole `TODO.md`: as
/// the save will write it when the file has unsaved edits (`dirty`), so
/// the copy matches the board, else as on disk, prose and all. A todo
/// copies its line as the save writes it, a code todo its source line.
/// Returns the footer message; `None` for any other key or no row.
fn yank_row(
    code: KeyCode,
    items: &[Task],
    row: Option<usize>,
    dirty: &HashSet<PathBuf>,
    write: &mut dyn FnMut(&str) -> Result<()>,
) -> Option<String> {
    let path_only = match code {
        KeyCode::Char('y') => false,
        KeyCode::Char('p') => true,
        _ => return None,
    };
    let task = items.get(row?)?;
    // The code section's header stands for no file.
    if task.source.as_os_str().is_empty() {
        return Some("nothing to copy here".to_string());
    }
    let copied = if path_only {
        std::path::absolute(&task.source)
            .map_err(anyhow::Error::from)
            .and_then(|path| write(&path.to_string_lossy()))
            .map(|()| "copied path".to_string())
    } else {
        yank_text(items, task, dirty).and_then(|text| {
            write(&text)?;
            Ok(format!("copied {}", copied_label(items, task)))
        })
    };
    Some(copied.unwrap_or_else(|e| format!("copy failed: {e:#}")))
}

/// The copy chord `y` + `code` on `row`, done: [`yank_row`]'s message on
/// the footer, and on a copy the cursor row's flash, which sweeps in from
/// the left for `yy` and from the right for `yp`.
fn finish_yank(
    code: KeyCode,
    items: &[Task],
    row: Option<usize>,
    dirty: &HashSet<PathBuf>,
    (status, flash): (&mut Notice, &mut YankFlash),
    write: &mut dyn FnMut(&str) -> Result<()>,
    now: Instant,
) {
    let copied = show_yank(status, yank_row(code, items, row, dirty, write), now);
    flash.show(copied, code == KeyCode::Char('p'), now);
}

/// What the footer says `yy` copied: the row's kind, or for a section
/// header the count of its file's task rows (subtasks included).
fn copied_label(items: &[Task], task: &Task) -> String {
    if task.is_header {
        let count = items
            .iter()
            .filter(|t| !t.is_header && t.source == task.source)
            .count();
        return match count {
            1 => "1 todo".to_string(),
            n => format!("{n} todos"),
        };
    }
    if task.is_code_todo {
        "1 code todo".to_string()
    } else if task.depth > 0 {
        "1 subtask".to_string()
    } else {
        "1 todo".to_string()
    }
}

/// What `yy` copies for `task`; see [`yank_row`].
fn yank_text(items: &[Task], task: &Task, dirty: &HashSet<PathBuf>) -> Result<String> {
    if task.is_code_todo {
        return code_todo_line(task);
    }
    if task.is_header {
        if dirty.contains(&task.source) {
            return Ok(todo::serialize_tasks_for_file(items, &task.source));
        }
        return std::fs::read_to_string(&task.source)
            .with_context(|| format!("failed to read {}", task.source.display()));
    }
    // The serializer's line for this one task, after its `# TODO` heading.
    let file = todo::serialize_tasks_for_file(std::slice::from_ref(task), &task.source);
    file.lines()
        .last()
        .map(str::to_string)
        .context("the todo has no line")
}

/// The source line a code todo was scanned from: its row text starts with
/// `file:line`, and `source` is the file.
fn code_todo_line(task: &Task) -> Result<String> {
    let number = task
        .text
        .split_whitespace()
        .next()
        .and_then(|place| place.rsplit_once(':'))
        .and_then(|(_, n)| n.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .context("no line number in the code todo")?;
    let content = std::fs::read_to_string(&task.source)
        .with_context(|| format!("failed to read {}", task.source.display()))?;
    content
        .lines()
        .nth(number - 1)
        .map(str::to_string)
        .with_context(|| format!("no line {number} in {}", task.source.display()))
}

// --- Preview pane ---
//
// The right pane shows the selected todo's `TODO.md`, rendered as markdown,
// with the todo's rows highlighted. Split, focus and fold come from
// `tui::panes`, as in the tree browser; the tree's preview helpers are
// private to that module, so the two small scroll ones are duplicated here.

/// Terminal width from which the preview is open when the board starts;
/// narrower, it starts folded. Separate from `Panes::fits`, which is only
/// the least room both panes need.
const PREVIEW_OPEN_MIN_WIDTH: u16 = 120;

/// What `p` says when the body cannot hold both panes.
const TOO_NARROW: &str = "too narrow for a preview";

/// Lines one wheel notch scrolls the preview, as in the tree.
const PREVIEW_WHEEL_STEP: i32 = 3;

/// Marks the start and end of the todo's line in the markdown handed to the
/// renderer, so its rows can be found in the output. A word joiner: zero
/// columns wide and not whitespace. It can still change how emphasis next
/// to it parses, so [`render_task_file`] checks the result before using it.
const TASK_MARK: char = '\u{2060}';

/// The keys of the preview toggle and the focus rows in `TODO_KEYS`.
const PREVIEW_KEY: &str = "p";
const PANE_FOCUS_KEY: &str = "1/2";
const PANE_CYCLE_KEY: &str = "tab";

/// The panes as the board opens in a terminal `terminal_width` columns
/// wide: the preview open from [`PREVIEW_OPEN_MIN_WIDTH`], folded below.
fn panes_at_start(terminal_width: u16) -> Panes {
    Panes { folded: terminal_width < PREVIEW_OPEN_MIN_WIDTH, ..Panes::default() }
}

/// `p`: fold or unfold the preview. Refused with [`TOO_NARROW`], changing
/// nothing, when `body_width` cannot hold both panes.
fn toggle_preview(panes: &mut Panes, body_width: u16) -> std::result::Result<(), &'static str> {
    if !Panes::fits(body_width) {
        return Err(TOO_NARROW);
    }
    panes.toggle_fold();
    Ok(())
}

/// The footer table for the board's panes. Folded, `TODO_KEYS` unchanged.
/// Open with the list focused, the pane keys join the hints last, so they
/// drop first. With the preview focused, only the preview set: `j/k
/// scroll`, `PgDn/PgUp page`, `2 fold`, `1/tab list`, `p`, `?` and quit;
/// every other browse row is help only. Same rows in the same order, so
/// the footer and the help overlay agree.
fn todo_keys(preview_open: bool, focus: Pane) -> Vec<KeyHint> {
    TODO_KEYS
        .iter()
        .map(|&hint| {
            if !preview_open || !hint.applies_in(Mode::Normal) {
                return hint;
            }
            let shown = |key, desc, priority| KeyHint { key, desc, slot: Slot::Priority(priority), ..hint };
            if focus == Pane::List {
                return match hint.key {
                    PREVIEW_KEY => shown(PREVIEW_KEY, hint.desc, 13),
                    PANE_FOCUS_KEY => shown(PANE_FOCUS_KEY, hint.desc, 14),
                    PANE_CYCLE_KEY => shown(PANE_CYCLE_KEY, hint.desc, 15),
                    "</>" => shown("</>", hint.desc, 16),
                    "=" => shown("=", hint.desc, 17),
                    _ => hint,
                };
            }
            match (hint.key, hint.slot) {
                ("j/k", _) => shown("j/k", "scroll", 1),
                ("PgDn/PgUp", _) => shown("PgDn/PgUp", "page", 2),
                (PANE_FOCUS_KEY, _) => shown("2", "fold", 3),
                (PANE_CYCLE_KEY, _) => shown("1/tab", "list", 4),
                (PREVIEW_KEY, _) => shown(PREVIEW_KEY, "preview off", 5),
                (_, Slot::Pinned | Slot::Quit) => hint,
                _ => KeyHint { slot: Slot::HelpOnly, ..hint },
            }
        })
        .collect()
}

/// What a key does with the preview focused: scroll it by a number of
/// lines, nothing (the keys that act on the list's cursor row), or pass
/// through to the list's handling. `page` is the PgDn/PgUp step.
#[derive(Debug, PartialEq, Eq)]
enum PreviewFocusKey {
    Scroll(i32),
    Inert,
    Pass,
}

/// The preview-focused meaning of `code`, as in the tree: `j`/`k`/Down/Up
/// scroll a line and PgDn/PgUp a page; `h`, `l`, Left, Right, Enter, Space
/// and `x` are inert; everything else passes through.
fn preview_focus_key(code: KeyCode, page: i32) -> PreviewFocusKey {
    match code {
        KeyCode::Char('j') | KeyCode::Down => PreviewFocusKey::Scroll(1),
        KeyCode::Char('k') | KeyCode::Up => PreviewFocusKey::Scroll(-1),
        KeyCode::PageDown => PreviewFocusKey::Scroll(page),
        KeyCode::PageUp => PreviewFocusKey::Scroll(-page),
        KeyCode::Char('h' | 'l' | 'x' | ' ') | KeyCode::Left | KeyCode::Right | KeyCode::Enter => {
            PreviewFocusKey::Inert
        }
        _ => PreviewFocusKey::Pass,
    }
}

/// The scroll offset after moving `delta` lines from `current`, clamped to
/// `0..=max` (the tree's `preview::scrolled`).
fn scrolled(current: u16, delta: i32, max: u16) -> u16 {
    (i64::from(current) + i64::from(delta)).clamp(0, i64::from(max)) as u16
}

/// Lines PgDn/PgUp scroll a pane `height` lines tall: a page minus one, at
/// least one (the tree's `preview::preview_page`).
fn preview_page(height: u16) -> i32 {
    i32::from(height.saturating_sub(1).max(1))
}

/// Which checkbox of its source file the todo at `idx` is: the count of
/// todos before it on the board from the same file. The board lists a
/// file's todos in file order (`todo::load_single_todo`), so this is its
/// line's place among the file's checkbox lines while the file is not
/// edited here. `None` for a header or a code TODO.
fn source_ordinal(items: &[Task], idx: usize) -> Option<usize> {
    let task = items.get(idx)?;
    if task.is_header || task.is_code_todo {
        return None;
    }
    let before = items[..idx]
        .iter()
        .filter(|t| !t.is_header && !t.is_code_todo && t.source == task.source)
        .count();
    Some(before)
}

/// The 0-based line of `content` that holds the todo with `text` and
/// `depth`, the `ordinal`-th checkbox line of the file as the board read it
/// (see [`source_ordinal`]). When that line holds another todo (the order
/// or the text changed here and is not saved yet), the checkbox line with
/// the same text and depth nearest to `ordinal` wins. `None` when no line
/// matches, such as a todo added here and not saved.
fn task_line(content: &str, ordinal: usize, text: &str, depth: u8) -> Option<usize> {
    let boxes: Vec<(usize, todo::TodoLine)> = content
        .lines()
        .enumerate()
        .filter_map(|(at, line)| todo::parse_todo_lines(line).pop().map(|t| (at, t)))
        .collect();
    let is_task = |t: &todo::TodoLine| t.text == text && t.depth == depth;
    if let Some((at, _)) = boxes.get(ordinal).filter(|(_, t)| is_task(t)) {
        return Some(*at);
    }
    boxes
        .iter()
        .enumerate()
        .filter(|(_, (_, t))| is_task(t))
        .min_by_key(|(n, _)| n.abs_diff(ordinal))
        .map(|(_, (at, _))| *at)
}

/// `content` with [`TASK_MARK`] just after the checkbox of line `line` and
/// at the end of its text, before any trailing whitespace (which would be a
/// hard break). `None` when that line is not a checkbox line.
fn mark_task_line(content: &str, line: usize) -> Option<String> {
    let source = content.lines().nth(line)?;
    let start = source.find("- [")? + "- [ ] ".len();
    let end = source.trim_end().len();
    if start > end {
        return None;
    }
    let marked = format!(
        "{}{TASK_MARK}{}{TASK_MARK}{}",
        &source[..start],
        &source[start..end],
        &source[end..]
    );
    let lines: Vec<&str> = content
        .lines()
        .enumerate()
        .map(|(at, l)| if at == line { marked.as_str() } else { l })
        .collect();
    Some(lines.join("\n"))
}

/// The preview's rendered lines, the highlighted rows of the selected todo
/// in them, and the rows the pane scrolls to: the highlighted ones, or a
/// best guess when nothing could be highlighted.
#[derive(Debug, Default)]
struct PaneView {
    lines: Vec<Line<'static>>,
    task_rows: Option<std::ops::Range<usize>>,
    scroll_rows: Option<std::ops::Range<usize>>,
    /// The `task_rows` lines before the highlight, drawn while the band
    /// glides over them (see [`preview_motion`]).
    unlit: Vec<Line<'static>>,
    /// A card's bars, drawn again each frame (see [`CardBars`]).
    progress: Option<CardBars>,
}

/// What a card's rows [`todo_card::BAR_ROW`] and [`todo_card::LEGEND_ROW`]
/// draw: the file's counts in its accent, and the task meter.
#[derive(Debug, Clone)]
struct CardBars {
    progress: todo_card::Progress,
    accent: Color,
    meter: Option<todo_card::Meter>,
}

/// `content` rendered as markdown `width` columns wide, with the rows of
/// source line `line` (a checkbox line) highlighted in
/// [`theme::selected_row`] across the width. The lines drawn are always
/// those of rendering `content` alone. The rows are found in a second
/// render with [`TASK_MARK`] around the line's text. The mark is not
/// whitespace or punctuation to CommonMark, so next to an emphasis
/// delimiter or a trailing backslash it can change how the line renders.
/// The rows are therefore highlighted only when that render, with the
/// marks stripped, has the same rows with the same text as the plain one.
/// Otherwise nothing is highlighted and the marked rows are kept only as a
/// scroll target. A file that already holds the mark is shown unlit and
/// unscrolled.
fn render_task_file(content: &str, line: Option<usize>, width: u16) -> PaneView {
    let mut lines = super::markdown::render_markdown(content, width);
    let marked = line
        .filter(|_| !content.contains(TASK_MARK))
        .and_then(|line| mark_task_line(content, line));
    let Some(marked) = marked else {
        return PaneView { lines, task_rows: None, scroll_rows: None, unlit: Vec::new(), progress: None };
    };
    let marked_lines = super::markdown::render_markdown(&marked, width);
    let has_mark = |l: &Line| l.spans.iter().any(|s| s.content.contains(TASK_MARK));
    let first = marked_lines.iter().position(has_mark);
    let last = marked_lines.iter().rposition(has_mark);
    let found = first.zip(last).map(|(first, last)| first..last + 1);
    let unmarked = |l: &Line| -> String {
        l.spans.iter().map(|s| s.content.as_ref()).collect::<String>().replace(TASK_MARK, "")
    };
    let same_rows = marked_lines.len() == lines.len()
        && marked_lines.iter().zip(&lines).all(|(m, p)| unmarked(m) == unmarked(p));
    if !same_rows {
        let scroll_rows = found.map(|rows| {
            let start = rows.start.min(lines.len().saturating_sub(1));
            start..start + 1
        });
        return PaneView { lines, task_rows: None, scroll_rows, unlit: Vec::new(), progress: None };
    }
    let unlit = found.as_ref().map(|rows| lines[rows.clone()].to_vec()).unwrap_or_default();
    if let Some(rows) = &found {
        for l in &mut lines[rows.clone()] {
            let pad = usize::from(width).saturating_sub(l.width());
            l.spans.push(Span::raw(" ".repeat(pad)));
            l.style = l.style.patch(theme::selected_row());
        }
    }
    PaneView { lines, task_rows: found.clone(), scroll_rows: found, unlit, progress: None }
}

/// The preview of `source`: read now, rendered for `task` (its ordinal,
/// text and depth; `None` for a header) `width` columns wide. A file that
/// cannot be read gives one line saying so.
fn load_pane_view(source: &Path, task: Option<&PreviewTask>, width: u16) -> PaneView {
    let content = match std::fs::read_to_string(source) {
        Ok(content) => content,
        Err(e) => {
            let message = if e.kind() == std::io::ErrorKind::NotFound {
                format!("{} does not exist yet", tilde::contract(source))
            } else {
                format!("cannot read {}: {e}", tilde::contract(source))
            };
            return PaneView {
                lines: vec![Line::from(Span::styled(message, Style::default().fg(theme::OVERLAY)))],
                task_rows: None,
                scroll_rows: None,
                unlit: Vec::new(),
                progress: None,
            };
        }
    };
    let line = task.and_then(|t| task_line(&content, t.ordinal, &t.text, t.depth));
    render_task_file(&content, line, width)
}

/// The card of `source` from the board's `items` (see [`todo_card`]), with
/// the `selected`-th todo of the file lit across the width.
fn card_view(items: &[Task], source: &Path, selected: Option<usize>, scope: Scope, width: u16) -> PaneView {
    let today = chrono::Local::now().date_naive();
    let card = todo_card::render(items, source, selected, scope, width, today);
    let mut lines = card.lines;
    let unlit = card.task_rows.as_ref().map(|rows| lines[rows.clone()].to_vec()).unwrap_or_default();
    if let Some(rows) = &card.task_rows {
        for l in &mut lines[rows.clone()] {
            let pad = usize::from(width).saturating_sub(l.width());
            l.spans.push(Span::raw(" ".repeat(pad)));
            l.style = l.style.patch(theme::selected_row());
        }
    }
    PaneView {
        lines,
        task_rows: card.task_rows.clone(),
        scroll_rows: card.task_rows,
        unlit,
        progress: Some(CardBars { progress: card.progress, accent: card.accent, meter: card.meter }),
    }
}

/// The scope of a board file by where it lives: under the vault's
/// `personal/` personal, in a `.notez/` folder scratch, elsewhere in the
/// vault global, and otherwise a project's public store.
fn scope_of(source: &Path, notez_root: &Path) -> Scope {
    if source.starts_with(notez_root.join("personal")) {
        Scope::Personal
    } else if source.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new(".notez")) {
        Scope::Local
    } else if source.starts_with(notez_root) {
        Scope::Global
    } else {
        Scope::Public
    }
}

/// The scroll offset that shows the todo's `rows` in a pane `height` lines
/// tall: from the top when they fit on the first page, else with the first
/// row a third of the way down. 0 with no rows.
fn scroll_to_task(rows: Option<&std::ops::Range<usize>>, height: u16) -> u16 {
    let Some(rows) = rows else { return 0 };
    let height = usize::from(height);
    if rows.end <= height {
        return 0;
    }
    u16::try_from(rows.start.saturating_sub(height / 3)).unwrap_or(u16::MAX)
}

/// The selected todo as the preview needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewTask {
    ordinal: usize,
    text: String,
    depth: u8,
}

/// What the cached preview was built from. `generation` counts the board's
/// reloads and saves. A todo file is drawn as a card from the board's own
/// rows, so `content`, the file as the board would save it, changes with
/// every edit and the card follows at once. A code TODO's file is read
/// from disk, once per key.
#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewKey {
    source: PathBuf,
    task: Option<PreviewTask>,
    width: u16,
    generation: u64,
    /// `None` for a code TODO, which previews its file as it is on disk.
    card: Option<(String, Scope)>,
    /// The file's folded todos, by place in the file: the card follows
    /// the board's folds, which the saved text does not hold.
    folds: Vec<usize>,
}

/// The preview's key for the row at `idx`, `None` on an empty board.
/// `scope` is the scope of the row's file.
fn preview_key(
    items: &[Task],
    idx: usize,
    width: u16,
    generation: u64,
    scope: Scope,
) -> Option<PreviewKey> {
    let item = items.get(idx)?;
    let task = source_ordinal(items, idx).map(|ordinal| PreviewTask {
        ordinal,
        text: item.text.clone(),
        depth: item.depth,
    });
    let card = (!item.is_code_todo).then(|| (todo::serialize_tasks_for_file(items, &item.source), scope));
    let folds = items
        .iter()
        .filter(|t| !t.is_header && !t.is_code_todo && t.source == item.source)
        .enumerate()
        .filter(|(_, t)| t.collapsed)
        .map(|(at, _)| at)
        .collect();
    Some(PreviewKey { source: item.source.clone(), task, width, generation, card, folds })
}

/// The last preview built and what it was built from.
#[derive(Debug, Default)]
struct TodoPreview {
    key: Option<PreviewKey>,
    view: PaneView,
}

impl TodoPreview {
    /// The view for `key`, built from `items` only when `key` differs from
    /// the last one. Also whether it was built now, so the caller scrolls
    /// to the todo.
    fn view(&mut self, key: Option<PreviewKey>, items: &[Task]) -> (&PaneView, bool) {
        let fresh = self.key != key;
        if fresh {
            self.view = match &key {
                Some(k) => match &k.card {
                    Some((_, scope)) => {
                        let selected = k.task.as_ref().map(|t| t.ordinal);
                        card_view(items, &k.source, selected, *scope, k.width)
                    }
                    None => load_pane_view(&k.source, k.task.as_ref(), k.width),
                },
                None => PaneView::default(),
            };
            self.key = key;
        }
        (&self.view, fresh)
    }
}

/// A date as the tree preview's footer writes it: `2026-10-20`, or
/// `2026-10-20 14:00` with a time.
fn footer_date(date: NoteDate) -> String {
    match date.time {
        Some(time) => format!("{} {}", date.date.format("%Y-%m-%d"), time.format("%H:%M")),
        None => date.date.format("%Y-%m-%d").to_string(),
    }
}

/// The preview's bottom title for a todo due `due`: ` due 2026-10-20 `,
/// red when overdue (before `today`), as the tree preview's date footer.
fn due_title(due: Option<NoteDate>, today: chrono::NaiveDate) -> Option<Line<'static>> {
    let due = due?;
    let style = Style::default().fg(if due.date < today { theme::RED } else { theme::NEUTRAL_SUFFIX });
    Some(Line::from(vec![
        Span::raw(" "),
        Span::styled(format!("due {}", footer_date(due)), style),
        Span::raw(" "),
    ]))
}

/// The list's bottom title on a main todo with subtasks: its rolled-up
/// bar and percent (see [`todo_card::weighted`]) and the count of its
/// direct subtasks done, as ` ━━━━━━──── 62%  2/4 subtasks `. Its
/// sub-subtasks count toward the percent through their subtask. `None`
/// on any other row.
fn subtask_title(items: &[Task], idx: usize) -> Option<Line<'static>> {
    let item = items.get(idx)?;
    if item.is_header || item.is_code_todo || item.depth != 0 || !item.has_subtasks {
        return None;
    }
    let under = super::todo_rows::descendants(items, idx);
    let subtasks: Vec<&Task> = under.iter().filter(|t| t.depth == 1).collect();
    if subtasks.is_empty() {
        return None;
    }
    let tree: Vec<&Task> = items[idx..=idx + under.len()].iter().collect();
    let done = subtasks.iter().filter(|t| t.state == CheckState::Checked).count();
    let mut spans = vec![Span::raw(" ")];
    spans.extend(todo_card::mini_bar(todo_card::weighted(&tree, 0), 10));
    let color = if done == subtasks.len() { theme::GREEN } else { theme::SUBTEXT };
    spans.push(Span::styled(
        format!("  {done}/{} subtasks ", subtasks.len()),
        Style::default().fg(color),
    ));
    Some(Line::from(spans))
}

/// The title of `pane`: its number (its focus key) in the pane number
/// style, then `rest`, as the tree's pane titles.
fn pane_title(pane: Pane, focus: Pane, rest: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(format!(" {} ", pane.number()), theme::pane_number(pane == focus))];
    spans.extend(rest);
    Line::from(spans)
}

/// The modes that type into a field, and the delete confirmation: the
/// focused pane's border takes the editing colour in them. The filter is a
/// search field with its own look.
const EDITING: &[Mode] = &[
    Mode::NewItem,
    Mode::NewCategory,
    Mode::AddSubtask,
    Mode::EditText,
    Mode::VimCommand,
    Mode::ConfirmDelete,
];

/// The border style of `pane`: highlighted while it has focus, and in the
/// editing colour while `mode` is one of the `EDITING` modes.
fn pane_border(pane: Pane, focus: Pane, mode: Mode) -> Style {
    if pane != focus {
        theme::border()
    } else if EDITING.contains(&mode) {
        theme::border_editing()
    } else {
        theme::border_focused()
    }
}

// --- Reload (`R` and the file-change probe) ---
//
// The probe mirrors the tree's (`tree::model`); its helpers are private to
// that module, so the three small ones are duplicated here.

/// How long the event loop waits for input before it probes the disk.
const PROBE_INTERVAL: Duration = Duration::from_secs(2);

/// The modified time of each probed path; `None` when it could not be read
/// (the path is gone or unreadable).
type ProbeSnapshot = HashMap<PathBuf, Option<SystemTime>>;

/// The paths the probe stats: every distinct `TODO.md` on the board (a
/// header's source counts, so an empty category's missing file is watched
/// for its creation), plus `todos_dir` (`<notez_root>/_todos` on the global
/// board), whose own time changes when a category folder is added or
/// removed. Code TODOs are never probed. A project `TODO.md` that is not on
/// the board yet shows on the next reload (`R`, or one the probe triggers).
fn probe_paths(items: &[Task], todos_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = items
        .iter()
        .filter(|t| !t.is_code_todo)
        .map(|t| t.source.clone())
        .chain(todos_dir.map(Path::to_path_buf))
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// The modified time of each of `paths`, from `metadata`: one `stat` per
/// path, no file is opened or read.
fn probe_snapshot(paths: &[PathBuf]) -> ProbeSnapshot {
    paths
        .iter()
        .map(|p| (p.clone(), std::fs::metadata(p).and_then(|m| m.modified()).ok()))
        .collect()
}

/// Whether `new` shows a change against `old`: a path probed in both whose
/// modified time differs, which covers a file that appeared or vanished. A
/// path in only one of them is a new baseline, not a change.
fn probe_changed(old: &ProbeSnapshot, new: &ProbeSnapshot) -> bool {
    new.iter()
        .any(|(path, time)| old.get(path).is_some_and(|before| before != time))
}

/// What an idle probe asks the event loop to do.
#[derive(Debug, PartialEq, Eq)]
enum ProbeStep {
    /// Nothing on the board changed on disk.
    Unchanged,
    /// Clean files changed and no unsaved edit is at risk: save the dirty
    /// files and reload. The change stays pending in the snapshot until the
    /// caller takes a fresh one after the reload succeeds, so a failed save
    /// is retried by the next probe.
    Reload,
    /// A file with unsaved edits here changed on disk, now or earlier: an
    /// automatic save would overwrite that outside edit, so nothing is saved
    /// or reloaded until `R`. Lists the files newly found so, for the footer;
    /// empty when they were reported before.
    Hold(Vec<PathBuf>),
}

/// Compare `reading` with the snapshot `last` and decide what to do.
/// Paths new to the probe become baselines. A dirty path that changed is
/// taken into `last` and added to `held`, so it is reported once and a
/// later change to it is still seen; while any held path is dirty, no
/// change reloads by itself. The caller clears `held` whenever a reload
/// clears `dirty`.
fn probe_step(
    last: &mut ProbeSnapshot,
    reading: ProbeSnapshot,
    dirty: &HashSet<PathBuf>,
    held: &mut HashSet<PathBuf>,
) -> ProbeStep {
    let changed = probe_changed(last, &reading);
    let mut newly_held: Vec<PathBuf> = Vec::new();
    for (path, time) in reading {
        match last.get(&path) {
            None => {
                last.insert(path, time);
            }
            Some(before) if *before != time && dirty.contains(&path) => {
                held.insert(path.clone());
                newly_held.push(path.clone());
                last.insert(path, time);
            }
            Some(_) => {}
        }
    }
    newly_held.sort();
    if !changed {
        ProbeStep::Unchanged
    } else if !newly_held.is_empty() || held.iter().any(|p| dirty.contains(p)) {
        ProbeStep::Hold(newly_held)
    } else {
        ProbeStep::Reload
    }
}

/// At quit, after waiting for a sync: the files with unsaved edits here
/// that the sync's pull changed on disk (`moved`: it moved `HEAD`), whose
/// time in `reading` differs from the probe baseline `last`. Saving those
/// would write a board parsed before the pull over the pulled file, and the
/// exit sync would push the revert, so quit goes back to the board with
/// [`held_message`] instead. As in [`probe_step`], each is taken into
/// `last` and `held`, so it is reported once and a second quit saves.
fn pulled_over_edits(
    moved: bool,
    last: &mut ProbeSnapshot,
    reading: ProbeSnapshot,
    dirty: &HashSet<PathBuf>,
    held: &mut HashSet<PathBuf>,
) -> Vec<PathBuf> {
    if !moved {
        return Vec::new();
    }
    let mut newly_held: Vec<PathBuf> = Vec::new();
    for (path, time) in reading {
        if dirty.contains(&path) && last.get(&path).is_some_and(|before| *before != time) {
            held.insert(path.clone());
            newly_held.push(path.clone());
            last.insert(path, time);
        }
    }
    newly_held.sort();
    newly_held
}

/// The footer message for files [`ProbeStep::Hold`] newly found.
fn held_message(paths: &[PathBuf]) -> String {
    let names: Vec<String> = paths.iter().map(|p| tilde::contract(p)).collect();
    format!(
        "{} changed on disk, unsaved edits here: R to save and reload",
        names.join(", ")
    )
}

/// Whether the idle probe may run: no prompt, mode, help overlay or mouse
/// drag is open. Focus is a view, not an input mode, so it does not block.
fn probe_allowed(flags: &InputFlags, help_open: bool, dragging: bool) -> bool {
    let InputFlags {
        confirm_quit,
        confirm_delete,
        flag_mode,
        search_mode,
        edit_mode,
        subtask_mode,
        picking_parent,
        category_mode,
        input_mode,
        vim_active,
        focus_active: _,
    } = *flags;
    !(confirm_quit
        || confirm_delete
        || flag_mode
        || search_mode
        || edit_mode
        || subtask_mode
        || picking_parent
        || category_mode
        || input_mode
        || vim_active
        || help_open
        || dragging)
}

/// Whether `task` can take a due date: the same guard as `e`, so headers
/// and code todos cannot.
fn takes_due(task: &Task) -> bool {
    !task.is_header && !task.is_code_todo
}

/// The `D` prompt's value: `YYYY-MM-DD` (or `YYYY-MM-DDTHH:MM`), `+Nd` days,
/// `+Nw` weeks, `+Nm` months or `+Ny` years from `today`, or `clear`
/// (`None`). A month step past a short month's end lands on its last day
/// (`+1m` from 01-31 is 02-28). Anything else is the footer message to show.
fn parse_due_input(input: &str, today: chrono::NaiveDate) -> Result<Option<NoteDate>, String> {
    let value = input.trim();
    if value.eq_ignore_ascii_case("clear") {
        return Ok(None);
    }
    if let Some(date) = NoteDate::parse(value) {
        return Ok(Some(date));
    }
    let relative = value.strip_prefix('+').and_then(|rest| {
        let unit = rest.chars().last()?;
        let count = rest[..rest.len() - unit.len_utf8()].parse::<u32>().ok()?;
        let date = match unit.to_ascii_lowercase() {
            'd' => today.checked_add_days(chrono::Days::new(u64::from(count))),
            'w' => today.checked_add_days(chrono::Days::new(u64::from(count) * 7)),
            'm' => today.checked_add_months(chrono::Months::new(count)),
            'y' => today.checked_add_months(chrono::Months::new(count.checked_mul(12)?)),
            _ => None,
        }?;
        // `NoteDate` is fixed width: a five-digit year would not read back.
        (chrono::Datelike::year(&date) <= 9999).then_some(date)
    });
    match relative {
        Some(date) => Ok(Some(NoteDate { date, time: None })),
        None => Err(format!("due: {value:?} is not a date ({DUE_HINT})")),
    }
}

/// The live colour of the `D` prompt's typed value: green when Enter would
/// accept it, red when it would refuse it, `None` (default text) while empty.
fn due_input_color(input: &str, today: chrono::NaiveDate) -> Option<Color> {
    if input.trim().is_empty() {
        return None;
    }
    Some(if parse_due_input(input, today).is_ok() { theme::GREEN } else { theme::RED })
}

/// What one key did in the `D` prompt.
#[derive(Debug, PartialEq, Eq)]
enum DueKey {
    /// The prompt stays open.
    Typing,
    /// Closed, nothing changed: `esc`, an empty value, or a todo that
    /// cannot take a due date.
    Closed,
    /// Closed after setting or clearing the todo's due date.
    Changed,
    /// Enter on an unparseable value: nothing changed, the prompt stays open
    /// with the typed text and this is its error line.
    Invalid(String),
}

/// One key in the `D` prompt editing `buffer` for `items[idx]`. Enter parses
/// the value against `today` and sets the todo's due date; the serializer
/// writes it on save. `Closed` and `Changed` empty the buffer.
fn due_prompt_key(
    key: impl Into<KeyEvent>,
    buffer: &mut String,
    cursor: &mut usize,
    items: &mut [Task],
    idx: usize,
    today: chrono::NaiveDate,
) -> DueKey {
    let key = key.into();
    let outcome = match key.code {
        KeyCode::Enter => match items.get(idx) {
            Some(task) if takes_due(task) && !buffer.trim().is_empty() => {
                match parse_due_input(buffer, today) {
                    Ok(due) => {
                        items[idx].due = due;
                        DueKey::Changed
                    }
                    Err(message) => DueKey::Invalid(message),
                }
            }
            _ => DueKey::Closed,
        },
        KeyCode::Esc => DueKey::Closed,
        _ => {
            line_edit::edit(buffer, cursor, key);
            DueKey::Typing
        }
    };
    if matches!(outcome, DueKey::Closed | DueKey::Changed) {
        buffer.clear();
        *cursor = 0;
    }
    outcome
}

/// The accepted forms, the `D` popup's hint line.
const DUE_HINT: &str = "2026-10-20, +3d, +1w, +2m, +1y or clear";

/// The `D` popup over the board: the typed value coloured by whether Enter
/// would take it on `today`, and the refused value's message beneath it.
fn due_popup<'a>(buffer: &'a str, cursor: usize, error: Option<&'a str>, today: chrono::NaiveDate) -> Prompt<'a> {
    Prompt {
        title: "due",
        hint: DUE_HINT,
        buffer,
        cursor,
        error,
        color: due_input_color(buffer, today),
    }
}

/// The text `e` opens the edit popup with on the row at `idx`: the todo's
/// own text, or `None` for a header, a code todo or no row.
fn edit_prefill(items: &[Task], idx: usize) -> Option<String> {
    items
        .get(idx)
        .filter(|task| !task.is_header && !task.is_code_todo)
        .map(|task| task.text.clone())
}

/// The `e` popup's hint line.
const EDIT_HINT: &str = "enter saves, esc cancels";

/// The `e` popup over the board: the todo's text as it is being edited. No
/// validator: any text saves.
fn edit_popup(buffer: &str, cursor: usize) -> Prompt<'_> {
    Prompt {
        title: "edit",
        hint: EDIT_HINT,
        buffer,
        cursor,
        error: None,
        color: None,
    }
}

/// The `n` and `s` popups' hint line.
const ADD_HINT: &str = "enter adds, esc cancels";

/// The `N` popup's hint line: the rule the category name is checked against.
const CATEGORY_HINT: &str = "a new name without / or \\, enter adds";

/// Which typed prompt is open.
#[derive(Clone, Copy, Default)]
struct OpenPrompt {
    due: bool,
    edit: bool,
    subtask: bool,
    category: bool,
    new_item: bool,
}

/// What the open typed prompt is filling in, for its popup.
struct PromptState<'a> {
    buffer: &'a str,
    cursor: usize,
    due_error: Option<&'a str>,
    category_error: Option<&'a str>,
    today: chrono::NaiveDate,
}

/// The popup of the open typed prompt, drawn over the list pane, or none
/// when no prompt is open. The footer keeps its hints under every one, so
/// it does not move as the value is typed.
fn open_popup<'a>(open: OpenPrompt, state: &PromptState<'a>) -> Option<Prompt<'a>> {
    let add = |title, hint, error| Prompt { title, hint, buffer: state.buffer, cursor: state.cursor, error, color: None };
    if open.due {
        Some(due_popup(state.buffer, state.cursor, state.due_error, state.today))
    } else if open.edit {
        Some(edit_popup(state.buffer, state.cursor))
    } else if open.subtask {
        Some(add("subtask", ADD_HINT, None))
    } else if open.category {
        Some(add("category", CATEGORY_HINT, state.category_error))
    } else if open.new_item {
        Some(add("new todo", ADD_HINT, None))
    } else {
        None
    }
}

/// `key` as line editing in the open `e`, `n`, `s` or `N` prompt. `None`
/// when none of them is open (the `D` prompt edits in `due_prompt_key`) or
/// the key is not an editing key, so the prompt's own Enter and Esc see it.
fn prompt_line_edit(open: OpenPrompt, key: KeyEvent, buffer: &mut String, cursor: &mut usize) -> Option<Edit> {
    if open.due || !(open.edit || open.new_item || open.subtask || open.category) {
        return None;
    }
    match line_edit::edit(buffer, cursor, key) {
        Edit::Ignored => None,
        edit => Some(edit),
    }
}

/// The delete confirmation's hint line.
const DELETE_HINT: &str = "y delete, n / esc cancel";

/// How many subtasks deleting the todo at `idx` takes with it: the rows
/// `todo::remove_task` removes besides the todo itself.
fn subtask_count(items: &[Task], idx: usize) -> usize {
    if idx >= items.len() || items[idx].is_header {
        return 0;
    }
    todo::block_end(items, idx) - idx - 1
}

/// The delete confirmation's hint for a todo with `subtasks` subtasks.
fn delete_hint(subtasks: usize) -> String {
    match subtasks {
        0 => DELETE_HINT.to_string(),
        1 => format!("and its 1 subtask: {DELETE_HINT}"),
        n => format!("and its {n} subtasks: {DELETE_HINT}"),
    }
}

/// The `d` confirmation over the board, naming the todo it deletes. `hint`
/// comes from `delete_hint`.
fn delete_popup<'a>(task: &'a Task, hint: &'a str) -> Confirm<'a> {
    Confirm { title: "delete?", body: &task.text, hint }
}

/// Whether `code` answers the delete confirmation with yes; any other key
/// cancels it.
fn confirms_delete(code: KeyCode) -> bool {
    code == KeyCode::Char('y')
}

/// The board as it is on disk now. The global board is listed again from
/// the registry, as after `N`; a single-scope board keeps its synthesized
/// header and code TODOs and reads each section's file again.
fn board_from_disk(items: &[Task], global: bool, config: &Config) -> Vec<Task> {
    if global {
        let registry = ProjectRegistry::load().unwrap_or_default();
        todo::load_board(config, &registry)
    } else {
        reload_sections(items, todo::load_single_todo)
    }
}

/// `items` with every file-backed section's rows replaced by what `load`
/// reads for that header's source and section. Headers and code TODOs stay.
fn reload_sections(items: &[Task], load: impl Fn(&Path, &str) -> Vec<Task>) -> Vec<Task> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if item.is_header && !item.is_code_todo {
            out.push(item.clone());
            out.extend(load(&item.source, &item.section));
        } else if item.is_header || item.is_code_todo {
            out.push(item.clone());
        }
    }
    out
}

/// What identifies a row across a reload: its file, section, kind, depth
/// and text. Indices shift when rows are added elsewhere; these do not.
fn same_row(a: &Task, b: &Task) -> bool {
    a.is_header == b.is_header
        && a.is_code_todo == b.is_code_todo
        && a.source == b.source
        && a.section == b.section
        && a.depth == b.depth
        && a.text == b.text
}

/// The visible position the cursor goes to after a reload: the row that was
/// selected (`old_real`, at visible position `old_sel`) when `new_items`
/// still has it visible (the nearest match by index when the text repeats),
/// else the same position clamped to the visible rows. `None` on an empty
/// board.
fn keep_row(
    old_items: &[Task],
    old_real: Option<usize>,
    old_sel: usize,
    new_items: &[Task],
    new_visible: &[usize],
) -> Option<usize> {
    if new_visible.is_empty() {
        return None;
    }
    let kept = old_real.and_then(|real| {
        let row = old_items.get(real)?;
        new_visible
            .iter()
            .enumerate()
            .filter(|&(_, &i)| same_row(&new_items[i], row))
            .min_by_key(|&(_, &i)| i.abs_diff(real))
            .map(|(pos, _)| pos)
    });
    Some(kept.unwrap_or(old_sel.min(new_visible.len() - 1)))
}

/// Give each header and parent in `new` the fold state its match in `old`
/// had, so a reload never opens or closes what the user left. Rows new to
/// the board keep the loader's state.
fn carry_collapsed(old: &[Task], new: &mut [Task]) {
    for item in new.iter_mut().filter(|t| t.is_header || t.has_subtasks) {
        if let Some(before) = old.iter().find(|o| same_row(o, item)) {
            item.collapsed = before.collapsed;
        }
    }
}

/// Focus mode's saved header fold states, re-indexed from `old` to `new`.
/// A header that is gone drops out.
fn remap_pre_focus(old: &[Task], pre_focus: &[(usize, bool)], new: &[Task]) -> Vec<(usize, bool)> {
    pre_focus
        .iter()
        .filter_map(|&(idx, collapsed)| {
            let header = old.get(idx)?;
            let at = new.iter().position(|n| same_row(n, header))?;
            Some((at, collapsed))
        })
        .collect()
}

/// Reload the board in place. Dirty edits are written first through `save`
/// and `dirty` cleared; if that fails nothing is reloaded and the message
/// is returned. Then `fresh` lists the board again, and the fold state, the
/// focus restore list and the cursor carry over (the filter `search_buffer`
/// is the caller's and stays).
fn reload_board(
    items: &mut Vec<Task>,
    dirty: &mut HashSet<PathBuf>,
    state: &mut ListState,
    pre_focus_collapsed: &mut Vec<(usize, bool)>,
    search_buffer: &str,
    save: impl FnOnce(&[Task], &HashSet<PathBuf>) -> std::io::Result<()>,
    fresh: impl FnOnce(&[Task]) -> Vec<Task>,
) -> std::result::Result<(), String> {
    if !dirty.is_empty() {
        save(items, dirty).map_err(|e| format!("save failed, not reloaded: {e}"))?;
        dirty.clear();
    }
    let old_visible = compute_visible(items, search_buffer);
    let old_sel = state.selected().unwrap_or(0);
    let old_real = old_visible.get(old_sel).copied();

    let mut new_items = fresh(items);
    carry_collapsed(items, &mut new_items);
    *pre_focus_collapsed = remap_pre_focus(items, pre_focus_collapsed, &new_items);
    let new_visible = compute_visible(&new_items, search_buffer);
    state.select(keep_row(items, old_real, old_sel, &new_items, &new_visible));
    *items = new_items;
    Ok(())
}

#[allow(clippy::too_many_lines)]
fn event_loop(
    terminal: &mut super::TuiTerminal,
    mut items: Vec<Task>,
    ctx: &BoardContext,
    config: &Config,
    mut prose_sources: HashSet<PathBuf>,
    vault_sync: &mut VaultSync,
) -> Result<BoardOutcome> {
    use super::text::{next_char_boundary, prev_char_boundary};

    // Source files whose persisted state changed; the only ones saved.
    let mut dirty: HashSet<PathBuf> = HashSet::new();

    let mut state = ListState::default();
    if !items.is_empty() {
        state.select(Some(0));
    }
    let mut vim = VimCommandMode::new();
    let mut input_mode = false;
    let mut subtask_mode = false;
    let mut edit_mode = false;
    let mut edit_idx: usize = 0;
    // The `D` due-date popup on `items[edit_idx]`; its footer is edit's.
    let mut due_mode = false;
    // Why Enter refused the popup's value, until the next key.
    let mut due_error: Option<String> = None;
    // Rows marked with `m`, as indices: cleared by whatever else moves rows.
    let mut marks: BTreeSet<usize> = BTreeSet::new();
    // `S` is choosing a parent for these todos.
    let mut parent_pick: Option<Vec<usize>> = None;
    let mut input_buffer = String::new();
    let mut flag_mode = false;
    let mut search_mode = false;
    let mut search_buffer = String::new();
    let mut cursor_pos: usize = 0;
    let mut confirm_delete = false;
    let mut quit_dialog = QuitDialog::default();
    let mut focus_active = false;
    let mut pre_focus_collapsed: Vec<(usize, bool)> = Vec::new();
    let mut help = HelpState::default();
    let mut category_mode = false;
    let mut category_error: Option<String> = None;

    // Mouse-drag reorder state: "click candidate" is set on Down, "drag
    // active" once a Drag event fires. Up with no drag is a plain click.
    let mut drag_candidate: Option<usize> = None;
    let mut drag_active: bool = false;
    let mut drag_start: Option<usize> = None;
    let mut drag_target: Option<usize> = None;
    let mut list_area: Rect = Rect::default();
    let mut filter_strip_area: Rect = Rect::default();
    let mut visible_for_mouse: Vec<usize> = Vec::new();
    let mut row_counts_for_mouse: Vec<u16> = Vec::new();
    // Tag dot under the cursor (real_idx, dot) driving the hover preview.
    let mut hover_flag: Option<(usize, u8)> = None;
    // Previous filter buffer; on change, sections/parents containing a match
    // auto-expand so results are not hidden behind collapsed rows.
    let mut prev_filter = String::new();
    // The header's count of uncommitted vault files. Checks and edits stay
    // in memory until the board saves on exit, so only creating a category,
    // which writes files, marks it stale; plain navigation never runs git.
    let mut vault_dirty = header::vault_dirty_count(config.notez_root_path(), ctx.sync);
    // A one-off footer message (a reload's outcome); each key press clears
    // it, and a success also clears by itself (`Notice`).
    let mut status_message = Notice::default();
    // `y` was pressed: the next key finishes the copy chord (see `yank_row`).
    let mut yank_pending = false;
    let mut yank_flash = YankFlash::default();
    let mut sync_wave = SyncWave::default();
    let todos_dir = ctx.global.then(|| config.notez_root_path().join(resolve::TODOS_DIR));
    // The file-change probe's last reading, taken fresh after every reload.
    let mut probe = probe_snapshot(&probe_paths(&items, todos_dir.as_deref()));
    // Dirty files the probe saw change on disk: no automatic reload until
    // a reload (`R`) saves over them and clears `dirty`.
    let mut held: HashSet<PathBuf> = HashSet::new();
    // A sync moved `HEAD` and the probe has not looked since: quit checks
    // the dirty files before saving over them.
    let mut sync_pulled = false;
    // The preview pane: split, focus and fold (session only), the cached
    // view, its scroll, and the rect both panes shared at the last draw for
    // the split keys' clamp and the mouse hit tests. `preview_generation`
    // goes up on every reload or save, so the file is read again.
    let mut panes = panes_at_start(terminal.size().map(|s| s.width).unwrap_or(0));
    let mut preview = TodoPreview::default();
    let mut preview_generation: u64 = 0;
    let mut preview_scroll: u16 = 0;
    let mut preview_max: u16 = 0;
    let mut preview_height: u16 = 0;
    let mut body_area: Rect = Rect::default();
    // The preview's glide and reveal, and whether the last frame drew the
    // preview, so it resolves when it unfolds.
    let mut preview_motion = PreviewMotion::default();
    let mut preview_was_drawn = false;

    loop {
        todo::derive_parent_states(&mut items);
        todo::derive_header_flags(&mut items);
        // Prompts, confirms, the filter, tag mode and the `:` line belong to
        // the list: opening one with the preview focused moves focus there.
        if confirm_delete
            || flag_mode
            || search_mode
            || edit_mode
            || due_mode
            || subtask_mode
            || parent_pick.is_some()
            || category_mode
            || input_mode
            || vim.active
        {
            panes.focus(Pane::List);
        }
        // No `git status` while a sync runs git in the vault.
        let vault_dirty_files = if vault_sync.running() {
            vault_dirty.cached()
        } else {
            vault_dirty.get()
        };
        let sync_state = vault_sync.state();
        let sync_running = vault_sync.running();

        terminal
            .draw(|frame| {
                // Picks the footer hints and the focused pane's border.
                let mode = InputFlags {
                    confirm_quit: quit_dialog.is_open(),
                    confirm_delete,
                    flag_mode,
                    search_mode,
                    edit_mode: edit_mode || due_mode,
                    subtask_mode,
                    picking_parent: parent_pick.is_some(),
                    category_mode,
                    input_mode,
                    vim_active: vim.active,
                    focus_active,
                }
                .footer_mode();
                let full = frame.area();
                let area = Rect::new(
                    full.x + 2,
                    full.y + 1,
                    full.width.saturating_sub(4),
                    full.height.saturating_sub(2),
                );
                // The header line above the board; filled in once the
                // counts are known.
                let [header_area, area] =
                    Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(area);

                let chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Min(1), Constraint::Length(1)])
                    .split(area);
                // Too narrow for both panes: the preview folds on its own.
                panes.fit(chunks[0].width);
                let (list_rect, _, preview_rect) = panes.layout(chunks[0]);
                body_area = chunks[0];

                let cur_filter = filter::parse(&search_buffer);
                let filter_changed = search_buffer != prev_filter;
                if !cur_filter.is_empty() && filter_changed {
                    let keep = compute_filter_keep(&items, &cur_filter);
                    for (i, k) in keep.iter().enumerate() {
                        if *k && (items[i].is_header || items[i].has_subtasks) {
                            items[i].collapsed = false;
                        }
                    }
                }
                prev_filter = search_buffer.clone();

                let visible: Vec<usize> = compute_visible(&items, &search_buffer);
                visible_for_mouse = visible.clone();

                // The list sits inside the frame's borders and padding.
                let mut rows = board_rows_matching(
                    &items,
                    &visible,
                    hover_flag,
                    list_rect.width.saturating_sub(4),
                    &search_buffer,
                );
                draw_marks(&mut rows, &visible, |idx| match &parent_pick {
                    Some(roots) => roots.contains(&idx),
                    None => marks.contains(&idx),
                });
                let no_matches = no_matches_row(&items, &visible, &search_buffer);
                row_counts_for_mouse = rows.iter().map(|r| r.height() as u16).collect();
                // One reading for the whole frame, so the copy flash's fade
                // and sweep agree.
                let drawn_at = Instant::now();
                let list_items = board_items_styled(
                    rows,
                    &visible,
                    state.selected(),
                    drag_start,
                    drag_target,
                    yank_flash.row_style(drawn_at),
                );

                let todo_count = items
                    .iter()
                    .filter(|i| {
                        !i.is_header
                            && i.depth == 0
                            && !i.is_code_todo
                            && i.state != CheckState::Checked
                    })
                    .count();
                let done_count = items
                    .iter()
                    .filter(|i| {
                        !i.is_header
                            && i.depth == 0
                            && !i.is_code_todo
                            && i.state == CheckState::Checked
                    })
                    .count();

                let header_line = header::line(
                    &header::Header {
                        title: &ctx.title,
                        path: &ctx.path_display,
                        sync: sync_state,
                        dirty: vault_dirty_files,
                        counts: header::todo_counts(todo_count, done_count),
                    },
                    usize::from(header_area.width),
                );
                frame.render_widget(Paragraph::new(header_line), header_area);

                // Filter strip: 5 tag dots (lit when in the active filter)
                // followed by the search input or hint. The dots align with
                // the dot column on todo rows.
                let active_tags = filter::active_tag_bits(&search_buffer);
                let mut filter_spans: Vec<Span> = Vec::new();
                filter_spans.push(Span::raw(FILTER_STRIP_LEAD));
                for (i, def) in FLAG_DEFS.iter().enumerate() {
                    let style = if active_tags & def.bit != 0 {
                        Style::default()
                            .fg(theme::FLAG_COLORS[i])
                            .add_modifier(Modifier::BOLD)
                    } else {
                        Style::default().fg(theme::dim_color(theme::FLAG_COLORS[i]))
                    };
                    filter_spans.push(Span::styled("●", style));
                }
                filter_spans.push(Span::raw("  "));
                if search_mode {
                    let (before, after) =
                        search_buffer.split_at(cursor_pos.min(search_buffer.len()));
                    let cursor_char = after
                        .chars()
                        .next()
                        .map(|c| c.to_string())
                        .unwrap_or_else(|| " ".to_string());
                    let rest = if after.len() > cursor_char.len() {
                        &after[cursor_char.len()..]
                    } else {
                        ""
                    };
                    filter_spans.push(Span::styled("/", Style::default().fg(theme::YELLOW)));
                    filter_spans.push(Span::styled(
                        before.to_string(),
                        Style::default().fg(theme::TEXT),
                    ));
                    filter_spans.push(Span::styled(
                        cursor_char,
                        Style::default().fg(theme::BASE).bg(theme::SAPPHIRE),
                    ));
                    filter_spans.push(Span::styled(
                        rest.to_string(),
                        Style::default().fg(theme::TEXT),
                    ));
                    if search_buffer.is_empty() {
                        filter_spans.push(Span::styled(
                            "  fuzzy text + #tag or click a dot",
                            Style::default().fg(Color::Rgb(80, 80, 95)),
                        ));
                    }
                } else if !search_buffer.is_empty() {
                    filter_spans.push(Span::styled("/", Style::default().fg(theme::YELLOW)));
                    for word in search_buffer.split(' ') {
                        if word.is_empty() {
                            continue;
                        }
                        let mut tag_color: Option<Color> = None;
                        if let Some(name) = word.strip_prefix('#') {
                            for (idx, def) in FLAG_DEFS.iter().enumerate() {
                                if def.key.eq_ignore_ascii_case(name) {
                                    tag_color = Some(theme::FLAG_COLORS[idx]);
                                    break;
                                }
                            }
                        }
                        let style = match tag_color {
                            Some(c) => {
                                Style::default().fg(c).add_modifier(Modifier::BOLD)
                            }
                            None => Style::default().fg(theme::YELLOW),
                        };
                        filter_spans.push(Span::styled(format!("{} ", word), style));
                    }
                    filter_spans.push(Span::styled(
                        " esc to clear ",
                        Style::default().fg(theme::OVERLAY),
                    ));
                } else {
                    filter_spans.push(Span::styled("/", Style::default().fg(theme::YELLOW)));
                    filter_spans.push(Span::styled(
                        "filter",
                        Style::default().fg(theme::OVERLAY),
                    ));
                }

                let mut block = Block::default()
                    .borders(Borders::ALL)
                    // With the preview folded the board is the only pane
                    // and has focus, so it takes the focused border.
                    .border_style(pane_border(Pane::List, panes.focus, mode))
                    .border_type(ratatui::widgets::BorderType::Rounded)
                    .padding(Padding::new(1, 1, 1, 0));
                if preview_rect.is_some() {
                    block = block.title(pane_title(Pane::List, panes.focus, Vec::new()));
                }
                // On a parent, the bottom border counts its subtasks.
                let on_row = state
                    .selected()
                    .and_then(|s| visible.get(s.min(visible.len().saturating_sub(1))))
                    .copied();
                if let Some(progress) = on_row.and_then(|idx| subtask_title(&items, idx)) {
                    block = block.title_bottom(progress);
                }

                // Inner area: [filter strip, divider, list].
                let inner = block.inner(list_rect);
                let inner_chunks = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(1),
                        Constraint::Length(1),
                        Constraint::Min(1),
                    ])
                    .split(inner);
                filter_strip_area = inner_chunks[0];
                let divider_rect = inner_chunks[1];
                list_area = inner_chunks[2];

                frame.render_widget(block, list_rect);
                frame.render_widget(
                    Paragraph::new(Line::from(filter_spans)),
                    filter_strip_area,
                );
                let divider_line = Line::from(Span::styled(
                    "─".repeat(divider_rect.width as usize),
                    Style::default().fg(Color::Rgb(50, 50, 65)),
                ));
                frame.render_widget(Paragraph::new(divider_line), divider_rect);

                if let Some(text) = no_matches {
                    frame.render_widget(
                        Paragraph::new(Line::from(Span::styled(
                            format!("  {text}"),
                            Style::default().fg(theme::OVERLAY),
                        ))),
                        list_area,
                    );
                } else {
                    frame.render_stateful_widget(List::new(list_items), list_area, &mut state);
                    if let Some(sweep) = yank_flash.sweep(drawn_at) {
                        if let Some(rect) = cursor_row_rect(list_area, &state, &row_counts_for_mouse) {
                            paint_sweep_over(frame.buffer_mut(), rect, sweep);
                        }
                    }
                }
                sync_wave.paint(frame.buffer_mut(), list_area, drawn_at);

                // A folded preview is neither read nor drawn.
                if let Some(preview_rect) = preview_rect {
                    let selected = state
                        .selected()
                        .and_then(|s| visible.get(s.min(visible.len().saturating_sub(1))))
                        .copied();
                    let shown = selected.and_then(|idx| items.get(idx));
                    let title = shown
                        .map(|t| vec![Span::styled(format!(" {} ", tilde::contract(&t.source)), Style::default().fg(theme::OVERLAY))])
                        .unwrap_or_default();
                    let mut preview_block = Block::default()
                        .title(pane_title(Pane::Preview, panes.focus, title))
                        .borders(Borders::ALL)
                        .border_style(pane_border(Pane::Preview, panes.focus, mode))
                        .border_type(ratatui::widgets::BorderType::Rounded)
                        .padding(Padding::new(1, 1, 0, 0));
                    let today = chrono::Local::now().date_naive();
                    if let Some(due) = shown.and_then(|t| due_title(t.due, today)) {
                        preview_block = preview_block.title_bottom(due);
                    }
                    let inner = preview_block.inner(preview_rect);
                    let key = selected
                        .and_then(|idx| {
                            let scope = scope_of(&items[idx].source, &config.notez_root_path());
                            preview_key(&items, idx, inner.width, preview_generation, scope)
                        });
                    let shown_source = preview.key.as_ref().map(|k| k.source.clone());
                    let new_source = key.as_ref().map(|k| k.source.clone());
                    let (view, fresh) = preview.view(key, &items);
                    // A card pins its header rows (chip, bar, legend and
                    // meter) to the top; only the rows under them scroll.
                    let pinned = if view.progress.is_some() {
                        todo_card::HEADER_ROWS.min(view.lines.len())
                    } else {
                        0
                    };
                    let pinned_rows = u16::try_from(pinned).unwrap_or(0).min(inner.height);
                    preview_height = inner.height - pinned_rows;
                    let body = &view.lines[pinned..];
                    let total = u16::try_from(body.len()).unwrap_or(u16::MAX);
                    preview_max = total.saturating_sub(preview_height);
                    // The todo's rows counted from the first scrolling row.
                    let rows_in_body = |rows: &std::ops::Range<usize>| {
                        rows.start.saturating_sub(pinned)..rows.end.saturating_sub(pinned)
                    };
                    if fresh {
                        let rows = view.scroll_rows.as_ref().map(rows_in_body);
                        preview_scroll = scroll_to_task(rows.as_ref(), preview_height);
                    }
                    preview_scroll = scrolled(preview_scroll, 0, preview_max);
                    // Another file, or a preview that was folded, resolves;
                    // another todo in the same file glides to.
                    let target = view.task_rows.as_ref().map(|rows| Band::of(&rows_in_body(rows)));
                    if !preview_was_drawn || (fresh && shown_source != new_source) {
                        preview_motion.reveal(inner.height, drawn_at);
                    } else if fresh && target != preview_motion.shown_band() {
                        preview_motion.glide(drawn_at);
                    }
                    preview_was_drawn = true;
                    let shown = preview_motion.frame(target, preview_scroll, preview_max, drawn_at);
                    // Only the visible lines are handed over: the pinned
                    // rows, then a pane's worth from the scroll. Nothing
                    // wraps here, the renderer wrapped them to the width.
                    // While the band glides, the todo's rows are drawn
                    // unlit under it.
                    let first = pinned + usize::from(shown.scroll).min(body.len());
                    let last = (first + usize::from(preview_height)).min(view.lines.len());
                    let lit = view.task_rows.clone().filter(|_| shown.gliding).unwrap_or_default();
                    // A card's bar and task meter are drawn again each
                    // frame at the shares their tweens have reached.
                    let bars = view.progress.as_ref().map(|CardBars { progress, accent, meter }| {
                        let width = usize::from(inner.width);
                        let shares = preview_motion.bar(progress.shares(), drawn_at);
                        let meter = meter.as_ref().map(|m| todo_card::Meter {
                            shares: preview_motion.meter(m.shares, drawn_at),
                            ..m.clone()
                        });
                        (
                            todo_card::bar_line(width, shares, *progress, *accent),
                            todo_card::legend_line(*progress, meter.as_ref(), width),
                        )
                    });
                    let lines: Vec<Line<'static>> = (0..usize::from(pinned_rows))
                        .chain(first..last)
                        .enumerate()
                        .map(|(row, at)| {
                            let line = match &bars {
                                Some((bar, _)) if at == todo_card::BAR_ROW => bar.clone(),
                                Some((_, legend)) if at == todo_card::LEGEND_ROW => legend.clone(),
                                _ if lit.contains(&at) => view.unlit[at - lit.start].clone(),
                                _ => view.lines[at].clone(),
                            };
                            match shown.reveal {
                                Some((elapsed, step)) => {
                                    let row = u32::try_from(row).unwrap_or(u32::MAX);
                                    let fraction = preview_motion::reveal_fraction(elapsed, step, row);
                                    preview_motion::fade_line(line, fraction)
                                }
                                None => line,
                            }
                        })
                        .collect();
                    frame.render_widget(Paragraph::new(lines).block(preview_block), preview_rect);
                    if let Some(band) = shown.band.filter(|_| shown.gliding) {
                        let scrolling = Rect { y: inner.y + pinned_rows, height: preview_height, ..inner };
                        preview_motion::paint_band(frame.buffer_mut(), scrolling, band, shown.scroll, shown.landed);
                    }
                } else {
                    preview_height = 0;
                    preview_max = 0;
                    preview_was_drawn = false;
                    preview_motion.clear();
                }

                // The grip on the border strip, from the same layout the
                // drag hit test uses; lit while it is being dragged.
                if let Some(grip) = panes.grip(chunks[0]) {
                    for y in grip.y..grip.y + grip.height {
                        if let Some(cell) = frame.buffer_mut().cell_mut((grip.x, y)) {
                            cell.set_symbol(panes::GRIP);
                            cell.set_style(theme::grip(panes.dragging));
                        }
                    }
                }

                // Status bar.
                let width = chunks[1].width as usize;
                let toggles = footer_toggles(
                    focus_active,
                    search_mode || !search_buffer.is_empty(),
                    flag_mode,
                    view_all_lit(&items),
                    help.open,
                );
                let keys = todo_keys(preview_rect.is_some(), panes.focus);
                let hint_line = |lead: Vec<Span<'static>>| {
                    footer::status_line(&keys, lead, true, mode, &toggles, Vec::new(), width)
                };
                let status = if confirm_delete || quit_dialog.is_open() {
                    hint_line(Vec::new())
                } else if flag_mode {
                    let vis = compute_visible(&items, &search_buffer);
                    let vs = state.selected().unwrap_or(0);
                    let ri = vis.get(vs).copied().unwrap_or(0);
                    let cur_flags = if ri < items.len() { items[ri].flags } else { 0 };
                    let mut spans = vec![Span::styled(
                        " tags: ",
                        Style::default().fg(Color::Rgb(205, 152, 115)),
                    )];
                    for (idx, def) in FLAG_DEFS.iter().enumerate() {
                        let active = cur_flags & def.bit != 0;
                        let color = theme::FLAG_COLORS[idx];
                        spans.push(Span::styled(
                            format!("{}", idx + 1),
                            Style::default().fg(color),
                        ));
                        spans.push(Span::styled(":", Style::default().fg(theme::OVERLAY)));
                        spans.push(Span::styled(
                            format!("{} ", def.label),
                            Style::default().fg(if active { color } else { theme::OVERLAY }),
                        ));
                        spans.push(Span::styled(" ", Style::default()));
                    }
                    hint_line(spans)
                } else if let Some(roots) = &parent_pick {
                    hint_line(vec![Span::styled(
                        format!(" parent for {} ", todos_label(roots.len())),
                        theme::header(),
                    )])
                } else if input_mode || subtask_mode || edit_mode || due_mode || category_mode {
                    hint_line(Vec::new())
                } else if vim.active {
                    hint_line(vec![Span::styled(
                        vim.buffer.clone(),
                        Style::default().fg(theme::MAUVE),
                    )])
                } else {
                    let list_height = chunks[0].height.saturating_sub(4) as usize;
                    let scroll_info = if visible.len() > list_height {
                        format!(" {}/{} ", state.selected().unwrap_or(0) + 1, visible.len())
                    } else {
                        String::new()
                    };
                    // A dirty file with non-todo text loses that text on
                    // save; keep the warning up so the loss is never silent.
                    let prose_warn =
                        prose_warning_sections(&items, &dirty, &prose_sources);
                    let warning = footer_warning(ctx.warning.as_deref(), &prose_warn);
                    let right = if scroll_info.is_empty() {
                        Vec::new()
                    } else {
                        vec![Span::styled(scroll_info, Style::default().fg(theme::OVERLAY))]
                    };
                    match warning {
                        _ if status_message.is_some() => Line::from(Span::styled(
                            format!(" {}", status_message.as_deref().unwrap_or_default()),
                            Style::default().fg(theme::PEACH),
                        )),
                        Some(text) => {
                            let right = warning_right(&text, right, width);
                            let lead = warning_lead(&text, span_cols(&right), width);
                            footer::status_line(&keys, lead, false, mode, &toggles, right, width)
                        }
                        None => {
                            let lead = if marks.is_empty() { Vec::new() } else { marked_lead(marks.len()) };
                            footer::status_line(&keys, lead, true, mode, &toggles, right, width)
                        }
                    }
                };
                frame.render_widget(Paragraph::new(status), chunks[1]);

                // Over the board pane, never the preview.
                let open = OpenPrompt {
                    due: due_mode,
                    edit: edit_mode,
                    subtask: subtask_mode,
                    category: category_mode,
                    new_item: input_mode,
                };
                let prompt_state = PromptState {
                    buffer: &input_buffer,
                    cursor: cursor_pos,
                    due_error: due_error.as_deref(),
                    category_error: category_error.as_deref(),
                    today: chrono::Local::now().date_naive(),
                };
                if let Some(popup) = open_popup(open, &prompt_state) {
                    popup.render(frame, list_rect);
                }
                if confirm_delete {
                    let selected = visible.get(state.selected().unwrap_or(0)).copied();
                    if let Some((ri, task)) = selected.and_then(|ri| items.get(ri).map(|t| (ri, t))) {
                        let hint = delete_hint(subtask_count(&items, ri));
                        delete_popup(task, &hint).render(frame, list_rect);
                    }
                }
                quit_dialog.render(frame, list_rect, sync_running);
                if help.open {
                    help::render(frame, full, TODO_KEYS, &mut help);
                }
            })
            .context("failed to draw")?;

        // Wait for input. Each `PROBE_INTERVAL` without any, probe the disk
        // unless a prompt, mode, the help overlay or a drag is open; only a
        // change ends the wait without an event, to reload and redraw.
        let flags = InputFlags {
            confirm_quit: quit_dialog.is_open(),
            confirm_delete,
            flag_mode,
            search_mode,
            edit_mode: edit_mode || due_mode,
            subtask_mode,
            picking_parent: parent_pick.is_some(),
            category_mode,
            input_mode,
            vim_active: vim.active,
            focus_active,
        };
        let can_probe = probe_allowed(&flags, help.open, drag_candidate.is_some() || panes.dragging);
        enum Wake {
            Input(Event),
            Reload,
            Redraw,
        }
        // A running sync shortens the wait so its result shows promptly and
        // holds the probe off; once it ends the probe runs at once, so files
        // the pull changed reload (or hold) as any outside change does. A
        // success message on the footer shortens the wait too, to clear on
        // time, and so does the copy flash on the cursor row.
        let wake = loop {
            let now = Instant::now();
            let wait = status_message.wait(vault_sync.poll_interval(PROBE_INTERVAL), now);
            let wait = yank_flash.wait(wait, now);
            let wait = sync_wave.wait(wait, now);
            let wait = preview_motion.wait(wait, now);
            if event::poll(wait).context("failed to poll for events")? {
                break Wake::Input(event::read().context("failed to read event")?);
            }
            let finished = vault_sync.take_finished();
            if let Some(done) = &finished {
                status_message.finished(done, Instant::now());
                sync_wave.start(done, Instant::now());
                vault_dirty.mark_stale();
                sync_pulled |= done.moved;
            }
            let now = Instant::now();
            // Both, not `||`: a message ending during the flash still goes.
            let flash_frame =
                yank_flash.tick(now) | sync_wave.tick(now) | preview_motion.tick(now);
            // The pass that takes a finished sync probes first, so a pull's
            // reload or held message is not put off by the wave; every way
            // out of that pass redraws.
            if (status_message.expire(now) | flash_frame) && finished.is_none() {
                break Wake::Redraw;
            }
            if vault_sync.running() || !can_probe {
                if finished.is_some() {
                    break Wake::Redraw;
                }
                continue;
            }
            sync_pulled = false;
            let reading = probe_snapshot(&probe_paths(&items, todos_dir.as_deref()));
            match probe_step(&mut probe, reading, &dirty, &mut held) {
                ProbeStep::Reload => break Wake::Reload,
                // The board stays as it is; only the footer message changes.
                ProbeStep::Hold(newly) if !newly.is_empty() => {
                    let hold = held_message(&newly);
                    status_message.set(Some(match finished {
                        Some(done) => format!("{}; {hold}", done.message()),
                        None => hold,
                    }));
                    break Wake::Redraw;
                }
                ProbeStep::Hold(_) | ProbeStep::Unchanged => {}
            }
            if finished.is_some() {
                break Wake::Redraw;
            }
        };
        let ev = match wake {
            Wake::Input(ev) => ev,
            Wake::Redraw => continue,
            Wake::Reload => {
                match reload_board(
                    &mut items,
                    &mut dirty,
                    &mut state,
                    &mut pre_focus_collapsed,
                    &search_buffer,
                    todo::save_todos_for,
                    |old| board_from_disk(old, ctx.global, config),
                ) {
                    Ok(()) => {
                        vault_dirty.mark_stale();
                        prose_sources = detect_prose_sources(&items);
                        probe = probe_snapshot(&probe_paths(&items, todos_dir.as_deref()));
                        held.clear();
                        marks.clear();
                        hover_flag = None;
                        preview_generation += 1;
                        if status_message.is_none() {
                            status_message.flash("reloaded (files changed)".to_string(), Instant::now());
                        }
                    }
                    // The change stays pending in `probe`; the next probe retries.
                    Err(message) => status_message.set(Some(message)),
                }
                continue;
            }
        };

        // A key, click or scroll ends the flash, so it never lands on a row
        // the cursor moved to; pointer motion, resize and focus do not.
        if ends_yank_flash(&ev) {
            yank_flash.clear();
        }

        if (quit_dialog.is_open() || parent_pick.is_some()) && matches!(ev, Event::Mouse(_)) {
            continue;
        }

        // Mouse: scroll, dot clicks, click-to-collapse, drag-to-reorder.
        if let Event::Mouse(mouse) = ev {
            // The panes first, as in the tree: a border drag owns every
            // mouse event until the button comes up; the wheel over the
            // preview scrolls it; a press grabs the border or focuses the
            // pane under it, and only a list press goes on below.
            if panes.dragging {
                match mouse.kind {
                    MouseEventKind::Drag(MouseButton::Left) => panes.drag_to(body_area, mouse.column),
                    _ => panes.dragging = false,
                }
                continue;
            }
            match mouse.kind {
                MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
                    if panes.pane_at(body_area, mouse.column, mouse.row) == Some(Pane::Preview) =>
                {
                    let delta = if mouse.kind == MouseEventKind::ScrollDown {
                        PREVIEW_WHEEL_STEP
                    } else {
                        -PREVIEW_WHEEL_STEP
                    };
                    preview_motion.clear();
                    preview_scroll = scrolled(preview_scroll, delta, preview_max);
                    continue;
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    match panes.press(body_area, mouse.column, mouse.row) {
                        Press::Grab | Press::Pane(Pane::Preview) => continue,
                        Press::Pane(Pane::List) | Press::Outside => {}
                    }
                }
                _ => {}
            }
            let vis_sel = state.selected().unwrap_or(0);
            match mouse.kind {
                MouseEventKind::ScrollDown => {
                    if vis_sel + 1 < visible_for_mouse.len() {
                        state.select(Some(vis_sel + 1));
                    }
                }
                MouseEventKind::ScrollUp => {
                    if vis_sel > 0 {
                        state.select(Some(vis_sel - 1));
                    }
                }
                MouseEventKind::Down(MouseButton::Left) => {
                    if mouse.row == filter_strip_area.y {
                        if let Some(d) = mouse_x_to_dot(mouse.column, filter_strip_area.x) {
                            search_buffer =
                                filter::toggle_tag_in_buffer(&search_buffer, d as usize);
                            cursor_pos = search_buffer.len();
                            continue;
                        }
                        search_mode = true;
                        cursor_pos = search_buffer.len();
                        continue;
                    }
                    if let Some(real_idx) = mouse_y_to_real_idx(
                        mouse.row,
                        list_area,
                        state.offset(),
                        &visible_for_mouse,
                        &row_counts_for_mouse,
                    ) {
                        if let Some(pos) =
                            visible_for_mouse.iter().position(|&i| i == real_idx)
                        {
                            state.select(Some(pos));
                        }
                        let it = &items[real_idx];
                        if let Some(d) = mouse_x_to_dot(mouse.column, list_area.x) {
                            if !it.is_header && !it.is_code_todo {
                                let flags = items[real_idx].flags ^ FLAG_DEFS[d as usize].bit;
                                dirty.insert(items[real_idx].source.clone());
                                todo::set_flags(&mut items, real_idx, flags);
                                continue;
                            }
                        }
                        drag_candidate = Some(real_idx);
                        drag_active = false;
                        drag_start = None;
                        drag_target = None;
                    }
                }
                MouseEventKind::Moved => {
                    // Hover preview only while not dragging, so the drag
                    // highlight stays clean.
                    if drag_candidate.is_none() {
                        let new_hover = mouse_y_to_real_idx(
                            mouse.row,
                            list_area,
                            state.offset(),
                            &visible_for_mouse,
                            &row_counts_for_mouse,
                        )
                        .and_then(|idx| {
                            let it = &items[idx];
                            if it.is_header || it.is_code_todo {
                                return None;
                            }
                            mouse_x_to_dot(mouse.column, list_area.x).map(|d| (idx, d))
                        });
                        if new_hover != hover_flag {
                            hover_flag = new_hover;
                        }
                    }
                }
                MouseEventKind::Drag(MouseButton::Left) => {
                    if let Some(start) = drag_candidate {
                        if !items[start].is_header && !items[start].is_code_todo {
                            drag_active = true;
                            drag_start = Some(start);
                            if let Some(real_idx) = mouse_y_to_real_idx(
                                mouse.row,
                                list_area,
                                state.offset(),
                                &visible_for_mouse,
                                &row_counts_for_mouse,
                            ) {
                                drag_target = Some(real_idx);
                            }
                        }
                    }
                }
                MouseEventKind::Up(MouseButton::Left) => {
                    if drag_active {
                        if let (Some(start), Some(target)) = (drag_start, drag_target) {
                            if start != target && todo::can_drag(&items, start, target) {
                                dirty.insert(items[start].source.clone());
                                marks.clear();
                                let new_start =
                                    todo::perform_drag_move(&mut items, start, target);
                                let new_vis = compute_visible(&items, &search_buffer);
                                if let Some(pos) =
                                    new_vis.iter().position(|&i| i == new_start)
                                {
                                    state.select(Some(pos));
                                }
                            }
                        }
                    } else if let Some(real_idx) = drag_candidate {
                        // Plain click: toggle collapse on headers and parents.
                        if items[real_idx].is_header || items[real_idx].has_subtasks {
                            items[real_idx].collapsed = !items[real_idx].collapsed;
                        }
                    }
                    drag_candidate = None;
                    drag_active = false;
                    drag_start = None;
                    drag_target = None;
                }
                _ => {}
            }
            continue;
        }

        let Event::Key(key) = ev else { continue };
        if key.kind != KeyEventKind::Press {
            continue;
        }

        if quit_dialog.is_open() {
            if quit_dialog.press(key) == QuitKey::Quit {
                if let Some(hold) =
                    quit_after_sync(terminal, vault_sync, &mut sync_pulled, &mut probe, &dirty, &mut held)?
                {
                    status_message.set(Some(hold));
                    continue;
                }
                break;
            }
            continue;
        }

        if key.code == KeyCode::Char('c')
            && key
                .modifiers
                .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            if let Some(hold) =
                quit_after_sync(terminal, vault_sync, &mut sync_pulled, &mut probe, &dirty, &mut held)?
            {
                status_message.set(Some(hold));
                continue;
            }
            break;
        }

        // Before help and the `:` line, so a key after `y` only ends the chord.
        if yank_pending {
            yank_pending = false;
            let visible = compute_visible(&items, &search_buffer);
            let row = state
                .selected()
                .and_then(|sel| visible.get(sel.min(visible.len().saturating_sub(1))))
                .copied();
            finish_yank(
                key.code,
                &items,
                row,
                &dirty,
                (&mut status_message, &mut yank_flash),
                &mut super::clipboard::copy,
                Instant::now(),
            );
            continue;
        }

        // Help overlay: only `?` and Esc close it; it swallows other keys.
        if help.handle_key(key) {
            continue;
        }

        status_message.set(None);

        if confirm_delete {
            if confirms_delete(key.code) {
                let vis = compute_visible(&items, &search_buffer);
                let vs = state.selected().unwrap_or(0);
                let ri = vis.get(vs).copied().unwrap_or(0);
                if ri < items.len() && !items[ri].is_header {
                    dirty.insert(items[ri].source.clone());
                    todo::remove_task(&mut items, ri);
                    marks.clear();
                    let new_vis = compute_visible(&items, &search_buffer);
                    if vs >= new_vis.len() && !new_vis.is_empty() {
                        state.select(Some(new_vis.len() - 1));
                    }
                }
            }
            confirm_delete = false;
            continue;
        }

        // Flag mode stays open until `t` or Esc so several tasks can be
        // tagged in one go (j/k navigation passes through).
        if flag_mode {
            let mut consumed = true;
            match key.code {
                KeyCode::Char(c @ '1'..='5') => {
                    let idx = (c as u8 - b'1') as usize;
                    let vis = compute_visible(&items, &search_buffer);
                    let vs = state.selected().unwrap_or(0);
                    let ri = vis.get(vs).copied().unwrap_or(0);
                    if ri < items.len() && !items[ri].is_header && !items[ri].is_code_todo {
                        let flags = items[ri].flags ^ FLAG_DEFS[idx].bit;
                        dirty.insert(items[ri].source.clone());
                        todo::set_flags(&mut items, ri, flags);
                    }
                }
                KeyCode::Char('t') | KeyCode::Esc => {
                    flag_mode = false;
                }
                KeyCode::Char('/') => {
                    flag_mode = false;
                    consumed = false;
                }
                KeyCode::Char('j')
                | KeyCode::Down
                | KeyCode::Char('k')
                | KeyCode::Up
                | KeyCode::Char('h')
                | KeyCode::Left
                | KeyCode::Char('l')
                | KeyCode::Right => {
                    consumed = false;
                }
                _ => {}
            }
            if consumed {
                continue;
            }
        }

        if search_mode {
            match key.code {
                KeyCode::Enter | KeyCode::Esc => {
                    search_mode = false;
                    cursor_pos = 0;
                    if key.code == KeyCode::Esc {
                        search_buffer.clear();
                    }
                }
                KeyCode::Left => {
                    cursor_pos = prev_char_boundary(&search_buffer, cursor_pos);
                }
                KeyCode::Right => {
                    cursor_pos = next_char_boundary(&search_buffer, cursor_pos);
                }
                KeyCode::Backspace => {
                    if cursor_pos > 0 {
                        let prev = prev_char_boundary(&search_buffer, cursor_pos);
                        search_buffer.remove(prev);
                        cursor_pos = prev;
                    } else {
                        search_buffer.clear();
                        search_mode = false;
                    }
                }
                KeyCode::Char(c) => {
                    search_buffer.insert(cursor_pos, c);
                    cursor_pos += c.len_utf8();
                }
                _ => {}
            }
            state.select(Some(0));
            continue;
        }

        // Line editing in the `N`, `n`, `s` and `e` prompts below.
        let open = OpenPrompt {
            due: due_mode,
            edit: edit_mode,
            subtask: subtask_mode,
            category: category_mode,
            new_item: input_mode,
        };
        if let Some(edit) = prompt_line_edit(open, key, &mut input_buffer, &mut cursor_pos) {
            if category_mode && edit == Edit::Changed {
                category_error = None;
            }
            continue;
        }

        // New top-level category prompt (global board only).
        if category_mode {
            match key.code {
                KeyCode::Enter => {
                    let name = input_buffer.trim().to_string();
                    if name.is_empty() {
                        category_error = Some("name cannot be empty".into());
                    } else if name.contains('/') || name.contains('\\') {
                        category_error = Some("name cannot contain '/' or '\\'".into());
                    } else {
                        let cat_dir = config.notez_root_path().join(resolve::TODOS_DIR).join(&name);
                        if cat_dir.exists() {
                            category_error =
                                Some(format!("category '{}' already exists", name));
                        } else {
                            std::fs::create_dir_all(&cat_dir).ok();
                            std::fs::write(cat_dir.join(resolve::TODO_FILE), "# TODO\n\n").ok();
                            // Persist the dirty in-memory edits, then reload
                            // so the new category appears in its slot. After
                            // the reload memory matches disk again.
                            todo::save_todos_for(&items, &dirty).ok();
                            dirty.clear();
                            vault_dirty.mark_stale();
                            let registry = ProjectRegistry::load().unwrap_or_default();
                            items = todo::load_board(config, &registry);
                            marks.clear();
                            probe = probe_snapshot(&probe_paths(&items, todos_dir.as_deref()));
                            held.clear();
                            preview_generation += 1;
                            input_buffer.clear();
                            cursor_pos = 0;
                            category_mode = false;
                            category_error = None;
                            if let Some(real_idx) = items
                                .iter()
                                .position(|i| i.is_header && i.section == name)
                            {
                                let new_vis = compute_visible(&items, &search_buffer);
                                if let Some(pos) =
                                    new_vis.iter().position(|&i| i == real_idx)
                                {
                                    state.select(Some(pos));
                                }
                            }
                        }
                    }
                }
                KeyCode::Esc => {
                    input_buffer.clear();
                    cursor_pos = 0;
                    category_mode = false;
                    category_error = None;
                }
                _ => {}
            }
            continue;
        }

        // New-todo prompt: on Enter the task lands at the end of the
        // selected item's section.
        if input_mode {
            match key.code {
                KeyCode::Enter => {
                    if !input_buffer.is_empty() {
                        let vis = compute_visible(&items, &search_buffer);
                        let vs = state.selected().unwrap_or(0);
                        let ri = vis.get(vs).copied().unwrap_or(0);
                        let mut insert_at = ri + 1;
                        while insert_at < items.len() && !items[insert_at].is_header {
                            insert_at += 1;
                        }
                        let at = todo::add_task(
                            &mut items,
                            insert_at.saturating_sub(1),
                            0,
                            input_buffer.clone(),
                        );
                        dirty.insert(items[at].source.clone());
                        marks.clear();
                        let new_vis = compute_visible(&items, &search_buffer);
                        if let Some(pos) = new_vis.iter().position(|&i| i == at) {
                            state.select(Some(pos));
                        }
                    }
                    input_buffer.clear();
                    cursor_pos = 0;
                    input_mode = false;
                }
                KeyCode::Esc => {
                    input_buffer.clear();
                    cursor_pos = 0;
                    input_mode = false;
                }
                _ => {}
            }
            continue;
        }

        // Subtask prompt: inserts after the parent's last child.
        if subtask_mode {
            match key.code {
                KeyCode::Enter => {
                    if !input_buffer.is_empty() {
                        let vis = compute_visible(&items, &search_buffer);
                        let vs = state.selected().unwrap_or(0);
                        let ri = vis.get(vs).copied().unwrap_or(0);
                        if items[ri].is_header || items[ri].depth >= 2 {
                            input_buffer.clear();
                            subtask_mode = false;
                            continue;
                        }
                        let child_depth = items[ri].depth + 1;
                        let end = todo::block_end(&items, ri);
                        let at = todo::add_task(
                            &mut items,
                            end - 1,
                            child_depth,
                            input_buffer.clone(),
                        );
                        dirty.insert(items[at].source.clone());
                        marks.clear();
                        items[ri].collapsed = false;
                        let new_vis = compute_visible(&items, &search_buffer);
                        if let Some(pos) = new_vis.iter().position(|&i| i == at) {
                            state.select(Some(pos));
                        }
                    }
                    input_buffer.clear();
                    cursor_pos = 0;
                    subtask_mode = false;
                }
                KeyCode::Esc => {
                    input_buffer.clear();
                    cursor_pos = 0;
                    subtask_mode = false;
                }
                _ => {}
            }
            continue;
        }

        if due_mode {
            let today = chrono::Local::now().date_naive();
            due_error = None;
            match due_prompt_key(key, &mut input_buffer, &mut cursor_pos, &mut items, edit_idx, today) {
                DueKey::Typing => {}
                DueKey::Closed => due_mode = false,
                DueKey::Changed => {
                    dirty.insert(items[edit_idx].source.clone());
                    due_mode = false;
                }
                DueKey::Invalid(message) => due_error = Some(message),
            }
            continue;
        }

        if edit_mode {
            match key.code {
                KeyCode::Enter => {
                    if !input_buffer.is_empty() && edit_idx < items.len() {
                        dirty.insert(items[edit_idx].source.clone());
                        todo::edit_text(&mut items, edit_idx, input_buffer.clone());
                    }
                    input_buffer.clear();
                    cursor_pos = 0;
                    edit_mode = false;
                }
                KeyCode::Esc => {
                    input_buffer.clear();
                    cursor_pos = 0;
                    edit_mode = false;
                }
                _ => {}
            }
            continue;
        }

        if let Some(roots) = &parent_pick {
            let step = parent_pick_key(key.code, &mut items, &mut state, roots, &search_buffer);
            match step {
                ParentPick::Open => {}
                ParentPick::Cancelled => {
                    select_real(&items, &mut state, &search_buffer, roots[0]);
                    parent_pick = None;
                }
                ParentPick::Nested(first) => {
                    dirty.insert(items[first].source.clone());
                    select_real(&items, &mut state, &search_buffer, first);
                    marks.clear();
                    parent_pick = None;
                }
            }
            continue;
        }

        match vim.handle_key(key) {
            VimKey::Command(cmd) if VimCommandMode::is_quit(&cmd) => {
                if let Some(hold) =
                    quit_after_sync(terminal, vault_sync, &mut sync_pulled, &mut probe, &dirty, &mut held)?
                {
                    status_message.set(Some(hold));
                    continue;
                }
                break;
            }
            VimKey::Command(_) | VimKey::Consumed => continue,
            VimKey::NotConsumed => {}
        }

        let visible = compute_visible(&items, &search_buffer);
        let vis_sel = state.selected().unwrap_or(0);
        let real_idx = visible.get(vis_sel).copied().unwrap_or(0);

        if panes.focus == Pane::Preview {
            match preview_focus_key(key.code, preview_page(preview_height)) {
                PreviewFocusKey::Scroll(delta) => {
                    preview_motion.clear();
                    preview_scroll = scrolled(preview_scroll, delta, preview_max);
                    continue;
                }
                PreviewFocusKey::Inert => continue,
                PreviewFocusKey::Pass => {}
            }
        }
        if panes.handle_key(key.code, body_area.width) {
            continue;
        }

        match key.code {
            KeyCode::Char('p') => {
                if let Err(message) = toggle_preview(&mut panes, body_area.width) {
                    status_message.set(Some(message.to_string()));
                }
            }
            KeyCode::Char('q') => {
                quit_dialog.press(key);
            }
            KeyCode::Esc => browse_escape(&mut marks, &mut search_buffer),

            KeyCode::Char('j') | KeyCode::Down => {
                if vis_sel + 1 < visible.len() {
                    let target_real = visible[vis_sel + 1];
                    navigate(
                        &mut items,
                        &mut state,
                        focus_active,
                        real_idx,
                        target_real,
                        vis_sel + 1,
                        &search_buffer,
                    );
                }
            }
            KeyCode::Char('k') | KeyCode::Up => {
                if vis_sel > 0 {
                    let target_real = visible[vis_sel - 1];
                    navigate(
                        &mut items,
                        &mut state,
                        focus_active,
                        real_idx,
                        target_real,
                        vis_sel - 1,
                        &search_buffer,
                    );
                }
            }

            KeyCode::Char('l') | KeyCode::Right => {
                if real_idx < items.len() && items[real_idx].collapsed {
                    items[real_idx].collapsed = false;
                    focus_active = false;
                }
            }
            KeyCode::Char('h') | KeyCode::Left => {
                match h_key(&items, real_idx) {
                    Some(HKey::Fold(idx)) => {
                        items[idx].collapsed = true;
                        focus_active = false;
                    }
                    Some(HKey::GoTo(parent)) => {
                        if let Some(pos) = visible.iter().position(|&i| i == parent) {
                            state.select(Some(pos));
                        }
                    }
                    None => {}
                }
            }

            KeyCode::Char('v') => {
                let current_header = (0..=real_idx.min(items.len().saturating_sub(1)))
                    .rev()
                    .find(|&i| items[i].is_header)
                    .unwrap_or(0);
                let any_collapsed = any_collapsed(&items);
                todo::set_all_collapsed(&mut items, !any_collapsed);
                let new_vis = compute_visible(&items, &search_buffer);
                if let Some(pos) = new_vis.iter().position(|&i| i == current_header) {
                    *state.offset_mut() = 0;
                    state.select(Some(pos));
                }
                focus_active = false;
            }

            KeyCode::Char(' ') | KeyCode::Char('x') | KeyCode::Enter => {
                if real_idx < items.len()
                    && !items[real_idx].is_header
                    && !items[real_idx].is_code_todo
                {
                    dirty.insert(items[real_idx].source.clone());
                    todo::toggle_done(&mut items, real_idx);
                }
            }

            KeyCode::Char('a') => {
                if items.get(real_idx).is_some_and(|t| t.has_subtasks && !t.is_header) {
                    status_message.set(Some(
                        "a parent follows its subtasks: mark a subtask almost".to_string(),
                    ));
                } else if real_idx < items.len()
                    && !items[real_idx].is_header
                    && !items[real_idx].has_subtasks
                    && !items[real_idx].is_code_todo
                {
                    let target = if items[real_idx].state == CheckState::Half {
                        CheckState::Unchecked
                    } else {
                        CheckState::Half
                    };
                    dirty.insert(items[real_idx].source.clone());
                    todo::set_state(&mut items, real_idx, target);
                }
            }

            KeyCode::Char('n') => {
                input_mode = true;
                input_buffer.clear();
                cursor_pos = 0;
            }

            // New category: only meaningful on the global board, where
            // categories live as <notez_root>/_todos/<name>/TODO.md.
            KeyCode::Char('N') => {
                if ctx.global {
                    category_mode = true;
                    input_buffer.clear();
                    cursor_pos = 0;
                    category_error = None;
                }
            }

            KeyCode::Char('s') => {
                if real_idx < items.len()
                    && !items[real_idx].is_header
                    && !items[real_idx].is_code_todo
                    && items[real_idx].depth < 2
                {
                    subtask_mode = true;
                    input_buffer.clear();
                    cursor_pos = 0;
                }
            }

            KeyCode::Char('S') => {
                let roots = todo_arrange::action_roots(&items, &marks, real_idx);
                match open_parent_pick(&items, &visible, &roots, vis_sel) {
                    Ok(Some(pos)) => {
                        state.select(Some(pos));
                        parent_pick = Some(roots);
                    }
                    Ok(None) => {}
                    Err(message) => status_message.set(Some(message.to_string())),
                }
            }

            KeyCode::Char('m') => {
                if items.get(real_idx).is_some_and(todo_arrange::is_todo) {
                    if !marks.remove(&real_idx) {
                        marks.insert(real_idx);
                    }
                    if let Some(&below) = visible.get(vis_sel + 1) {
                        navigate(&mut items, &mut state, focus_active, real_idx, below, vis_sel + 1, &search_buffer);
                    }
                }
            }

            KeyCode::Char('d') => {
                if real_idx < items.len()
                    && !items[real_idx].is_header
                    && !items[real_idx].is_code_todo
                {
                    confirm_delete = true;
                }
            }

            KeyCode::Char('e') => {
                if let Some(text) = edit_prefill(&items, real_idx) {
                    edit_mode = true;
                    edit_idx = real_idx;
                    input_buffer = text;
                    cursor_pos = input_buffer.len();
                }
            }

            KeyCode::Char('D') => {
                if items.get(real_idx).is_some_and(takes_due) {
                    due_mode = true;
                    edit_idx = real_idx;
                    input_buffer = items[real_idx].due.map(|d| d.to_string()).unwrap_or_default();
                    cursor_pos = input_buffer.len();
                }
            }

            KeyCode::Char('t') => {
                flag_mode = true;
            }

            KeyCode::Char('y') => yank_pending = true,

            KeyCode::Char('f') => {
                if real_idx < items.len() {
                    if focus_active {
                        let current_header = (0..=real_idx)
                            .rev()
                            .find(|&i| items[i].is_header)
                            .unwrap_or(real_idx);
                        for &(idx, was_collapsed) in &pre_focus_collapsed {
                            if idx < items.len() {
                                items[idx].collapsed = was_collapsed;
                            }
                        }
                        let new_vis = compute_visible(&items, &search_buffer);
                        if let Some(pos) = new_vis.iter().position(|&i| i == current_header)
                        {
                            state.select(Some(pos));
                        }
                        focus_active = false;
                    } else {
                        pre_focus_collapsed = items
                            .iter()
                            .enumerate()
                            .filter(|(_, item)| item.is_header)
                            .map(|(i, item)| (i, item.collapsed))
                            .collect();
                        let focused_header =
                            (0..=real_idx).rev().find(|&i| items[i].is_header);
                        for i in 0..items.len() {
                            if items[i].is_header {
                                items[i].collapsed = Some(i) != focused_header;
                            }
                        }
                        focus_active = true;
                    }
                }
            }

            KeyCode::Char('/') => {
                // Reopen the current filter to extend it; Esc clears it.
                search_mode = true;
                cursor_pos = search_buffer.len();
            }

            KeyCode::Char(SYNC_KEY) => {
                let started = match vault_sync.refusal() {
                    Some(why) => Err(why.message().to_string()),
                    None => save_before_sync(&items, &mut dirty, &mut held, &mut probe, todo::save_todos_for)
                        .and_then(|()| vault_sync.start().map_err(|why| why.message().to_string())),
                };
                // The save may have rewritten the shown file.
                preview_generation += 1;
                status_message.set(Some(match started {
                    Ok(()) => "syncing the vault".to_string(),
                    Err(message) => message,
                }));
            }

            KeyCode::Char('R') => match reload_board(
                &mut items,
                &mut dirty,
                &mut state,
                &mut pre_focus_collapsed,
                &search_buffer,
                todo::save_todos_for,
                |old| board_from_disk(old, ctx.global, config),
            ) {
                Ok(()) => {
                    vault_dirty.mark_stale();
                    prose_sources = detect_prose_sources(&items);
                    probe = probe_snapshot(&probe_paths(&items, todos_dir.as_deref()));
                    held.clear();
                    marks.clear();
                    hover_flag = None;
                    preview_generation += 1;
                    status_message.flash("reloaded".to_string(), Instant::now());
                }
                Err(message) => status_message.set(Some(message)),
            },

            KeyCode::Char(c @ ('J' | 'K')) => {
                let up = c == 'K';
                let roots = todo_arrange::action_roots(&items, &marks, real_idx);
                match todo_arrange::move_together(&mut items, &roots, up) {
                    Ok(moved) => {
                        if moved != roots {
                            dirty.insert(items[moved[0]].source.clone());
                        }
                        if !marks.is_empty() {
                            marks = moved.iter().copied().collect();
                        }
                        let leading = if up { moved.first() } else { moved.last() };
                        if let Some(&idx) = leading {
                            select_real(&items, &mut state, &search_buffer, idx);
                        }
                    }
                    Err(message) => status_message.set(Some(message.to_string())),
                }
            }

            KeyCode::Char('?') => {
                help.open();
            }

            _ => {}
        }
    }

    Ok(BoardOutcome { items, dirty })
}

/// Draw the todos for which `is_marked` holds as the tree browser draws its
/// marked rows.
fn draw_marks(rows: &mut [Text<'static>], visible: &[usize], is_marked: impl Fn(usize) -> bool) {
    for (row, &idx) in rows.iter_mut().zip(visible) {
        if is_marked(idx) {
            if let Some(line) = row.lines.first_mut() {
                *line = mark_row(std::mem::take(line));
            }
        }
    }
}

fn todos_label(count: usize) -> String {
    if count == 1 { "1 todo".to_string() } else { format!("{count} todos") }
}

/// Put the cursor on row `real_idx` of `items`, if it is shown.
fn select_real(items: &[Task], state: &mut ListState, search_buffer: &str, real_idx: usize) {
    if let Some(pos) = compute_visible(items, search_buffer).iter().position(|&i| i == real_idx) {
        state.select(Some(pos));
    }
}

/// `S`: where the cursor starts when choosing a parent for `roots`, the
/// nearest fitting row above, else below. `None` with nothing to move.
fn open_parent_pick(
    items: &[Task],
    visible: &[usize],
    roots: &[usize],
    from: usize,
) -> std::result::Result<Option<usize>, &'static str> {
    if roots.is_empty() {
        return Ok(None);
    }
    if !todo_arrange::same_file(items, roots) {
        return Err(todo_arrange::DIFFERENT_FILES);
    }
    [true, false]
        .into_iter()
        .find_map(|up| todo_arrange::next_parent(items, visible, roots, from, up))
        .or_else(|| visible.get(from).filter(|&&i| todo_arrange::can_nest(items, roots, i)).map(|_| from))
        .map(Some)
        .ok_or(todo_arrange::NO_PARENT)
}

#[derive(Debug, PartialEq, Eq)]
enum ParentPick {
    Open,
    Cancelled,
    /// The first moved todo's new index.
    Nested(usize),
}

/// A key while `S` chooses the parent of `roots`.
fn parent_pick_key(
    code: KeyCode,
    items: &mut Vec<Task>,
    state: &mut ListState,
    roots: &[usize],
    search_buffer: &str,
) -> ParentPick {
    let visible = compute_visible(items, search_buffer);
    let pos = state.selected().unwrap_or(0);
    let Some(&cursor) = visible.get(pos) else { return ParentPick::Cancelled };
    match code {
        KeyCode::Esc => return ParentPick::Cancelled,
        KeyCode::Enter if todo_arrange::can_nest(items, roots, cursor) => {
            return ParentPick::Nested(todo_arrange::nest(items, roots, cursor));
        }
        KeyCode::Char('j' | 'k') | KeyCode::Down | KeyCode::Up => {
            let up = matches!(code, KeyCode::Char('k') | KeyCode::Up);
            if let Some(next) = todo_arrange::next_parent(items, &visible, roots, pos, up) {
                state.select(Some(next));
            }
        }
        KeyCode::Char('l') | KeyCode::Right => items[cursor].collapsed = false,
        KeyCode::Char('h') | KeyCode::Left if items[cursor].has_subtasks => {
            items[cursor].collapsed = true;
        }
        _ => {}
    }
    ParentPick::Open
}

/// Before `r`'s sync: write the dirty files through `save`, as quit would,
/// so the sync commits them. Then `dirty` and `held` clear and the saved
/// files' new times go into the probe's reading `probe`, so the save does
/// not read as an outside change. A failed save changes nothing and
/// returns the footer message.
fn save_before_sync(
    items: &[Task],
    dirty: &mut HashSet<PathBuf>,
    held: &mut HashSet<PathBuf>,
    probe: &mut ProbeSnapshot,
    save: impl FnOnce(&[Task], &HashSet<PathBuf>) -> std::io::Result<()>,
) -> std::result::Result<(), String> {
    if dirty.is_empty() {
        return Ok(());
    }
    save(items, dirty).map_err(|e| format!("save failed, not synced: {e}"))?;
    let saved: Vec<PathBuf> = dirty.drain().collect();
    probe.extend(probe_snapshot(&saved));
    held.clear();
    Ok(())
}

/// j/k step that, in focus mode, closes the section being left and opens
/// the one being entered.
fn navigate(
    items: &mut [Task],
    state: &mut ListState,
    focus_active: bool,
    from_real: usize,
    target_real: usize,
    fallback_vis: usize,
    search_buffer: &str,
) {
    if focus_active {
        let new_header = (0..=target_real).rev().find(|&i| items[i].is_header);
        let old_header = (0..=from_real).rev().find(|&i| items[i].is_header);
        if new_header != old_header {
            if let Some(oh) = old_header {
                items[oh].collapsed = true;
            }
            if let Some(nh) = new_header {
                items[nh].collapsed = false;
            }
            let new_vis = compute_visible(items, search_buffer);
            if let Some(pos) = new_vis.iter().position(|&i| i == target_real) {
                state.select(Some(pos));
            }
            return;
        }
    }
    state.select(Some(fallback_vis));
}

#[cfg(test)]
mod tests {
    use super::*;
    use notez_core::tags::{FLAG_BLOCKED, FLAG_IMPORTANT, FLAG_PRIO};
    use ratatui::widgets::StatefulWidget;
    use std::path::{Path, PathBuf};

    fn sync_done(result: notez_core::sync::AutoSync, state: SyncState) -> super::super::sync::Finished {
        super::super::sync::Finished {
            result,
            state,
            moved: false,
        }
    }

    #[test]
    fn a_sync_success_clears_after_the_expiry_and_a_failure_stays() {
        use super::super::notice::EXPIRY;
        use notez_core::sync::AutoSync;
        let t0 = Instant::now();
        for done in [
            sync_done(AutoSync::Done, SyncState::Synced),
            sync_done(AutoSync::Idle, SyncState::Synced),
        ] {
            let mut status = Notice::default();
            status.finished(&done, t0);
            assert!(!status.expire(t0 + EXPIRY - Duration::from_millis(1)), "{done:?}");
            assert!(status.expire(t0 + EXPIRY), "{done:?}");
            assert!(status.is_none());
        }
        for done in [
            sync_done(AutoSync::Idle, SyncState::Offline),
            sync_done(AutoSync::Idle, SyncState::NoUpstream),
            sync_done(AutoSync::Stopped("CONFLICT".into()), SyncState::Stopped),
        ] {
            let mut status = Notice::default();
            status.finished(&done, t0);
            assert!(!status.expire(t0 + EXPIRY * 10), "{done:?}");
            assert_eq!(status.as_deref(), Some(done.message().as_str()));
        }
    }

    #[test]
    fn a_new_board_message_resets_the_timer() {
        use super::super::notice::EXPIRY;
        let t0 = Instant::now();
        let mut status = Notice::default();
        status.finished(&sync_done(notez_core::sync::AutoSync::Done, SyncState::Synced), t0);
        let later = t0 + EXPIRY / 2;
        status.flash("reloaded (files changed)".to_string(), later);
        assert!(!status.expire(t0 + EXPIRY));
        assert!(status.wait(PROBE_INTERVAL, t0 + EXPIRY) > Duration::ZERO);
        assert!(status.expire(later + EXPIRY));
    }

    #[test]
    fn esc_clears_the_filter_and_otherwise_does_nothing() {
        let mut search = "abc".to_string();
        let mut marks = BTreeSet::from([1]);
        browse_escape(&mut marks, &mut search);
        assert!(marks.is_empty());
        assert_eq!(search, "abc", "marks go first, the filter stays");
        browse_escape(&mut marks, &mut search);
        assert!(search.is_empty());
        browse_escape(&mut marks, &mut search);
        assert!(search.is_empty(), "with no filter Esc changes nothing and never quits");
    }

    fn task(text: &str, depth: u8, flags: u8) -> Task {
        Task {
            text: text.to_string(),
            state: CheckState::Unchecked,
            source: PathBuf::from("/tmp/TODO.md"),
            section: "s".to_string(),
            is_header: false,
            depth,
            has_subtasks: false,
            collapsed: false,
            is_code_todo: false,
            flags,
            due: None,
        }
    }

    fn header(label: &str) -> Task {
        Task {
            is_header: true,
            collapsed: false,
            ..task(label, 0, 0)
        }
    }

    #[test]
    fn filter_keeps_matches_and_their_ancestors() {
        let mut items = vec![
            header("SECTION"),
            task("parent", 0, 0),
            task("child match", 1, 0),
            task("other", 0, 0),
        ];
        items[1].has_subtasks = true;
        let f = filter::parse("match");
        let keep = compute_filter_keep(&items, &f);
        assert_eq!(keep, vec![true, true, true, false]);
    }

    #[test]
    fn filter_by_tag_uses_flag_bits() {
        let items = vec![
            header("SECTION"),
            task("tagged", 0, FLAG_PRIO),
            task("untagged", 0, 0),
        ];
        let f = filter::parse("#prio");
        let keep = compute_filter_keep(&items, &f);
        assert_eq!(keep, vec![true, true, false]);
    }

    #[test]
    fn filter_and_across_tokens() {
        let items = vec![
            header("SECTION"),
            task("both", 0, FLAG_PRIO | FLAG_BLOCKED),
            task("only prio", 0, FLAG_PRIO),
        ];
        let f = filter::parse("#prio #blocked");
        let keep = compute_filter_keep(&items, &f);
        assert_eq!(keep, vec![true, true, false]);
    }

    #[test]
    fn compute_visible_with_empty_filter_matches_core() {
        let items = vec![header("A"), task("t1", 0, 0), task("t2", 0, 0)];
        assert_eq!(
            compute_visible(&items, ""),
            todo::get_visible_indices(&items)
        );
    }

    #[test]
    fn compute_visible_applies_filter() {
        let items = vec![
            header("A"),
            task("apple", 0, 0),
            task("banana", 0, 0),
        ];
        let v = compute_visible(&items, "apple");
        assert_eq!(v, vec![0, 1]);
    }

    #[test]
    fn headers_do_not_match_text_directly() {
        // A header matching the query must not pull in its whole section.
        let items = vec![header("apple SECTION"), task("banana", 0, 0)];
        let v = compute_visible(&items, "apple");
        assert!(v.is_empty());
    }

    #[test]
    fn the_filter_finds_todos_by_subsequence() {
        let items = vec![
            header("A"),
            task("try fleetz", 0, 0),
            task("banana", 0, FLAG_PRIO),
        ];
        assert_eq!(compute_visible(&items, "flz"), vec![0, 1]);
        assert_eq!(compute_visible(&items, "bnn #prio"), vec![0, 2]);
        assert!(compute_visible(&items, "flz #prio").is_empty());
    }

    #[test]
    fn a_filter_that_hides_every_todo_shows_one_no_matches_row() {
        let items = vec![header("A"), task("apple", 0, 0)];
        let hidden = compute_visible(&items, "zzz");
        assert_eq!(no_matches_row(&items, &hidden, "zzz"), Some("no matches"));
        let shown = compute_visible(&items, "apl");
        assert_eq!(no_matches_row(&items, &shown, "apl"), None);
        assert_eq!(no_matches_row(&[], &[], "zzz"), None, "an empty board");
        assert_eq!(no_matches_row(&items, &[], ""), None, "no filter");
    }

    #[test]
    fn matched_characters_are_lit_on_every_line_of_a_todo() {
        let items = vec![
            header("A"),
            task("fleetz", 0, 0),
            task("a fleet of z", 0, 0),
        ];
        let lit = theme::filter_match();
        let lit_text = |rows: &[Text<'static>], row: usize| -> String {
            rows[row]
                .lines
                .iter()
                .flat_map(|l| l.spans.iter())
                .filter(|s| s.style.fg == lit.fg && s.style.add_modifier.contains(Modifier::BOLD))
                .map(|s| s.content.to_string())
                .collect()
        };
        let visible = compute_visible(&items, "flz");
        assert_eq!(visible, vec![0, 1, 2]);
        let rows = board_rows_matching(&items, &visible, None, 80, "flz");
        assert_eq!(lit_text(&rows, 0), "", "headers are never lit");
        assert_eq!(lit_text(&rows, 1), "flz");
        assert_eq!(lit_text(&rows, 2), "flz");
        // Wrapped onto several lines, each line lights its own matches.
        let narrow = board_rows_matching(&items, &visible, None, 20, "flz");
        assert!(narrow[2].lines.len() > 1, "{:?}", narrow[2]);
        assert_eq!(lit_text(&narrow, 2), "flz");
        let last = narrow[2].lines.last().unwrap();
        assert!(last
            .spans
            .iter()
            .any(|s| s.content == "z" && s.style.fg == lit.fg));
        // No filter: the rows as before, nothing lit.
        let plain = board_rows(&items, &visible, None, 80);
        assert_eq!(lit_text(&plain, 1), "");
    }

    #[test]
    fn dot_mapping_covers_five_contiguous_columns() {
        // Dots start at area_x + 1, after the gutter, and are contiguous.
        // They moved from area_x + 5 when the 4-column highlight symbol
        // went away (NZ-41).
        assert_eq!(mouse_x_to_dot(1, 0), Some(0));
        assert_eq!(mouse_x_to_dot(5, 0), Some(4));
        assert_eq!(mouse_x_to_dot(0, 0), None);
        assert_eq!(mouse_x_to_dot(6, 0), None);
        assert_eq!(mouse_x_to_dot(13, 10), Some(2));
    }

    /// A small board: a section, a parent with two subtasks (the first
    /// checked and tagged), a grandchild under the second, and a last
    /// top-level todo.
    fn nested_board() -> Vec<Task> {
        let mut items = vec![
            header("WORK"),
            task("parent", 0, 0),
            task("first child", 1, FLAG_IMPORTANT),
            task("second child", 1, 0),
            task("grandchild", 2, 0),
            task("last", 0, 0),
        ];
        items[1].has_subtasks = true;
        items[3].has_subtasks = true;
        items[2].state = CheckState::Checked;
        items
    }

    /// `rows` drawn as a list `width` columns wide with the cursor on
    /// `selected`, as the event loop draws them: each cell's symbol and
    /// style, row by row.
    fn render_board(rows: Vec<Text<'static>>, visible: &[usize], selected: Option<usize>, width: u16) -> Vec<Vec<(String, Style)>> {
        use ratatui::buffer::Buffer;
        let height: u16 = rows.iter().map(|r| r.height() as u16).sum();
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        let list = List::new(board_items(rows, visible, selected, None, None));
        let mut state = ListState::default();
        state.select(selected);
        StatefulWidget::render(list, area, &mut buf, &mut state);
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| {
                        let cell = &buf[(x, y)];
                        (cell.symbol().to_string(), cell.style())
                    })
                    .collect()
            })
            .collect()
    }

    fn row_text(cells: &[(String, Style)]) -> String {
        cells.iter().map(|c| c.0.as_str()).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn the_cursor_row_is_bold_on_the_selection_background_and_keeps_its_colours() {
        let items = nested_board();
        let visible = compute_visible(&items, "");
        let rows = board_rows(&items, &visible, None, 80);
        // Cursor on "first child" (visible position 2).
        let cells = render_board(rows, &visible, Some(2), 80);
        let cursor = &cells[2];
        for (x, (_, style)) in cursor.iter().enumerate() {
            assert_eq!(style.bg, theme::selected_row().bg, "column {x}");
            assert!(style.add_modifier.contains(Modifier::BOLD), "column {x}");
        }
        assert_eq!(cursor[0].0, " ", "the gutter is blank: no highlight symbol");
        assert_eq!(cursor[1].0, "●");
        assert_eq!(cursor[1].1.fg, Some(theme::FLAG_COLORS[0]), "the tag dot keeps its colour");
        let check = row_text(cursor).find('x').map(|b| row_text(cursor)[..b].chars().count()).unwrap();
        assert_eq!(cursor[check].1.fg, Some(theme::SAPPHIRE), "the check mark keeps its colour");
        // Other rows carry no selection style.
        for (y, row) in cells.iter().enumerate().filter(|&(y, _)| y != 2) {
            assert!(row.iter().all(|(_, s)| s.bg != theme::selected_row().bg), "row {y}");
            assert!(row.iter().all(|(_, s)| !s.add_modifier.contains(Modifier::BOLD) || y == 0), "row {y}");
        }
    }

    #[test]
    fn a_drag_dims_the_dragged_row_lights_the_target_and_the_cursor_style_stays_on_top() {
        let items = nested_board();
        let visible = compute_visible(&items, "");
        let rows = || board_rows(&items, &visible, None, 40);
        let bg_of = |items: Vec<ListItem<'static>>, y: u16| {
            use ratatui::buffer::Buffer;
            let area = Rect::new(0, 0, 40, 6);
            let mut buf = Buffer::empty(area);
            StatefulWidget::render(List::new(items), area, &mut buf, &mut ListState::default());
            buf[(10, y)].style().bg
        };
        let dragging = || board_items(rows(), &visible, None, Some(5), Some(1));
        assert_eq!(bg_of(dragging(), 5), Some(theme::SURFACE), "dragged row");
        assert_eq!(bg_of(dragging(), 1), Some(theme::OVERLAY), "drop target");
        let on_itself = board_items(rows(), &visible, None, Some(5), Some(5));
        assert_eq!(bg_of(on_itself, 5), Some(theme::SURFACE), "a target on the dragged row stays dim");
        let selected = board_items(rows(), &visible, Some(5), Some(5), Some(1));
        assert_eq!(bg_of(selected, 5), theme::selected_row().bg, "the cursor row wins");
    }

    #[test]
    fn a_main_task_shows_its_rolled_up_progress_in_the_list_border() {
        let mut items = vec![
            task("main", 0, 0),
            task("a", 1, 0),
            task("b", 1, 0),
            task("b1", 2, 0),
            task("b2", 2, 0),
            task("next", 0, 0),
        ];
        items[0].has_subtasks = true;
        items[2].has_subtasks = true;
        items[1].state = CheckState::Checked;
        items[3].state = CheckState::Checked;
        let title = |idx| subtask_title(&items, idx).map(|l| line_text(&l));
        // a is half the main task; b is the other half, and b1 is half of b.
        let main = title(0).unwrap();
        assert!(main.ends_with(" 75%  1/2 subtasks "), "{main}");
        assert_eq!(title(2), None, "a subtask has no bar of its own");
        assert_eq!(title(5), None, "nor a main task without subtasks");
    }

    #[test]
    fn nested_todos_draw_the_tree_branch_lines() {
        let items = nested_board();
        let visible = compute_visible(&items, "");
        let later = later_siblings(&items, &visible);
        let g = &theme::TREE_GLYPHS;
        assert_eq!(branch_prefix(&items, 0, &later), g.section_open);
        assert_eq!(branch_prefix(&items, 1, &later), format!("{}{}", g.branch, g.folder_open));
        assert_eq!(branch_prefix(&items, 2, &later), format!("{}{}{}", g.ancestor_bar, g.branch, g.file));
        assert_eq!(branch_prefix(&items, 3, &later), format!("{}{}{}", g.ancestor_bar, g.last_branch, g.folder_open));
        assert_eq!(
            branch_prefix(&items, 4, &later),
            format!("{}{}{}{}", g.ancestor_bar, g.ancestor_blank, g.last_branch, g.file)
        );
        assert_eq!(branch_prefix(&items, 5, &later), format!("{}{}", g.last_branch, g.file));

        let rows = board_rows(&items, &visible, None, 80);
        let cells = render_board(rows, &visible, None, 80);
        let fold = super::super::todo_rows::FOLD_OPEN;
        assert!(row_text(&cells[0]).starts_with(&format!(" ····· {fold}WORK ")), "{:?}", row_text(&cells[0]));
        assert_eq!(row_text(&cells[1]), format!(" ····· ├─{}[ ] parent", super::super::todo_rows::FOLD_OPEN));
        assert_eq!(row_text(&cells[4]), " ····· │   └─  [ ] grandchild");
        assert_eq!(row_text(&cells[5]), " ····· └─  [ ] last");
        // The branch lines are drawn in the tree's dim colour.
        assert_eq!(cells[4][TREE_COL].1.fg, Some(theme::SURFACE));
        assert_eq!(cells[4][TREE_COL + 4].1.fg, Some(theme::SURFACE));
    }

    #[test]
    fn h_folds_an_open_parent_and_otherwise_goes_one_level_up() {
        let mut items = nested_board();
        assert_eq!(h_key(&items, 1), Some(HKey::Fold(1)), "an open parent folds");
        assert_eq!(h_key(&items, 2), Some(HKey::GoTo(1)), "a leaf goes to its parent");
        assert_eq!(h_key(&items, 4), Some(HKey::GoTo(3)), "a grandchild goes to its own parent");
        assert_eq!(h_key(&items, 5), Some(HKey::GoTo(0)), "a top-level leaf goes to its header");
        items[3].collapsed = true;
        assert_eq!(h_key(&items, 3), Some(HKey::GoTo(1)), "a folded parent goes one level up");
        items[0].collapsed = true;
        assert_eq!(h_key(&items, 0), None, "a folded header has nothing above it");
    }

    #[test]
    fn a_collapsed_parent_shows_the_closed_fold_mark() {
        let mut items = nested_board();
        items[1].collapsed = true;
        let visible = compute_visible(&items, "");
        let later = later_siblings(&items, &visible);
        let g = &theme::TREE_GLYPHS;
        assert_eq!(branch_prefix(&items, 1, &later), format!("{}{}", g.branch, g.folder_closed));
        items[0].collapsed = true;
        assert_eq!(branch_prefix(&items, 0, &later), g.section_closed);
    }

    /// The column where every row's tree drawing starts: after the
    /// gutter, the five tag dots and their space.
    const TREE_COL: usize = 7;

    #[test]
    fn a_click_on_a_drawn_tag_dot_maps_to_that_tag_and_the_strip_dots_line_up() {
        let mut items = nested_board();
        items[5].flags = FLAG_DEFS[3].bit;
        let visible = compute_visible(&items, "");
        let rows = board_rows(&items, &visible, None, 80);
        let cells = render_board(rows, &visible, None, 80);
        let last = &cells[5];
        for x in 0..80u16 {
            let drawn_dot = (1..=5).contains(&x);
            assert_eq!(mouse_x_to_dot(x, 0).is_some(), drawn_dot, "column {x}");
            if let Some(d) = mouse_x_to_dot(x, 0) {
                let glyph = &last[x as usize].0;
                assert!(glyph == "●" || glyph == "·", "column {x}: {glyph:?}");
                assert_eq!(glyph == "●", d == 3, "column {x}");
            }
        }
        assert_eq!(last[TREE_COL - 1].0, " ", "one space before the tree");
        // The filter strip's first dot sits over the rows' first dot.
        assert_eq!(Span::raw(FILTER_STRIP_LEAD).width(), 1);
        assert_eq!(mouse_x_to_dot(Span::raw(FILTER_STRIP_LEAD).width() as u16, 0), Some(0));
    }

    #[test]
    fn a_wrapped_todo_continues_two_past_its_text_with_the_branch_line_carried_on() {
        let mut items = nested_board();
        items[2].text = "word ".repeat(30).trim_end().to_string();
        let visible = compute_visible(&items, "");
        let rows = board_rows(&items, &visible, None, 60);
        assert!(rows[2].height() > 1, "the long todo wraps");
        let cells = render_board(rows, &visible, None, 60);
        let first = row_text(&cells[2]);
        let second = row_text(&cells[3]);
        let text_col = |s: &str| s.chars().position(|c| c == 'w').unwrap();
        assert_eq!(text_col(&second), text_col(&first) + 2, "{first:?} / {second:?}");
        assert!(second.starts_with("       │ │"), "{second:?}");
    }

    #[test]
    fn mouse_y_maps_through_wrapped_rows() {
        let list_area = Rect::new(0, 10, 80, 20);
        let visible = vec![0, 1, 2];
        // Item 0 renders as 2 rows (wrapped), items 1 and 2 as 1 row each.
        let row_counts = vec![2, 1, 1];
        assert_eq!(mouse_y_to_real_idx(10, list_area, 0, &visible, &row_counts), Some(0));
        assert_eq!(mouse_y_to_real_idx(11, list_area, 0, &visible, &row_counts), Some(0));
        assert_eq!(mouse_y_to_real_idx(12, list_area, 0, &visible, &row_counts), Some(1));
        assert_eq!(mouse_y_to_real_idx(13, list_area, 0, &visible, &row_counts), Some(2));
        assert_eq!(mouse_y_to_real_idx(14, list_area, 0, &visible, &row_counts), None);
        assert_eq!(mouse_y_to_real_idx(9, list_area, 0, &visible, &row_counts), None);
    }

    #[test]
    fn mouse_y_respects_scroll_offset() {
        let list_area = Rect::new(0, 0, 80, 5);
        let visible = vec![0, 1, 2, 3];
        let row_counts = vec![1, 1, 1, 1];
        // Scrolled past the first item: row 0 is item 1.
        assert_eq!(mouse_y_to_real_idx(0, list_area, 1, &visible, &row_counts), Some(1));
    }

    #[test]
    fn flags_slots_render_five_dots_plus_padding() {
        let spans = flags_slots(FLAG_IMPORTANT | FLAG_BLOCKED);
        // Leading space + 5 dots + trailing space.
        assert_eq!(spans.len(), 7);
        assert_eq!(spans[1].content, "●");
        assert_eq!(spans[2].content, "·");
        assert_eq!(spans[5].content, "●");
    }

    #[test]
    fn prose_warning_names_only_dirty_prose_sections() {
        let mut items = vec![header("ALPHA"), task("a", 0, 0), header("BETA")];
        items[2].source = PathBuf::from("/tmp/beta/TODO.md");

        let prose: HashSet<PathBuf> = [
            PathBuf::from("/tmp/TODO.md"),
            PathBuf::from("/tmp/beta/TODO.md"),
        ]
        .into();

        // Nothing dirty: no warning.
        assert!(prose_warning_sections(&items, &HashSet::new(), &prose).is_empty());

        // Only the dirty prose file is named, via its header label.
        let dirty: HashSet<PathBuf> = [PathBuf::from("/tmp/TODO.md")].into();
        assert_eq!(prose_warning_sections(&items, &dirty, &prose), vec!["ALPHA"]);

        // A dirty file without prose stays silent.
        let clean_dirty: HashSet<PathBuf> = [PathBuf::from("/tmp/clean/TODO.md")].into();
        assert!(prose_warning_sections(&items, &clean_dirty, &prose).is_empty());
    }

    #[test]
    fn footer_shows_the_pull_warning_and_the_prose_warning_together() {
        let pull = "vault pull hit a conflict, rebase aborted";
        let prose = vec!["ALPHA".to_string()];

        assert_eq!(footer_warning(None, &[]), None);
        assert_eq!(footer_warning(Some(pull), &[]).as_deref(), Some(pull));
        assert_eq!(
            footer_warning(None, &prose).as_deref(),
            Some("non-todo text in ALPHA will be dropped on save")
        );

        let both = footer_warning(Some(pull), &prose).unwrap();
        assert!(both.starts_with(pull), "pull warning first: {both}");
        assert!(
            both.contains("non-todo text in ALPHA will be dropped on save"),
            "prose warning must not be hidden: {both}"
        );
    }

    fn text_of(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn footer_keys(mode: Mode, on: &[Toggle], width: usize) -> Vec<&'static str> {
        footer::select(TODO_KEYS, mode, on, width)
            .left
            .iter()
            .map(|&(i, _)| TODO_KEYS[i].key)
            .collect()
    }

    fn quit_shown(mode: Mode) -> bool {
        footer::select(TODO_KEYS, mode, &[], 200).quit.is_some()
    }

    #[test]
    fn footer_mode_follows_the_input_flags_most_specific_first() {
        let none = InputFlags::default();
        assert_eq!(none.footer_mode(), Mode::Normal);
        let focus = InputFlags { focus_active: true, ..none };
        assert_eq!(focus.footer_mode(), Mode::Focus);
        assert_eq!(InputFlags { vim_active: true, ..focus }.footer_mode(), Mode::VimCommand);
        assert_eq!(InputFlags { edit_mode: true, ..focus }.footer_mode(), Mode::EditText);
        assert_eq!(InputFlags { subtask_mode: true, ..focus }.footer_mode(), Mode::AddSubtask);
        assert_eq!(InputFlags { picking_parent: true, ..focus }.footer_mode(), Mode::PickParent);
        assert_eq!(InputFlags { input_mode: true, ..focus }.footer_mode(), Mode::NewItem);
        assert_eq!(InputFlags { category_mode: true, ..focus }.footer_mode(), Mode::NewCategory);
        assert_eq!(InputFlags { search_mode: true, ..focus }.footer_mode(), Mode::Filter);
        assert_eq!(InputFlags { flag_mode: true, search_mode: true, ..focus }.footer_mode(), Mode::Tag);
        let all = InputFlags {
            confirm_quit: false,
            confirm_delete: true,
            flag_mode: true,
            search_mode: true,
            edit_mode: true,
            subtask_mode: true,
            picking_parent: true,
            category_mode: true,
            input_mode: true,
            vim_active: true,
            focus_active: true,
        };
        assert_eq!(all.footer_mode(), Mode::ConfirmDelete);
        assert_eq!(InputFlags { confirm_quit: true, ..all }.footer_mode(), Mode::ConfirmQuit);
    }

    /// The quit dialog names its own keys: the footer under it lists none,
    /// and the `q` help row never names the second `q` that also quits.
    #[test]
    fn the_quit_dialog_footer_lists_no_key_and_the_q_row_hides_qq() {
        assert!(footer_keys(Mode::ConfirmQuit, &[], 200).is_empty());
        assert!(!quit_shown(Mode::ConfirmQuit));
        let q = TODO_KEYS.iter().find(|k| k.key == "q").expect("a q row");
        assert!(q.help.contains("quit? y/n"), "{}", q.help);
        for hint in TODO_KEYS {
            assert!(!hint.help.contains("qq") && !hint.desc.contains("qq"), "{}", hint.help);
        }
    }

    #[test]
    fn the_focused_pane_border_turns_editing_in_text_entry_modes_only() {
        let editing = [
            Mode::NewItem,
            Mode::NewCategory,
            Mode::AddSubtask,
            Mode::EditText,
            Mode::VimCommand,
            Mode::ConfirmDelete,
        ];
        let other = [Mode::Normal, Mode::Focus, Mode::Filter, Mode::Tag];
        for mode in editing {
            assert_eq!(pane_border(Pane::List, Pane::List, mode), theme::border_editing(), "{mode:?}");
            assert_eq!(pane_border(Pane::Preview, Pane::Preview, mode), theme::border_editing(), "{mode:?}");
            assert_eq!(pane_border(Pane::Preview, Pane::List, mode), theme::border(), "{mode:?}");
        }
        for mode in other {
            assert_eq!(pane_border(Pane::List, Pane::List, mode), theme::border_focused(), "{mode:?}");
            assert_eq!(pane_border(Pane::Preview, Pane::List, mode), theme::border(), "{mode:?}");
        }
        assert_ne!(theme::border_editing(), theme::border_focused());
        assert_ne!(theme::border_editing(), theme::border());
    }

    /// NZ-77a: `d` turns the list pane's border the editing red, as a
    /// prompt does, while its confirmation is open.
    #[test]
    fn the_list_border_is_the_editing_red_while_the_delete_confirm_is_open() {
        let asking = InputFlags { confirm_delete: true, ..InputFlags::default() }.footer_mode();
        assert_eq!(pane_border(Pane::List, Pane::List, asking), theme::border_editing());
        assert_eq!(theme::border_editing().fg, Some(theme::RED));
        let prompt = InputFlags { edit_mode: true, ..InputFlags::default() }.footer_mode();
        assert_eq!(pane_border(Pane::List, Pane::List, asking), pane_border(Pane::List, Pane::List, prompt));
        let idle = InputFlags::default().footer_mode();
        assert_eq!(pane_border(Pane::List, Pane::List, idle), theme::border_focused(), "closed, the focus colour");
    }

    #[test]
    fn footer_hints_follow_the_mode() {
        let normal = footer_keys(Mode::Normal, &[], 200);
        assert_eq!(normal, vec!["x", "n", "e", "t", "s", "S", "m", "d", "a", "/", "f", "v", "?"]);
        assert_eq!(footer_keys(Mode::Focus, &[], 200), normal);
        assert!(quit_shown(Mode::Normal) && quit_shown(Mode::Focus));

        assert_eq!(footer_keys(Mode::Tag, &[], 200), vec!["t", "1-5", "esc", "/"]);
        assert_eq!(footer_keys(Mode::Filter, &[], 200), vec!["enter", "esc", "\u{2190}/\u{2192}", "bksp"]);
        for mode in [Mode::NewItem, Mode::NewCategory, Mode::AddSubtask, Mode::EditText] {
            assert_eq!(footer_keys(mode, &[], 200), vec!["enter", "esc", "\u{2190}/\u{2192}", "bksp"], "{mode:?}");
        }
        assert_eq!(footer_keys(Mode::PickParent, &[], 200), vec!["enter", "esc", "j/k"]);
        assert_eq!(footer_keys(Mode::VimCommand, &[], 200), vec!["enter", "esc", "bksp"]);
        assert_eq!(footer_keys(Mode::ConfirmDelete, &[], 200), vec!["y", "n"]);
        // `q` and `?` are typed text or swallowed outside the board modes.
        for mode in [Mode::Tag, Mode::Filter, Mode::NewItem, Mode::VimCommand, Mode::ConfirmDelete] {
            assert!(!quit_shown(mode), "{mode:?}");
        }
    }

    #[test]
    fn footer_lights_the_keys_whose_mode_is_on() {
        let lit = |mode: Mode, on: &[Toggle]| -> Vec<&'static str> {
            footer::select(TODO_KEYS, mode, on, 200)
                .left
                .iter()
                .filter(|&&(_, lit)| lit)
                .map(|&(i, _)| TODO_KEYS[i].key)
                .collect()
        };
        assert!(lit(Mode::Normal, &[]).is_empty());
        assert_eq!(lit(Mode::Focus, &footer_toggles(true, false, false, false, false)), vec!["f"]);
        assert_eq!(lit(Mode::Normal, &footer_toggles(false, true, false, false, false)), vec!["/"]);
        assert_eq!(lit(Mode::Tag, &footer_toggles(false, false, true, false, false)), vec!["t"]);
        assert_eq!(lit(Mode::Normal, &footer_toggles(false, false, false, true, false)), vec!["v"]);
        assert_eq!(lit(Mode::Normal, &footer_toggles(false, false, false, false, true)), vec!["?"]);

        // `v` is lit exactly when its handler would collapse everything.
        let mut items = vec![header("A"), task("one", 0, 0)];
        assert!(!any_collapsed(&items));
        items[0].collapsed = true;
        assert!(any_collapsed(&items));
    }

    #[test]
    fn view_all_is_lit_only_with_a_collapsible_row_and_none_collapsed() {
        assert!(!view_all_lit(&[]));
        assert!(!view_all_lit(&[task("one", 0, 0), task("two", 0, 0)]));
        let mut items = vec![header("A"), task("one", 0, 0)];
        assert!(view_all_lit(&items));
        items[0].collapsed = true;
        assert!(!view_all_lit(&items));
        let mut parent = task("parent", 0, 0);
        parent.has_subtasks = true;
        assert!(view_all_lit(&[parent.clone()]));
        parent.collapsed = true;
        assert!(!view_all_lit(&[parent]));
    }

    #[test]
    fn footer_drops_low_priority_hints_and_keeps_help_and_quit() {
        let wide = footer_keys(Mode::Normal, &[], 200);
        let mut previous = wide.len();
        for width in (0..=120).rev() {
            let keys = footer_keys(Mode::Normal, &[], width);
            assert!(keys.contains(&"?"), "width {width}");
            assert!(quit_shown(Mode::Normal));
            assert!(keys.len() <= previous, "width {width}");
            previous = keys.len();
            let sel = footer::select(TODO_KEYS, Mode::Normal, &[], width);
            assert!(sel.quit.is_some(), "width {width}");
            if sel.left.len() > 1 {
                assert!(sel.left_cols + QUIT_HINT_RESERVED_COLS + 1 <= width, "width {width}");
            }
            for mode in [Mode::Normal, Mode::Tag, Mode::Filter, Mode::NewItem, Mode::ConfirmDelete] {
                let _ = status_line(Vec::new(), true, mode, &[Toggle::Help], Vec::new(), width);
                let lead = warning_lead("pull failed", 7, width);
                let _ = status_line(lead, false, mode, &[], Vec::new(), width);
            }
        }
        // The scroll info gives way before `?` or quit would be cut off.
        for width in 12..=120 {
            let line = status_line(Vec::new(), true, Mode::Normal, &[], vec![Span::raw(" 12/240 ")], width);
            let rendered = text_of(&line);
            assert!(rendered.chars().count() <= width, "width {width}: {rendered:?}");
            assert!(rendered.contains("? help") && rendered.ends_with("quit"), "width {width}: {rendered:?}");
        }
        // Check, new and edit outlast the low-priority keys.
        let narrow = footer_keys(Mode::Normal, &[], 40);
        assert_eq!(narrow, vec!["x", "n", "e", "t", "?"]);
        assert_eq!(footer_keys(Mode::Normal, &[], 0), vec!["?"]);
    }

    #[test]
    fn status_line_matches_the_shared_footer_without_extras() {
        for width in [0usize, 20, 40, 100, 160] {
            for mode in [Mode::Normal, Mode::Focus, Mode::Filter, Mode::Tag] {
                assert_eq!(
                    text_of(&status_line(Vec::new(), true, mode, &[], Vec::new(), width)),
                    text_of(&footer::line(TODO_KEYS, mode, &[], width)),
                    "width {width}, {mode:?}"
                );
            }
        }
    }

    #[test]
    fn warning_and_scroll_info_keep_the_quit_hint_on_the_shared_column() {
        let q_col = |line: &Line| {
            let rendered = text_of(line);
            rendered.chars().count() - rendered.chars().rev().position(|c| c == 'q').unwrap() - 1
        };
        let short = "pull failed";
        let long = "x".repeat(300);
        for width in [40usize, 60, 100, 120] {
            for mode in [Mode::Normal, Mode::Focus] {
                let shared = footer::line(TODO_KEYS, mode, &[], width);
                let shared_col = q_col(&shared);
                assert_eq!(footer::select(TODO_KEYS, mode, &[], width).quit_col, Some(shared_col));
                assert_eq!(shared_col, width - QUIT_HINT_RESERVED_COLS);
                for scroll in ["", " 12/240 "] {
                    let right = || {
                        if scroll.is_empty() { Vec::new() } else { vec![Span::raw(scroll)] }
                    };
                    let hints = status_line(Vec::new(), true, mode, &[], right(), width);
                    assert_eq!(q_col(&hints), shared_col, "width {width}, {mode:?}, scroll {scroll:?}");
                    assert!(text_of(&hints).contains(scroll));
                    for warning in [short, long.as_str()] {
                        let lead = warning_lead(warning, scroll.len(), width);
                        let line = status_line(lead, false, mode, &[], right(), width);
                        let rendered = text_of(&line);
                        assert_eq!(q_col(&line), shared_col, "width {width}, {mode:?}, scroll {scroll:?}");
                        assert!(rendered.starts_with(" ! "));
                        assert!(rendered.contains(scroll));
                        assert_eq!(rendered.chars().count(), width);
                    }
                }
            }
        }
        // The warning outranks the scroll info: when both do not fit, the
        // scroll info goes and the warning stays whole.
        let warning = "non-todo text in HOME will be dropped on save";
        let scroll = || vec![Span::raw(" 3/36 ")];
        assert_eq!(warning_right(warning, scroll(), 100).len(), 1);
        assert_eq!(warning_right(warning, scroll(), 59).len(), 1);
        for width in [53usize, 58] {
            let right = warning_right(warning, scroll(), width);
            assert!(right.is_empty(), "width {width}");
            let lead = warning_lead(warning, span_cols(&right), width);
            let rendered = text_of(&status_line(lead, false, Mode::Normal, &[], right, width));
            assert!(rendered.contains(warning), "width {width}: {rendered:?}");
            assert!(rendered.ends_with("quit"), "width {width}: {rendered:?}");
        }
        // A short warning is shown whole, exactly as `footer_warning` built it.
        let line = status_line(warning_lead(short, 0, 100), false, Mode::Normal, &[], Vec::new(), 100);
        assert!(text_of(&line).starts_with(" ! pull failed "));
    }

    #[test]
    fn warning_with_wide_and_combining_text_keeps_the_quit_hint_on_its_column() {
        let warnings = [
            "pull failed for /Users/\u{5b89}\u{5fb7}\u{70c8}/\u{7b14}\u{8bb0}/\u{65e5}\u{8bb0}.md \u{1f4a5}\u{1f525} retry later",
            "\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}\u{1f4a5}",
            "cafe\u{301} nai\u{308}ve re\u{301}sume\u{301} e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}e\u{301}",
        ];
        for warning in warnings {
            for width in 12usize..=80 {
                for scroll in [None, Some(" 3/36 ")] {
                    let right =
                        warning_right(warning, scroll.map(Span::raw).into_iter().collect(), width);
                    let lead = warning_lead(warning, span_cols(&right), width);
                    let shown = lead[1].content.to_string();
                    assert!(warning.starts_with(&shown));
                    assert!(
                        !warning[shown.len()..].starts_with(['\u{301}', '\u{308}']),
                        "width {width}: combining mark split from its base in {shown:?}"
                    );
                    let line = status_line(lead, false, Mode::Normal, &[], right, width);
                    assert!(line.width() <= width, "width {width}: {:?}", text_of(&line));
                    let q = line.spans.iter().rposition(|s| s.content == "q").unwrap();
                    let q_col: usize = line.spans[..q].iter().map(Span::width).sum();
                    assert_eq!(
                        q_col,
                        width - QUIT_HINT_RESERVED_COLS,
                        "width {width}: {:?}",
                        text_of(&line)
                    );
                    assert_eq!(line.spans[q + 1].content, "uit", "width {width}");
                }
            }
        }
    }

    #[test]
    fn status_line_never_overflows_and_scroll_info_ends_on_the_edge_without_quit() {
        let modes = [
            Mode::Normal,
            Mode::Filter,
            Mode::Tag,
            Mode::Rename,
            Mode::Focus,
            Mode::VimCommand,
            Mode::NewItem,
            Mode::NewCategory,
            Mode::AddSubtask,
            Mode::EditText,
            Mode::ConfirmDelete,
        ];
        let scroll = " 13/120 ";
        for width in 12usize..=200 {
            for mode in modes {
                for with_scroll in [false, true] {
                    let right = if with_scroll { vec![Span::raw(scroll)] } else { Vec::new() };
                    let rendered = text_of(&status_line(Vec::new(), true, mode, &[], right, width));
                    let cols = rendered.chars().count();
                    assert!(cols <= width, "width {width}, {mode:?}, scroll {with_scroll}: {rendered:?}");
                    if with_scroll && !quit_shown(mode) && rendered.contains(scroll) {
                        assert_eq!(cols, width, "width {width}, {mode:?}: {rendered:?}");
                        assert!(rendered.ends_with(scroll), "width {width}, {mode:?}: {rendered:?}");
                    }
                }
            }
        }
        // The reported widths keep the scroll info whole on the right edge.
        for width in [19usize, 30, 42, 55] {
            let right = vec![Span::raw(scroll)];
            let rendered = text_of(&status_line(Vec::new(), true, Mode::Filter, &[], right, width));
            assert!(rendered.ends_with(scroll), "width {width}: {rendered:?}");
            assert_eq!(rendered.chars().count(), width, "width {width}");
        }
    }

    #[test]
    fn every_one_letter_todo_key_starts_its_footer_word() {
        assert_eq!(KeyHint::unjoined_letter_keys(TODO_KEYS), Vec::<String>::new());
        for (open, focus) in [(false, Pane::List), (true, Pane::List), (true, Pane::Preview)] {
            let keys = todo_keys(open, focus);
            assert_eq!(KeyHint::unjoined_letter_keys(&keys), Vec::<String>::new(), "{open} {focus:?}");
        }
    }

    #[test]
    fn help_lists_every_todo_key_exactly_once() {
        let rows = help::rows(TODO_KEYS);
        for i in 0..TODO_KEYS.len() {
            let n = rows.iter().filter(|r| **r == help::Row::Key(i)).count();
            assert_eq!(n, 1, "key {} ({})", TODO_KEYS[i].key, TODO_KEYS[i].help);
        }
        let headings: Vec<Group> = rows
            .iter()
            .filter_map(|r| match r {
                help::Row::Heading(g) => Some(*g),
                _ => None,
            })
            .collect();
        assert_eq!(headings, Group::ALL.to_vec());
    }

    // --- `D` due date prompt ---

    fn today() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 4).unwrap()
    }

    /// Opens the prompt on `items[idx]` as `D` does, types `typed`, then
    /// presses `last`; returns the outcome and the todo's saved line.
    fn due_prompt(items: &mut [Task], idx: usize, typed: &str, last: KeyCode) -> (DueKey, String) {
        let mut buffer = items[idx].due.map(|d| d.to_string()).unwrap_or_default();
        let mut cursor = buffer.len();
        for c in typed.chars() {
            let key = if c == '\u{8}' { KeyCode::Backspace } else { KeyCode::Char(c) };
            assert_eq!(due_prompt_key(key, &mut buffer, &mut cursor, items, idx, today()), DueKey::Typing);
        }
        let typed_value = buffer.clone();
        let outcome = due_prompt_key(last, &mut buffer, &mut cursor, items, idx, today());
        if matches!(outcome, DueKey::Invalid(_)) {
            assert_eq!(buffer, typed_value, "a refused value stays in the open prompt");
        } else {
            assert!(buffer.is_empty() && cursor == 0, "{outcome:?} leaves the buffer {buffer:?}");
        }
        let file = todo::serialize_tasks_for_file(items, Path::new("/tmp/TODO.md"));
        (outcome, file.lines().last().unwrap_or_default().to_string())
    }

    #[test]
    fn help_has_one_help_only_d_row_naming_the_three_forms() {
        let rows: Vec<&KeyHint> = TODO_KEYS.iter().filter(|k| k.key == "D").collect();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].slot, Slot::HelpOnly);
        for form in ["2026-10-20", "+3d", "+1w", "clear"] {
            assert!(rows[0].help.contains(form), "{form}: {}", rows[0].help);
        }
    }

    #[test]
    fn due_prompt_sets_an_absolute_date_on_the_line() {
        let mut items = vec![task("ship it", 0, FLAG_PRIO)];
        let (outcome, line) = due_prompt(&mut items, 0, "2026-10-20", KeyCode::Enter);
        assert_eq!(outcome, DueKey::Changed);
        assert_eq!(line, "- [ ] ship it @2026-10-20 #prio");
    }

    #[test]
    fn due_prompt_counts_days_and_weeks_from_today() {
        let mut items = vec![task("ship it", 0, 0)];
        assert_eq!(due_prompt(&mut items, 0, "+3d", KeyCode::Enter), (DueKey::Changed, "- [ ] ship it @2026-11-07".into()));
        // The prompt opens on the current date; backspace it away first.
        let erase = "\u{8}".repeat(10);
        assert_eq!(due_prompt(&mut items, 0, &format!("{erase}+1w"), KeyCode::Enter), (DueKey::Changed, "- [ ] ship it @2026-11-11".into()));
        assert_eq!(due_prompt(&mut items, 0, &format!("{erase}+0d"), KeyCode::Enter).1, "- [ ] ship it @2026-11-04");
    }

    /// NZ-72: months and years, clamped to the last day of a shorter month.
    #[test]
    fn due_input_counts_months_and_years() {
        let day = |s: &str| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").unwrap();
        let due = |t: &str, from: &str| parse_due_input(t, day(from)).unwrap().unwrap().to_string();
        assert_eq!(due("+2m", "2026-01-31"), "2026-03-31");
        assert_eq!(due("+1m", "2026-01-31"), "2026-02-28");
        assert_eq!(due("+1M", "2026-01-31"), "2026-02-28");
        assert_eq!(due("+1y", "2024-02-29"), "2025-02-28");
        assert_eq!(due("+2Y", "2024-02-29"), "2026-02-28");
        assert_eq!(due("+7973y", "2026-11-04"), "9999-11-04");
        for refused in ["+7974y", "+95689m", "+4294967295y", "+m", "+1é", "+-1m"] {
            let message = parse_due_input(refused, day("2026-11-04")).unwrap_err();
            assert!(message.contains(DUE_HINT), "{refused}: {message}");
        }
    }

    #[test]
    fn due_prompt_clear_removes_the_token() {
        let mut items = vec![task("ship it", 0, 0)];
        items[0].due = NoteDate::parse("2026-10-20");
        let (outcome, line) = due_prompt(&mut items, 0, &format!("{}clear", "\u{8}".repeat(10)), KeyCode::Enter);
        assert_eq!(outcome, DueKey::Changed);
        assert_eq!(line, "- [ ] ship it");
        assert_eq!(items[0].due, None);
    }

    #[test]
    fn due_prompt_rejects_a_bad_value_without_changing_the_line() {
        for bad in ["tomorrow", "2026-13-45", "+3", "+d", "+3q", "+-1d", "20261020", "+é", "+3日", "+3ß", "+3000000d"] {
            let mut items = vec![task("ship it", 0, 0)];
            items[0].due = NoteDate::parse("2026-10-20");
            let (outcome, line) = due_prompt(&mut items, 0, &format!("{}{bad}", "\u{8}".repeat(10)), KeyCode::Enter);
            let DueKey::Invalid(message) = outcome else { panic!("{bad}: {outcome:?}") };
            assert!(message.contains(bad) && message.contains("+3d"), "{bad}: {message}");
            assert_eq!(line, "- [ ] ship it @2026-10-20", "{bad}");
        }
    }

    #[test]
    fn due_popup_refuses_then_applies_with_the_prompt_kept_open_in_between() {
        let mut items = vec![task("ship it", 0, 0)];
        items[0].due = NoteDate::parse("2026-10-20");
        let mut buffer = String::new();
        let mut cursor = 0;
        for c in "=1d".chars() {
            due_prompt_key(KeyCode::Char(c), &mut buffer, &mut cursor, &mut items, 0, today());
        }
        let outcome = due_prompt_key(KeyCode::Enter, &mut buffer, &mut cursor, &mut items, 0, today());
        let DueKey::Invalid(message) = outcome else { panic!("{outcome:?}") };
        assert_eq!((buffer.as_str(), cursor), ("=1d", 3), "the prompt stays open with the typed text");
        let file = todo::serialize_tasks_for_file(&items, Path::new("/tmp/TODO.md"));
        assert_eq!(file.lines().last(), Some("- [ ] ship it @2026-10-20"), "the line is unchanged");
        let popup = due_popup(&buffer, cursor, Some(&message), today());
        assert_eq!(popup.error, Some(message.as_str()));
        assert_eq!(popup.color, Some(theme::RED));
        assert_eq!((popup.title, popup.hint), ("due", DUE_HINT));

        for key in [KeyCode::Backspace, KeyCode::Backspace, KeyCode::Backspace] {
            due_prompt_key(key, &mut buffer, &mut cursor, &mut items, 0, today());
        }
        for c in "+1d".chars() {
            due_prompt_key(KeyCode::Char(c), &mut buffer, &mut cursor, &mut items, 0, today());
        }
        assert_eq!(due_popup(&buffer, cursor, None, today()).color, Some(theme::GREEN));
        assert_eq!(due_prompt_key(KeyCode::Enter, &mut buffer, &mut cursor, &mut items, 0, today()), DueKey::Changed);
        let file = todo::serialize_tasks_for_file(&items, Path::new("/tmp/TODO.md"));
        assert_eq!(file.lines().last(), Some("- [ ] ship it @2026-11-05"));
    }

    fn prompt_state(buffer: &str) -> PromptState<'_> {
        PromptState { buffer, cursor: buffer.len(), due_error: None, category_error: None, today: today() }
    }

    /// Every typed prompt with its footer mode and the popup title it opens.
    fn every_prompt() -> [(OpenPrompt, Mode, &'static str, &'static str); 5] {
        let none = OpenPrompt::default();
        [
            (OpenPrompt { due: true, ..none }, Mode::EditText, "due", DUE_HINT),
            (OpenPrompt { edit: true, ..none }, Mode::EditText, "edit", EDIT_HINT),
            (OpenPrompt { new_item: true, ..none }, Mode::NewItem, "new todo", ADD_HINT),
            (OpenPrompt { subtask: true, ..none }, Mode::AddSubtask, "subtask", ADD_HINT),
            (OpenPrompt { category: true, ..none }, Mode::NewCategory, "category", CATEGORY_HINT),
        ]
    }

    /// NZ-77: every typed prompt is a popup, so the footer under it keeps
    /// its hints and is the same whatever is typed; the value is in the
    /// popup.
    #[test]
    fn the_footer_keeps_its_hints_while_the_due_or_edit_popup_is_typed_in() {
        let keys = todo_keys(false, Pane::List);
        for (open, mode, title, _) in every_prompt() {
            let footer = || {
                let line = footer::status_line(&keys, Vec::new(), true, mode, &[], Vec::new(), 120);
                line.spans.iter().map(|s| s.content.as_ref()).collect::<String>()
            };
            let empty = footer();
            assert!(empty.contains("enter") && empty.contains("esc"), "{title}: {empty:?}");
            for typed in ["+1d", "=1d", "2026-10-20T09:30 and more"] {
                let popup = open_popup(open, &prompt_state(typed)).expect(title);
                assert_eq!((popup.title, popup.buffer, popup.cursor), (title, typed, typed.len()));
                assert_eq!(footer(), empty, "{title}: {typed}");
                assert!(!empty.contains(typed), "{title}: the value is not in the footer");
            }
        }
        assert!(open_popup(OpenPrompt::default(), &prompt_state("x")).is_none(), "no prompt, no popup");
    }

    /// NZ-77: `n`, `s` and `N` open popups titled for their action, with a
    /// short hint, drawn inside the list pane.
    #[test]
    fn the_new_subtask_and_category_prompts_are_popups_in_the_list_pane() {
        let pane = Rect::new(0, 1, 60, 29);
        for (open, _, title, hint) in every_prompt() {
            let state = prompt_state("draft");
            let popup = open_popup(open, &state).expect(title);
            assert_eq!(popup.hint, hint, "{title}");
            let area = popup.area(pane);
            assert!(
                area.x >= pane.x && area.y >= pane.y && area.right() <= pane.right() && area.bottom() <= pane.bottom(),
                "{title}: {area:?}"
            );
            let mut terminal = ratatui::Terminal::new(ratatui::backend::TestBackend::new(120, 30)).unwrap();
            terminal.draw(|frame| popup.render(frame, pane)).unwrap();
            let buf = terminal.backend().buffer().clone();
            let row = |y: u16| (0..120).map(|x| buf[(x, y)].symbol()).collect::<String>();
            assert!(row(area.y).contains(&format!(" {title} ")), "{title}: {:?}", row(area.y));
            assert!(row(area.y + 1).contains("draft"), "{title}");
            assert!(row(area.y + 3).contains(hint), "{title}");
            let past: String = (pane.right()..120).map(|x| buf[(x, area.y + 1)].symbol()).collect();
            assert!(past.trim().is_empty(), "{title}: nothing past the pane: {past:?}");
        }
    }

    /// NZ-77: a refused category name shows on the popup's error line, and
    /// the popup stays open with the typed value.
    #[test]
    fn a_category_refusal_shows_in_the_popup_error_line() {
        let open = OpenPrompt { category: true, ..OpenPrompt::default() };
        let refused = "name cannot contain '/' or '\\'";
        let state = PromptState { category_error: Some(refused), ..prompt_state("a/b") };
        let popup = open_popup(open, &state).expect("still open");
        assert_eq!((popup.buffer, popup.error), ("a/b", Some(refused)));
        let ok = open_popup(open, &prompt_state("work")).unwrap();
        assert_eq!(ok.error, None);
        let other = OpenPrompt { new_item: true, ..OpenPrompt::default() };
        assert_eq!(open_popup(other, &state).unwrap().error, None, "only the category prompt shows its error");
    }

    /// One key in the open prompt `open` with `buffer` typed and the cursor
    /// at its end, through the route the event loop takes: the `D` prompt's
    /// `due_prompt_key`, the others' `prompt_line_edit`.
    fn prompt_key(open: OpenPrompt, buffer: &mut String, cursor: &mut usize, key: KeyEvent) {
        if open.due {
            let mut items = vec![task("ship it", 0, 0)];
            assert_eq!(due_prompt_key(key, buffer, cursor, &mut items, 0, today()), DueKey::Typing);
        } else {
            assert!(prompt_line_edit(open, key, buffer, cursor).is_some(), "{key:?} edits the line");
        }
    }

    /// NZ-77a: every todoz prompt edits through `line_edit`: Ctrl+U empties
    /// the value, Ctrl+A then a character inserts at the start, and a
    /// Ctrl or Alt character that is not an editing key types nothing.
    #[test]
    fn every_prompt_edits_its_line_through_line_edit() {
        use crossterm::event::KeyModifiers;
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        for (open, _, title, _) in every_prompt() {
            let (mut buffer, mut cursor) = (String::from("call b\u{e5}nk"), "call b\u{e5}nk".len());
            prompt_key(open, &mut buffer, &mut cursor, ctrl('w'));
            assert_eq!((buffer.as_str(), cursor), ("call ", 5), "{title}: ctrl+w");
            prompt_key(open, &mut buffer, &mut cursor, ctrl('u'));
            assert_eq!((buffer.as_str(), cursor), ("", 0), "{title}: ctrl+u");

            let (mut buffer, mut cursor) = (String::from("\u{65e5}x"), "\u{65e5}x".len());
            prompt_key(open, &mut buffer, &mut cursor, ctrl('a'));
            prompt_key(open, &mut buffer, &mut cursor, KeyEvent::from(KeyCode::Char('>')));
            assert_eq!((buffer.as_str(), cursor), (">\u{65e5}x", 1), "{title}: ctrl+a then a char");

            for key in [ctrl('x'), KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT)] {
                let before = buffer.clone();
                if open.due {
                    prompt_key(open, &mut buffer, &mut cursor, key);
                } else {
                    assert_eq!(prompt_line_edit(open, key, &mut buffer, &mut cursor), None, "{title}");
                }
                assert_eq!(buffer, before, "{title}: {key:?} types nothing");
            }
        }
        let mut buffer = String::from("x");
        let mut cursor = 1;
        assert_eq!(prompt_line_edit(OpenPrompt::default(), ctrl('u'), &mut buffer, &mut cursor), None, "no prompt");
        let enter = KeyEvent::from(KeyCode::Enter);
        let edit = OpenPrompt { edit: true, ..OpenPrompt::default() };
        assert_eq!(prompt_line_edit(edit, enter, &mut buffer, &mut cursor), None, "enter stays with the prompt");
        assert_eq!(buffer, "x");
    }

    /// NZ-77: `d` asks in a popup naming the todo; `y` and Enter delete, `n`,
    /// Esc and any other key cancel.
    #[test]
    fn the_delete_popup_names_the_todo_and_only_y_confirms() {
        let item = task("call the bank", 0, 0);
        let popup = delete_popup(&item, DELETE_HINT);
        assert_eq!((popup.title, popup.body, popup.hint), ("delete?", "call the bank", DELETE_HINT));
        assert_eq!(delete_hint(0), DELETE_HINT);
        assert_eq!(delete_hint(1), format!("and its 1 subtask: {DELETE_HINT}"));
        assert_eq!(delete_hint(2), format!("and its 2 subtasks: {DELETE_HINT}"));
        assert!(confirms_delete(KeyCode::Char('y')));
        for no in [KeyCode::Char('n'), KeyCode::Esc, KeyCode::Enter, KeyCode::Char('Y'), KeyCode::Char('d')] {
            assert!(!confirms_delete(no), "{no:?}");
        }
    }

    /// NZ-77a: the delete popup counts subtasks the way `remove_task` removes
    /// them: deeper rows after the todo, up to a sibling or a header.
    #[test]
    fn the_delete_popup_counts_the_subtasks_remove_task_takes() {
        let items = vec![
            header("Work"),
            task("two", 0, 0),
            task("a", 1, 0),
            task("b", 2, 0),
            task("one", 0, 0),
            task("c", 1, 0),
            task("none", 0, 0),
            header("Home"),
            task("after header", 1, 0),
        ];
        for (idx, want, hint) in [
            (1, 2, "and its 2 subtasks: "),
            (4, 1, "and its 1 subtask: "),
            (6, 0, ""),
        ] {
            assert_eq!(subtask_count(&items, idx), want, "row {idx}");
            assert!(delete_hint(want).starts_with(hint), "row {idx}");
            let mut after = items.clone();
            todo::remove_task(&mut after, idx);
            assert_eq!(items.len() - after.len() - 1, want, "row {idx} matches remove_task");
        }
        assert_eq!(subtask_count(&items, 0), 0, "a header has none");
    }

    /// NZ-72: `e` edits in a popup titled `edit`, prefilled with the todo's
    /// text and the cursor at its end, with no validator colour.
    #[test]
    fn the_edit_popup_shows_the_todo_text_without_a_validator() {
        let code = Task { is_code_todo: true, ..task("fix it", 0, 0) };
        let items = vec![header("Work"), task("call the bank", 0, FLAG_PRIO), code];
        assert_eq!(edit_prefill(&items, 1).as_deref(), Some("call the bank"));
        for idx in [0, 2, 3] {
            assert_eq!(edit_prefill(&items, idx), None, "row {idx}");
        }
        let text = edit_prefill(&items, 1).unwrap();
        let popup = edit_popup(&text, text.len());
        assert_eq!((popup.title, popup.hint, popup.buffer, popup.cursor), ("edit", EDIT_HINT, "call the bank", 13));
        assert_eq!((popup.error, popup.color), (None, None));
    }

    #[test]
    fn due_input_color_is_green_when_enter_would_accept_red_when_not_none_when_empty() {
        for good in ["+1d", "2026-11-20", "clear", "CLEAR", "+2W", " +1w ", "+1m", "+1y"] {
            assert_eq!(due_input_color(good, today()), Some(theme::GREEN), "{good}");
        }
        for bad in ["=1d", "+1q", "friday", "+", "2026-11-2"] {
            assert_eq!(due_input_color(bad, today()), Some(theme::RED), "{bad}");
        }
        for empty in ["", "  "] {
            assert_eq!(due_input_color(empty, today()), None, "{empty:?}");
        }
    }

    #[test]
    fn due_prompt_esc_and_an_empty_value_change_nothing() {
        let mut items = vec![task("ship it", 0, 0)];
        items[0].due = NoteDate::parse("2026-10-20");
        assert_eq!(due_prompt(&mut items, 0, "\u{8}+3d", KeyCode::Esc), (DueKey::Closed, "- [ ] ship it @2026-10-20".into()));
        let erase = "\u{8}".repeat(10);
        assert_eq!(due_prompt(&mut items, 0, &format!("{erase}  "), KeyCode::Enter), (DueKey::Closed, "- [ ] ship it @2026-10-20".into()));
    }

    #[test]
    fn headers_and_code_todos_take_no_due_date() {
        assert!(takes_due(&task("ship it", 1, 0)));
        assert!(!takes_due(&header("s")));
        let code = code_todo("fix me", "/tmp/TODO.md");
        assert!(!takes_due(&code));
        let mut items = vec![header("s"), code];
        for idx in 0..items.len() {
            let mut buffer = String::from("2026-10-20");
            let mut cursor = buffer.len();
            assert_eq!(due_prompt_key(KeyCode::Enter, &mut buffer, &mut cursor, &mut items, idx, today()), DueKey::Closed);
            assert_eq!(items[idx].due, None);
        }
    }

    // --- Reload (`R` and the file-change probe) ---

    fn in_file(mut t: Task, source: &str, section: &str) -> Task {
        t.source = PathBuf::from(source);
        t.section = section.to_string();
        t
    }

    fn code_todo(text: &str, source: &str) -> Task {
        Task {
            is_code_todo: true,
            ..in_file(task(text, 0, 0), source, "code")
        }
    }

    #[test]
    fn probe_paths_are_the_distinct_todo_files_plus_the_categories_dir() {
        let items = vec![
            in_file(header("A"), "/n/TODO.md", "global"),
            in_file(task("one", 0, 0), "/n/TODO.md", "global"),
            in_file(task("two", 0, 0), "/n/TODO.md", "global"),
            // An empty category: only its header carries the path.
            in_file(header("WORK"), "/n/_todos/work/TODO.md", "work"),
            code_todo("main.rs:3 fix", "src/main.rs"),
        ];
        assert_eq!(
            probe_paths(&items, None),
            vec![PathBuf::from("/n/TODO.md"), PathBuf::from("/n/_todos/work/TODO.md")],
            "deduped, headers count, code TODOs are never probed"
        );
        let todos = PathBuf::from("/n/_todos");
        assert_eq!(
            probe_paths(&items, Some(&todos)),
            vec![
                PathBuf::from("/n/TODO.md"),
                PathBuf::from("/n/_todos"),
                PathBuf::from("/n/_todos/work/TODO.md"),
            ],
        );
    }

    #[test]
    fn probe_sees_a_changed_vanished_or_created_file_once() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.md");
        let b = dir.path().join("b.md");
        std::fs::write(&a, "- [ ] a\n").unwrap();
        let paths = vec![a.clone(), b.clone()];
        let first = probe_snapshot(&paths);
        assert!(!probe_changed(&first, &probe_snapshot(&paths)));

        std::fs::write(&b, "- [ ] b\n").unwrap();
        let created = probe_snapshot(&paths);
        assert!(probe_changed(&first, &created), "a file that appeared");
        assert!(!probe_changed(&created, &probe_snapshot(&paths)), "reported once");

        std::fs::remove_file(&a).unwrap();
        assert!(probe_changed(&created, &probe_snapshot(&paths)), "a file that vanished");

        let only_b = probe_snapshot(std::slice::from_ref(&b));
        assert!(!probe_changed(&only_b, &created), "a newly probed path is a baseline");
    }

    #[test]
    fn probe_runs_only_while_no_input_mode_is_open() {
        let none = InputFlags::default();
        assert!(probe_allowed(&none, false, false));
        assert!(
            probe_allowed(&InputFlags { focus_active: true, ..none }, false, false),
            "focus is a view, not an input mode"
        );
        let open = [
            InputFlags { confirm_quit: true, ..none },
            InputFlags { confirm_delete: true, ..none },
            InputFlags { flag_mode: true, ..none },
            InputFlags { search_mode: true, ..none },
            InputFlags { edit_mode: true, ..none },
            InputFlags { subtask_mode: true, ..none },
            InputFlags { picking_parent: true, ..none },
            InputFlags { category_mode: true, ..none },
            InputFlags { input_mode: true, ..none },
            InputFlags { vim_active: true, ..none },
        ];
        for flags in open {
            assert!(!probe_allowed(&flags, false, false), "{flags:?}");
        }
        assert!(!probe_allowed(&none, true, false), "help overlay open");
        assert!(!probe_allowed(&none, false, true), "mouse drag in progress");
    }

    #[test]
    fn single_board_reload_rereads_each_section_and_keeps_code_todos() {
        let code_header = Task {
            is_header: true,
            ..code_todo("code TODOs", "")
        };
        let items = [
            in_file(header("proj (local)"), "/p/TODO.md", "proj"),
            in_file(task("old", 0, 0), "/p/TODO.md", "proj"),
            code_header,
            code_todo("main.rs:3 fix", "src/main.rs"),
        ];
        let fresh = reload_sections(&items, |path, section| {
            assert_eq!((path, section), (Path::new("/p/TODO.md"), "proj"));
            vec![
                in_file(task("new one", 0, 0), "/p/TODO.md", "proj"),
                in_file(task("new two", 0, 0), "/p/TODO.md", "proj"),
            ]
        });
        let texts: Vec<&str> = fresh.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(texts, ["proj (local)", "new one", "new two", "code TODOs", "main.rs:3 fix"]);
    }

    #[test]
    fn reload_keeps_the_selected_task_by_source_and_text() {
        let old = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("x", 0, 0), "/a.md", "a"),
            in_file(task("y", 0, 0), "/a.md", "a"),
        ];
        // Someone added a row above `y`.
        let new = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("x", 0, 0), "/a.md", "a"),
            in_file(task("w", 0, 0), "/a.md", "a"),
            in_file(task("y", 0, 0), "/a.md", "a"),
        ];
        let new_vis = vec![0, 1, 2, 3];
        assert_eq!(keep_row(&old, Some(2), 2, &new, &new_vis), Some(3));
        // Same text in another file is a different task.
        let other = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("y", 0, 0), "/b.md", "b"),
        ];
        assert_eq!(keep_row(&old, Some(2), 2, &other, &[0, 1]), Some(1), "falls back");
    }

    #[test]
    fn reload_falls_back_to_the_nearest_visible_row_when_the_task_is_gone() {
        let old = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("x", 0, 0), "/a.md", "a"),
            in_file(task("y", 0, 0), "/a.md", "a"),
            in_file(task("z", 0, 0), "/a.md", "a"),
        ];
        let new = vec![in_file(header("A"), "/a.md", "a"), in_file(task("x", 0, 0), "/a.md", "a")];
        assert_eq!(keep_row(&old, Some(3), 3, &new, &[0, 1]), Some(1), "clamped to the last row");
        assert_eq!(keep_row(&old, Some(1), 1, &new, &[0, 1]), Some(1));
        assert_eq!(keep_row(&old, Some(2), 2, &[], &[]), None, "empty board");
        assert_eq!(keep_row(&[], None, 0, &new, &[0, 1]), Some(0));
    }

    #[test]
    fn reload_saves_dirty_edits_first_and_keeps_view_state() {
        let mut items = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("parent", 0, 0), "/a.md", "a"),
            in_file(task("kid", 1, 0), "/a.md", "a"),
            in_file(header("B"), "/b.md", "b"),
            in_file(task("b1", 0, 0), "/b.md", "b"),
        ];
        items[1].has_subtasks = true;
        items[1].collapsed = true;
        items[3].collapsed = true;
        let mut dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let mut state = ListState::default();
        state.select(Some(2)); // visible: A, parent, B -> B
        let mut pre_focus = vec![(0, false), (3, false)];
        let mut saved: Vec<PathBuf> = Vec::new();

        // The fresh board gained a row in A, so B moved down one; the
        // loader's own fold state (all open) must not win.
        let fresh = {
            let mut f = items.clone();
            f.insert(3, in_file(task("new", 0, 0), "/a.md", "a"));
            for t in &mut f {
                t.collapsed = false;
            }
            f
        };
        let result = reload_board(
            &mut items,
            &mut dirty,
            &mut state,
            &mut pre_focus,
            "",
            |_, d| {
                saved.extend(d.iter().cloned());
                Ok(())
            },
            |_| fresh,
        );
        assert_eq!(result, Ok(()));
        assert_eq!(saved, vec![PathBuf::from("/a.md")], "the dirty file is saved first");
        assert!(dirty.is_empty(), "memory matches disk after the reload");
        assert_eq!(items.len(), 6);
        assert!(items[1].collapsed, "the parent stays folded");
        assert!(items[4].is_header && items[4].collapsed, "B stays folded");
        assert_eq!(compute_visible(&items, ""), vec![0, 1, 3, 4]);
        assert_eq!(state.selected(), Some(3), "still on B");
        assert_eq!(pre_focus, vec![(0, false), (4, false)], "focus restore follows B");
    }

    #[test]
    fn reload_does_not_run_when_the_save_fails() {
        let mut items = vec![in_file(header("A"), "/a.md", "a"), in_file(task("x", 0, 0), "/a.md", "a")];
        let before = items.clone();
        let mut dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let mut state = ListState::default();
        state.select(Some(1));
        let result = reload_board(
            &mut items,
            &mut dirty,
            &mut state,
            &mut Vec::new(),
            "",
            |_, _| Err(std::io::Error::other("disk full")),
            |_| panic!("must not reload after a failed save"),
        );
        let err = result.unwrap_err();
        assert!(err.contains("disk full") && err.contains("not reloaded"), "{err}");
        assert_eq!(dirty.len(), 1, "the edits stay pending");
        assert_eq!(items.iter().map(|t| &t.text).collect::<Vec<_>>(), before.iter().map(|t| &t.text).collect::<Vec<_>>());
        assert_eq!(state.selected(), Some(1));
    }

    #[test]
    fn reload_with_nothing_dirty_does_not_save() {
        let mut items = vec![in_file(header("A"), "/a.md", "a")];
        let result = reload_board(
            &mut items,
            &mut HashSet::new(),
            &mut ListState::default(),
            &mut Vec::new(),
            "",
            |_, _| panic!("nothing to save"),
            |old| old.to_vec(),
        );
        assert_eq!(result, Ok(()));
    }

    fn at(secs: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(secs))
    }

    fn snap(entries: &[(&str, Option<SystemTime>)]) -> ProbeSnapshot {
        entries.iter().map(|&(p, t)| (PathBuf::from(p), t)).collect()
    }

    #[test]
    fn a_changed_dirty_file_holds_the_reload_and_is_reported_once() {
        let mut last = snap(&[("/a.md", at(1)), ("/b.md", at(1))]);
        let dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let mut held = HashSet::new();

        let reading = snap(&[("/a.md", at(2)), ("/b.md", at(1))]);
        assert_eq!(
            probe_step(&mut last, reading.clone(), &dirty, &mut held),
            ProbeStep::Hold(vec![PathBuf::from("/a.md")]),
            "no save, no reload: the outside edit and the unsaved one both survive"
        );
        assert_eq!(last[Path::new("/a.md")], at(2), "the held path's change is taken in");
        assert_eq!(
            probe_step(&mut last, reading, &dirty, &mut held),
            ProbeStep::Unchanged,
            "the next probe does not report it again"
        );
        let later = snap(&[("/a.md", at(3)), ("/b.md", at(1))]);
        assert_eq!(
            probe_step(&mut last, later, &dirty, &mut held),
            ProbeStep::Hold(vec![PathBuf::from("/a.md")]),
            "a later change to the same file is noticed"
        );
    }

    #[test]
    fn a_clean_change_never_auto_saves_over_a_held_file() {
        let mut last = snap(&[("/a.md", at(1)), ("/b.md", at(1))]);
        let dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let mut held = HashSet::new();
        probe_step(&mut last, snap(&[("/a.md", at(2)), ("/b.md", at(1))]), &dirty, &mut held);

        // b changes; reloading would save a over its outside edit.
        let reading = snap(&[("/a.md", at(2)), ("/b.md", at(2))]);
        assert_eq!(probe_step(&mut last, reading, &dirty, &mut held), ProbeStep::Hold(vec![]));
        assert_eq!(last[Path::new("/b.md")], at(1), "b stays pending for the reload `R` does");
    }

    #[test]
    fn a_changed_clean_file_reloads_and_stays_pending_until_the_reload_succeeds() {
        let mut last = snap(&[("/a.md", at(1)), ("/b.md", at(1))]);
        let dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let mut held = HashSet::new();
        let reading = snap(&[("/a.md", at(1)), ("/b.md", at(2)), ("/new.md", at(5))]);

        assert_eq!(probe_step(&mut last, reading.clone(), &dirty, &mut held), ProbeStep::Reload);
        assert_eq!(last[Path::new("/b.md")], at(1), "not taken in before the reload");
        assert_eq!(last[Path::new("/new.md")], at(5), "a newly probed path is a baseline");
        // The save failed, so the caller did not refresh: the next probe retries.
        assert_eq!(probe_step(&mut last, reading, &dirty, &mut held), ProbeStep::Reload);
        assert!(held.is_empty());
    }

    #[test]
    fn an_unchanged_reading_is_quiet() {
        let mut last = snap(&[("/a.md", at(1)), ("/gone.md", None)]);
        let reading = snap(&[("/a.md", at(1)), ("/gone.md", None)]);
        let dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        assert_eq!(
            probe_step(&mut last, reading, &dirty, &mut HashSet::new()),
            ProbeStep::Unchanged
        );
    }

    #[test]
    fn the_hold_message_names_the_files_and_the_way_out() {
        let msg = held_message(&[PathBuf::from("/x/TODO.md")]);
        assert_eq!(msg, "/x/TODO.md changed on disk, unsaved edits here: R to save and reload");
    }

    #[test]
    fn reload_key_is_listed_for_the_board() {
        let r = TODO_KEYS.iter().find(|k| k.key == "R").expect("R in TODO_KEYS");
        assert_eq!(r.group, Group::View);
        assert_eq!(r.modes, BOARD);
    }

    #[test]
    fn sync_key_is_r_listed_once_for_the_board_and_in_its_help() {
        assert_eq!(SYNC_KEY, 'r');
        let sync = SYNC_KEY.to_string();
        let rows: Vec<usize> = (0..TODO_KEYS.len()).filter(|&i| TODO_KEYS[i].key == sync).collect();
        assert_eq!(rows.len(), 1);
        let s = &TODO_KEYS[rows[0]];
        assert_eq!((s.group, s.modes, s.slot), (Group::View, BOARD, Slot::HelpOnly));
        assert!(s.help.starts_with("sync the vault now"), "{}", s.help);
        assert!(help::rows(TODO_KEYS).contains(&help::Row::Key(rows[0])));
        assert!(!TODO_KEYS.iter().any(|k| k.key == "g"), "g is unbound");
    }

    #[test]
    fn choosing_a_parent_steps_over_unfit_rows_and_nests_on_enter() {
        let mut items = nested_board();
        let visible = compute_visible(&items, "");
        let mut state = ListState::default();
        let roots = [5];
        let start = open_parent_pick(&items, &visible, &roots, 5).unwrap();
        assert_eq!(start, Some(3), "over the grandchild, which is too deep");
        state.select(start);
        let press = |code, items: &mut Vec<Task>, state: &mut ListState| {
            parent_pick_key(code, items, state, &roots, "")
        };
        assert_eq!(press(KeyCode::Char('x'), &mut items, &mut state), ParentPick::Open);
        assert_eq!(press(KeyCode::Char('k'), &mut items, &mut state), ParentPick::Open);
        assert_eq!(state.selected(), Some(2));
        assert_eq!(press(KeyCode::Enter, &mut items, &mut state), ParentPick::Nested(3));
        assert_eq!((items[3].text.as_str(), items[3].depth), ("last", 2));
        assert_eq!(items[2].state, CheckState::Unchecked, "a done parent reopens");
    }

    #[test]
    fn esc_while_choosing_a_parent_changes_nothing() {
        let mut items = nested_board();
        let before: Vec<_> = items.iter().map(|t| (t.text.clone(), t.depth)).collect();
        let mut state = ListState::default();
        state.select(Some(1));
        assert_eq!(parent_pick_key(KeyCode::Esc, &mut items, &mut state, &[5], ""), ParentPick::Cancelled);
        assert_eq!(items.iter().map(|t| (t.text.clone(), t.depth)).collect::<Vec<_>>(), before);
        let visible = compute_visible(&items, "");
        assert_eq!(open_parent_pick(&items, &visible, &[1], 1), Err(todo_arrange::NO_PARENT));
        assert_eq!(open_parent_pick(&items, &visible, &[], 0), Ok(None));
    }

    #[test]
    fn the_sync_saves_dirty_edits_first_and_the_save_is_not_an_outside_change() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.md");
        std::fs::write(&a, "# TODO\n").unwrap();
        let items = vec![in_file(header("A"), a.to_str().unwrap(), "a")];
        let mut probe = probe_snapshot(&[a.clone()]);
        let mut dirty: HashSet<PathBuf> = [a.clone()].into_iter().collect();
        let mut held: HashSet<PathBuf> = [a.clone()].into_iter().collect();
        let mut saved = Vec::new();

        let result = save_before_sync(&items, &mut dirty, &mut held, &mut probe, |_, d| {
            saved.extend(d.iter().cloned());
            let file = std::fs::File::options().write(true).open(&a)?;
            file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(42))
        });

        assert_eq!(result, Ok(()));
        assert_eq!(saved, vec![a.clone()]);
        assert!(dirty.is_empty() && held.is_empty());
        let reading = probe_snapshot(&[a.clone()]);
        assert!(!probe_changed(&probe, &reading), "our own save does not reload");
    }

    #[test]
    fn quit_after_a_sync_that_pulled_over_unsaved_edits_goes_back_to_the_board() {
        let dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let base = snap(&[("/a.md", at(1)), ("/b.md", at(1))]);
        let pulled_a = snap(&[("/a.md", at(2))]);

        // The sync moved HEAD and A, edited here, changed on disk: hold.
        let mut probe = base.clone();
        let mut held = HashSet::new();
        assert_eq!(
            pulled_over_edits(true, &mut probe, pulled_a.clone(), &dirty, &mut held),
            vec![PathBuf::from("/a.md")]
        );
        assert!(held.contains(Path::new("/a.md")));
        assert_eq!(probe[Path::new("/a.md")], at(2), "a second quit saves over it, knowingly");
        assert!(
            pulled_over_edits(true, &mut probe, pulled_a.clone(), &dirty, &mut held).is_empty(),
            "reported once"
        );

        // HEAD did not move: an outside change is NZ-42's business, not quit's.
        let mut probe = base.clone();
        assert!(pulled_over_edits(false, &mut probe, pulled_a, &dirty, &mut HashSet::new()).is_empty());
        assert_eq!(probe, base);

        // The pull left A alone: quit goes ahead.
        let mut probe = base.clone();
        let same = snap(&[("/a.md", at(1))]);
        assert!(pulled_over_edits(true, &mut probe, same, &dirty, &mut HashSet::new()).is_empty());

        // Only a clean file changed: nothing unsaved is at risk.
        let mut probe = base.clone();
        let pulled_b = snap(&[("/a.md", at(1)), ("/b.md", at(2))]);
        assert!(pulled_over_edits(true, &mut probe, pulled_b, &dirty, &mut HashSet::new()).is_empty());
    }

    #[test]
    fn a_failed_save_starts_no_sync_and_keeps_the_edits_dirty() {
        let mut dirty: HashSet<PathBuf> = [PathBuf::from("/a.md")].into_iter().collect();
        let result = save_before_sync(
            &[],
            &mut dirty,
            &mut HashSet::new(),
            &mut ProbeSnapshot::new(),
            |_, _| Err(std::io::Error::other("disk full")),
        );
        let err = result.unwrap_err();
        assert!(err.contains("disk full") && err.contains("not synced"), "{err}");
        assert_eq!(dirty.len(), 1);
        let nothing = save_before_sync(
            &[],
            &mut HashSet::new(),
            &mut HashSet::new(),
            &mut ProbeSnapshot::new(),
            |_, _| panic!("nothing to save"),
        );
        assert_eq!(nothing, Ok(()));
    }

    // --- Preview pane ---

    /// A `TODO.md` with headings, prose, blank lines, nested todos, a loose
    /// list, a due date and tags: every case the line search must survive.
    const PREVIEW_FILE: &str = "# TODO\n\
        \n\
        Some prose about the list.\n\
        \n\
        ## Work\n\
        \n\
        - [ ] write the report @2026-11-02\n\
        \x20 - [x] gather numbers\n\
        \x20 - [ ] draft\n\
        \x20\x20\x20\x20- [/] intro #prio\n\
        - [ ] call the venue\n\
        \n\
        ## Home\n\
        \n\
        - [ ] fix the tap\n\
        \n\
        - [ ] water the plants\n";

    fn line_text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn the_preview_opens_at_start_from_120_columns() {
        for width in [0u16, 44, 45, 80, 119] {
            let panes = panes_at_start(width);
            assert!(panes.folded, "width {width}");
            assert_eq!(panes.focus, Pane::List);
        }
        for width in [120u16, 121, 200] {
            let panes = panes_at_start(width);
            assert!(!panes.folded, "width {width}");
            assert_eq!(panes.focus, Pane::List);
            assert_eq!(panes.split, panes::DEFAULT_SPLIT);
        }
    }

    #[test]
    fn p_is_refused_when_too_narrow_and_toggles_the_fold_otherwise() {
        for folded in [false, true] {
            let mut panes = Panes { folded, ..Panes::default() };
            panes.fit(44);
            let before = panes;
            assert_eq!(toggle_preview(&mut panes, 44), Err(TOO_NARROW));
            assert_eq!(panes, before, "a refused p changes nothing");
        }
        assert_eq!(TOO_NARROW, "too narrow for a preview");
        let mut panes = Panes::default();
        assert_eq!(toggle_preview(&mut panes, 45), Ok(()));
        assert!(panes.folded);
        assert_eq!(toggle_preview(&mut panes, 45), Ok(()));
        assert!(!panes.folded);
        // Folding the focused preview hands focus back to the list.
        panes.focus(Pane::Preview);
        assert_eq!(toggle_preview(&mut panes, 120), Ok(()));
        assert!(panes.folded && panes.focus == Pane::List);
    }

    #[test]
    fn source_ordinal_counts_the_todos_before_it_in_the_same_file() {
        let items = vec![
            in_file(header("A"), "/a.md", "a"),
            in_file(task("one", 0, 0), "/a.md", "a"),
            in_file(task("one.one", 1, 0), "/a.md", "a"),
            in_file(header("B"), "/b.md", "b"),
            in_file(task("two", 0, 0), "/b.md", "b"),
            in_file(task("three", 0, 0), "/a.md", "a"),
        ];
        let ordinals: Vec<Option<usize>> = (0..items.len()).map(|i| source_ordinal(&items, i)).collect();
        assert_eq!(ordinals, vec![None, Some(0), Some(1), None, Some(0), Some(2)]);
        assert_eq!(source_ordinal(&items, 99), None);
    }

    #[test]
    fn task_line_finds_each_todo_as_the_board_loads_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TODO.md");
        std::fs::write(&path, PREVIEW_FILE).unwrap();
        let items = todo::load_single_todo(&path, "s");
        assert_eq!(items.len(), 7);
        let source: Vec<&str> = PREVIEW_FILE.lines().collect();
        let mut found = Vec::new();
        for (idx, item) in items.iter().enumerate() {
            let ordinal = source_ordinal(&items, idx).unwrap();
            let line = task_line(PREVIEW_FILE, ordinal, &item.text, item.depth).unwrap();
            assert!(source[line].contains(&item.text), "{:?} on {:?}", item.text, source[line]);
            found.push(line);
        }
        assert_eq!(found, vec![6, 7, 8, 9, 10, 14, 16]);
    }

    #[test]
    fn task_line_falls_back_to_the_text_when_the_order_changed_here() {
        // "call the venue" moved to the top here, not saved: the board's
        // ordinal 0 is now "call the venue", whose file line is 10.
        assert_eq!(task_line(PREVIEW_FILE, 0, "call the venue", 0), Some(10));
        assert_eq!(task_line(PREVIEW_FILE, 6, "write the report", 0), Some(6));
        // Depth counts: "draft" is a subtask.
        assert_eq!(task_line(PREVIEW_FILE, 2, "draft", 0), None);
        // Added or edited here and not saved: no line.
        assert_eq!(task_line(PREVIEW_FILE, 3, "not in the file", 0), None);
        assert_eq!(task_line("", 0, "x", 0), None);
        // A repeated text picks the copy nearest the ordinal.
        let twice = "- [ ] a\n- [ ] dup\n- [ ] b\n- [ ] dup\n";
        assert_eq!(task_line(twice, 3, "dup", 0), Some(3));
        assert_eq!(task_line(twice, 0, "dup", 0), Some(1));
    }

    #[test]
    fn the_highlight_lands_on_the_todo_rows_and_the_render_is_unchanged() {
        let width = 40;
        let plain: Vec<String> =
            super::super::markdown::render_markdown(PREVIEW_FILE, width).iter().map(line_text).collect();
        let checkbox_lines = [6usize, 7, 8, 9, 10, 14, 16];
        let texts = ["write the report", "gather numbers", "draft", "intro", "call the venue", "fix the tap", "water the plants"];
        for (line, text) in checkbox_lines.into_iter().zip(texts) {
            let view = render_task_file(PREVIEW_FILE, Some(line), width);
            let shown: Vec<String> = view.lines.iter().map(line_text).collect();
            // Same rows as rendering the file alone, apart from the padding
            // of the highlighted rows, and no mark left anywhere.
            assert_eq!(shown.len(), plain.len(), "line {line}");
            for (a, b) in shown.iter().zip(&plain) {
                assert_eq!(a.trim_end(), b.trim_end(), "line {line}");
                assert!(!a.contains(TASK_MARK));
            }
            let rows = view.task_rows.clone().unwrap_or_else(|| panic!("line {line} not found"));
            assert_eq!(rows.len(), 1, "line {line}");
            assert!(shown[rows.start].contains(text), "line {line}: {:?}", shown[rows.start]);
            // Highlighted across the width; no other row is.
            for (at, l) in view.lines.iter().enumerate() {
                let lit = l.style == Style::default().patch(theme::selected_row());
                assert_eq!(lit, rows.contains(&at), "line {line}, row {at}");
                if lit {
                    assert_eq!(l.width(), usize::from(width));
                }
            }
        }
    }

    #[test]
    fn emphasis_next_to_the_mark_never_changes_what_the_pane_draws() {
        let width = 40;
        let cases = [
            ("# TODO\n\n- [ ] first\n- [ ] _urgent_ call _now_\n- [ ] last\n", 3, "urgent"),
            ("# TODO\n\n- [ ] first\n- [ ] check the **API.**\n- [ ] last\n", 3, "API."),
            ("# TODO\n\n- [ ] first\n- [ ] say *\"quoted\"*\n- [ ] last\n", 3, "quoted"),
            ("# TODO\n\n- [ ] first\n- [ ] two rows\\\n  here\n- [ ] last\n", 3, "two rows"),
        ];
        for (content, line, text) in cases {
            let plain = super::super::markdown::render_markdown(content, width);
            let view = render_task_file(content, Some(line), width);
            let shown: Vec<String> = view.lines.iter().map(|l| line_text(l).trim_end().to_string()).collect();
            let expected: Vec<String> = plain.iter().map(|l| line_text(l).trim_end().to_string()).collect();
            assert_eq!(shown, expected, "{content:?}");
            // The marked render differs here, so nothing is lit and the
            // lines are exactly the plain ones, styles included.
            assert!(view.task_rows.is_none(), "{content:?}");
            assert_eq!(view.lines, plain, "{content:?}");
            // The pane still scrolls to the todo's row.
            let scroll = view.scroll_rows.clone().unwrap_or_else(|| panic!("{content:?}: no scroll row"));
            assert!(shown[scroll.start].contains(text), "{content:?}: {:?}", shown[scroll.start]);
        }
        // Emphasis away from the marks still lights the row.
        let content = "# TODO\n\n- [ ] call the _venue_ today\n- [ ] check **API** docs\n";
        for (line, text) in [(2, "venue"), (3, "API")] {
            let view = render_task_file(content, Some(line), width);
            let rows = view.task_rows.clone().unwrap_or_else(|| panic!("line {line} not lit"));
            assert!(line_text(&view.lines[rows.start]).contains(text));
            assert!(!line_text(&view.lines[rows.start]).contains('_') && !line_text(&view.lines[rows.start]).contains('*'));
        }
    }

    #[test]
    fn a_prefix_render_would_miss_the_row_in_a_loose_list() {
        // Why the rows are found by marking the line, not by rendering the
        // text above it and counting: a blank line later in a list makes
        // the whole list loose, which spaces out its earlier items too.
        let content = "- [ ] one\n- [ ] two\n\n- [ ] three\n";
        let prefix_rows = super::super::markdown::render_markdown("- [ ] one\n", 40).len();
        let view = render_task_file(content, Some(1), 40);
        let rows = view.task_rows.unwrap();
        assert!(line_text(&view.lines[rows.start]).contains("two"));
        assert_ne!(rows.start, prefix_rows, "the prefix count happens to agree; the test no longer shows why");
    }

    #[test]
    fn a_wrapped_todo_is_lit_on_every_row() {
        let content = "# TODO\n\n- [ ] a todo long enough to wrap over several rows here\n- [ ] next\n";
        let view = render_task_file(content, Some(2), 20);
        let rows = view.task_rows.clone().unwrap();
        assert!(rows.len() > 1, "{rows:?}");
        assert!(!line_text(&view.lines[rows.end]).contains("long"));
        for at in rows {
            assert_eq!(view.lines[at].style, Style::default().patch(theme::selected_row()));
        }
    }

    #[test]
    fn a_header_or_an_unmatched_todo_shows_the_file_with_nothing_lit() {
        for line in [None, Some(0), Some(99)] {
            let view = render_task_file(PREVIEW_FILE, line, 40);
            assert!(view.task_rows.is_none(), "{line:?}");
            assert!(!view.lines.is_empty());
        }
        // A file already holding the mark is shown, unlit.
        let marked = format!("- [ ] a{TASK_MARK}b\n");
        assert!(render_task_file(&marked, Some(0), 40).task_rows.is_none());
    }

    #[test]
    fn a_missing_or_unreadable_file_shows_one_line_and_no_panic() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("TODO.md");
        let view = load_pane_view(&missing, None, 40);
        assert_eq!(view.lines.len(), 1);
        assert!(line_text(&view.lines[0]).contains("does not exist yet"));
        let task = PreviewTask { ordinal: 0, text: "x".into(), depth: 0 };
        // A directory cannot be read as a file.
        let view = load_pane_view(dir.path(), Some(&task), 40);
        assert_eq!(view.lines.len(), 1);
        assert!(line_text(&view.lines[0]).starts_with("cannot read "), "{:?}", line_text(&view.lines[0]));
        assert!(view.task_rows.is_none());
    }

    #[test]
    fn the_preview_builds_once_per_key_and_reads_a_code_todo_file_again_after_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "old\n").unwrap();
        let mut code = in_file(task("old", 0, 0), path.to_str().unwrap(), "code");
        code.is_code_todo = true;
        let items = vec![code];
        let mut preview = TodoPreview::default();
        let shown = |preview: &mut TodoPreview, generation| {
            let (view, fresh) = preview.view(preview_key(&items, 0, 40, generation, Scope::Public), &items);
            (view.lines.iter().map(line_text).collect::<String>(), fresh)
        };
        let (text, fresh) = shown(&mut preview, 0);
        assert!(text.contains("old") && fresh);
        std::fs::write(&path, "new\n").unwrap();
        let (text, fresh) = shown(&mut preview, 0);
        assert!(text.contains("old") && !fresh, "a redraw does not read the file");
        let (text, fresh) = shown(&mut preview, 1);
        assert!(text.contains("new") && fresh, "a reload does");
        let (view, fresh) = preview.view(None, &items);
        assert!(view.lines.is_empty() && fresh);
    }

    #[test]
    fn the_preview_card_follows_the_boards_edits_not_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TODO.md");
        std::fs::write(&path, "- [ ] ship it\n").unwrap();
        let mut items = vec![in_file(task("ship it", 0, 0), path.to_str().unwrap(), "s")];
        let mut preview = TodoPreview::default();
        let mut shown = |items: &[Task]| {
            let (view, fresh) = preview.view(preview_key(items, 0, 40, 0, Scope::Public), items);
            (view.lines.iter().map(line_text).collect::<String>(), fresh, view.task_rows.clone())
        };
        let (text, fresh, rows) = shown(&items);
        assert!(text.contains(&format!("{} ship it", todo_card::OPEN)) && fresh, "{text}");
        assert!(rows.is_some(), "the todo is lit");
        assert!(!shown(&items).1, "a redraw builds nothing");

        items[0].state = CheckState::Checked;
        let (text, fresh, rows) = shown(&items);
        assert!(fresh && text.contains(&format!("{} ship it", todo_card::DONE)), "the check shows: {text}");
        assert!(rows.is_some(), "the checked todo stays lit");
        items[0].state = CheckState::Half;
        assert!(shown(&items).0.contains(&format!("{} ship it", todo_card::ALMOST)), "almost shows too");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "- [ ] ship it\n", "nothing is written");
    }

    #[test]
    fn the_preview_scrolls_the_todo_into_view() {
        assert_eq!(scroll_to_task(None, 20), 0);
        assert_eq!(scroll_to_task(Some(&(5..6)), 20), 0);
        assert_eq!(scroll_to_task(Some(&(19..20)), 20), 0);
        assert_eq!(scroll_to_task(Some(&(20..21)), 20), 14);
        assert_eq!(scroll_to_task(Some(&(100..102)), 30), 90);
        assert_eq!(scroll_to_task(Some(&(3..40)), 30), 0);
        assert_eq!(scrolled(5, 3, 6), 6);
        assert_eq!(scrolled(5, -9, 6), 0);
        assert_eq!(preview_page(20), 19);
        assert_eq!(preview_page(0), 1);
    }

    #[test]
    fn with_the_preview_focused_j_k_and_pages_scroll_and_row_keys_are_inert() {
        assert_eq!(preview_focus_key(KeyCode::Char('j'), 9), PreviewFocusKey::Scroll(1));
        assert_eq!(preview_focus_key(KeyCode::Up, 9), PreviewFocusKey::Scroll(-1));
        assert_eq!(preview_focus_key(KeyCode::PageDown, 9), PreviewFocusKey::Scroll(9));
        assert_eq!(preview_focus_key(KeyCode::PageUp, 9), PreviewFocusKey::Scroll(-9));
        for code in [KeyCode::Char('x'), KeyCode::Char(' '), KeyCode::Enter, KeyCode::Char('h'), KeyCode::Right] {
            assert_eq!(preview_focus_key(code, 9), PreviewFocusKey::Inert, "{code:?}");
        }
        for code in [KeyCode::Char('q'), KeyCode::Char('2'), KeyCode::Tab, KeyCode::Char('p'), KeyCode::Char('?')] {
            assert_eq!(preview_focus_key(code, 9), PreviewFocusKey::Pass, "{code:?}");
        }
    }

    #[test]
    fn the_pane_keys_are_listed_once_and_shown_while_the_preview_is_open() {
        for k in ["p", "1/2", "tab", "</>", "=", "PgDn/PgUp", "drag grip"] {
            let rows: Vec<&KeyHint> = TODO_KEYS.iter().filter(|h| h.key == k).collect();
            assert_eq!(rows.len(), 1, "{k}");
            assert_eq!(rows[0].slot, Slot::HelpOnly, "{k} stays out of the folded footer");
        }
        let shown = |keys: &[KeyHint]| -> Vec<&'static str> {
            footer::select(keys, Mode::Normal, &[], 300).left.iter().map(|&(i, _)| keys[i].key).collect()
        };
        let folded = todo_keys(false, Pane::List);
        assert_eq!(shown(&folded), shown(TODO_KEYS));
        let open = todo_keys(true, Pane::List);
        assert_eq!(
            shown(&open),
            vec!["x", "n", "e", "t", "s", "S", "m", "d", "a", "/", "f", "v", "p", "1/2", "tab", "</>", "=", "?"]
        );
        // The pane keys drop first.
        assert_eq!(shown_at(&open, 80), shown_at(TODO_KEYS, 80));
        let focused = todo_keys(true, Pane::Preview);
        assert_eq!(shown(&focused), vec!["j/k", "PgDn/PgUp", "p", "2", "1/tab", "?"]);
        // Prompt footers are untouched, and every table has the same rows.
        for keys in [&folded, &open, &focused] {
            assert_eq!(keys.len(), TODO_KEYS.len());
            assert_eq!(footer::select(keys, Mode::Filter, &[], 300).left, footer::select(TODO_KEYS, Mode::Filter, &[], 300).left);
            assert!(footer::select(keys, Mode::Normal, &[], 300).quit.is_some());
        }
    }

    fn shown_at(keys: &[KeyHint], width: usize) -> Vec<&'static str> {
        footer::select(keys, Mode::Normal, &[], width).left.iter().map(|&(i, _)| keys[i].key).collect()
    }

    #[test]
    fn the_due_title_shows_the_date_red_when_overdue() {
        let today = chrono::NaiveDate::from_ymd_opt(2026, 10, 27).unwrap();
        assert!(due_title(None, today).is_none());
        let date = |s: &str| NoteDate::parse(s).unwrap();
        let soon = due_title(Some(date("2026-10-28")), today).unwrap();
        assert_eq!(line_text(&soon), " due 2026-10-28 ");
        assert_eq!(soon.spans[1].style.fg, Some(theme::NEUTRAL_SUFFIX));
        let late = due_title(Some(date("2026-10-26T14:00")), today).unwrap();
        assert_eq!(line_text(&late), " due 2026-10-26 14:00 ");
        assert_eq!(late.spans[1].style.fg, Some(theme::RED));
        let today_due = due_title(Some(date("2026-10-27")), today).unwrap();
        assert_eq!(today_due.spans[1].style.fg, Some(theme::NEUTRAL_SUFFIX));
    }

    /// `y` + `code` on `items[row]` with a clipboard that keeps what it
    /// got: the footer message and the copies.
    fn yank_on(
        code: KeyCode,
        items: &[Task],
        row: usize,
        dirty: &HashSet<PathBuf>,
    ) -> (Option<String>, Vec<String>) {
        let mut written = Vec::new();
        let message = yank_row(code, items, Some(row), dirty, &mut |text: &str| {
            written.push(text.to_string());
            Ok(())
        });
        (message, written)
    }

    #[test]
    fn yy_on_a_section_header_copies_its_todo_md_as_on_disk_or_as_saved_when_edited() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TODO.md");
        let on_disk = "# TODO\n\nsome prose the save drops\n\n- [ ] call the bank\n";
        std::fs::write(&path, on_disk).unwrap();
        let file = path.to_str().unwrap();
        let mut items = vec![
            in_file(header("WORK"), file, "work"),
            in_file(task("call the bank", 0, 0), file, "work"),
        ];
        let clean = HashSet::new();
        let (message, written) = yank_on(KeyCode::Char('y'), &items, 0, &clean);
        assert_eq!(written, [on_disk]);
        assert_eq!(message.as_deref(), Some("copied 1 todo"));

        items[1].text = "call the bank today".to_string();
        let dirty = HashSet::from([path.clone()]);
        let (_, written) = yank_on(KeyCode::Char('y'), &items, 0, &dirty);
        assert_eq!(written, ["# TODO\n\n- [ ] call the bank today\n"], "unsaved edits as the save writes them");
    }

    #[test]
    fn yy_on_a_section_header_counts_its_files_task_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("TODO.md");
        std::fs::write(&path, "# TODO\n").unwrap();
        let file = path.to_str().unwrap();
        let items = vec![
            in_file(header("WORK"), file, "work"),
            in_file(task("one", 0, 0), file, "work"),
            in_file(task("child", 1, 0), file, "work"),
            in_file(header("HOME"), "/n/home/TODO.md", "home"),
            in_file(task("solo", 0, 0), "/n/home/TODO.md", "home"),
            in_file(header("EMPTY"), "/n/empty/TODO.md", "empty"),
        ];
        let dirty = HashSet::from([path.clone()]);
        let (message, _) = yank_on(KeyCode::Char('y'), &items, 0, &dirty);
        assert_eq!(message.as_deref(), Some("copied 2 todos"), "subtasks count, the header does not");
        let dirty = HashSet::from([PathBuf::from("/n/home/TODO.md")]);
        let (message, _) = yank_on(KeyCode::Char('y'), &items, 3, &dirty);
        assert_eq!(message.as_deref(), Some("copied 1 todo"));
        let dirty = HashSet::from([PathBuf::from("/n/empty/TODO.md")]);
        let (message, _) = yank_on(KeyCode::Char('y'), &items, 5, &dirty);
        assert_eq!(message.as_deref(), Some("copied 0 todos"));
    }

    #[test]
    fn yy_on_a_todo_copies_its_line_as_the_save_writes_it() {
        let mut t = task("call the bank", 0, FLAG_PRIO | FLAG_BLOCKED);
        t.due = NoteDate::parse("2026-10-20");
        t.state = CheckState::Half;
        let items = vec![header("WORK"), t];
        let (message, written) = yank_on(KeyCode::Char('y'), &items, 1, &HashSet::new());
        assert_eq!(written, ["- [/] call the bank @2026-10-20 #prio #blocked"]);
        assert_eq!(message.as_deref(), Some("copied 1 todo"));
    }

    #[test]
    fn yy_on_a_subtask_keeps_its_indent() {
        let mut parent = task("parent", 0, 0);
        parent.has_subtasks = true;
        let items = vec![header("WORK"), parent, task("child", 1, 0), task("grandchild", 2, FLAG_IMPORTANT)];
        let (message, written) = yank_on(KeyCode::Char('y'), &items, 2, &HashSet::new());
        assert_eq!(written, ["  - [ ] child"]);
        assert_eq!(message.as_deref(), Some("copied 1 subtask"));
        let (message, written) = yank_on(KeyCode::Char('y'), &items, 3, &HashSet::new());
        assert_eq!(written, ["    - [ ] grandchild #important"]);
        assert_eq!(message.as_deref(), Some("copied 1 subtask"));
    }

    #[test]
    fn a_code_todo_copies_its_source_line_and_yp_its_source_file() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("x.rs");
        std::fs::write(&source, "fn main() {\n    // TODO: fix the fleet\n}\n").unwrap();
        let items = vec![
            Task { is_code_todo: true, source: PathBuf::new(), ..header("CODE") },
            code_todo("x.rs:2 fix the fleet", source.to_str().unwrap()),
        ];
        let (message, written) = yank_on(KeyCode::Char('y'), &items, 1, &HashSet::new());
        assert_eq!(written, ["    // TODO: fix the fleet"]);
        assert_eq!(message.as_deref(), Some("copied 1 code todo"));
        let (message, written) = yank_on(KeyCode::Char('p'), &items, 1, &HashSet::new());
        assert_eq!(written, [source.to_string_lossy().into_owned()]);
        assert_eq!(message.as_deref(), Some("copied path"));
        // The code section's header has no file behind it.
        for code in [KeyCode::Char('y'), KeyCode::Char('p')] {
            let (message, written) = yank_on(code, &items, 0, &HashSet::new());
            assert!(written.is_empty());
            assert_eq!(message.as_deref(), Some("nothing to copy here"));
        }
    }

    #[test]
    #[serial_test::serial]
    fn yp_copies_the_absolute_path_of_the_rows_todo_md() {
        let items = vec![
            in_file(header("WORK"), "/n/_todos/work/TODO.md", "work"),
            in_file(task("one", 0, 0), "/n/_todos/work/TODO.md", "work"),
            in_file(task("two", 0, 0), "rel/TODO.md", "rel"),
        ];
        for row in [0, 1] {
            let (message, written) = yank_on(KeyCode::Char('p'), &items, row, &HashSet::new());
            assert_eq!(written, ["/n/_todos/work/TODO.md"], "row {row}");
            assert_eq!(message.as_deref(), Some("copied path"));
        }
        let (_, written) = yank_on(KeyCode::Char('p'), &items, 2, &HashSet::new());
        let want = std::env::current_dir().unwrap().join("rel/TODO.md");
        assert_eq!(written, [want.to_string_lossy().into_owned()], "a relative path is made absolute");
        // Any other key after `y` copies nothing.
        let (message, written) = yank_on(KeyCode::Char('j'), &items, 1, &HashSet::new());
        assert_eq!((message, written.len()), (None, 0));
    }

    #[test]
    fn yy_sweeps_from_the_left_yp_from_the_right_and_a_failed_copy_does_not_flash() {
        let t0 = Instant::now();
        let mid = t0 + crate::tui::yank::YANK_SWEEP / 2;
        let items = vec![header("WORK"), task("one", 0, 0)];
        let dirty = HashSet::new();
        for (code, from_right) in [(KeyCode::Char('y'), false), (KeyCode::Char('p'), true)] {
            let mut status = Notice::default();
            let mut flash = YankFlash::default();
            finish_yank(code, &items, Some(1), &dirty, (&mut status, &mut flash), &mut |_: &str| Ok(()), t0);
            assert_eq!(flash.sweep(mid), Some(crate::tui::yank::Sweep { reached: 0.5, from_right }), "{code:?}");
            assert!(status.as_deref().is_some_and(|m| m.starts_with("copied")));
        }

        let mut status = Notice::default();
        let mut flash = YankFlash::default();
        let mut fail = |_: &str| anyhow::bail!("no clipboard");
        finish_yank(KeyCode::Char('y'), &items, Some(1), &dirty, (&mut status, &mut flash), &mut fail, t0);
        assert_eq!(status.as_deref(), Some("copy failed: no clipboard"));
        assert!(!status.expire(t0 + super::super::notice::EXPIRY * 10), "the error stays");
        assert_eq!(flash.sweep(mid), None, "no flash");
        assert_eq!(flash.row_style(mid), theme::selected_row());
        assert!(!flash.tick(mid), "nothing to redraw");
    }

    #[test]
    fn the_sweep_covers_every_line_of_a_wrapped_cursor_row_below_the_offset() {
        // Rows 2, 1 and 3 lines tall, scrolled past the first, cursor on the
        // last: it starts one line down and is cut at the area's bottom.
        let area = Rect::new(2, 1, 10, 3);
        let heights = [2, 1, 3];
        let mut state = ListState::default().with_offset(1);
        state.select(Some(2));
        assert_eq!(cursor_row_rect(area, &state, &heights), Some(Rect::new(2, 2, 10, 2)));
        state.select(Some(1));
        assert_eq!(cursor_row_rect(area, &state, &heights), Some(Rect::new(2, 1, 10, 1)));
        state.select(Some(0));
        assert_eq!(cursor_row_rect(area, &state, &heights), None, "above the offset");
        state.select(None);
        assert_eq!(cursor_row_rect(area, &state, &heights), None);

        let mut buf = Buffer::empty(Rect::new(0, 0, 14, 5));
        let sweep = crate::tui::yank::Sweep { reached: 0.5, from_right: false };
        paint_sweep_over(&mut buf, Rect::new(2, 2, 10, 2), sweep);
        let yanked = |x: u16, y: u16| buf[(x, y)].style().bg == theme::yanked_row().bg;
        for y in [2, 3] {
            assert!((2..7).all(|x| yanked(x, y)), "line {y}: the left half");
            assert!(!(7..12).any(|x| yanked(x, y)), "line {y}: not the right half");
        }
        assert!(!(0..14).any(|x| yanked(x, 1) || yanked(x, 4)), "other lines untouched");
    }
}
