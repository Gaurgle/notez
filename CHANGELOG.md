# Changelog

All notable changes to notez are recorded here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses
[Semantic Versioning](https://semver.org/spec/v2.0.0.html); see
[docs/versioning.md](docs/versioning.md) for what each bump means here.
Both crates, `notez-core` and `notez-cli`, share one version. Changes to the
`notez-core` public API or to any on-disk format go under a `notez-core`
subsection, because epoz pins the crate by git rev and reads this file to
decide when to move its pin.

## [Unreleased]

### notez-cli

- todoz: `S` makes a todo, or all marked todos, a subtask of a todo you
  choose, at either subtask level.
- todoz: `m` marks todos, and `J`/`K` move all marked todos together. Marked
  todos with gaps between them close up in their own order.
- todoz: the sync key is now `r`; it was `S`. The tree keeps `S`.

## [0.2.2] - 2026-12-09

### notez-core

Dates on notes and todos, read-only (NZ-48, design in
`docs/design-nz47-dates.md`). The workspace version is 0.2.0. Nothing in
notez writes a date into a file yet. epoz's pinned rev is unaffected until
it moves; after a move, every addition below is additive for serde.

- New module `core::frontmatter`: `split`, `get` and `set` for the
  Pinz-style `---` block at the top of a note. `set` changes one key and
  keeps every other byte; it has no caller yet.
- New module `core::dates` with the `NoteDate` type (`date` plus an
  optional `time`), parsed from `YYYY-MM-DD` or `YYYY-MM-DDTHH:MM` and
  serialized as that string. Any other value is not a date.
- `core::dates::NoteDates` (`created`, `due`, `event: Option<NoteDate>`),
  read on demand: `NoteDates::from_text(text, file_name)` is pure, and
  `NoteDates::read(path)` reads at most the first 4 KiB of a file (a read
  error gives no dates). Values come from the frontmatter; `created` falls
  back to a `Date:` line near the top, then a `YYYY-MM-DD-` or
  `YYYY-MM-DD-HHMMSS-` filename prefix. `NoteEntry` and `collect_all` are
  unchanged.
- `Task` gains `due: Option<NoteDate>`, the one new field on an existing
  type. It is read from an `@YYYY-MM-DD` or `@YYYY-MM-DDTHH:MM` word on the
  line (the last such word, if several) and written back after the text and
  before the tags (`- [ ] text @2026-10-20 #prio`). Code that builds a
  `Task` with a struct literal must add the field.
- New `todo::parse_todo_lines`, returning `TodoLine` values that carry the
  due date. `parse_todos_from_content` keeps its tuple signature and output,
  with the `@date` word left in the text.
- New constants `core::resolve::TODOS_DIR` (`"_todos"`) and
  `core::resolve::TODO_FILE` (`"TODO.md"`) name the todos store once
  (NZ-80). Additive; no path or on-disk byte changes.

### todoz board

The workspace version is 0.2.1. No change to `notez-core` or to any on-disk
format.

- Bare `todoz` in a project shows every store of the project: public,
  personal, and scratch when `.notez/` exists. A scope flag narrows the
  board to one store. A quick add still writes to one store.
- In the vault, with no scope flag, `todoz` opens the global board and a
  quick add goes to the global `TODO.md`. Before, it showed three empty
  project stores and a quick add made a `notez/` folder in the vault.
- The preview pane is a card drawn from the board's rows: scope chip, file
  progress bar, a meter for the selected main task, and the todos as a tree
  that follows the board's folds. It shows a check before the board saves.
  It does not show free text of a `TODO.md`.
- Progress rolls up: a main task is the mean of its subtasks, and a subtask
  with subtasks of its own is the mean of those.
- The preview animates: the highlight glides, a new file fades in, and the
  bars fill.
- The list has one fold chevron for headers and parents, darker per level.
  A folded parent shows `+N` hidden subtasks. A selected main task shows
  its progress in the bottom border.
- `a` on a parent says why it does nothing: a parent follows its subtasks.
- `h` / Left on a todo inside a branch moves the cursor to its parent, as
  in the tree browser. `h` again folds the parent. Before, `h` did nothing
  on a child.
- Fold chevrons are mauve, open or folded. A folded chevron stays bold.
- Done todos in the preview are dimmed, not struck through, as on the board.
- The delete confirmation takes `y` only, as the tree browser's. Enter no
  longer deletes.

### Tree browser

The workspace version is 0.2.2. No change to `notez-core` or to any on-disk
format.

- An editor pane with vim keys: `e` edits the selected file beside the tree
  with a live preview. Normal, insert, visual and visual-line modes, counts,
  operators with motions and text objects, undo and redo, `/` search and a
  `:` line (`:w`, `:q`, `:wq`, `:x`, `:q!`). The footer shows the mode as a
  badge, the gutter shows relative line numbers, and insert mode has a bar
  cursor. Unsaved changes are never dropped silently.
- While editing, the tree, the editor and the preview are three panes at
  1/5, 2/5, 2/5. Both borders have a grip to drag; `<` `>` move the focused
  pane's border and `=` resets. Ctrl-w `h`/`l`/`w` or Tab move focus from
  the editor, and `e` on another file in the tree switches to it.
- Vim keys in the editor can be turned off for plain typing: Ctrl-w `v`, or
  a click on the `vim` / `plain` label in the editor's border. Session only.
- Every pane names itself on its top border: ` 1 files `, ` 2 preview ` and
  ` 2 editor · name.md `.
- An inspector under the list (`i`): path, type, size, line and word counts,
  modified time, note dates and tags of the row under the cursor, or what a
  folder holds. Read once per change on disk, never on a redraw.
- The filter keeps its find: a folder found by its name opens onto its
  contents (tag and `@type` tokens still apply), and Esc clears the filter
  with the cursor left on the found row, in the full tree.
- Sections and folders show the board's mauve fold chevron in place of the
  grey triangles.

## [0.1.0] - 2026-10-15

First versioned release. Everything below shipped before versioning began.

### Storage and sync

- Two-axis scope model: personal or project, public or private, plus local
  scratch notes, stored as plain markdown in the notez vault.
- Global folder tree under `~/notez/`, with notes bound to no project.
- Project registry and per-project metadata; notez repos are registered
  automatically.
- Interactive sessions pull the vault when they open (NZ-1) and commit and
  push it when they end, committing pending changes before pull and push.
- Exit sync stays quiet when the remote is unreachable (NZ-6).
- Creating a note never overwrites an existing file (NZ-9), and a file that
  exists but cannot be read is never replaced (NZ-10).
- Names that sanitizing would alter are refused, and the todo store is
  protected from rename and delete (NZ-20, NZ-26).
- Importance tags stored per note in `.tags`.
- `notez migrate-from-legacy` imports notes and projects from the old
  notez-cli layout.

### CLI

- Bare `notez` opens the project view; scope flags (`-g`, `-p`, `-l`) turn
  the words that follow into a quick note (NZ-7).
- Public notes by default, `-p` for private, and `notez quick`.
- Commands: `add`, `log`, `logz`, `edit`, `nav`, `search`, `rename`,
  `mkdir`, `todo`, `init`, `attach`, `detach`, `sync`, `setup`, `list`,
  `completions`, plus a command picker.
- argv-0 aliases: `todoz`, `zlog`, `logz`, `zlogs`, `znote`, `treez`,
  `editz`, `findz`.
- Full-text search across notes and project docs.
- `install.sh` builds, installs, codesigns and links the aliases, and shows
  cargo's build progress and timing (NZ-35).
- CI builds and tests on ubuntu and macos (NZ-19).

### Tree browser

- Unified default view across scopes, with scope badges (NZ-13, NZ-21).
- Create (NZ-8), rename, delete (NZ-12) and move notes, and change their
  scope (NZ-15).
- Folders: list, create, rename, delete and move (NZ-14).
- Multi-select with `Space` for bulk delete, move and set scope (NZ-16).
- Shared context footer and per-view help overlay (NZ-2).
- Header line with sync state, dirty count and note counts (NZ-3).
- Resizable split, preview fold and pane focus (NZ-4).
- Reload on demand and when files change (NZ-34).
- `Esc` never quits the browser or the todo board (NZ-37).
- Tight left margin and real branch lines (NZ-31).
- Fixed three-column tag field, two tags per cell (NZ-38), and five fixed
  importance dot slots (NZ-40).
- Check-list icon for the todo store and `TODO.md` rows (NZ-24).
- Empty stores are listed.

### todoz

- Todo board across the global store and every project's `TODO.md`, with
  nested tasks, tri-state check boxes, drag and reorder, and quick-add.
- Layout matches the tree browser: cursor row, branch lines and margin
  (NZ-41).

### Preview

- Markdown rendering in the preview pane, toggled with `p` (NZ-25), including
  tables and footnotes (NZ-36).
- Syntax highlighting with tree-sitter for Rust, Python, Kotlin, Java, C,
  TOML, JSON, Bash and Markdown (NZ-27).
- Language suffix on the preview border; `p` toggles highlighting too
  (NZ-39).
- Scrolling with `Shift+Up`/`Shift+Down` and page keys (NZ-22).
- Lint diagnostics for syntax and markdown (NZ-28, first pass): the lint
  module landed but is not yet shown in the UI.

### notez-core

The public API that epoz builds on, as of this release. Later entries record
changes to it and to the on-disk formats.

- Scopes and notes: `Scope`, `Note`, `Project` (`core`), and scope
  resolution in `core::resolve`.
- Config and registry: `Config`, `ProjectRegistry`, `NotezMetadata`
  (`config`), read from the config and registry TOML and from
  `.notez-config.toml`.
- Aggregation: `core::aggregate::collect_all` and `collect_in_scope`,
  returning `NoteEntry` values.
- Todos: `todo::load_board`, `load_scope_board`, `save_todos_for` and the
  `Task` and `CheckState` model, over the `TODO.md` conventions.
- Tags: `tags` (inline flags) and `note_tags` (the `.tags` file).
- Search and filtering: `search::search_notes`, `filter`.
- Migration: `migrate::plan` and `migrate::apply`.
- Sync: `sync::pull_on_open`, `auto_sync`, `commit_pending` and the
  `AutoSync` result.

[Unreleased]: https://github.com/Gaurgle/notez/compare/v0.2.2...HEAD
[0.2.2]: https://github.com/Gaurgle/notez/compare/v0.1.0...v0.2.2
[0.1.0]: https://github.com/Gaurgle/notez/releases/tag/v0.1.0
