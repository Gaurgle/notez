//! A vim-style modal text buffer: the state machine behind the tree
//! browser's editor pane.
//!
//! Pure state, no drawing and no I/O: `VimEdit::handle_key` takes a key and
//! returns an [`Action`] for what the buffer cannot do itself (write, quit,
//! move pane focus, resize). The pane that owns the buffer draws it from the
//! getters (`lines`, `cursor`, `mode`, `selection`, `search_matches`).
//!
//! Covered: normal, insert, visual and visual-line modes, counts, the
//! motions `h j k l w b e W B E 0 ^ $ gg G { }`, the operators `d c y > <`
//! with a motion, doubled, or on `iw aw i" a"`, `x X r J ~ D C Y s S`,
//! `p P`, `u` and Ctrl-r, `/` `?` `n` `N`, and a `:` line. Search is a
//! literal substring, case-insensitive until the pattern has an uppercase
//! letter. There is no `.` repeat, no macros and no named registers.
//!
//! `set_plain` turns the vim keys off: the buffer then takes plain typing
//! (the `plain` child module), with the same text, undo and getters.
//!
//! Columns count characters, not bytes. Undo keeps whole-buffer snapshots,
//! one per command and one per insert session, which is cheap at note size.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

/// Spaces one `>` or `<` shifts a line, and the insert-mode Tab stop: the
/// indent of one todo nesting level.
pub const SHIFT_WIDTH: usize = 2;

/// Snapshots the undo stack keeps.
const UNDO_DEPTH: usize = 200;

/// Largest count a run of digits builds.
const MAX_COUNT: usize = 99_999;

/// A place in the buffer: a line and a character column in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}

impl Pos {
    pub fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

/// The editing mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Normal,
    Insert,
    /// Charwise selection (`v`).
    Visual,
    /// Linewise selection (`V`).
    VisualLine,
    /// Typing a `:` command.
    Command,
    /// Typing a `/` or `?` pattern.
    Search,
}

impl Mode {
    /// The mode's name as a status badge shows it.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Normal => "NORMAL",
            Mode::Insert => "INSERT",
            Mode::Visual => "VISUAL",
            Mode::VisualLine => "V-LINE",
            Mode::Command => "COMMAND",
            Mode::Search => "SEARCH",
        }
    }
}

/// Where a pane-focus key moves the focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusMove {
    Left,
    Right,
    Next,
    Prev,
}

/// A window-resize key: Ctrl-w `<`, `>` or `=`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resize {
    Narrow,
    Widen,
    Reset,
}

/// What a key asks of the pane that owns the buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    None,
    /// `:w` or Ctrl-s.
    Write,
    /// `:wq`, `:x` or `ZZ`.
    WriteQuit,
    /// `:q`: refused by the owner while there are unsaved changes.
    Quit,
    /// `:q!` or `ZQ`: close and drop unsaved changes.
    ForceQuit,
    /// `q` in normal mode: close, asking first about unsaved changes.
    Leave,
    /// Ctrl-c in normal mode with nothing pending.
    Interrupt,
    /// Ctrl-w `h` `l` `w` `p`, Tab or Shift-Tab.
    Focus(FocusMove),
    /// Ctrl-w `<` `>` `=`.
    Resize(Resize),
    /// Ctrl-w `v`: switch between vim keys and plain typing.
    ToggleKeys,
}

/// An operator waiting for its motion.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Delete,
    Change,
    Yank,
    Indent,
    Dedent,
}

impl Op {
    fn from_key(c: char) -> Option<Self> {
        Some(match c {
            'd' => Op::Delete,
            'c' => Op::Change,
            'y' => Op::Yank,
            '>' => Op::Indent,
            '<' => Op::Dedent,
            _ => return None,
        })
    }

    fn key(self) -> char {
        match self {
            Op::Delete => 'd',
            Op::Change => 'c',
            Op::Yank => 'y',
            Op::Indent => '>',
            Op::Dedent => '<',
        }
    }
}

/// How a motion's target bounds the text an operator takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Up to, not including, the target.
    Exclusive,
    /// Through the target.
    Inclusive,
    /// Every line from the cursor's to the target's.
    Linewise,
}

/// A stretch of the buffer an operator acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Region {
    /// From the first position up to, not including, the second.
    Chars(Pos, Pos),
    /// Whole lines, both ends included.
    Lines(usize, usize),
}

/// A key that waits for the next one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prefix {
    G,
    Replace,
    Window,
    Z,
    /// `i` or `a` after an operator or in visual mode; true for `a`.
    Object(bool),
}

/// The half-typed command: a count, an operator and its own count, a prefix.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Pending {
    count: Option<usize>,
    op: Option<Op>,
    op_count: Option<usize>,
    prefix: Option<Prefix>,
}

impl Pending {
    /// The repeat count: the operator's times the motion's, 1 without any.
    fn n(&self) -> usize {
        self.op_count
            .unwrap_or(1)
            .saturating_mul(self.count.unwrap_or(1))
            .min(MAX_COUNT)
    }

    fn has_count(&self) -> bool {
        self.count.is_some() || self.op_count.is_some()
    }

    fn is_empty(&self) -> bool {
        *self == Pending::default()
    }
}

/// The yank register: `p` puts it back, as lines when it was taken as lines.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Register {
    text: String,
    linewise: bool,
}

/// The buffer and cursor before a change, for undo.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
}

/// The last search: `n` repeats it in its direction, `N` against it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Search {
    pattern: String,
    backward: bool,
}

/// A vim-style buffer. See the module documentation for what it covers.
#[derive(Debug, Clone)]
pub struct VimEdit {
    /// Never empty: an empty buffer is one empty line.
    lines: Vec<String>,
    cursor: Pos,
    /// The column `j` and `k` aim for; `usize::MAX` after `$`.
    want_col: usize,
    mode: Mode,
    /// Where the visual selection started.
    anchor: Pos,
    pending: Pending,
    register: Register,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The text typed after `:`, `/` or `?`.
    cmdline: String,
    /// `?` opened the search line: the pattern searches backward.
    cmdline_backward: bool,
    search: Option<Search>,
    /// Matches of the last search are highlighted; Esc or `:noh` clears.
    search_lit: bool,
    message: Option<String>,
    /// Text of the last `y`, for the owner to offer to the system clipboard.
    yanked: Option<String>,
    /// Bumped on every change to the text.
    revision: u64,
    /// Rows the pane shows, for Ctrl-d / Ctrl-u / Ctrl-f / Ctrl-b.
    page: usize,
    /// Plain typing instead of vim keys (see `plain`).
    plain: bool,
    /// The run of plain edits the last key belonged to, for undo steps.
    run: plain::Run,
}

