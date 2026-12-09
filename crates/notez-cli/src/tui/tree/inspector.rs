//! The inspector: a few rows of details about the row under the cursor (or
//! the file being edited), docked at the bottom of the file pane. `i` shows
//! or hides it, and it hides on its own when the pane is too short.
//!
//! A file shows its section-relative path, section root, type, size with
//! line and word counts, modified time, note dates and tags. A folder
//! shows its path, root, section, how many notes and folders it holds,
//! their total size and its modified time.
//!
//! What the forest already knows (path, tags, type, the rows under a
//! folder) costs nothing. The rest is read once and kept until the row
//! changes on disk: one `stat` per draw tells whether it did, as the
//! preview cache does. A file is read for its counts only under
//! `COUNT_CAP`, and a folder's files are sized only up to `FOLDER_CAP`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use notez_core::core::dates::NoteDates;
use notez_core::tags::FLAG_DEFS;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::doc_type::DocType;
use super::model::TreeNode;
use super::preview::{section_relative_path, text_width, tilde_path};
use super::SectionSpec;
use crate::tui::clipboard::size_label;
use crate::tui::footer::clip_to_cols;
use crate::tui::theme;

/// Detail rows the inspector shows, under its one-row rule.
pub(super) const DETAIL_ROWS: u16 = 7;

/// Rows the list keeps above the inspector; with fewer the inspector hides.
pub(super) const MIN_LIST_ROWS: u16 = 6;

/// Largest file read for its line and word counts.
const COUNT_CAP: u64 = 1024 * 1024;

/// Most files under a folder that are sized for its total.
const FOLDER_CAP: usize = 2000;

/// Columns of the label in front of each value.
const LABEL_COLS: usize = 6;

/// The row the inspector describes, from what the forest knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Subject {
    pub path: PathBuf,
    pub is_dir: bool,
    /// The root of the row's section.
    pub root: PathBuf,
    /// The section's label, as its row shows it.
    pub section: String,
    /// The row is the section itself.
    pub is_section: bool,
    pub flags: u8,
    pub doc_types: u8,
    /// Every file under a folder, at any depth.
    pub files: Vec<PathBuf>,
    /// How many folders a folder holds, at any depth.
    pub folders: usize,
}

impl Subject {
    /// The subject for row `idx` of `nodes`, `None` when there is no such
    /// row. The rows under a folder follow it, deeper than it.
    pub(super) fn of(nodes: &[TreeNode], sections: &[SectionSpec], idx: usize) -> Option<Self> {
        let node = nodes.get(idx)?;
        let section = sections.get(node.section)?;
        let under = nodes[idx + 1..]
            .iter()
            .take_while(|n| node.is_dir && n.depth > node.depth);
        let mut files = Vec::new();
        let mut folders = 0;
        for row in under {
            if row.is_dir {
                folders += 1;
            } else {
                files.push(row.path.clone());
            }
        }
        Some(Self {
            path: node.path.clone(),
            is_dir: node.is_dir,
            root: section.root.clone(),
            section: section.label.clone(),
            is_section: node.depth == 0 && node.is_dir,
            flags: node.flags,
            doc_types: node.doc_types,
            files,
            folders,
        })
    }
}

/// What tells a cached reading is still good: the row, its `stat`, and for
/// a folder how many files the forest lists under it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Key {
    path: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    files: usize,
}

/// What was read from disk for one row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Reading {
    /// A file's size, or the total of a folder's files; `None` when the
    /// row could not be read or the folder holds more than `FOLDER_CAP`.
    size: Option<u64>,
    modified: Option<SystemTime>,
    /// Lines and words of a text file no larger than `COUNT_CAP`.
    counts: Option<(usize, usize)>,
    dates: NoteDates,
}

