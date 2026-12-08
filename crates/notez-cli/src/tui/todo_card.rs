//! The todo board preview's card: one `TODO.md` drawn from the board's own
//! rows, so an edit shows the moment it happens. A scope chip and the
//! file's name, a progress bar, a legend of the counts, then the todos as
//! a tree with state glyphs, titles in their tag's colour, and due pills.
//! Right of the legend, a meter named after the main task under the cursor
//! shows that task's progress.
//!
//! Progress rolls up (see [`weighted`]): a main task is the mean of its
//! subtasks, and a subtask with subtasks of its own is the mean of those,
//! so it weighs the same as a plain subtask.

use std::ops::Range;
use std::path::Path;

use chrono::{Datelike, NaiveDate};
use notez_core::core::{NoteDate, Scope};
use notez_core::tags::FLAG_DEFS;
use notez_core::todo::{CheckState, Task};
use ratatui::prelude::*;

use super::theme;

/// Nerd Font (Font Awesome) state glyphs: open ring, half disc, check.
pub(super) const OPEN: &str = "\u{f10c}";
pub(super) const ALMOST: &str = "\u{f042}";
pub(super) const DONE: &str = "\u{f058}";
const CALENDAR: &str = "\u{f073}";

/// The row the progress bar sits on: after the chip and one blank row.
pub(super) const BAR_ROW: usize = 2;

/// The row of the legend and the task meter: right under the bar.
pub(super) const LEGEND_ROW: usize = BAR_ROW + 1;
/// The rows the preview pins to the top: chip, blank, bar, legend, blank.
pub(super) const HEADER_ROWS: usize = LEGEND_ROW + 2;
/// The fewest cells the task meter draws; with less room the legend drops
/// its words, and then the meter goes.
const METER_MIN_CELLS: usize = 6;
/// The most columns of the task's title the meter is labelled with.
const METER_LABEL_COLS: usize = 20;

/// The task meter: the rolled-up shares of the main task the selected
/// todo is in, and that task's title in its colour as the label.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Meter {
    pub(super) shares: (f64, f64),
    pub(super) label: String,
    pub(super) color: Color,
}

/// A file's top-level todos by state, for the legend, and the file's
/// rolled-up done and almost shares, for the bar.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Progress {
    pub(super) done: usize,
    pub(super) almost: usize,
    pub(super) total: usize,
    shares: (f64, f64),
}

impl Progress {
    /// The done and almost shares of the file, each 0..=1: the mean of
    /// its main tasks' [`weighted`] shares.
    pub(super) fn shares(self) -> (f64, f64) {
        self.shares
    }
}

/// The done and almost shares (each 0..=1) of the todo at `tasks[at]`,
/// rolled up. A todo without subtasks counts whole: done, almost or open.
/// A todo with subtasks is the mean of its direct subtasks, each worked
/// out the same way, so a subtask's own subtasks split that subtask's
/// share between them. Almost shows on the bar but adds nothing to done.
pub(super) fn weighted(tasks: &[&Task], at: usize) -> (f64, f64) {
    let depth = tasks[at].depth;
    let under = tasks[at + 1..]
        .iter()
        .take_while(|t| t.depth > depth)
        .count();
    let Some(child_depth) = tasks[at + 1..at + 1 + under].iter().map(|t| t.depth).min() else {
        return match tasks[at].state {
            CheckState::Checked => (1.0, 0.0),
            CheckState::Half => (0.0, 1.0),
            CheckState::Unchecked => (0.0, 0.0),
        };
    };
    let children: Vec<usize> = (at + 1..at + 1 + under)
        .filter(|&j| tasks[j].depth == child_depth)
        .collect();
    let n = children.len() as f64;
    children.iter().fold((0.0, 0.0), |(d, a), &c| {
        let (cd, ca) = weighted(tasks, c);
        (d + cd / n, a + ca / n)
    })
}