fn char_class(c: char, big: bool) -> u8 {
    if c.is_whitespace() {
        0
    } else if big || c.is_alphanumeric() || c == '_' {
        2
    } else {
        1
    }
}

/// Byte offset of character column `col` in `line`, its length past the end.
fn byte_at(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(i, _)| i)
}

fn char_len(line: &str) -> usize {
    line.chars().count()
}

/// The column of the first character of `line` that is not whitespace, 0 on
/// a blank line.
fn first_nonblank(line: &str) -> usize {
    line.chars().position(|c| !c.is_whitespace()).unwrap_or(0)
}

fn leading_whitespace(line: &str) -> String {
    line.chars().take_while(|c| c.is_whitespace()).collect()
}

/// One lowercase character per character, so columns stay aligned.
fn fold(c: char) -> char {
    c.to_lowercase().next().unwrap_or(c)
}

impl VimEdit {
    /// A buffer on `text`, in normal mode at the first character. A final
    /// newline in `text` does not make a last empty line.
    pub fn new(text: &str) -> Self {
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            lines,
            cursor: Pos::default(),
            want_col: 0,
            mode: Mode::Normal,
            anchor: Pos::default(),
            pending: Pending::default(),
            register: Register::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            cmdline: String::new(),
            cmdline_backward: false,
            search: None,
            search_lit: false,
            message: None,
            yanked: None,
            revision: 0,
            page: 20,
            plain: false,
            run: plain::Run::None,
        }
    }

    // --- Getters for the pane ---

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The buffer joined with newlines, without a final one.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn cursor(&self) -> Pos {
        self.cursor
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// A number that changes whenever the text does.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// The `:`, `/` or `?` line being typed, with its lead character.
    pub fn cmdline(&self) -> Option<String> {
        let lead = match self.mode {
            Mode::Command => ':',
            Mode::Search if self.cmdline_backward => '?',
            Mode::Search => '/',
            _ => return None,
        };
        Some(format!("{lead}{}", self.cmdline))
    }

    /// The half-typed command, as vim's `showcmd` shows it: `2d`, `g`.
    pub fn pending_keys(&self) -> String {
        let p = &self.pending;
        let mut out = String::new();
        if let Some(n) = p.op_count {
            out.push_str(&n.to_string());
        }
        if let Some(op) = p.op {
            out.push(op.key());
        }
        if let Some(n) = p.count {
            out.push_str(&n.to_string());
        }
        match p.prefix {
            Some(Prefix::G) => out.push('g'),
            Some(Prefix::Replace) => out.push('r'),
            Some(Prefix::Window) => out.push_str("^W"),
            Some(Prefix::Z) => out.push('Z'),
            Some(Prefix::Object(around)) => out.push(if around { 'a' } else { 'i' }),
            None => {}
        }
        out
    }

    /// The visual selection: its first and last position, both included,
    /// and whether it takes whole lines.
    pub fn selection(&self) -> Option<(Pos, Pos, bool)> {
        let (start, end) = if self.anchor <= self.cursor {
            (self.anchor, self.cursor)
        } else {
            (self.cursor, self.anchor)
        };
        match self.mode {
            Mode::Visual => Some((start, end, false)),
            Mode::VisualLine => Some((start, end, true)),
            _ => None,
        }
    }

    /// The character ranges of line `row` the last search matches, each as
    /// start and end column, the end not included. Empty once the highlight
    /// is cleared.
    pub fn search_matches(&self, row: usize) -> Vec<(usize, usize)> {
        let (Some(search), true) = (&self.search, self.search_lit) else {
            return Vec::new();
        };
        let Some(line) = self.lines.get(row) else {
            return Vec::new();
        };
        let len = char_len(&search.pattern);
        match_columns(line, &search.pattern)
            .into_iter()
            .map(|col| (col, col + len))
            .collect()
    }

    /// The message of the last key (a refused command, a search that found
    /// nothing), handed over once.
    pub fn take_message(&mut self) -> Option<String> {
        self.message.take()
    }

    /// The text of a yank since the last call, for the system clipboard.
    pub fn take_yank(&mut self) -> Option<String> {
        self.yanked.take()
    }

    /// Show `message` as if a key had produced it.
    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
    }

    /// Tell the buffer how many rows the pane shows, for the page keys.
    pub fn set_page(&mut self, rows: usize) {
        self.page = rows.max(1);
    }

    /// Put the cursor at `pos`, clamped into the text: a mouse click.
    pub fn set_cursor(&mut self, pos: Pos) {
        self.cursor = pos;
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// Move the cursor `delta` lines, keeping its column: the mouse wheel.
    pub fn scroll_lines(&mut self, delta: isize) {
        self.cursor = self.vertical(delta);
        self.clamp_cursor();
    }

    // --- Line helpers ---

    fn last_row(&self) -> usize {
        self.lines.len() - 1
    }

    fn len(&self, row: usize) -> usize {
        char_len(&self.lines[row])
    }

    fn chars(&self, row: usize) -> Vec<char> {
        self.lines[row].chars().collect()
    }

    fn is_visual(&self) -> bool {
        matches!(self.mode, Mode::Visual | Mode::VisualLine)
    }

    /// Hold the cursor inside the text. Outside insert mode it sits on a
    /// character, never past the last one.
    fn clamp_cursor(&mut self) {
        self.cursor.row = self.cursor.row.min(self.last_row());
        let len = self.len(self.cursor.row);
        let max = if self.mode == Mode::Insert {
            len
        } else {
            len.saturating_sub(1)
        };
        self.cursor.col = self.cursor.col.min(max);
    }

    /// The cursor `delta` lines away, at the column `j` and `k` aim for.
    fn vertical(&self, delta: isize) -> Pos {
        let row = self
            .cursor
            .row
            .saturating_add_signed(delta)
            .min(self.last_row());
        Pos::new(row, self.want_col.min(self.len(row)))
    }

    // --- Undo ---

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
        }
    }

    /// Record the buffer before a change, so `u` returns to it.
    fn checkpoint(&mut self) {
        self.undo.push(self.snapshot());
        if self.undo.len() > UNDO_DEPTH {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision += 1;
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.lines = snapshot.lines;
        self.cursor = snapshot.cursor;
        self.revision += 1;
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// Undo one change. A snapshot equal to the buffer (an insert session
    /// that typed nothing) is skipped.
    fn undo(&mut self) -> bool {
        while let Some(snapshot) = self.undo.pop() {
            if snapshot.lines != self.lines {
                self.redo.push(self.snapshot());
                self.restore(snapshot);
                return true;
            }
        }
        false
    }

    fn redo(&mut self) -> bool {
        let Some(snapshot) = self.redo.pop() else {
            return false;
        };
        self.undo.push(self.snapshot());
        self.restore(snapshot);
        true
    }

    // --- Text surgery ---

    fn region_text(&self, region: Region) -> String {
        match region {
            Region::Lines(first, last) => {
                let mut text = String::new();
                for line in &self.lines[first..=last] {
                    text.push_str(line);
                    text.push('\n');
                }
                text
            }
            Region::Chars(a, b) if a.row == b.row => {
                let line = &self.lines[a.row];
                line[byte_at(line, a.col)..byte_at(line, b.col)].to_string()
            }
            Region::Chars(a, b) => {
                let first = &self.lines[a.row];
                let mut text = first[byte_at(first, a.col)..].to_string();
                for line in &self.lines[a.row + 1..b.row] {
                    text.push('\n');
                    text.push_str(line);
                }
                let last = &self.lines[b.row];
                text.push('\n');
                text.push_str(&last[..byte_at(last, b.col)]);
                text
            }
        }
    }

    /// Take `region` out of the buffer and return its text.
    fn remove(&mut self, region: Region) -> String {
        let text = self.region_text(region);
        match region {
            Region::Lines(first, last) => {
                self.lines.drain(first..=last);
                if self.lines.is_empty() {
                    self.lines.push(String::new());
                }
            }
            Region::Chars(a, b) => {
                let last = &self.lines[b.row];
                let tail = last[byte_at(last, b.col)..].to_string();
                let first = &mut self.lines[a.row];
                first.truncate(byte_at(first, a.col));
                first.push_str(&tail);
                self.lines.drain(a.row + 1..=b.row);
            }
        }
        text
    }

    /// Insert `text` at `at`; returns the position just past it.
    fn insert_text(&mut self, at: Pos, text: &str) -> Pos {
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        let line = &mut self.lines[at.row];
        let tail = line.split_off(byte_at(line, at.col));
        line.push_str(first);
        let mut end = Pos::new(at.row, at.col + char_len(first));
        for part in parts {
            end = Pos::new(end.row + 1, char_len(part));
            self.lines.insert(end.row, part.to_string());
        }
        self.lines[end.row].push_str(&tail);
        end
    }

    // --- Word motions ---

    fn word_forward(&self, from: Pos, big: bool) -> Pos {
        let (mut row, mut col) = (from.row, from.col);
        let chars = self.chars(row);
        if let Some(&c) = chars.get(col) {
            let class = char_class(c, big);
            if class != 0 {
                while col < chars.len() && char_class(chars[col], big) == class {
                    col += 1;
                }
            }
        }
        loop {
            let chars = self.chars(row);
            while col < chars.len() && char_class(chars[col], big) == 0 {
                col += 1;
            }
            if col < chars.len() {
                return Pos::new(row, col);
            }
            if row >= self.last_row() {
                return Pos::new(row, chars.len());
            }
            row += 1;
            col = 0;
            if self.lines[row].is_empty() {
                return Pos::new(row, 0);
            }
        }
    }

    /// The end of the word at or after column `col` of `row`, looking on
    /// later lines when the rest of this one is blank.
    fn word_end_from(&self, mut row: usize, mut col: usize, big: bool) -> Pos {
        loop {
            let chars = self.chars(row);
            while col < chars.len() && char_class(chars[col], big) == 0 {
                col += 1;
            }
            if col < chars.len() {
                let class = char_class(chars[col], big);
                while col + 1 < chars.len() && char_class(chars[col + 1], big) == class {
                    col += 1;
                }
                return Pos::new(row, col);
            }
            if row >= self.last_row() {
                return Pos::new(row, chars.len().saturating_sub(1));
            }
            row += 1;
            col = 0;
        }
    }

    fn word_back(&self, from: Pos, big: bool) -> Pos {
        let mut row = from.row;
        let mut col = from.col;
        loop {
            let chars = self.chars(row);
            let mut c = col.min(chars.len());
            while c > 0 && char_class(chars[c - 1], big) == 0 {
                c -= 1;
            }
            if c > 0 {
                let class = char_class(chars[c - 1], big);
                while c > 0 && char_class(chars[c - 1], big) == class {
                    c -= 1;
                }
                return Pos::new(row, c);
            }
            if row == 0 {
                return Pos::new(0, 0);
            }
            row -= 1;
            col = usize::MAX;
            if self.lines[row].is_empty() {
                return Pos::new(row, 0);
            }
        }
    }

    /// The next blank line after (`forward`) or before the cursor's line,
    /// the last or first line without one.
    fn paragraph(&self, from: usize, forward: bool) -> Pos {
        let blank = |row: usize| self.lines[row].trim().is_empty();
        if forward {
            let row = (from + 1..=self.last_row())
                .find(|&row| blank(row))
                .unwrap_or(self.last_row());
            let col = if blank(row) { 0 } else { self.len(row) };
            Pos::new(row, col)
        } else {
            let row = (0..from).rev().find(|&row| blank(row)).unwrap_or(0);
            Pos::new(row, 0)
        }
    }

    // --- Search ---

    /// Every match of the last search, in buffer order.
    fn all_matches(&self) -> Vec<Pos> {
        let Some(search) = &self.search else {
            return Vec::new();
        };
        self.lines
            .iter()
            .enumerate()
            .flat_map(|(row, line)| {
                match_columns(line, &search.pattern)
                    .into_iter()
                    .map(move |col| Pos::new(row, col))
            })
            .collect()
    }

    /// The match after (`forward`) or before `from`, wrapping around.
    fn search_from(&self, from: Pos, forward: bool) -> Option<Pos> {
        let matches = self.all_matches();
        if forward {
            matches
                .iter()
                .find(|&&m| m > from)
                .or(matches.first())
                .copied()
        } else {
            matches
                .iter()
                .rev()
                .find(|&&m| m < from)
                .or(matches.last())
                .copied()
        }
    }

    /// `n` (`same` direction as the search) or `N`: the target, or the
    /// cursor itself with a message when there is nothing to find.
    fn search_step(&mut self, same: bool, n: usize) -> Pos {
        let Some(search) = self.search.clone() else {
            self.message = Some("no search pattern yet: / searches".to_string());
            return self.cursor;
        };
        self.search_lit = true;
        let forward = search.backward != same;
        let mut at = self.cursor;
        for _ in 0..n {
            match self.search_from(at, forward) {
                Some(found) => at = found,
                None => {
                    self.message = Some(format!("pattern not found: {}", search.pattern));
                    return self.cursor;
                }
            }
        }
        at
    }

    // --- Keys ---

    /// Handle one key press.
    pub fn handle_key(&mut self, key: KeyEvent) -> Action {
        self.message = None;
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('s') {
            return Action::Write;
        }
        if self.plain {
            return self.plain_key(key.code, ctrl);
        }
        match self.mode {
            Mode::Insert => self.insert_key(key.code, ctrl),
            Mode::Command | Mode::Search => self.cmdline_key(key.code, ctrl),
            Mode::Normal | Mode::Visual | Mode::VisualLine => self.normal_key(key.code, ctrl),
        }
    }

    fn normal_key(&mut self, code: KeyCode, ctrl: bool) -> Action {
        let p = std::mem::take(&mut self.pending);
        if let Some(prefix) = p.prefix {
            return self.prefixed_key(prefix, p, code);
        }
        if ctrl {
            return self.control_key(p, code);
        }
        let visual = self.is_visual();
        match code {
            KeyCode::Esc => {
                if visual {
                    self.leave_visual();
                } else if p.is_empty() {
                    self.search_lit = false;
                }
                return Action::None;
            }
            // Enter toggles the pane: it opens a file from the tree and closes it here.
            KeyCode::Enter if !visual && p.is_empty() => return Action::Leave,
            KeyCode::Tab if !visual && p.is_empty() => return Action::Focus(FocusMove::Next),
            KeyCode::BackTab if !visual && p.is_empty() => return Action::Focus(FocusMove::Prev),
            KeyCode::Char(d @ '0'..='9') if d != '0' || p.count.is_some() => {
                let digit = d as usize - '0' as usize;
                let count = p.count.unwrap_or(0).saturating_mul(10) + digit;
                self.pending = Pending {
                    count: Some(count.min(MAX_COUNT)),
                    ..p
                };
                return Action::None;
            }
            KeyCode::Char('g') => {
                self.pending = Pending {
                    prefix: Some(Prefix::G),
                    ..p
                };
                return Action::None;
            }
            KeyCode::Char(c @ ('i' | 'a')) if p.op.is_some() || visual => {
                self.pending = Pending {
                    prefix: Some(Prefix::Object(c == 'a')),
                    ..p
                };
                return Action::None;
            }
            KeyCode::Char(c) if p.op.is_some_and(|op| op.key() == c) => {
                let row = self.cursor.row;
                let last = (row + p.n() - 1).min(self.last_row());
                self.operate(
                    p.op.expect("checked by the guard"),
                    Region::Lines(row, last),
                );
                return Action::None;
            }
            _ => {}
        }
        if let Some((target, kind)) = self.motion(code, &p) {
            self.apply_motion(p.op, target, kind, code);
            return Action::None;
        }
        // Not a motion: an operator waiting for one is dropped.
        let (KeyCode::Char(c), None) = (code, p.op) else {
            return Action::None;
        };
        if visual {
            self.visual_command(c, p.n());
            Action::None
        } else {
            self.normal_command(c, p)
        }
    }

    /// The target of the motion key `code` and how it bounds an operator,
    /// `None` when `code` is not a motion.
    fn motion(&mut self, code: KeyCode, p: &Pending) -> Option<(Pos, Kind)> {
        let n = p.n();
        let cur = self.cursor;
        let len = self.len(cur.row);
        let repeat = |mut at: Pos, step: &dyn Fn(Pos) -> Pos| {
            for _ in 0..n {
                at = step(at);
            }
            at
        };
        Some(match code {
            KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => (
                Pos::new(cur.row, cur.col.saturating_sub(n)),
                Kind::Exclusive,
            ),
            KeyCode::Char('l' | ' ') | KeyCode::Right => {
                (Pos::new(cur.row, (cur.col + n).min(len)), Kind::Exclusive)
            }
            KeyCode::Char('j') | KeyCode::Down => (self.vertical(n as isize), Kind::Linewise),
            KeyCode::Char('k') | KeyCode::Up => (self.vertical(-(n as isize)), Kind::Linewise),
            KeyCode::Char(c @ ('w' | 'W')) => return Some(self.word_motion(c == 'W', p)),
            KeyCode::Char(c @ ('b' | 'B')) => (
                repeat(cur, &|at| self.word_back(at, c == 'B')),
                Kind::Exclusive,
            ),
            KeyCode::Char(c @ ('e' | 'E')) => (
                repeat(cur, &|at| self.word_end_from(at.row, at.col + 1, c == 'E')),
                Kind::Inclusive,
            ),
            KeyCode::Char('0') | KeyCode::Home => (Pos::new(cur.row, 0), Kind::Exclusive),
            KeyCode::Char('^') => (
                Pos::new(cur.row, first_nonblank(&self.lines[cur.row])),
                Kind::Exclusive,
            ),
            KeyCode::Char('$') | KeyCode::End => {
                let row = (cur.row + n - 1).min(self.last_row());
                (
                    Pos::new(row, self.len(row).saturating_sub(1)),
                    Kind::Inclusive,
                )
            }
            KeyCode::Char('G') => {
                let row = if p.has_count() { n - 1 } else { usize::MAX };
                let row = row.min(self.last_row());
                (
                    Pos::new(row, first_nonblank(&self.lines[row])),
                    Kind::Linewise,
                )
            }
            KeyCode::Char('}') => (
                repeat(cur, &|at| self.paragraph(at.row, true)),
                Kind::Exclusive,
            ),
            KeyCode::Char('{') => (
                repeat(cur, &|at| self.paragraph(at.row, false)),
                Kind::Exclusive,
            ),
            KeyCode::Char('n') => (self.search_step(true, n), Kind::Exclusive),
            KeyCode::Char('N') => (self.search_step(false, n), Kind::Exclusive),
            _ => return None,
        })
    }

    /// `w` or `W`. Two vim special cases under an operator: `cw` on a word
    /// changes to the word's end, keeping the space after it, and a `w` that
    /// would end at the start of a later line stops at the end of the line
    /// before, so `dw` on a line's last word never joins lines.
    fn word_motion(&self, big: bool, p: &Pending) -> (Pos, Kind) {
        let cur = self.cursor;
        let on_word = self
            .chars(cur.row)
            .get(cur.col)
            .is_some_and(|&c| char_class(c, big) != 0);
        if p.op == Some(Op::Change) && on_word {
            let mut at = self.word_end_from(cur.row, cur.col, big);
            for _ in 1..p.n() {
                at = self.word_end_from(at.row, at.col + 1, big);
            }
            return (at, Kind::Inclusive);
        }
        let mut at = cur;
        for _ in 0..p.n() {
            at = self.word_forward(at, big);
        }
        if p.op.is_some() && at.row > cur.row && at.col <= first_nonblank(&self.lines[at.row]) {
            at = Pos::new(at.row - 1, self.len(at.row - 1));
        }
        (at, Kind::Exclusive)
    }

    /// Move to `target`, or run `op` over the text between it and the cursor.
    fn apply_motion(&mut self, op: Option<Op>, target: Pos, kind: Kind, code: KeyCode) {
        let Some(op) = op else {
            self.cursor = target;
            match code {
                KeyCode::Char('j' | 'k') | KeyCode::Up | KeyCode::Down => {}
                KeyCode::Char('$') | KeyCode::End => self.want_col = usize::MAX,
                _ => self.want_col = target.col,
            }
            self.clamp_cursor();
            return;
        };
        let (a, b) = if self.cursor <= target {
            (self.cursor, target)
        } else {
            (target, self.cursor)
        };
        let region = match kind {
            Kind::Linewise => Region::Lines(a.row, b.row),
            Kind::Exclusive => Region::Chars(a, b),
            Kind::Inclusive => Region::Chars(a, Pos::new(b.row, (b.col + 1).min(self.len(b.row)))),
        };
        self.operate(op, region);
    }

    /// Run `op` over `region` and return to normal mode (insert for `c`).
    fn operate(&mut self, op: Op, region: Region) {
        if let Region::Chars(a, b) = region {
            if a == b && op != Op::Change {
                self.mode = Mode::Normal;
                return;
            }
        }
        let linewise = matches!(region, Region::Lines(..));
        let start = match region {
            Region::Lines(first, _) => Pos::new(first, 0),
            Region::Chars(a, _) => a,
        };
        self.mode = Mode::Normal;
        match op {
            Op::Yank => {
                let text = self.region_text(region);
                if let Region::Lines(first, last) = region {
                    if last > first {
                        self.message = Some(format!("{} lines yanked", last - first + 1));
                    }
                    self.cursor.row = self.cursor.row.min(first);
                } else {
                    self.cursor = start;
                }
                self.yanked = Some(text.clone());
                self.register = Register { text, linewise };
            }
            Op::Delete => {
                self.checkpoint();
                let text = self.remove(region);
                self.register = Register { text, linewise };
                self.cursor = start;
                if linewise {
                    self.cursor.row = start.row.min(self.last_row());
                    self.cursor.col = first_nonblank(&self.lines[self.cursor.row]);
                }
            }
            Op::Change => {
                self.checkpoint();
                if let Region::Lines(first, last) = region {
                    let indent = leading_whitespace(&self.lines[first]);
                    // `remove` leaves one empty line when it took them all.
                    let all = last - first + 1 == self.lines.len();
                    let text = self.remove(region);
                    self.register = Register { text, linewise };
                    self.cursor = Pos::new(first, char_len(&indent));
                    if all {
                        self.lines[0] = indent;
                    } else {
                        self.lines.insert(first, indent);
                    }
                } else {
                    let text = self.remove(region);
                    self.register = Register { text, linewise };
                    self.cursor = start;
                }
                self.mode = Mode::Insert;
            }
            Op::Indent | Op::Dedent => {
                let (first, last) = match region {
                    Region::Lines(first, last) => (first, last),
                    Region::Chars(a, b) if b.col == 0 && b.row > a.row => (a.row, b.row - 1),
                    Region::Chars(a, b) => (a.row, b.row),
                };
                self.shift(first, last, op == Op::Indent, 1);
            }
        }
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// Shift lines `first..=last` right or left by `levels` shift widths and
    /// put the cursor on the first one's text.
    fn shift(&mut self, first: usize, last: usize, right: bool, levels: usize) {
        self.checkpoint();
        let width = SHIFT_WIDTH * levels;
        for line in &mut self.lines[first..=last] {
            if right {
                if !line.is_empty() {
                    line.insert_str(0, &" ".repeat(width));
                }
            } else {
                let mut cut = 0;
                let mut columns = 0;
                for c in line.chars() {
                    if columns >= width || !(c == ' ' || c == '\t') {
                        break;
                    }
                    columns += if c == '\t' { SHIFT_WIDTH } else { 1 };
                    cut += c.len_utf8();
                }
                line.drain(..cut);
            }
        }
        self.cursor = Pos::new(first, first_nonblank(&self.lines[first]));
    }

    fn leave_visual(&mut self) {
        self.mode = Mode::Normal;
        self.clamp_cursor();
    }

    /// Enter insert mode at the cursor. `checkpoint` is false when the
    /// command that leads here already recorded the buffer, so one `u`
    /// undoes the command and what was typed after it.
    fn enter_insert(&mut self, checkpoint: bool) {
        if checkpoint {
            self.checkpoint();
        }
        self.mode = Mode::Insert;
    }

    /// The key after `g`, `r`, Ctrl-w, `Z`, or an operator's `i` / `a`.
    fn prefixed_key(&mut self, prefix: Prefix, p: Pending, code: KeyCode) -> Action {
        let p = Pending { prefix: None, ..p };
        match (prefix, code) {
            (Prefix::G, KeyCode::Char('g')) => {
                let row = if p.has_count() { p.n() - 1 } else { 0 };
                let row = row.min(self.last_row());
                let target = Pos::new(row, first_nonblank(&self.lines[row]));
                self.apply_motion(p.op, target, Kind::Linewise, code);
            }
            (Prefix::Replace, KeyCode::Char(c)) => self.replace_chars(c, p.n()),
            (Prefix::Z, KeyCode::Char('Z')) => return Action::WriteQuit,
            (Prefix::Z, KeyCode::Char('Q')) => return Action::ForceQuit,
            (Prefix::Window, code) => return window_key(code),
            (Prefix::Object(around), KeyCode::Char(c)) => {
                if let Some((a, b)) = self.text_object(c, around) {
                    if let Some(op) = p.op {
                        self.operate(op, Region::Chars(a, b));
                    } else if self.is_visual() && b.col > a.col {
                        self.mode = Mode::Visual;
                        self.anchor = a;
                        self.cursor = Pos::new(b.row, b.col - 1);
                    }
                }
            }
            _ => {}
        }
        Action::None
    }

    /// The text object `c` at the cursor, on its line: a word (`w`, `W`) or
    /// a quoted string (`"`, `'`, `` ` ``). `around` takes the space after a
    /// word (before it when none follows) or the quotes themselves.
    fn text_object(&self, c: char, around: bool) -> Option<(Pos, Pos)> {
        let row = self.cursor.row;
        let chars = self.chars(row);
        let col = self.cursor.col.min(chars.len().checked_sub(1)?);
        let (start, end) = match c {
            'w' | 'W' => {
                let big = c == 'W';
                let class = char_class(chars[col], big);
                let same = |i: usize| char_class(chars[i], big) == class;
                let mut start = col;
                while start > 0 && same(start - 1) {
                    start -= 1;
                }
                let mut end = col + 1;
                while end < chars.len() && same(end) {
                    end += 1;
                }
                if around && class != 0 {
                    let after = end;
                    while end < chars.len() && chars[end].is_whitespace() {
                        end += 1;
                    }
                    if end == after {
                        while start > 0 && chars[start - 1].is_whitespace() {
                            start -= 1;
                        }
                    }
                }
                (start, end)
            }
            '"' | '\'' | '`' => {
                let quotes: Vec<usize> = (0..chars.len()).filter(|&i| chars[i] == c).collect();
                let pair = quotes.windows(2).step_by(2).find(|pair| col <= pair[1])?;
                if around {
                    (pair[0], pair[1] + 1)
                } else {
                    (pair[0] + 1, pair[1])
                }
            }
            _ => return None,
        };
        Some((Pos::new(row, start), Pos::new(row, end)))
    }

    /// `r`: replace `n` characters from the cursor with `c`, when the line
    /// has that many.
    fn replace_chars(&mut self, c: char, n: usize) {
        let Pos { row, col } = self.cursor;
        if col + n > self.len(row) {
            return;
        }
        self.checkpoint();
        let line = &mut self.lines[row];
        let range = byte_at(line, col)..byte_at(line, col + n);
        line.replace_range(range, &c.to_string().repeat(n));
        self.cursor.col = col + n - 1;
        self.want_col = self.cursor.col;
    }

    /// A Ctrl key in normal or visual mode.
    fn control_key(&mut self, p: Pending, code: KeyCode) -> Action {
        let KeyCode::Char(c) = code else {
            return Action::None;
        };
        let page = self.page as isize;
        match c {
            'r' if !self.is_visual() => {
                for _ in 0..p.n() {
                    if !self.redo() {
                        self.message = Some("already at newest change".to_string());
                        break;
                    }
                }
            }
            'd' => self.scroll_lines((page / 2).max(1)),
            'u' => self.scroll_lines(-(page / 2).max(1)),
            'f' => self.scroll_lines(page),
            'b' => self.scroll_lines(-page),
            'w' if !self.is_visual() => {
                self.pending = Pending {
                    prefix: Some(Prefix::Window),
                    ..Pending::default()
                };
            }
            'c' | '[' => {
                if self.is_visual() {
                    self.leave_visual();
                } else if p.is_empty() && c == 'c' {
                    return Action::Interrupt;
                }
            }
            _ => {}
        }
        Action::None
    }

    /// A command key in normal mode that is not a motion.
    fn normal_command(&mut self, c: char, p: Pending) -> Action {
        let n = p.n();
        let Pos { row, col } = self.cursor;
        let len = self.len(row);
        let last = (row + n - 1).min(self.last_row());
        match c {
            'i' => self.enter_insert(true),
            'a' => {
                self.enter_insert(true);
                self.cursor.col = (col + 1).min(len);
            }
            'I' => {
                self.enter_insert(true);
                self.cursor.col = first_nonblank(&self.lines[row]);
            }
            'A' => {
                self.enter_insert(true);
                self.cursor.col = len;
            }
            'o' | 'O' => self.open_line(c == 'O'),
            'x' => self.operate(
                Op::Delete,
                Region::Chars(self.cursor, Pos::new(row, (col + n).min(len))),
            ),
            'X' => self.operate(
                Op::Delete,
                Region::Chars(Pos::new(row, col.saturating_sub(n)), self.cursor),
            ),
            's' => self.operate(
                Op::Change,
                Region::Chars(self.cursor, Pos::new(row, (col + n).min(len))),
            ),
            'S' => self.operate(Op::Change, Region::Lines(row, last)),
            'D' | 'C' => {
                let op = if c == 'D' { Op::Delete } else { Op::Change };
                self.operate(
                    op,
                    Region::Chars(self.cursor, Pos::new(last, self.len(last))),
                );
            }
            'Y' => self.operate(Op::Yank, Region::Lines(row, last)),
            'J' => self.join(row, (row + n.max(2) - 1).min(self.last_row())),
            '~' => self.toggle_case(n),
            'p' | 'P' => self.paste(c == 'P', n),
            'u' => {
                for _ in 0..n {
                    if !self.undo() {
                        self.message = Some("already at oldest change".to_string());
                        break;
                    }
                }
            }
            'v' | 'V' => {
                self.anchor = self.cursor;
                self.mode = if c == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
            }
            '/' | '?' => {
                self.mode = Mode::Search;
                self.cmdline.clear();
                self.cmdline_backward = c == '?';
            }
            ':' => {
                self.mode = Mode::Command;
                self.cmdline.clear();
            }
            'r' | 'Z' => {
                let prefix = if c == 'r' { Prefix::Replace } else { Prefix::Z };
                self.pending = Pending {
                    prefix: Some(prefix),
                    ..p
                };
            }
            'q' => return Action::Leave,
            _ => {
                if let Some(op) = Op::from_key(c) {
                    self.pending = Pending {
                        op: Some(op),
                        op_count: p.count,
                        ..Pending::default()
                    };
                }
            }
        }
        Action::None
    }

    /// `o` / `O`: open a line below or above the cursor's, at its indent.
    fn open_line(&mut self, above: bool) {
        self.checkpoint();
        let row = self.cursor.row;
        let indent = leading_whitespace(&self.lines[row]);
        let at = if above { row } else { row + 1 };
        self.cursor = Pos::new(at, char_len(&indent));
        self.lines.insert(at, indent);
        self.enter_insert(false);
    }

    /// `J`: join lines `first..=last` with one space between each pair.
    fn join(&mut self, first: usize, last: usize) {
        if last == first {
            return;
        }
        self.checkpoint();
        for _ in first..last {
            let next = self.lines.remove(first + 1);
            let next = next.trim_start();
            let line = &mut self.lines[first];
            let trimmed = line.trim_end().len();
            line.truncate(trimmed);
            self.cursor = Pos::new(first, char_len(line));
            if !line.is_empty() && !next.is_empty() {
                line.push(' ');
            }
            line.push_str(next);
        }
        self.mode = Mode::Normal;
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// `~`: flip the case of `n` characters and move past them.
    fn toggle_case(&mut self, n: usize) {
        let Pos { row, col } = self.cursor;
        let mut chars = self.chars(row);
        if col >= chars.len() {
            return;
        }
        self.checkpoint();
        let end = (col + n).min(chars.len());
        for c in &mut chars[col..end] {
            *c = if c.is_uppercase() {
                fold(*c)
            } else {
                c.to_uppercase().next().unwrap_or(*c)
            };
        }
        self.lines[row] = chars.into_iter().collect();
        self.cursor.col = end;
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// `p` / `P`: put the register after or before the cursor, `n` times.
    fn paste(&mut self, before: bool, n: usize) {
        if self.register.text.is_empty() {
            return;
        }
        self.checkpoint();
        let Pos { row, col } = self.cursor;
        if self.register.linewise {
            let at = if before { row } else { row + 1 };
            let text = self.register.text.clone();
            for _ in 0..n {
                for (offset, line) in text.lines().enumerate() {
                    self.lines.insert(at + offset, line.to_string());
                }
            }
            self.cursor = Pos::new(at, first_nonblank(&self.lines[at]));
        } else {
            let text = self.register.text.repeat(n);
            let after = !before && self.len(row) > 0;
            let at = Pos::new(row, col + usize::from(after));
            let end = self.insert_text(at, &text);
            self.cursor = Pos::new(end.row, end.col.saturating_sub(1));
        }
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// The visual selection as the region an operator takes.
    fn selected_region(&self) -> Region {
        match self.selection() {
            Some((a, b, true)) => Region::Lines(a.row, b.row),
            Some((a, b, false)) => {
                Region::Chars(a, Pos::new(b.row, (b.col + 1).min(self.len(b.row))))
            }
            None => Region::Chars(self.cursor, self.cursor),
        }
    }

    /// `p` in visual mode: the register takes the selection's place, as one
    /// change. The register keeps its text, so it can be put again.
    fn replace_selection(&mut self, region: Region) {
        let put = self.register.clone();
        if put.text.is_empty() {
            return;
        }
        self.checkpoint();
        self.mode = Mode::Normal;
        match region {
            Region::Lines(first, last) => {
                let all = last - first + 1 == self.lines.len();
                self.remove(region);
                for (offset, line) in put.text.lines().enumerate() {
                    self.lines.insert(first + offset, line.to_string());
                }
                if all {
                    self.lines.pop();
                }
                self.cursor = Pos::new(first, first_nonblank(&self.lines[first]));
            }
            Region::Chars(at, _) => {
                self.remove(region);
                let text = put.text.strip_suffix('\n').unwrap_or(&put.text);
                let end = self.insert_text(at, text);
                self.cursor = Pos::new(end.row, end.col.saturating_sub(1));
            }
        }
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// A command key in visual mode that is not a motion.
    fn visual_command(&mut self, c: char, n: usize) {
        let region = self.selected_region();
        let (first, last) = match region {
            Region::Lines(first, last) => (first, last),
            Region::Chars(a, b) => (a.row, b.row),
        };
        match c {
            'd' | 'x' => self.operate(Op::Delete, region),
            'D' | 'X' => self.operate(Op::Delete, Region::Lines(first, last)),
            'y' => self.operate(Op::Yank, region),
            'Y' => self.operate(Op::Yank, Region::Lines(first, last)),
            'c' | 's' => self.operate(Op::Change, region),
            'C' | 'S' => self.operate(Op::Change, Region::Lines(first, last)),
            '>' | '<' => {
                self.mode = Mode::Normal;
                self.shift(first, last, c == '>', n);
                self.clamp_cursor();
                self.want_col = self.cursor.col;
            }
            'J' => self.join(first, last.max(first + 1).min(self.last_row())),
            'p' | 'P' => self.replace_selection(region),
            'o' => std::mem::swap(&mut self.anchor, &mut self.cursor),
            'v' | 'V' => {
                let mode = if c == 'v' {
                    Mode::Visual
                } else {
                    Mode::VisualLine
                };
                if self.mode == mode {
                    self.leave_visual();
                } else {
                    self.mode = mode;
                }
            }
            _ => {}
        }
    }

    fn insert_key(&mut self, code: KeyCode, ctrl: bool) -> Action {
        let Pos { row, col } = self.cursor;
        let len = self.len(row);
        match code {
            KeyCode::Esc => self.leave_insert(),
            KeyCode::Char('c' | '[') if ctrl => self.leave_insert(),
            KeyCode::Char('w') if ctrl => {
                if col == 0 {
                    self.backspace();
                } else {
                    let start = self.word_back(self.cursor, false);
                    let start = if start.row == row {
                        start
                    } else {
                        Pos::new(row, 0)
                    };
                    self.remove(Region::Chars(start, self.cursor));
                    self.cursor = start;
                    self.revision += 1;
                }
            }
            KeyCode::Char('u') if ctrl => {
                self.remove(Region::Chars(Pos::new(row, 0), self.cursor));
                self.cursor.col = 0;
                self.revision += 1;
            }
            KeyCode::Char(_) if ctrl => {}
            KeyCode::Char(c) => self.type_text(&c.to_string()),
            KeyCode::Tab => self.type_text(&" ".repeat(SHIFT_WIDTH - col % SHIFT_WIDTH)),
            KeyCode::Enter => {
                let indent: String = self.lines[row]
                    .chars()
                    .take(col)
                    .take_while(|c| c.is_whitespace())
                    .collect();
                self.type_text(&format!("\n{indent}"));
            }
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => {
                if col < len {
                    self.remove(Region::Chars(self.cursor, Pos::new(row, col + 1)));
                    self.revision += 1;
                } else if row < self.last_row() {
                    self.remove(Region::Chars(self.cursor, Pos::new(row + 1, 0)));
                    self.revision += 1;
                }
            }
            KeyCode::Left => self.cursor.col = col.saturating_sub(1),
            KeyCode::Right => self.cursor.col = (col + 1).min(len),
            KeyCode::Up => self.cursor = self.vertical(-1),
            KeyCode::Down => self.cursor = self.vertical(1),
            KeyCode::Home => self.cursor.col = 0,
            KeyCode::End => self.cursor.col = len,
            _ => {}
        }
        if !matches!(code, KeyCode::Up | KeyCode::Down) {
            self.want_col = self.cursor.col;
        }
        Action::None
    }

    fn type_text(&mut self, text: &str) {
        self.cursor = self.insert_text(self.cursor, text);
        self.revision += 1;
    }

    /// Backspace in insert mode: the character before the cursor, or the
    /// line break at the start of a line.
    fn backspace(&mut self) {
        let Pos { row, col } = self.cursor;
        let start = if col > 0 {
            Pos::new(row, col - 1)
        } else if row > 0 {
            Pos::new(row - 1, self.len(row - 1))
        } else {
            return;
        };
        self.remove(Region::Chars(start, self.cursor));
        self.cursor = start;
        self.revision += 1;
    }

    /// Esc in insert mode: back to normal, the cursor one to the left as
    /// in vim.
    fn leave_insert(&mut self) {
        self.mode = Mode::Normal;
        self.cursor.col = self.cursor.col.saturating_sub(1);
        self.clamp_cursor();
    }

    /// A key on the `:`, `/` or `?` line.
    fn cmdline_key(&mut self, code: KeyCode, ctrl: bool) -> Action {
        let searching = self.mode == Mode::Search;
        match code {
            KeyCode::Esc => self.mode = Mode::Normal,
            KeyCode::Char('c' | '[') if ctrl => self.mode = Mode::Normal,
            KeyCode::Char('u') if ctrl => self.cmdline.clear(),
            KeyCode::Char(_) if ctrl => {}
            KeyCode::Char(c) => self.cmdline.push(c),
            KeyCode::Backspace => {
                if self.cmdline.pop().is_none() {
                    self.mode = Mode::Normal;
                }
            }
            KeyCode::Enter => {
                self.mode = Mode::Normal;
                let line = std::mem::take(&mut self.cmdline);
                if searching {
                    self.run_search(line);
                } else {
                    return self.run_command(line.trim());
                }
            }
            _ => {}
        }
        Action::None
    }

    /// Enter on the search line: an empty pattern repeats the last one.
    fn run_search(&mut self, pattern: String) {
        if !pattern.is_empty() {
            self.search = Some(Search {
                pattern,
                backward: self.cmdline_backward,
            });
        } else if let Some(search) = &mut self.search {
            search.backward = self.cmdline_backward;
        }
        let target = self.search_step(true, 1);
        self.cursor = target;
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }

    /// Enter on the `:` line.
    fn run_command(&mut self, command: &str) -> Action {
        match command {
            "" => {}
            "w" | "w!" => return Action::Write,
            "q" => return Action::Quit,
            "q!" => return Action::ForceQuit,
            "wq" | "wq!" | "x" | "x!" => return Action::WriteQuit,
            "noh" | "nohlsearch" => self.search_lit = false,
            "$" => self.goto_line(usize::MAX),
            _ => match command.parse::<usize>() {
                Ok(line) => self.goto_line(line),
                Err(_) => self.message = Some(format!("not an editor command: {command}")),
            },
        }
        Action::None
    }

    /// `:N`: the cursor on line `line`, counted from 1.
    fn goto_line(&mut self, line: usize) {
        let row = line.saturating_sub(1).min(self.last_row());
        self.cursor = Pos::new(row, first_nonblank(&self.lines[row]));
        self.clamp_cursor();
        self.want_col = self.cursor.col;
    }
}

/// The columns where `pattern` starts in `line`: a literal match, ignoring
/// case unless the pattern has an uppercase letter. Matches do not overlap.
fn match_columns(line: &str, pattern: &str) -> Vec<usize> {
    let exact = pattern.chars().any(char::is_uppercase);
    let norm = |c: char| if exact { c } else { fold(c) };
    let pattern: Vec<char> = pattern.chars().map(norm).collect();
    let line: Vec<char> = line.chars().map(norm).collect();
    let mut found = Vec::new();
    if pattern.is_empty() || pattern.len() > line.len() {
        return found;
    }
    let mut col = 0;
    while col + pattern.len() <= line.len() {
        if line[col..col + pattern.len()] == pattern[..] {
            found.push(col);
            col += pattern.len();
        } else {
            col += 1;
        }
    }
    found
}

/// The key after Ctrl-w: a pane focus move, a resize, or the keys toggle.
fn window_key(code: KeyCode) -> Action {
    match code {
        KeyCode::Char('h') | KeyCode::Left => Action::Focus(FocusMove::Left),
        KeyCode::Char('l') | KeyCode::Right => Action::Focus(FocusMove::Right),
        KeyCode::Char('w') => Action::Focus(FocusMove::Next),
        KeyCode::Char('p' | 'W') => Action::Focus(FocusMove::Prev),
        KeyCode::Char('<') => Action::Resize(Resize::Narrow),
        KeyCode::Char('>') => Action::Resize(Resize::Widen),
        KeyCode::Char('=') => Action::Resize(Resize::Reset),
        KeyCode::Char('v') => Action::ToggleKeys,
        _ => Action::None,
    }
}

mod plain;

#[cfg(test)]
mod tests;