/// Lines and words of `text`.
fn counts(text: &str) -> (usize, usize) {
    (text.lines().count(), text.split_whitespace().count())
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

/// Read what the inspector shows for `subject`, whose `stat` is `meta`.
fn read(subject: &Subject, meta: &std::fs::Metadata) -> Reading {
    let modified = meta.modified().ok();
    if subject.is_dir {
        let size = (subject.files.len() <= FOLDER_CAP).then(|| {
            subject
                .files
                .iter()
                .filter_map(|file| std::fs::metadata(file).ok())
                .map(|meta| meta.len())
                .sum()
        });
        return Reading {
            size,
            modified,
            ..Reading::default()
        };
    }
    let text = (meta.len() <= COUNT_CAP)
        .then(|| std::fs::read_to_string(&subject.path).ok())
        .flatten();
    Reading {
        size: Some(meta.len()),
        modified,
        counts: text.as_deref().map(counts),
        dates: match &text {
            Some(text) if is_markdown(&subject.path) => {
                let name = subject.path.file_name().and_then(|n| n.to_str());
                NoteDates::from_text(text, name.unwrap_or(""))
            }
            // Too large to count: the dates still come from its head.
            None if is_markdown(&subject.path) => NoteDates::read(&subject.path),
            _ => NoteDates::default(),
        },
    }
}

/// The inspector's state: whether it is shown, and the last reading.
#[derive(Debug)]
pub(super) struct Inspector {
    /// `i` flips this; session only.
    pub shown: bool,
    cache: Option<(Key, Reading)>,
}

impl Default for Inspector {
    fn default() -> Self {
        Self {
            shown: true,
            cache: None,
        }
    }
}

impl Inspector {
    /// The list's rows `area` split in two: the rows the list keeps, and
    /// under them the inspector's rule and detail rows. `None` while the
    /// inspector is hidden or `area` is too short to leave the list
    /// `MIN_LIST_ROWS`.
    pub(super) fn split(&self, area: Rect) -> (Rect, Option<Rect>) {
        let height = DETAIL_ROWS + 1;
        if !self.shown || area.height < height + MIN_LIST_ROWS {
            return (area, None);
        }
        let list = Rect {
            height: area.height - height,
            ..area
        };
        let inspector = Rect {
            y: area.y + list.height,
            height,
            ..area
        };
        (list, Some(inspector))
    }

    /// The reading for `subject`, from disk only when the row or its
    /// `stat` changed since the last call. `None` for a row that is gone.
    fn reading(&mut self, subject: &Subject) -> Option<&Reading> {
        let meta = std::fs::metadata(&subject.path).ok()?;
        let key = Key {
            path: subject.path.clone(),
            modified: meta.modified().ok(),
            len: meta.len(),
            files: subject.files.len(),
        };
        if self.cache.as_ref().is_none_or(|(cached, _)| *cached != key) {
            self.cache = Some((key, read(subject, &meta)));
        }
        self.cache.as_ref().map(|(_, reading)| reading)
    }

    /// Draw the rule and the details of `subject` into `area`.
    pub(super) fn render(&mut self, frame: &mut Frame, area: Rect, subject: Option<&Subject>) {
        let width = usize::from(area.width);
        let mut lines = vec![rule(width)];
        if let Some(subject) = subject {
            let reading = self.reading(subject).cloned().unwrap_or_default();
            lines.extend(detail_lines(subject, &reading, width));
        }
        frame.render_widget(Paragraph::new(lines), area);
    }
}

/// The rule above the details: `── info ─────`, as wide as the pane.
fn rule(width: usize) -> Line<'static> {
    let line = Style::default().fg(theme::SURFACE0);
    let lead = "\u{2500}\u{2500} ";
    let name = "info ";
    let rest = width.saturating_sub(text_width(lead) + text_width(name));
    Line::from(vec![
        Span::styled(lead, line),
        Span::styled(name, Style::default().fg(theme::OVERLAY)),
        Span::styled("\u{2500}".repeat(rest), line),
    ])
}

/// `text` cut from the left to `max` columns, led by `…` when cut.
fn clip_left(text: &str, max: usize) -> String {
    if text_width(text) <= max {
        return text.to_string();
    }
    let mut kept: Vec<char> = Vec::new();
    let mut used = 1;
    for c in text.chars().rev() {
        let cols = text_width(c.encode_utf8(&mut [0; 4]));
        if used + cols > max {
            break;
        }
        used += cols;
        kept.push(c);
    }
    std::iter::once('\u{2026}')
        .chain(kept.into_iter().rev())
        .collect()
}