/// A small bar `cells` wide filled to `shares` (done in a teal-to-green
/// ramp, then almost in yellow, the rest a thin track) and the done
/// percent, ` 62%`.
pub(super) fn mini_bar(shares: (f64, f64), cells: usize) -> Vec<Span<'static>> {
    let done_end = shares.0 * cells as f64;
    let almost_end = (shares.0 + shares.1) * cells as f64;
    let mut spans: Vec<Span<'static>> = (0..cells)
        .map(|i| {
            let center = i as f64 + 0.5;
            let along = i as f64 / cells.max(2).saturating_sub(1) as f64;
            let (glyph, color) = if center <= done_end {
                ("━", theme::mix(theme::TEAL, theme::GREEN, along))
            } else if center <= almost_end {
                ("━", theme::YELLOW)
            } else {
                ("─", theme::SURFACE)
            };
            Span::styled(glyph, Style::default().fg(color))
        })
        .collect();
    let percent = percent(shares.0);
    let color = if percent == 100 {
        theme::GREEN
    } else {
        theme::SUBTEXT
    };
    spans.push(Span::styled(
        format!("{percent:>4}%"),
        Style::default().fg(color).add_modifier(Modifier::BOLD),
    ));
    spans
}

/// The card's lines, the selected todo's rows in them, the counts the bar
/// on [`BAR_ROW`] draws in `accent`, and the meter on [`LEGEND_ROW`]: the
/// main task the selected todo is in, when it has subtasks.
#[derive(Debug)]
pub(super) struct Card {
    pub(super) lines: Vec<Line<'static>>,
    pub(super) task_rows: Option<Range<usize>>,
    pub(super) progress: Progress,
    pub(super) accent: Color,
    pub(super) meter: Option<Meter>,
}

/// The card for `source` from the board's `items`, `width` columns wide,
/// with the `selected`-th todo of the file (see `source_ordinal`) lit.
/// `scope` colours the chip and the tree; `today` colours due pills.
pub(super) fn render(
    items: &[Task],
    source: &Path,
    selected: Option<usize>,
    scope: Scope,
    width: u16,
    today: NaiveDate,
) -> Card {
    let accent = theme::scope_color(scope);
    let width = usize::from(width).max(8);
    let tasks: Vec<&Task> = items
        .iter()
        .filter(|t| !t.is_header && !t.is_code_todo && t.source == source)
        .collect();
    let mut progress = Progress::default();
    let mains: Vec<usize> = (0..tasks.len())
        .filter(|&at| tasks[at].depth == 0)
        .collect();
    for &at in &mains {
        progress.total += 1;
        match tasks[at].state {
            CheckState::Checked => progress.done += 1,
            CheckState::Half => progress.almost += 1,
            CheckState::Unchecked => {}
        }
        let (d, a) = weighted(&tasks, at);
        let n = mains.len() as f64;
        progress.shares = (progress.shares.0 + d / n, progress.shares.1 + a / n);
    }

    let header = items.iter().find(|t| t.is_header && t.source == source);
    let suffix = format!(" ({})", scope.label());
    let title = header
        .map(|h| h.text.strip_suffix(&suffix).unwrap_or(&h.text).to_string())
        .unwrap_or_default();

    let mut lines = vec![
        Line::from(vec![
            Span::styled(
                format!(" {} ", scope.label()),
                Style::default()
                    .fg(theme::BASE)
                    .bg(accent)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::raw("  "),
            Span::styled(
                title,
                Style::default().fg(accent).add_modifier(Modifier::BOLD),
            ),
        ]),
        Line::default(),
        bar_line(width, (0.0, 0.0), progress, accent),
        legend_line(progress, None, width),
        Line::default(),
    ];

    if tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "No todos here yet. Press n to add one.",
            Style::default().fg(theme::OVERLAY),
        )));
        return Card {
            lines,
            task_rows: None,
            progress,
            accent,
            meter: None,
        };
    }

    // The tree follows the board's folds: a folded parent's subtasks are
    // not drawn, and it counts them instead. Progress still counts them.
    let mut shown: Vec<usize> = Vec::with_capacity(tasks.len());
    let mut at = 0;
    while at < tasks.len() {
        shown.push(at);
        let skip = if tasks[at].collapsed {
            descendant_count(&tasks, at)
        } else {
            0
        };
        at += 1 + skip;
    }
    let drawn: Vec<&Task> = shown.iter().map(|&at| tasks[at]).collect();

    let wire = Style::default().fg(theme::mix(theme::BASE, accent, 0.55));
    let mut task_rows = None;
    for (row, (&at, task)) in shown.iter().zip(&drawn).enumerate() {
        let depth = usize::from(task.depth);
        let continues = |level: usize| has_later_sibling(&drawn, row, level);
        let has_child = drawn
            .get(row + 1)
            .is_some_and(|next| usize::from(next.depth) > depth);
        let hidden = if task.collapsed {
            descendant_count(&tasks, at)
        } else {
            0
        };

        let mut first = Vec::new();
        let mut rest = Vec::new();
        for level in 1..depth {
            let bar = if continues(level) { "│  " } else { "   " };
            first.push(Span::styled(bar, wire));
            rest.push(Span::styled(bar, wire));
        }
        if depth > 0 {
            let last = !continues(depth);
            first.push(Span::styled(if last { "╰─ " } else { "├─ " }, wire));
            rest.push(Span::styled(if last { "   " } else { "│  " }, wire));
        }
        let (glyph, glyph_color, text_style) = state_look(task.state, depth);
        first.push(Span::styled(glyph, Style::default().fg(glyph_color)));
        first.push(Span::raw(" "));
        rest.push(Span::styled(if has_child { "│ " } else { "  " }, wire));

        let start = lines.len();
        let mut tokens = tokens(task, text_style, today);
        if hidden > 0 {
            tokens.push(Span::styled(
                format!("+{hidden}"),
                Style::default().fg(theme::PEACH),
            ));
        }
        lines.extend(wrap(first, rest, tokens, width));
        if selected == Some(at) {
            task_rows = Some(start..lines.len());
        }
    }
    // The meter follows the main task the selected todo sits in.
    let main = selected
        .filter(|&at| at < tasks.len())
        .and_then(|at| (0..=at).rev().find(|&j| tasks[j].depth == 0));
    let meter = main
        .filter(|&m| tasks.get(m + 1).is_some_and(|next| next.depth > 0))
        .map(|m| Meter {
            shares: weighted(&tasks, m),
            label: tasks[m].text.clone(),
            color: title_color(tasks[m]).unwrap_or(theme::SUBTEXT),
        });
    lines[LEGEND_ROW] = legend_line(progress, meter.as_ref(), width);
    Card {
        lines,
        task_rows,
        progress,
        accent,
        meter,
    }
}

