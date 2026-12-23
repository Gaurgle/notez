# notez architecture

The code map: what the structure is (measured) and the shape the owner
accepted. `nz-architect` keeps the as-is sections true; the target shape and
its rules are Andreas's. How the doc is used: `docs/agent-workflow.md`,
"Architecture". Scope model and storage design: `DESIGN.md`.

As-is sections measured 2026-11-08 at `main` = `642ee41`; module map,
dependencies and state re-measured 2026-12-09 at `main` = `a401031` (code
as of `0102b28`, 0.2.2) for the editor pane, the inspector and the todo
card. Counts are from `rg` over import paths, `wc -l`, and `#[test]`
markers; "non-test" lines are the lines before a file's `mod tests`.

## Overview

One Cargo workspace, two crates, one version (`0.2.2`, `docs/versioning.md`):

- `crates/notez-core`: the engine. Scopes, project discovery, config and
  registry, note aggregation, frontmatter and dates, todos, tags, search,
  migration, vault sync. Plain data in and out, no terminal I/O (measured:
  zero `println!`/`eprintln!`/`stdin` outside tests). Pinned by git rev from
  the desktop app epoz, so its public API and the on-disk formats are a
  contract.
- `crates/notez-cli`: the `notez` binary and its aliases (`todoz`, `treez`,
  `logz`, ...). Three layers inside: `cli` (clap types), `commands` (one
  module per subcommand), `tui` (ratatui browser with an editor pane, and
  the todo board).

Size: 54,147 lines of Rust in total (tests included). notez-core 5,719 of
them; notez-cli 48,428, of which `tui/` is 41,267 (`tui/tree/` 21,377).
The total on 2026-11-08 was 44,398 (notez-core 5,703, notez-cli 38,695);
almost all the growth since is in `tui/`.

## Module map

### notez-core (`crates/notez-core/src`)

| Module | Owns | Public types |
|---|---|---|
| `config/` (`mod`, `paths`, `metadata`, `registry`) | `config.toml`, per-machine `registry.toml`, synced `.notez-config.toml`; XDG paths | `Config`, `PathsConfig`, `EditorConfig`, `ToolsConfig`, `NotezMetadata`, `ProjectMetadata`, `ProjectRegistry`, `ProjectEntry` |
| `core/scope` | the four scopes | `Scope` |
| `core/project` | git toplevel discovery, `notez/` and `.notez/` stores, scratch gitignore | `Project` |
| `core/resolve` | scope to directory: `root`, `quick_notes`, `daily_logs`; the todos store names `TODOS_DIR` (`_todos`) and `TODO_FILE` (`TODO.md`) | |
| `core/aggregate` | walking every store into one list | `SourceKind`, `NoteEntry` |
| `core/frontmatter`, `core/dates` | the `---` block, `NoteDate` parsing | `NoteDate`, `NoteDates` |
| `core/note` | | `Note` |
| `todo/` (`mod`, `model`) | `TODO.md` parse and serialize, board load and save, tree edits (toggle, drag, add, remove, collapse) | `Task`, `TodoLine`, `CheckState` |
| `tags`, `note_tags` | flag definitions and `.tags` files | `FlagDef` |
| `filter` | `@type` and flag filter language | `Filter` |
| `search` | full-text search | `SearchHit` |
| `sync` | `commit_pending`, `auto_sync`, `pull_on_open` over `git` | `AutoSync` |
| `migrate` | notez-cli layout to notez | `PlanItem` |
| `util/` (`sanitize`, `tilde`, `tools`) | file names, `~` display, external tool lookup | |

Largest file: `todo/mod.rs`, 947 lines (629 non-test). 205 unit tests.

### notez-cli (`crates/notez-cli/src`)