/// A modified time as local `YYYY-MM-DD HH:MM`.
fn time_label(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// `n` with `one` or `many` after it.
fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// The names of the document types set in `bits`, comma separated.
fn type_names(bits: u8) -> String {
    DocType::ALL
        .into_iter()
        .filter(|t| bits & t.bit() != 0)
        .map(DocType::name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// One detail row: the dim label, then `value` in the room left.
fn row(label: &str, value: Vec<Span<'static>>) -> Line<'static> {
    let mut spans = vec![Span::styled(
        format!("{label:<LABEL_COLS$}"),
        Style::default().fg(theme::OVERLAY),
    )];
    spans.extend(value);
    Line::from(spans)
}

/// A detail row whose value is plain text, cut on the right to fit `width`.
fn text_row(label: &str, value: &str, width: usize) -> Line<'static> {
    let room = width.saturating_sub(LABEL_COLS);
    row(
        label,
        vec![Span::styled(
            clip_to_cols(value, room),
            Style::default().fg(theme::SUBTEXT),
        )],
    )
}

/// The tag row: each set tag as its coloured dot and name, as many as fit.
fn tag_row(flags: u8, width: usize) -> Line<'static> {
    let mut spans = Vec::new();
    let mut used = LABEL_COLS;
    for (i, def) in FLAG_DEFS.iter().enumerate() {
        if flags & def.bit == 0 {
            continue;
        }
        let text = format!("\u{25cf} {} ", def.label);
        if used + text_width(&text) > width + 1 {
            break;
        }
        used += text_width(&text);
        spans.push(Span::styled(
            text,
            Style::default().fg(theme::FLAG_COLORS[i]),
        ));
    }
    if spans.is_empty() {
        spans.push(Span::styled("none", Style::default().fg(theme::SURFACE2)));
    }
    row("tags", spans)
}

/// The detail rows of `subject` with `reading`, `width` columns wide. At
/// most `DETAIL_ROWS`; a file fills them all, a folder leaves the last
/// empty.
fn detail_lines(subject: &Subject, reading: &Reading, width: usize) -> Vec<Line<'static>> {
    let room = width.saturating_sub(LABEL_COLS);
    let mut path = section_relative_path(&subject.path, &subject.root);
    if subject.is_section {
        path = ".".to_string();
    } else if subject.is_dir {
        path.push('/');
    }
    let size = reading.size.map(|bytes| size_label(bytes as usize));
    let modified = reading.modified.map_or("unknown".to_string(), time_label);
    let mut lines = vec![
        row(
            "path",
            vec![Span::styled(
                clip_left(&path, room),
                Style::default()
                    .fg(theme::TEXT)
                    .add_modifier(Modifier::BOLD),
            )],
        ),
        text_row("root", &clip_left(&tilde_path(&subject.root), room), width),
    ];
    if subject.is_dir {
        let kind = if subject.is_section {
            "section"
        } else {
            "folder"
        };
        lines.push(text_row(
            "type",
            &format!("{kind} in {}", subject.section),
            width,
        ));
        lines.push(text_row(
            "holds",
            &format!(
                "{} \u{b7} {}",
                plural(subject.files.len(), "note", "notes"),
                plural(subject.folders, "folder", "folders")
            ),
            width,
        ));
        let size = size.unwrap_or_else(|| "too many notes to add up".to_string());
        lines.push(text_row("size", &size, width));
        lines.push(text_row("mod", &modified, width));
        return lines;
    }
    let types = type_names(subject.doc_types);
    let kind = if types.is_empty() {
        subject.section.clone()
    } else {
        types
    };
    lines.push(text_row("type", &kind, width));
    let mut size = size.unwrap_or_else(|| "unreadable".to_string());
    if let Some((lines, words)) = reading.counts {
        size.push_str(&format!(
            " \u{b7} {} \u{b7} {}",
            plural(lines, "line", "lines"),
            plural(words, "word", "words")
        ));
    }
    lines.push(text_row("size", &size, width));
    lines.push(text_row("mod", &modified, width));
    let dates = [
        ("created", reading.dates.created),
        ("due", reading.dates.due),
        ("on", reading.dates.event),
    ]
    .into_iter()
    .filter_map(|(word, date)| date.map(|date| format!("{word} {date}")))
    .collect::<Vec<_>>();
    if dates.is_empty() {
        lines.push(row(
            "dates",
            vec![Span::styled("none", Style::default().fg(theme::SURFACE2))],
        ));
    } else {
        lines.push(text_row("dates", &dates.join(" \u{b7} "), width));
    }
    lines.push(tag_row(subject.flags, width));
    lines
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{forest_of, list_sections, temp_tree, text_of};
    use super::*;

    fn file_subject(path: &Path, root: &Path) -> Subject {
        Subject {
            path: path.to_path_buf(),
            is_dir: false,
            root: root.to_path_buf(),
            section: "notez".to_string(),
            is_section: false,
            flags: 0,
            doc_types: 0,
            files: Vec::new(),
            folders: 0,
        }
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(text_of).collect()
    }

    #[test]
    fn the_inspector_takes_its_rows_from_the_bottom_of_the_list() {
        let inspector = Inspector::default();
        assert!(inspector.shown, "shown until `i` hides it");
        let area = Rect::new(3, 4, 30, 20);
        let (list, panel) = inspector.split(area);
        let panel = panel.unwrap();
        assert_eq!(panel.height, DETAIL_ROWS + 1);
        assert_eq!(list.height + panel.height, area.height);
        assert_eq!((list.y, panel.y), (4, 4 + list.height));
        assert_eq!((panel.x, panel.width), (3, 30));
    }

    #[test]
    fn the_inspector_hides_when_hidden_or_when_the_list_would_get_too_short() {
        let area = Rect::new(0, 0, 30, DETAIL_ROWS + 1 + MIN_LIST_ROWS);
        let shown = Inspector::default();
        assert!(shown.split(area).1.is_some());
        let short = Rect {
            height: area.height - 1,
            ..area
        };
        assert_eq!(shown.split(short), (short, None));
        let hidden = Inspector {
            shown: false,
            ..Inspector::default()
        };
        assert_eq!(hidden.split(area), (area, None));
    }

    #[test]
    fn counts_are_lines_and_words() {
        assert_eq!(counts(""), (0, 0));
        assert_eq!(counts("one two\nthree\n"), (2, 3));
        assert_eq!(counts("  spaced   out  "), (1, 2));
    }

    #[test]
    fn a_file_shows_path_root_type_size_counts_time_dates_and_tags() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("ideas").join("plan.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        std::fs::write(
            &note,
            "---\ndue: 2026-12-24\n---\n# Plan\n\none two three\n",
        )
        .unwrap();
        let mut subject = file_subject(&note, dir.path());
        subject.flags = FLAG_DEFS[0].bit | FLAG_DEFS[2].bit;
        subject.doc_types = DocType::Private.bit() | DocType::Todo.bit();
        let mut inspector = Inspector::default();
        let reading = inspector.reading(&subject).cloned().unwrap();
        assert_eq!(reading.size, Some(46));
        assert_eq!(reading.counts, Some((6, 9)));
        let lines = texts(&detail_lines(&subject, &reading, 60));
        assert_eq!(lines.len(), usize::from(DETAIL_ROWS));
        assert_eq!(lines[0], "path  ideas/plan.md");
        assert!(lines[1].starts_with("root  "), "{lines:?}");
        assert_eq!(lines[2], "type  todo, private");
        assert_eq!(lines[3], "size  46 B \u{b7} 6 lines \u{b7} 9 words");
        assert_eq!(
            lines[4],
            format!("mod   {}", time_label(reading.modified.unwrap()))
        );
        assert_eq!(lines[5], "dates due 2026-12-24");
        let tags = format!(
            "tags  \u{25cf} {} \u{25cf} {} ",
            FLAG_DEFS[0].label, FLAG_DEFS[2].label
        );
        assert_eq!(lines[6], tags);
    }

    #[test]
    fn a_file_without_dates_tags_or_a_type_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("tool.rs");
        std::fs::write(&file, "fn main() {}\n").unwrap();
        let subject = file_subject(&file, dir.path());
        let reading = read(&subject, &std::fs::metadata(&file).unwrap());
        let lines = texts(&detail_lines(&subject, &reading, 60));
        assert_eq!(lines[0], "path  tool.rs");
        assert_eq!(lines[2], "type  notez", "no type: the section");
        assert_eq!(lines[5], "dates none");
        assert_eq!(lines[6], "tags  none");
    }

    #[test]
    fn a_file_that_is_not_text_or_is_too_large_has_no_counts() {
        let dir = tempfile::tempdir().unwrap();
        let blob = dir.path().join("blob.bin");
        std::fs::write(&blob, [0xff, 0xfe, 0x00]).unwrap();
        let subject = file_subject(&blob, dir.path());
        let reading = read(&subject, &std::fs::metadata(&blob).unwrap());
        assert_eq!((reading.size, reading.counts), (Some(3), None));
        assert_eq!(texts(&detail_lines(&subject, &reading, 60))[3], "size  3 B");

        let big = dir.path().join("2026-10-01-big.md");
        std::fs::write(&big, "word\n".repeat(COUNT_CAP as usize / 5 + 1)).unwrap();
        let subject = file_subject(&big, dir.path());
        let reading = read(&subject, &std::fs::metadata(&big).unwrap());
        assert_eq!(reading.counts, None, "over the cap: not read for counts");
        assert!(
            reading.dates.created.is_some(),
            "the dates still come from its head"
        );
    }

    #[test]
    fn a_reading_is_kept_until_the_file_changes_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("a.md");
        std::fs::write(&note, "one\n").unwrap();
        let subject = file_subject(&note, dir.path());
        let mut inspector = Inspector::default();
        assert_eq!(inspector.reading(&subject).unwrap().counts, Some((1, 1)));
        // Same `stat`: the cached reading is handed back, not a new read.
        inspector.cache.as_mut().unwrap().1.counts = Some((7, 7));
        assert_eq!(inspector.reading(&subject).unwrap().counts, Some((7, 7)));
        std::fs::write(&note, "one two\nthree\n").unwrap();
        assert_eq!(inspector.reading(&subject).unwrap().counts, Some((2, 3)));
        // Another row replaces it; a row that is gone has no reading.
        let other = dir.path().join("b.md");
        std::fs::write(&other, "x\n").unwrap();
        let other = file_subject(&other, dir.path());
        assert_eq!(inspector.reading(&other).unwrap().counts, Some((1, 1)));
        let gone = file_subject(&dir.path().join("gone.md"), dir.path());
        assert!(inspector.reading(&gone).is_none());
    }

    #[test]
    fn a_folder_shows_what_it_holds_and_the_total_size() {
        let (_dir, roots) = temp_tree();
        let forest = forest_of(list_sections(&roots));
        let root = &forest.sections[0].root;
        let section = Subject::of(&forest.nodes, &forest.sections, 0).unwrap();
        assert!(section.is_section && section.is_dir);
        assert_eq!(section.path, *root);
        let under: Vec<&TreeNode> = forest.nodes[1..]
            .iter()
            .take_while(|n| n.depth > 0)
            .collect();
        assert_eq!(
            section.files.len(),
            under.iter().filter(|n| !n.is_dir).count()
        );
        assert_eq!(section.folders, under.iter().filter(|n| n.is_dir).count());
        assert!(!section.files.is_empty());

        let meta = std::fs::metadata(&section.path).unwrap();
        let reading = read(&section, &meta);
        let total: u64 = section
            .files
            .iter()
            .map(|f| std::fs::metadata(f).unwrap().len())
            .sum();
        assert_eq!(reading.size, Some(total));
        assert_eq!(reading.counts, None);
        let lines = texts(&detail_lines(&section, &reading, 60));
        assert_eq!(lines[0], "path  .");
        assert_eq!(lines[2], format!("type  section in {}", section.section));
        assert_eq!(
            lines[3],
            format!(
                "holds {} \u{b7} {}",
                plural(section.files.len(), "note", "notes"),
                plural(section.folders, "folder", "folders")
            )
        );
        assert_eq!(lines[4], format!("size  {}", size_label(total as usize)));
        assert!(lines.len() < usize::from(DETAIL_ROWS) + 1);
    }

    #[test]
    fn a_file_row_is_a_subject_with_nothing_under_it() {
        let (_dir, roots) = temp_tree();
        let forest = forest_of(list_sections(&roots));
        let idx = forest.nodes.iter().position(|n| !n.is_dir).unwrap();
        let subject = Subject::of(&forest.nodes, &forest.sections, idx).unwrap();
        assert!(!subject.is_dir && !subject.is_section);
        assert!(subject.files.is_empty());
        assert_eq!(subject.folders, 0);
        assert_eq!(subject.path, forest.nodes[idx].path);
        assert!(Subject::of(&forest.nodes, &forest.sections, forest.nodes.len()).is_none());
    }

    #[test]
    fn a_folder_with_too_many_files_is_not_sized() {
        let dir = tempfile::tempdir().unwrap();
        let mut subject = file_subject(dir.path(), dir.path());
        subject.is_dir = true;
        subject.files = vec![dir.path().join("x.md"); FOLDER_CAP + 1];
        let reading = read(&subject, &std::fs::metadata(dir.path()).unwrap());
        assert_eq!(reading.size, None);
        let lines = texts(&detail_lines(&subject, &reading, 60));
        assert_eq!(lines[4], "size  too many notes to add up");
    }

    #[test]
    fn narrow_rows_cut_the_path_from_the_left_and_the_rest_from_the_right() {
        assert_eq!(clip_left("ideas/plan.md", 20), "ideas/plan.md");
        assert_eq!(clip_left("ideas/deep/plan.md", 10), "\u{2026}p/plan.md");
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("a-rather-long-folder").join("plan.md");
        std::fs::create_dir_all(note.parent().unwrap()).unwrap();
        std::fs::write(&note, "one two three four five\n").unwrap();
        let subject = file_subject(&note, dir.path());
        let reading = read(&subject, &std::fs::metadata(&note).unwrap());
        for line in detail_lines(&subject, &reading, 20) {
            assert!(line.width() <= 20, "{:?}", text_of(&line));
        }
        let lines = texts(&detail_lines(&subject, &reading, 20));
        assert_eq!(lines[0], "path  \u{2026}older/plan.md");
        assert!(
            lines[3].starts_with("size  24 B \u{b7} 1 line"),
            "{lines:?}"
        );
    }

    #[test]
    fn the_rule_names_the_panel_and_spans_the_width() {
        let line = rule(24);
        assert_eq!(line.width(), 24);
        assert!(text_of(&line).starts_with("\u{2500}\u{2500} info \u{2500}"));
    }

    #[test]
    fn render_draws_the_rule_and_the_details_and_only_the_rule_without_a_row() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("a.md");
        std::fs::write(&note, "one\n").unwrap();
        let subject = file_subject(&note, dir.path());
        let mut inspector = Inspector::default();
        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        let mut draw = |subject: Option<&Subject>| {
            terminal
                .draw(|frame| inspector.render(frame, frame.area(), subject))
                .unwrap();
            let buffer = terminal.backend().buffer().clone();
            (0..8u16)
                .map(|y| {
                    (0..30u16)
                        .map(|x| buffer[(x, y)].symbol())
                        .collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let rows = draw(Some(&subject));
        assert!(rows[0].starts_with("\u{2500}\u{2500} info "), "{rows:?}");
        assert!(rows[1].starts_with("path  a.md"), "{rows:?}");
        assert!(
            rows[4].starts_with("size  4 B \u{b7} 1 line \u{b7} 1 word"),
            "{rows:?}"
        );
        let rows = draw(None);
        assert!(rows[0].starts_with("\u{2500}\u{2500} info "));
        assert_eq!(rows[1].trim(), "");
    }
}