/// The glyph, its colour and the text style for a todo in `state` at
/// `depth`. Open rings shade deeper with depth, as the board's brackets.
fn state_look(state: CheckState, depth: usize) -> (&'static str, Color, Style) {
    match state {
        CheckState::Checked => (
            DONE,
            theme::GREEN,
            Style::default()
                .fg(theme::OVERLAY)
                .add_modifier(Modifier::CROSSED_OUT),
        ),
        CheckState::Half => (ALMOST, theme::YELLOW, Style::default().fg(theme::SUBTEXT)),
        CheckState::Unchecked => {
            let ring = match depth {
                0 => theme::SAPPHIRE,
                1 => Color::Rgb(86, 169, 206),
                _ => Color::Rgb(56, 139, 176),
            };
            (OPEN, ring, Style::default().fg(theme::TEXT))
        }
    }
}

/// How many todos sit under `tasks[at]`, at any depth.
fn descendant_count(tasks: &[&Task], at: usize) -> usize {
    let depth = tasks[at].depth;
    tasks[at + 1..]
        .iter()
        .take_while(|t| t.depth > depth)
        .count()
}

/// True when a todo at `level` follows `at` before the tree climbs above
/// `level`: the connector at that level continues down past `at`.
fn has_later_sibling(tasks: &[&Task], at: usize, level: usize) -> bool {
    for t in &tasks[at + 1..] {
        let depth = usize::from(t.depth);
        if depth < level {
            return false;
        }
        if depth == level {
            return true;
        }
    }
    false
}