| Layer | Files | Role |
|---|---|---|
| `main.rs` (1,104; 614 non-test) | | argv rewrite for aliases, `decide` which action, config load, auto-register discovered projects, `todo_view` (which board bare `todoz` opens), open-pull and after-sync around interactive sessions, help text |
| `cli/mod.rs` (334) | `Cli`, `Commands` | clap derive types only |
| `commands/` | 21 modules, `add` 1,341 lines (490 non-test), `tree` 1,073 (446), `agenda` 623 (326), `todo` 426 (312), the rest under 300 | one `run` per subcommand; `tree` and `todo` build the data and start a TUI session |
| `tui/` shared | `mod` (enter/leave, editor, Vim command mode), `header` (`SyncState`, `VaultRepo`), `footer` (the shared `Mode` enum), `panes`, `prompt` (`Prompt`, `Confirm`), `line_edit`, `notice`, `help`, `theme`, `text`, `clipboard`, `yank`, `sync` (`VaultSync` background runner), `sync_wave` (`SyncWave`, the list pane's wave after a synced vault), `quit` (`QuitDialog`, the `quit? y/n` question and its key rule), `tags`, `todo_rows`, `move_path` | widgets and session plumbing shared by both sessions |
| `tui/markdown`, `tui/highlight`, `tui/lint` | 1,931 (1,192 non-test), 895, 787 lines | preview rendering: pulldown-cmark, tree-sitter grammars, diagnostics (lint computed, not yet shown) |
| `tui/vim_edit.rs`, `vim_edit/{plain,tests}.rs` | 1,677 non-test lines, 101 in `plain`; tests in their own file (862 lines, 61 tests) | `VimEdit`: a modal text buffer as a pure state machine. `handle_key` returns an `Action` (write, quit, focus move, resize) for the owner to carry out. No drawing, no I/O, no ratatui: crossterm key types only. `plain` is the same buffer with the vim keys off |
| `tui/edit_panes.rs` | 750 (395) | `EditPanes`: geometry and focus of the three panes while the editor is open (tree, editor, preview), two draggable borders. Pure state; reuses the constants of `panes` |
| `tui/tree/` | 19 files, 21,377 lines total; `render` 2,866 (865 non-test), `input` 2,411 (1,941), `move_prompt` 2,028 (703), `preview` 1,768 (633), `bulk` 1,668 (664), `delete` 1,616 (438), `model` 1,593 (684), `editor` 1,580 (918), `inspector` 707 (425), `test_support` 697, `editing` 389 (157), `editor/keys` 326 (152) | the browser: `Forest` of `TreeNode`s built from `SectionSpec`s, one event loop in `input.rs` (lines 46 to 1819, 1,774 lines) |
| `tui/todo.rs` | 5,439 lines, 3,287 non-test, one file | the todo board: `run_board`, one `event_loop` (lines 1720 to 3232, 1,513 lines) |
| `tui/todo_arrange.rs` | 304 (144) | the board's moves on marked todos: `move_together` (`J`/`K`), `can_nest` and `nest` (`S`). Pure functions of the board. Used by `tui/todo.rs` only |
| `tui/todo_card.rs`, `tui/preview_motion.rs` | 977 (598), 545 (341) | the board's preview pane: `Card` draws one `TODO.md` from the board's rows with rolled-up `Progress`; `PreviewMotion` times the glide, the reveal and the bar tweens. Used by `tui/todo.rs` only |

Inside `tui/tree/`, added since 2026-11-08 (owner commits `aa41e86`,
`c578613`):

| Module | Owns | Used by |
|---|---|---|
| `editor` | `Editor`: one open file, its `VimEdit`, the saved text, the save and leave rules (`Leave`, `EditorOutcome`), drawing of the pane and its footer hints | `input` (the loop holds `Option<Editor>`), `editing` |
| `editor/keys` | `EditorKeys` (vim or plain, one value per session) and the pane's top border | `editor`, `input` |
| `editing` | what a key or a mouse event means while the editor is open and another pane has focus (`OutsideKey`, `EditMouse`); refuses rename, move, delete and create until the editor closes | `input` |
| `inspector` | `Inspector`: detail rows for the cursor row or the edited file, read once per row and kept until its `stat` changes | `input`, drawn from the loop |

Over the size limit of rule 7 (non-test lines): `tui/todo.rs` 3,287,
`tui/tree/input.rs` 1,941, `tui/vim_edit.rs` 1,677, `tui/markdown.rs`
1,192. Next below it: `tui/tree/editor.rs` 918, `tui/tree/render.rs` 865.
Functions over 300 lines: the two event loops, 1,774 and 1,513 lines; no
other function is over 200 (`main` is 172).

1,023 unit tests in `src`, 5 integration tests in
`tests/storage_scenarios.rs` (DESIGN.md scenarios A, C, E, I, J; B, D, F,
G, H, K have no test).

## Dependencies

Crate edge: `notez-cli -> notez-core` only. notez-core depends on no
workspace crate and no UI crate (serde, toml, dirs, chrono, anyhow, which,
walkdir).

Inside notez-core (`use crate::` edges, 19 counted): `todo -> config, core,
tags`; `filter -> tags`; `search -> core, config`; `migrate -> config, util`;
`config/registry -> core, util`; `core/resolve -> config`; `core/aggregate ->
config`; `core/project -> util`. No cycles beyond `config <-> core`
(`registry` uses `core::Project`, `resolve` and `aggregate` use `Config`).

notez-cli into notez-core (96 distinct file-to-module edges in `src`):
`core` 24, `config` 22, `util` 14, `tags` 13, `todo` 7, `sync` 6,
`filter` 6, `note_tags` 2, `search` 1, `migrate` 1.

Inside notez-cli:

- `main -> cli, commands, tui::header::SyncState, commands::tree::View`.
- `commands -> tui`: `commands/tree.rs:18-19` (`SyncState`, `run_tree`,
  `TreeContext`, `SectionSpec`, `NewNoteRoots`), `commands/todo.rs:21-22`
  (`SyncState`, `run_board`, `BoardContext`), `commands/cp.rs:13`
  (`clipboard`).
- `tui -> commands`: `tui/tree/mod.rs:41` (`commands::{add, mkdir,
  rename}`), used by the browser's new-note, mkdir and rename prompts
  (11 call sites in `input`, `new_note`, `folder`, `rename_prompt`), and
  `tui/tree/rename_prompt.rs:4` (`commands::agenda::is_daily_log`, since
  NZ-76). Together with the line above this is a `commands <-> tui` cycle.
- `tui -> cli`: none.
- The editor pane's edges stay inside `tui`: `tree/editor -> vim_edit,
  edit_panes, tree/preview, theme`; `tree/editor/keys -> tree/render,
  footer, theme`; `tree/editing -> tree/editor, tree/input, edit_panes,
  vim_edit`; `edit_panes -> panes`. `vim_edit` imports no ratatui and no
  notez-core; `edit_panes`, `preview_motion` and `tree/editor` import no
  notez-core.
- `tree/inspector -> notez_core::{core::dates, tags}`, `tree/{doc_type,
  model, preview}`, `clipboard`. `todo_card -> notez_core::{core, tags,
  todo}`, `theme`. `preview_motion -> theme`. `todo_rows` is shared by
  `tui/todo.rs` and `tree/{preview,render}`.

`git` is spawned by production code at 6 sites: in core `sync.rs:135` and
`core/project.rs:147`; in the CLI `commands/sync.rs:28,37` (pull and push
of the explicit `notez sync`), `tui/header.rs:114` (`git_output`, behind
the header's repo, upstream, fetch-age and dirty-count probes) and
`tui/sync.rs:124` (`head`). Every other `Command::new("git")` in `src`
(19 sites in 13 files, among them all of `commands/tree.rs`,
`commands/add.rs`, `commands/mkdir.rs`, `commands/logz.rs`,
`commands/todo.rs`, `main.rs`, `tui/tree/folder.rs` and
`core/resolve.rs`) is a fixture inside a `mod tests`, next to `build.rs`
and the integration test helper. The 2026-11-08 count of 14 files did not
separate the two.

No layer test exists; the edges above are hand-counted with `rg`.

## Runtime and data flow

1. `main` rewrites argv for the alias the binary was invoked as
   (`rewrite_for_symlink`), parses `Cli`, loads `Config`, and runs
   `decide` to pick an action: a subcommand, the quick-note shorthand, or
   the browser for bare `notez`.
2. A subcommand's `commands::<name>::run(...)` does the work and prints.
   `add` creates the note file, then `main::report_created` opens it in the
   editor and syncs if asked.
3. The browser (`commands/tree.rs`) resolves the repo, registry and
   metadata, calls `notez_core::core::aggregate::collect_all`, groups the
   entries into `SectionSpec`s (one per store, ordered current repo, then
   global, then other projects, per DESIGN.md "TUI aggregation"), and hands
   them to `tui::tree::run_tree` with a `rebuild` closure. The session
   returns changed `.tags` maps per tag root and the caller persists them.
4. The todo board: `main::todo_view` picks the scope and whether the board
   shows every store of the project (bare `todoz` in a project does; in
   the vault it is the global board). `commands/todo.rs::build_board`
   then calls `notez_core::todo::load_board` for the global board, or
   `todo::load_single_todo` once per store under a header row it
   synthesizes, and appends the code TODOs it scans with `rg`. Then
   `tui::todo::run_board`. The session returns `BoardOutcome { items,
   dirty }`; only dirty source files are rewritten through
   `todo::save_todos_for`.
5. Around both sessions `main` runs the opening pull
   (`notez_core::sync::pull_on_open`), classifies it into a
   `tui::header::SyncState` for the header, and runs `auto_sync` after.
   Inside a session `g` runs `tui::sync::VaultSync` in a thread; the board
   also polls source files (`probe_*`) and reloads on change.
6. The preview pane (both sessions) reads the selected file and renders it
   through `tui::markdown` or `tui::highlight`, cached by `PreviewKey`.
   On the board the preview of a `TODO.md` is `tui::todo_card::Card`,
   drawn from the board's rows in memory, with `PreviewMotion` timing its
   moves.
7. The editor pane (browser only): `e` or Enter on a note calls
   `tree::editor::Editor::open_with`, which reads the file into a
   `VimEdit`. A key goes event loop, `Editor`, `VimEdit::handle_key`; the
   buffer answers with an `Action`, the `Editor` turns it into an
   `EditorOutcome` (close, quit, open another file) and the loop carries
   that out. A save (`:w`, Ctrl-s or the leave prompt) writes the file
   (`tree/editor.rs:192`). While the editor is open the preview pane
   renders the buffer, not the file, and `tree::editing` decides what a
   key means in the other two panes. `o` opens the external editor as
   before.

epoz calls notez-core directly (at least `todo::load_board`, per
DESIGN.md) and shares every on-disk format.

## State and who changes it

| State | Lives | Written by |
|---|---|---|
| `config.toml`, `registry.toml` | XDG config dir | `notez_core::config` (`Config::save`, `ProjectRegistry::save`); `main::register_discovered` and `commands/{attach,detach,setup,init}` call them |
| `.notez-config.toml` | vault root, synced | `notez_core::config::metadata` |
| Note files | the four scope roots | created by `commands/add.rs` (`create_new_note_file`, `create_dated_in_dir`), `commands/log.rs`, `commands/logz.rs`; renamed, moved and deleted by `commands/rename.rs`, `commands/mkdir.rs`, `tui/move_path.rs` (4), `tui/tree/delete.rs` (2), `tui/tree/rename_prompt.rs` (2); contents edited by the external editor and, since 0.2.2, by the browser's editor pane (`tui/tree/editor.rs:192`, `Editor::save`, the one content write site in `tui/`) |
| `TODO.md` files | per store and `_todos/<category>/` | `notez_core::todo::{save_all_todos, save_todos_for}` (`todo/mod.rs:480`); `commands/todo.rs` calls `save_todos_for` after the session, and the board calls it inside the session before a sync, on a reload (`R` or a change on disk) and when it adds a category (`tui/todo.rs:2396,2753,3160,3177`). Two writers outside core: `commands/todo.rs:70` (`quick_add` appends a `- [ ]` line to the file's text) and `tui/todo.rs:2748-2749` (the board's new-category prompt creates the folder and an empty `TODO.md`, global board only) |
| `.tags` | per tag root | `notez_core::note_tags` (1 write site). The browser edits the maps in memory, retires keys on rename, move and delete (`bulk`, `delete`, `move_prompt`, `rename_prompt`), and returns them to `commands/tree.rs` to persist |
| The vault git repo | `~/notez` | `notez_core::sync` for commit, pull, push; `commands/sync.rs:28,37` runs its own pull and push; `tui/header.rs:114` and `tui/sync.rs:124` read it directly (see Dependencies) |
| Frontmatter | inside notes | `notez_core::core::frontmatter::set` is the one writer of a key; its only callers are `commands/add.rs:247,250` (`due` and `event` at creation, `notez add --due/--on`). No code changes a key of an existing note. A save from the editor pane rewrites the whole file, block included |
| Session state (cursor, modes, panes, search, drag, prompts) | locals of `tui/tree/input.rs::event_loop` (46 `let mut` locals) and `tui/todo.rs::event_loop` (48), plus `Forest` for the tree. Animations are locals too: `YankFlash` (`tui/yank.rs`) and `SyncWave` (`tui/sync_wave.rs`), which a reload does not touch. The quit question is a `QuitDialog` local (`tui/quit.rs`) in each loop. A mode is a `bool` or an `Option` local; `footer::Mode` is derived from them for the footer and the pane borders | the event loops only; nothing escapes a session except the outcomes above |
| The editor pane (open file, buffer, undo history, unsaved changes, vim or plain keys, pane split, inspector cache) | `Option<Editor>`, `EditPanes`, `EditorKeys` and `Inspector` locals of the tree's `event_loop`; the buffer inside `Editor.vim` (`VimEdit`) | `Editor::handle_key` and the loop. Nothing but a save leaves the session. An unsaved buffer is never dropped silently: `:q` refuses, and `q`, Ctrl-c and opening another file ask to save, discard or keep editing |

## Where the domain rules live

In notez-core, as intended: scope to path (`core/resolve`), store discovery
and the scratch gitignore (`core/project`), what counts as a note
(`core/aggregate`), the `---` block and date grammar (`core/frontmatter`,
`core/dates`), `TODO.md` syntax and tree semantics (`todo`), flags and the
filter language (`tags`, `filter`), sync order and refusal (`sync`),
migration (`migrate`), file-name sanitising (`util/sanitize`).

In the CLI, where epoz cannot reach them:

- Note creation: title to file name with `-N` suffixes, the quick-note
  folder and scope flip, dated notes (`commands/add.rs:186-304`,
  `parse_due`/`parse_on` at 87-118).
- The agenda: which dates of a note or todo become entries, what a daily
  log is (`commands/agenda.rs:77-189`, `agenda`, `is_daily_log`,
  `todo_entries`, `note_entries`).
- Section ordering and labels of the aggregated tree
  (`commands/tree.rs:135-404`, `scope_rank`, `section_meta`,
  `sections_from_entries`), and the `tag_root` rule (personal and global
  share the vault's `.tags`, other stores keep their own).
- The browser's view scopes and document types (`tui/tree/scope.rs`,
  `tui/tree/doc_type.rs`), and the move rules (`tui/move_path.rs`).
- Store names as literals: `core/resolve` names `quick_notes`,
  `daily_logs` and the todos store (`TODOS_DIR`, `TODO_FILE`, NZ-80), and
  core's `todo` and `migrate` and the CLI's `commands/{todo,add}.rs`,
  `tui/todo.rs`, `tui/lint.rs` and `tui/tree/{render,doc_type,delete}.rs`
  read `TODOS_DIR` and `TODO_FILE` from it. `00_quick-notes`, `daily*`
  and the alias names were not recounted. Measured 2026-12-09:
  `tui/tree/rename_prompt.rs:37` keeps its own `TODO_FILE = "TODO.md"`
  (NZ-76), and the store folders `personal`, `notez` and `.notez` are
  path literals in `commands/tree.rs` (12 sites), `commands/agenda.rs`
  (2), `commands/nav.rs`, `tui/todo.rs:1018-1020` (`scope_of`),
  `tui/tree/new_note.rs:60` and `tui/tree/move_prompt.rs:340`, as they
  are in core outside `core/resolve` (`todo/mod.rs:400-416`,
  `aggregate`, `project`, `migrate`).
- Which stores a board shows and under which header rows
  (`main.rs` `todo_view`, `commands/todo.rs:96-195` `build_board` and
  `push_store`), and the quick add's line format (`commands/todo.rs:44-75`).
- How todo progress rolls up into a file's bar and a task's meter
  (`tui/todo_card.rs`, `weighted`): presentation today, a rule the day
  epoz shows the same number.

## Target shape

Drafted by the architect from `DESIGN.md`, `docs/versioning.md` and the
`notez-core` crate doc. Accepted by the owner 2026-11-08 ("I trust you
regarding the new shape"), with his reason for rule 7: a similar project
ended up with `app.rs` and `main.rs` files past 10,000 lines, which is
neither clean code nor encapsulation. Changes to this section are his.

1. **Core is the engine.** Every rule about files on disk (where a scope
   lives, what a note or todo is, how a name, a date or a tag is written,
   how the vault syncs) lives in `notez-core` and returns plain data. No
   terminal, no ratatui, no prompts, no `println!`.
2. **One direction.** `main -> commands -> tui -> notez-core`, and
   `tui -> notez-core`. `tui` never imports `commands`; `commands` import
   `tui` only to start a session and read its outcome. `cli` is types only.
3. **Sessions own their state and return outcomes.** A TUI session holds
   its cursor, modes and buffers privately and returns what changed
   (`BoardOutcome`, the `.tags` maps). Files are written by core functions
   or by the command that started the session, never from a keystroke
   handler.
4. **git goes through `notez_core::sync`.** Vault state (dirty count,
   upstream, head) is read through one core probe; no CLI or TUI module
   spawns `git` itself except for project discovery already in core.
5. **Store names in one place.** `_todos`, `TODO.md`, `00_quick-notes`, the
   daily-log folder and the default folders are named once in core
   (`core/resolve` or config), never as string literals in the CLI.
6. **Contract discipline.** A change to notez-core's public API or an
   on-disk format is a minor bump with a `notez-core` changelog subsection
   (`docs/versioning.md`); epoz compatibility is checked before merge.
7. **Size.** A file stays readable in one sitting: 1,000 non-test lines
   per file and 300 lines per function, applied to new and touched code.
   `tui/todo.rs` is the one standing exception until P2 (the board split)
   lands; the other files over the limit shrink as tickets touch them.

## Owner items

Open: none.

Decided 2026-11-08. Andreas accepted the target shape and delegated the
rest of this survey's items to the architect's recommendation; each stays
reversible by his word.

1. Target shape: accepted as written above.
2. Size guideline: 1,000 non-test lines per file, 300 per function (rule
   7). At the time: `tui/todo.rs` 3,059 non-test lines with a 1,425-line
   `event_loop`; `tui/tree/input.rs` 1,692 with a 1,559-line `event_loop`;
   `tui/markdown.rs` 1,192.
3. Core API moves: the agenda (`commands/agenda.rs`) moves into notez-core
   when ticketed, as a minor bump with a `notez-core` changelog entry;
   note creation (`commands/add.rs`) waits for a ticket that needs it.
4. Layer test: wanted. A unit test in notez-cli that scans `src` for
   `use crate::commands` under `tui/` and for `Command::new("git")`
   outside the allowed files, so rules 2 and 4 run under `cargo test`.

Refactor proposals from the 2026-11-08 survey, for the lead to ticket, in
the recommended order. Each names one seam, the rule it restores and what
it must not change.

- **P1 Todos store name in core.** Add the todos store to `core/resolve`
  next to `quick_notes` and `daily_logs`; replace the `_todos` and
  `TODO.md` literals in `commands/todo.rs`, `tui/todo.rs`,
  `tui/tree/{render,doc_type,rename_prompt}.rs`, `main.rs`,
  `commands/nav.rs`. Rule 5. No path written may change. Before or with
  NZ-76.
- **P3 `SyncState` and `VaultRepo` out of `tui/header.rs`** into
  `notez_core::sync`. Removes the `commands -> tui::header` edge (rule 2).
  Header text unchanged.
- **P4 Note creation into core** (`create_new_note_file`, `suffixed_name`,
  `quick_scope`, `create_dated_in_dir` from `commands/add.rs`) so
  `tui/tree/new_note.rs` imports core, not `commands`. Removes the
  `tui -> commands` edge; with P3 ends the cycle (rule 2). File names
  produced unchanged. Minor bump (item 3).
- **P2 Split `tui/todo.rs`** into `tui/todo/{mod,model,input,render,
  preview}.rs` on the tree's pattern, with a `Board` state struct in place
  of the loop's mode locals. Rule 7. No keybinding, drawn row or saved byte
  changes; the unit tests are the net.
- **P5 Agenda into `notez_core::agenda`** (`agenda`, `todo_entries`,
  `note_entries`, `is_daily_log`), `run` and JSON output stay in the CLI.
  Rule 1. Minor bump (item 3).
- **P6 One vault probe in core** replacing the direct `git` calls in
  `tui/header.rs`, `tui/sync.rs`, `commands/sync.rs`, `commands/tree.rs`.
  Rule 4. The sites were counted, not read: the ticket lists what each one
  asks git before merging them.

## Keeping it true

- A ticket that adds a module, moves a responsibility, adds an event or a
  kind of state, or changes a dependency edge updates the as-is sections
  in the same ticket; the reviewer checks it against the diff.
- The architect re-measures on a survey (milestone retro, after a batch of
  refactor tickets, or two open `Structure` notes) and records the date
  and commit at the top.
- Re-measure with: `rg -o "use crate::([a-z_]+)" crates/notez-core/src`,
  `rg -o "notez_core::([a-z_]+)" crates/notez-cli/src`,
  `rg -n "crate::commands" crates/notez-cli/src/tui`,
  `rg -n 'Command::new\("git"\)' crates`, and `wc -l` over
  `crates/**/*.rs`.