/// The colour of a todo's first tag (tags in [`FLAG_DEFS`] order) while it
/// is not done: the hue of its title. `None` without a tag or once done.
fn title_color(task: &Task) -> Option<Color> {
    if task.state == CheckState::Checked {
        return None;
    }
    let first = FLAG_DEFS.iter().position(|def| task.flags & def.bit != 0)?;
    Some(theme::FLAG_COLORS[first])
}

/// The todo's text as words in `style`, hued in its first tag's colour
/// while it is not done (tags in [`FLAG_DEFS`] order), then its due pill.
/// Each is one unbreakable token.
fn tokens(task: &Task, style: Style, today: NaiveDate) -> Vec<Span<'static>> {
    let style = match title_color(task) {
        Some(hue) => style.fg(hue),
        None => style,
    };
    let mut out: Vec<Span<'static>> = task
        .text
        .split_whitespace()
        .map(|w| Span::styled(w.to_string(), style))
        .collect();
    if let Some(due) = task.due {
        out.push(due_pill(due, today, task.state == CheckState::Checked));
    }
    out
}

/// A due date as a pill: red when overdue, peach when due today, quiet
/// peach on grey later or once done. The grey is a shade lighter than the
/// selected row, so the pill still reads as a pill on it.
fn due_pill(due: NoteDate, today: NaiveDate, done: bool) -> Span<'static> {
    let date = if due.date.year() == today.year() {
        due.date.format("%b %-d").to_string()
    } else {
        due.date.format("%Y-%m-%d").to_string()
    };
    let time = due
        .time
        .map(|t| t.format(" %H:%M").to_string())
        .unwrap_or_default();
    let text = format!(" {CALENDAR} {date}{time} ");
    let style = if done || due.date > today {
        Style::default().fg(theme::PEACH).bg(theme::SURFACE)
    } else if due.date == today {
        Style::default()
            .fg(theme::BASE)
            .bg(theme::PEACH)
            .add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme::BASE)
            .bg(theme::RED)
            .add_modifier(Modifier::BOLD)
    };
    Span::styled(text, style)
}

/// `text` split where it has filled `cols` display columns: the part that
/// fits, at least one character, and the rest.
fn split_at_cols(text: &str, cols: usize) -> (String, String) {
    let mut used = 0;
    let mut at = text.len();
    for (i, c) in text.char_indices() {
        let w = Span::raw(c.to_string()).width();
        if i > 0 && used + w > cols {
            at = i;
            break;
        }
        used += w;
    }
    (text[..at].to_string(), text[at..].to_string())
}

/// The done share as a whole percent. Only a finished bar reads 100: a
/// share just short of whole rounds down to 99.
fn percent(done: f64) -> u32 {
    if done >= 1.0 - 1e-9 {
        100
    } else {
        ((done * 100.0).round() as u32).min(99)
    }
}

/// Lay `tokens` out `width` columns wide, one space apart: the first line
/// after `first`, the others after `rest`. A token wider than a line is
/// split over lines, so a line never overflows and no text is lost.
fn wrap(
    first: Vec<Span<'static>>,
    rest: Vec<Span<'static>>,
    tokens: Vec<Span<'static>>,
    width: usize,
) -> Vec<Line<'static>> {
    let indent = |spans: &[Span]| spans.iter().map(Span::width).sum::<usize>();
    let mut lines = Vec::new();
    let mut spans = first;
    let mut used = indent(&spans);
    let mut empty = true;
    for token in tokens {
        let w = token.width();
        if !empty && used + 1 + w > width {
            lines.push(Line::from(std::mem::replace(&mut spans, rest.clone())));
            used = indent(&rest);
            empty = true;
        }
        if !empty {
            spans.push(Span::raw(" "));
            used += 1;
        }
        // A token wider than a whole line runs on over the next lines.
        let mut token = token;
        while token.width() > width.saturating_sub(used) {
            let (head, tail) = split_at_cols(&token.content, width.saturating_sub(used).max(1));
            spans.push(Span::styled(head, token.style));
            lines.push(Line::from(std::mem::replace(&mut spans, rest.clone())));
            used = indent(&rest);
            token = Span::styled(tail, token.style);
        }
        used += token.width();
        spans.push(token);
        empty = false;
    }
    lines.push(Line::from(spans));
    lines
}

/// The legend row `width` columns wide: the legend, then the task meter
/// (its shares animated by the caller) under the task's title, stretched
/// over the rest of the row. A long title is cut to
/// [`METER_LABEL_COLS`], and further while the bar would have fewer than
/// [`METER_MIN_CELLS`]. When even a bare bar does not fit, the legend drops
/// its words; when that still leaves too little, the meter goes. With no
/// meter, the legend alone.
pub(super) fn legend_line(
    progress: Progress,
    meter: Option<&Meter>,
    width: usize,
) -> Line<'static> {
    let Some(meter) = meter else {
        return legend(progress, true);
    };
    const GAP: usize = 3;
    // The meter's percent: a space and `100%`.
    const PERCENT_COLS: usize = 5;
    for words in [true, false] {
        let mut line = legend(progress, words);
        let room = width.saturating_sub(line.width() + GAP + PERCENT_COLS);
        if room < METER_MIN_CELLS {
            continue;
        }
        // The title takes what the shortest bar leaves, and a space.
        let label = fit_label(
            &meter.label,
            METER_LABEL_COLS
                .min(room - METER_MIN_CELLS)
                .saturating_sub(1),
        );
        let label_cols = if label.is_empty() {
            0
        } else {
            Span::raw(label.as_str()).width() + 1
        };
        line.spans.push(Span::raw(" ".repeat(GAP)));
        if !label.is_empty() {
            line.spans.push(Span::styled(
                format!("{label} "),
                Style::default().fg(meter.color),
            ));
        }
        line.spans.extend(mini_bar(meter.shares, room - label_cols));
        return line;
    }
    legend(progress, true)
}

/// `text` in at most `cols` columns: whole when it fits, else cut with an
/// ellipsis, and empty when not even two columns are free.
fn fit_label(text: &str, cols: usize) -> String {
    if Span::raw(text).width() <= cols {
        return text.to_string();
    }
    if cols < 2 {
        return String::new();
    }
    let (head, _) = split_at_cols(text, cols - 1);
    format!("{}\u{2026}", head.trim_end())
}

/// The legend under the bar: each state's glyph and count in its colour,
/// a zero count dimmed, and with `words` each state's name.
fn legend(progress: Progress, words: bool) -> Line<'static> {
    let open = progress.total - progress.done - progress.almost;
    let mut spans = Vec::new();
    for (glyph, count, word, color) in [
        (OPEN, open, "open", theme::SAPPHIRE),
        (ALMOST, progress.almost, "almost", theme::YELLOW),
        (DONE, progress.done, "done", theme::GREEN),
    ] {
        let color = if count == 0 { theme::SURFACE2 } else { color };
        if !spans.is_empty() {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(
            format!("{glyph} {count}"),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        if words {
            spans.push(Span::styled(
                format!(" {word}"),
                Style::default().fg(theme::mix(theme::BASE, color, 0.7)),
            ));
        }
    }
    Line::from(spans)
}

/// The progress bar `width` columns wide, filled to `shares` (done, then
/// almost; animated by the caller): done in a teal-to-green ramp, almost
/// in yellow, the rest a thin track, then the done share in percent.
pub(super) fn bar_line(
    width: usize,
    shares: (f64, f64),
    progress: Progress,
    accent: Color,
) -> Line<'static> {
    let label = if progress.total == 0 {
        "   -".to_string()
    } else {
        format!("{:>4}", format!("{}%", percent(shares.0)))
    };
    let cells = width.saturating_sub(label.chars().count() + 1).max(1);
    let done_end = shares.0 * cells as f64;
    let almost_end = (shares.0 + shares.1) * cells as f64;
    let mut spans = Vec::with_capacity(cells + 2);
    for i in 0..cells {
        let center = i as f64 + 0.5;
        let along = i as f64 / cells.max(2).saturating_sub(1) as f64;
        let (glyph, color) = if center <= done_end {
            ("━", theme::mix(accent, theme::GREEN, along))
        } else if center <= almost_end {
            ("━", theme::YELLOW)
        } else {
            ("─", theme::SURFACE)
        };
        spans.push(Span::styled(glyph, Style::default().fg(color)));
    }
    spans.push(Span::raw(" "));
    spans.push(Span::styled(
        label,
        Style::default()
            .fg(theme::SUBTEXT)
            .add_modifier(Modifier::BOLD),
    ));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn todo(text: &str, depth: u8, state: CheckState) -> Task {
        Task {
            text: text.to_string(),
            state,
            source: PathBuf::from("/p/TODO.md"),
            section: "public".to_string(),
            is_header: false,
            depth,
            has_subtasks: false,
            collapsed: false,
            is_code_todo: false,
            flags: 0,
            due: None,
        }
    }

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 8).unwrap()
    }

    #[test]
    fn the_card_counts_top_level_todos_and_draws_the_tree() {
        let mut header = todo("proj (public)", 0, CheckState::Unchecked);
        header.is_header = true;
        let items = vec![
            header,
            todo("ship", 0, CheckState::Checked),
            todo("notes", 0, CheckState::Half),
            todo("one", 1, CheckState::Unchecked),
            todo("two", 1, CheckState::Checked),
            todo("later", 0, CheckState::Unchecked),
        ];
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(3),
            Scope::Public,
            40,
            today(),
        );
        let p = card.progress;
        assert_eq!((p.done, p.almost, p.total), (1, 1, 3));
        // ship 100%, notes 50% (one of two subtasks), later 0%.
        assert_eq!(p.shares(), (0.5, 0.0));
        assert_eq!(text(&card.lines[0]), " public   proj");
        let rows: Vec<String> = card.lines[HEADER_ROWS..].iter().map(text).collect();
        assert_eq!(
            rows,
            [
                format!("{DONE} ship"),
                format!("{ALMOST} notes"),
                format!("├─ {OPEN} one"),
                format!("╰─ {DONE} two"),
                format!("{OPEN} later"),
            ]
        );
        // The cursor is on "one", so the meter shows "notes": one of two.
        let meter = card.meter.clone().unwrap();
        assert_eq!((meter.shares, meter.label.as_str()), ((0.5, 0.0), "notes"));
        let legend = text(&card.lines[LEGEND_ROW]);
        assert!(
            !legend.contains("open") && legend.contains(" notes "),
            "at 40 columns the words go first, and the meter is named: {legend}"
        );
        assert!(legend.ends_with("  50%"), "{legend}");
        assert_eq!(legend.chars().count(), 40, "the meter fills the row");
        let cells = |l: &str| l.chars().filter(|&c| c == '━' || c == '─').count();
        let at = |w| {
            text(
                &render(
                    &items,
                    Path::new("/p/TODO.md"),
                    Some(3),
                    Scope::Public,
                    w,
                    today(),
                )
                .lines[LEGEND_ROW],
            )
        };
        let (wide, wider) = (at(70), at(100));
        assert!(
            wide.contains("1 open"),
            "room for both keeps the words: {wide}"
        );
        assert_eq!((wide.chars().count(), wider.chars().count()), (70, 100));
        assert_eq!(
            cells(&wider),
            cells(&wide) + 30,
            "a wider pane makes a longer meter"
        );
        assert_eq!(card.task_rows, Some(8..9));
    }

    #[test]
    fn a_folded_parent_hides_its_subtasks_and_counts_them() {
        let mut items = vec![
            todo("main", 0, CheckState::Half),
            todo("a", 1, CheckState::Checked),
            todo("a1", 2, CheckState::Checked),
            todo("b", 1, CheckState::Unchecked),
            todo("next", 0, CheckState::Unchecked),
        ];
        items[0].collapsed = true;
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(4),
            Scope::Public,
            60,
            today(),
        );
        let rows: Vec<String> = card.lines[HEADER_ROWS..].iter().map(text).collect();
        assert_eq!(rows, [format!("{ALMOST} main +3"), format!("{OPEN} next")]);
        assert_eq!(
            card.task_rows,
            Some(HEADER_ROWS + 1..HEADER_ROWS + 2),
            "the cursor's row is found past the fold"
        );

        items[0].collapsed = false;
        items[1].collapsed = true;
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(0),
            Scope::Public,
            60,
            today(),
        );
        let rows: Vec<String> = card.lines[HEADER_ROWS..].iter().map(text).collect();
        assert_eq!(rows[1], format!("├─ {DONE} a +1"), "a folded subtask too");
        assert_eq!(rows[2], format!("╰─ {OPEN} b"));
        assert_eq!(
            card.meter.map(|m| m.shares),
            Some((0.5, 0.0)),
            "hidden todos still count"
        );
    }

    #[test]
    fn a_long_todo_wraps_under_its_text_and_keeps_the_wire() {
        let items = vec![
            todo(
                "parent with a rather long text that wraps",
                0,
                CheckState::Unchecked,
            ),
            todo("child", 1, CheckState::Unchecked),
        ];
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(0),
            Scope::Personal,
            20,
            today(),
        );
        let rows: Vec<String> = card.lines[HEADER_ROWS..].iter().map(text).collect();
        assert!(rows.len() > 2, "{rows:?}");
        assert!(
            rows[1].starts_with("│ "),
            "the wire runs down to the child: {rows:?}"
        );
        assert!(rows.iter().all(|r| r.chars().count() <= 20), "{rows:?}");
        assert_eq!(card.task_rows.map(|r| r.len()), Some(rows.len() - 1));
    }

    #[test]
    fn a_tag_hues_the_title_and_the_due_pill_follows_it() {
        let mut t = todo("pay", 0, CheckState::Unchecked);
        t.flags = FLAG_DEFS[1].bit | FLAG_DEFS[3].bit;
        t.due = Some(NoteDate {
            date: NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
            time: None,
        });
        let mut done = t.clone();
        done.state = CheckState::Checked;
        let card = render(
            &[t, done],
            Path::new("/p/TODO.md"),
            None,
            Scope::Public,
            60,
            today(),
        );
        let row = &card.lines[HEADER_ROWS];
        assert_eq!(
            text(row),
            format!("{OPEN} pay  {CALENDAR} Dec 1 "),
            "no tag labels"
        );
        assert_eq!(
            row.spans[2].style.fg,
            Some(theme::FLAG_COLORS[1]),
            "the first tag hues the title"
        );
        assert_eq!(
            row.spans.last().unwrap().style.bg,
            Some(theme::RED),
            "overdue"
        );
        let done_row = &card.lines[HEADER_ROWS + 1];
        assert_eq!(
            done_row.spans[2].style.fg,
            Some(theme::OVERLAY),
            "a done title is not hued"
        );
    }

    #[test]
    fn progress_rolls_up_through_each_subtask() {
        // Four subtasks are 25% each. The third has four sub-subtasks, two
        // of them done, so it adds half its 25%.
        let items = vec![
            todo("main", 0, CheckState::Half),
            todo("a", 1, CheckState::Checked),
            todo("b", 1, CheckState::Unchecked),
            todo("c", 1, CheckState::Half),
            todo("c1", 2, CheckState::Checked),
            todo("c2", 2, CheckState::Checked),
            todo("c3", 2, CheckState::Unchecked),
            todo("c4", 2, CheckState::Half),
            todo("d", 1, CheckState::Half),
            todo("other", 0, CheckState::Checked),
        ];
        let tasks: Vec<&Task> = items.iter().collect();
        let (done, almost) = weighted(&tasks, 0);
        assert!((done - 0.375).abs() < 1e-9, "{done}");
        assert!(
            (almost - (0.25 / 4.0 + 0.25)).abs() < 1e-9,
            "c4 and d are almost: {almost}"
        );
        assert_eq!(weighted(&tasks, 3), (0.5, 0.25), "c alone");

        // On a sub-subtask, the meter still shows its main task.
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(5),
            Scope::Public,
            60,
            today(),
        );
        assert!(text(&card.lines[LEGEND_ROW]).ends_with("  38%"));
        assert!(
            (card.progress.shares().0 - (0.375 + 1.0) / 2.0).abs() < 1e-9,
            "the file is the mean of its main tasks"
        );
        let leaf = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(9),
            Scope::Public,
            60,
            today(),
        );
        assert_eq!(
            leaf.meter, None,
            "a main task without subtasks has no meter"
        );
        assert!(
            text(&leaf.lines[LEGEND_ROW]).ends_with("done"),
            "the legend stands alone"
        );
    }

    #[test]
    fn the_meter_is_named_after_its_task_in_the_tasks_colour() {
        let mut main = todo(
            "a main task with quite a long title to cut",
            0,
            CheckState::Unchecked,
        );
        main.flags = FLAG_DEFS[1].bit;
        let items = vec![main, todo("sub", 1, CheckState::Checked)];
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            Some(1),
            Scope::Public,
            80,
            today(),
        );
        let legend = &card.lines[LEGEND_ROW];
        let label = legend
            .spans
            .iter()
            .find(|s| s.content.starts_with("a main"))
            .unwrap();
        assert_eq!(label.style.fg, Some(theme::FLAG_COLORS[1]));
        assert!(label.content.ends_with("\u{2026} "), "{:?}", label.content);
        assert!(label.content.chars().count() <= METER_LABEL_COLS + 1);
        assert_eq!(legend.width(), 80, "the bar takes the rest of the row");
        assert!(text(legend).ends_with("100%"));
        assert_eq!(fit_label("abc", 1), "", "no room, no label");
    }

    #[test]
    fn a_word_longer_than_the_line_is_split_not_cut() {
        let url = "https://example.com/a/very/long/path/that/does/not/fit/on/one/line";
        let items = vec![todo(&format!("see {url} now"), 0, CheckState::Unchecked)];
        let card = render(
            &items,
            Path::new("/p/TODO.md"),
            None,
            Scope::Public,
            24,
            today(),
        );
        let rows: Vec<String> = card.lines[HEADER_ROWS..].iter().map(text).collect();
        assert!(rows.iter().all(|r| r.chars().count() <= 24), "{rows:?}");
        let joined: String = rows
            .iter()
            .map(|r| r.trim_start_matches([' ', '\u{f10c}']))
            .collect();
        assert!(joined.contains(url), "no character is lost: {rows:?}");
        assert!(rows.last().unwrap().ends_with("now"), "{rows:?}");
    }

    #[test]
    fn only_a_finished_bar_reads_100_percent() {
        let label = |done: f64| text(&Line::from(mini_bar((done, 0.0), 10)));
        assert!(label(0.996).ends_with(" 99%"), "{}", label(0.996));
        assert!(label(1.0).ends_with("100%"));
        assert!(
            label(1.0 / 3.0 * 3.0).ends_with("100%"),
            "a sum of thirds still finishes"
        );
        let p = Progress {
            total: 1,
            ..Progress::default()
        };
        assert!(text(&bar_line(30, (0.999, 0.0), p, theme::TEAL)).ends_with(" 99%"));
    }

    #[test]
    fn an_empty_file_says_how_to_start() {
        let card = render(
            &[],
            Path::new("/p/TODO.md"),
            None,
            Scope::Local,
            40,
            today(),
        );
        assert!(text(card.lines.last().unwrap()).contains("Press n"));
        assert_eq!(card.progress.shares(), (0.0, 0.0));
    }

    #[test]
    fn the_bar_fills_to_its_shares_and_fits_the_width() {
        let progress = Progress {
            done: 1,
            almost: 1,
            total: 4,
            ..Progress::default()
        };
        let line = bar_line(30, (0.25, 0.25), progress, theme::TEAL);
        assert_eq!(line.width(), 30);
        let full = line.spans.iter().filter(|s| s.content == "━").count();
        let cells = line
            .spans
            .iter()
            .filter(|s| s.content == "━" || s.content == "─")
            .count();
        // Half the cells, give or take the one the boundary sits on.
        assert!(full.abs_diff(cells / 2) <= 1, "{full} of {cells}");
        assert!(text(&line).ends_with("25%"));
    }
}
