# notez

A local-first note-taking tool with a CLI/TUI. Cross-machine portable rewrite of [notez-cli](https://github.com/Gaurgle/notez-cli) (now deprecated).

**Naming:** `notez` is the CLI and core (`crates/`). The desktop app, **epoz**, lives in [its own repo](https://github.com/Gaurgle/epoz) and builds on `notez-core`.

## What it is

- Two axes, not four silos: **accessibility** (personal vs public) x **binding** (project vs global). Default = public+project: committed with the repo, shared with collaborators (outside a repo it falls back to `~/notez`). `-p` = personal+project: private notes in your own notez repo, synced across your machines, never touching the project repo. `notez add` writes to the scope root; `notez quick` (or `notez add quick`) writes a private quick note to `00_quick-notes/`. `-g` = personal+global: the `~/notez` repo itself, for notes bound to no project. `-l` = scratch: gitignored, this machine only.
- One model that surfaces everything from the CLI or epoz: local scratch, personal-per-project, public-with-team, and global cross-project notes.
- A full todoz todo manager: tags, subtasks, drag-to-reorder.
- Cross-machine portable. No OS symlinks. No absolute paths persisted. Per-machine project registry; private notes stay private by living in your own repo.

## Repository layout

A Cargo workspace:

```
crates/notez-core/   # scopes, aggregation, todoz model, tags (GUI-agnostic)
crates/notez-cli/    # the `notez` binary (+ todoz/zlog symlink dispatch)
```

## Desktop app

The desktop app, **epoz**, moved to its own repo:
[Gaurgle/epoz](https://github.com/Gaurgle/epoz). It uses `notez-core` as a
library, so notes and todos round-trip between `notez`, `nvim` and epoz.

## CLI

The CLI surface mirrors notez-cli's. Working today:

```
notez add        notez quick       notez log
notez mkdir
notez attach     notez detach      notez list
notez sync       notez setup       notez completions
notez init       notez --help      notez migrate-from-legacy
notez search     todoz             todoz -g
notez tree       notez -g tree     notez edit
notez cp         notez cpwd
notez            notez -g <title>  notez -p <title>
notez nav        notez logz        notez logs
notez agenda
```

**todoz** is the full interactive board TUI (tags, subtasks, drag-to-reorder,
`#tag` filtering, code-TODO scanning, mouse support); `todoz "item"` quick-adds
without opening it. Bare `todoz` in a project shows all of the project's
stores, each in its own section: public, personal, and scratch when `.notez/`
exists. `-p` or `-l` narrows the board to that one store. A quick add still
writes to one store: public by default, personal with `-p`. Personal todos
live in the vault, so the combined view never commits them. The vault is a
git repository but no project: with no scope flag, `todoz` there opens the
global board and a quick add goes to the global list. A section
header or parent todo shows a chevron that folds and unfolds it, a shade
darker at each level down. A folded parent shows `+N`,
the count of subtasks it hides. On a main todo with subtasks, the list's
bottom border shows its rolled-up bar and percent, and how many of its
subtasks are done. `a` marks a todo almost
done. It works on todos without subtasks, because a parent's state follows its
subtasks. Saves rewrite only the files you actually edited, and the
footer warns if a `TODO.md` contains non-todo text a save would drop.

**Due dates in todoz.** `D` on a todo opens a small popup centred over the
board pane holding its current due date: `2026-10-20` sets that date, `+3d`
today plus three days, `+1w` today plus a week, `+2m` two months on and `+1y`
a year on (a day past the end of a shorter month becomes its last day, so
`+1m` from 31 January is 28 February), and `clear` removes it; `Esc` cancels.
The value turns green as you type once it reads as one of these, red while
it does not. `Enter` on a value it cannot read changes nothing: the popup
stays open with your text and says why beneath it. The footer keeps its
keys while the popup is open. The date
is written as an `@2026-10-20` token after the text, before the tags. Headers
and code TODOs take no due date. `e` edits a todo's text in the same kind of
popup, filled with the current text; `Enter` saves, `Esc` cancels.

**Copying from todoz.** `yy` copies the selected row: a todo or subtask its
line as the board saves it (`- [ ] call the bank @2026-10-20 #prio`, a
subtask with its indent), a section header its whole `TODO.md` (as on disk,
or as the save will write it while the file has unsaved edits), a code TODO
its source line. `yp` copies the absolute path of the row's `TODO.md`, or a
code TODO's source file. The footer confirms with `copied 1 todo`,
`copied 1 subtask`, `copied 1 code todo` or, on a header, `copied N todos`,
or `copied path`, and the row flashes, swept from the left for `yy` and
from the right for `yp`, then fading; a failed copy shows its error and no
flash.

**The todoz preview.** A right pane shows the selected todo's file as a card.
The card has a scope chip and the file's name, then a progress bar and a
count of open, almost and done top-level todos. Right of the count, a task
meter stretched over the rest of the row shows the main task the cursor is
in, under that task's title. Only a finished bar reads 100%. These rows stay pinned while
the todos scroll. Progress rolls up. A main task is the mean of its direct
subtasks. A subtask with subtasks of its own is the mean of those, so with 4
subtasks each subtask is 25%, however many subtasks it has. The file's bar
is the mean of its main tasks. An almost todo shows in yellow but adds
nothing to the percent. Below the pinned rows the todos form a tree with
state glyphs and due pills. The tree follows the board's folds: a folded
parent hides its subtasks and shows `+N`. A todo's title takes its first tag's colour. A
due pill is red when overdue and peach when due today. The card is drawn
from the board's rows, so a check or an edit shows at once, before the
board saves. The card scrolls to the selected todo and highlights its
rows. A section header shows
its file with nothing highlighted. A code TODO shows its source file. The
bottom border shows the todo's due date. The pane moves with the cursor. The
highlight glides to the next todo in the same file (240 ms). It glows in
flight and settles as it lands. Another file, or a preview that unfolds,
resolves top-down out of the background. Its bar and task meter fill from
empty. They grow or shrink when a check changes them, and the meter moves
when the cursor goes to another main task. Any scroll of the preview
ends a glide at once. The pane is read-only. It is open at start
in a terminal 120 columns or wider and folded below; `p` shows or hides it,
and says `too narrow for a preview` when the board cannot hold both panes.
The pane keys are the tree's: `<` / `>` resize, `=` resets the split, `1` /
`2` focus the list or the preview (`2` on the focused preview folds it),
`tab` switches, and the grip on the border drags. With the preview focused,
`j`/`k` and PgDn/PgUp scroll it; the wheel scrolls whichever pane is under
the pointer. It shows the file as saved, so edits not yet saved appear after
the next save or reload.

**notez search** (alias `findz`) is case-insensitive full-text search across
every note source: global root, every registered project's scopes, and each
project's `docs/*.md` (surfaced as `docs`; disable with `project_docs = false`
under `[paths]` in config.toml).

**notez agenda** (`notez agenda [--days N] [--json]`) lists what is coming up across
every scope: notes with a `due:` or `event:` date in their frontmatter, and
unchecked todos with an `@YYYY-MM-DD` token. Overdue entries come first,
then one group per day from today through today + N days (default 7). Each
line shows the date (and time when set), the kind (`due`, `event` or
`todo`), the note's first heading or file name (or the task text), and its
scope or project. Daily logs, checked todos and notes that only have a
`created` date are left out, and a date that does not parse is ignored.
When nothing is scheduled it prints one line and exits 0.
`--json` prints the same agenda as one uncoloured JSON document (`today`,
`days`, `overdue`, `days_list` of `{date, entries}`; each entry has `date`,
`time`, `kind`, `title`, `path`, `scope` and `project`), empty arrays when
nothing is listed.

**notez tree** is the interactive tree browser (sections per scope and
project including `docs`, tag strip + `#tag` filtering, preview pane,
open-in-editor). Tag changes write only `.tags` roots that actually changed.
A bare `notez` opens it too. With no scope flag it shows everything in one
view: the current repository's sections first (personal, public, docs and
scratch), then the vault's global notes, then every other project;
outside a repository the first group is absent. Only the current
repository's sections open expanded, and only when it has a `notez/` or
`.notez/` folder; everything else opens collapsed. A flag
narrows the view: `-g` the vault's global notes only (not the `personal/`
folders), `-p` only the project's personal notes, `-l` only its scratch
notes. It opens even when the view has no notes yet, with an empty-state
line pointing at `n` that names the scope in a narrowed view. A project's
stores (`personal/<project>/`, `notez/`, `.notez/`) are listed whenever their
folder exists, even with nothing in it, so `n` and `N` can create the first
note or folder there. A narrowed view lists only its own store that way.

**Registering projects.** The browser lists the current repository and every
project in the per-machine registry. A repository registers itself the
first time any notez command runs inside it while it has a `notez/` or
`.notez/` folder, with a one-line `registered <name>` notice; `notez attach`
is only needed for a repository without either folder, or to pick a name.
Auto-registration never replaces an existing entry, skips the vault itself,
and does not run for `attach` or `detach`, so a detached repository stays
detached until its next other notez command.

**Reload.** `R` lists the tree again from disk, so a note written by the
editor, by `notez add` in another shell or by a sync shows up; the cursor
row, open folders, the filter, marks and unsaved tag edits stay, and the
footer says `reloaded`. The tree also reloads by itself: after 2 seconds
without input it compares the modified times of the section roots and the
open folders with its last look (no file is read) and reloads on any
change, saying `reloaded (files changed)`. It does not look while a
prompt, a mode, the help or a split drag is open, and a change inside a
closed folder waits for the next reload. The todo board reloads the same
way: `R` saves any unsaved edits, then reads its `TODO.md` files again,
keeping the cursor row, folds, focus and the filter, and after 2 seconds
idle it compares the modified times of the files it shows (and, on the
global board, the `_todos` folder) and reloads on any change, except when
a changed file has unsaved edits on the board: then it leaves the board
alone and the footer asks for `R`.

A row starts with a one-column gutter (the mark of a marked row), then a
tag field of five dots, one per tag in their fixed order (1 to 5), so the
tree never shifts as tags come and go. A set tag is a `●` in its colour,
an unset one a dim `·`, as on the todo board. A folder or section row
shows every tag its notes carry, and leaves the field blank when they
carry none. Clicking a note's dot toggles that tag; clicking a folder's
or section's dots acts like a click anywhere on that row (it selects the
row and opens or closes it). The filter strip's dots stand
right above the rows' dots. The
selected row is shown by its highlight across the whole line. Nested rows
are drawn as a classic tree (`├─` for a row with a later sibling, `└─` for
the last, `│` for an ancestor with more to come), with a mauve fold chevron on sections and
folders: it points down when open and right when folded.

Every nested row carries a scope badge right before its name: the
section's scope icon (the docs icon for a `docs` section) in that scope's
colour, so rows from different sections tell apart at a glance. Section
headers show the scope icon in the same colour before their label; the
icon and colour name the scope, so no scope word is repeated. Todo rows
(the `_todos` store, every row in it, and every `TODO.md` file) carry a
check-list icon instead of the scope icon, still in the scope's colour.

**New notes in the tree.** `n` creates a note in the folder under the
cursor, in that row's scope. The footer prompt names the target before
anything is created, for example `new note in personal/ideas: _`; on a
project's `docs` section the target is the project's personal root.
`Tab` cycles the scope (personal, public, local scratch, global, as far as
they apply), each time at that scope's root, and returns to the original
folder after a full cycle. Public notes are committed with the project
repository, so the prompt says so: `public (committed with the project)`.
`Enter` creates the note the way `notez add` does (same file name and
content, never overwriting an existing file; an empty title becomes
`untitled`), opens it in the editor, and selects it in the refreshed tree;
`Esc` cancels. A note created in a daily-logs folder, by `n` or by
`notez add`, gets today's date prefix (`standup` makes
`2026-11-08-standup.md`), unless its title already starts with a date. In `n`, `N` and `r` the file name is lowercased and spaces
become hyphens without a word (`My Note` makes `my-note.md` with the heading
`# My Note`), but a name sanitizing would drop characters from (`_`, `.`,
punctuation) is refused with `name would become <cleaned>; use letters,
digits and -`, and the prompt stays open with what you typed; the
`notez add`, `notez mkdir` and `notez rename` commands still sanitize.

**Folders in the tree.** Every folder under a section's root is listed,
including empty ones; hidden folders (names starting with `.`) are not.
`N` creates a folder with the same prompt as `n`: the target is the folder
under the cursor, the footer names it (`new folder in personal/ideas: _`)
and `Tab` cycles the scope the same way. `Enter` creates the folder the way
`notez mkdir` does (the same `.gitignore` step for local scratch), then selects and expands it in the refreshed tree; `Esc`
cancels. An empty name, or the name of anything already in the target
folder, is refused in the footer and creates nothing. `N` does nothing in a
`docs` section.

`r` on a folder renames it in place: a popup centred over the tree pane shows the current name,
`Enter` renames it, and every note inside
moves with it; their `.tags` entries move to the new paths on exit. `r` on
a note shows its title (the file name without the date and extension) and
renames it the way `notez rename` does; on a note or a folder, `Enter` on
the name as shown changes nothing, even one like `My_Note` that sanitizing
would alter. A note's popup edits only the name, never the extension: `b`
renames `a.md` to `b.md` (and `D.MD` to `b.MD`), and a name typed with an
extension (`b.md`, `b.txt`) is refused. Beneath the name the popup shows,
as you type, `preview:` and the complete name the rename gives, date prefix
and extension included (`x` on `2026-10-06-dated.md` shows
`preview: 2026-10-06-x.md`, so a daily log keeps its date; `ideas2` on a
folder shows `preview: ideas2`). Its title names what is renamed:
`rename directory`, `rename log` (a note in a daily-logs folder),
`rename quick note`, `rename doc` (a note in a docs section) or
`rename note`. A name already taken in that folder (file or folder, in any
case), an empty name, a note name typed with an extension or one
sanitizing would alter shows why in red instead of the preview, and
`Enter` on it changes nothing: the popup stays open with the name, and
`Esc` closes it. The folders notez finds by name, the quick-notes and
daily-logs folders (by their configured names) and the todo store `_todos`
in the global notes, stay where they are: `r`, `m` and `d` on them, or
on a marked set holding one, say `<verb>: <name> is a notez folder and keeps
its name` and change nothing. Everything inside them, notes and folders
alike, is yours: it renames, moves and deletes like any other
row, and the todo store's folders are move destinations. A `TODO.md` keeps
its name (todoz finds it by name) but moves and deletes like any note.
Changing only the case of a folder's name works. `d` on a folder asks first, counting what goes, for
example `delete ideas/ and its 2 notes from personal? y/n` (`and its 1 note`,
or `(no notes)` for an empty folder), adding `and other files` when the folder holds anything but
notes and `(not recoverable)` in local scratch. `y` removes the folder with
everything in it, drops the `.tags` entries of the notes that went, and
refreshes the tree with the cursor on the next row. If the delete fails
partway, the footer says `delete failed: ...` and the tree shows what is
left. `r` and `d` on a section row, and on a folder in a `docs` section,
change nothing.

**Deleting notes in the tree.** `d` on a note asks first in the footer,
naming the file and its scope, for example
`delete ideas/2026-10-07-x.md from personal? y/n`; a local scratch note's
prompt adds `(not recoverable)`, since scratch is in no repository. `y`
deletes the file and refreshes the tree, keeping open folders, unsaved tag
changes and the filter, with the cursor on the next note in the folder (or
the one before it). `n`, `Esc` or any other key cancels. The note's `.tags`
entry goes on exit, and the exit sync commits the deletion like any other
change. There is no trash and no undo. `d` on a folder is covered under
**Folders in the tree** above.

**Copying from the tree.** `yy` copies the selected note's content to the
clipboard and `yp` its absolute path; on a folder both copy the folder's
path. The footer confirms with `copied N lines` or `copied path`. `y`
followed by any other key copies nothing. The clipboard tool is the one
`notez cp` uses.

**Moving notes in the tree.** `m` on a note or folder moves it: the footer
asks `move <name> to <scope>/<folder>_`, prefilled with the folder it is in
now, where the typed path is relative to the scope's root (empty means the
root) and `Tab` cycles the scope (the row's project's personal, public and
local scratch, then global). The
destination folder must already exist (`N` creates one; `move: no folder
...` otherwise), a name that is taken there is refused, a folder cannot go
inside itself, and nothing is ever overwritten. Every note inside a moved
folder goes with it, and the `.tags` entries follow to the new paths on
exit, into the destination's `.tags` when the scope changes. A move to
another scope asks first, `y` to go ahead, naming the folder's notes the way
a delete does and adding a warning per change: into public `(it will be in
the <repo> repository, public, not yet committed)`, out of public `(it stays
in the repository's git history)`, into local scratch `(scratch is not
synced and not recoverable)`, and out of the vault (personal or global) into
a repository `(it leaves the vault; the deletion syncs on exit)`. notez never
commits or pushes in a project repository: a note moved into public is
yours to commit. A move between volumes copies, checks the copy, then
deletes the original; if that fails partway, both copies stay and the footer
names where. `m` on a section row or in a `docs` section change
nothing; `docs` is never a destination. The quick-notes, daily-logs and
todo store folders themselves never move (see rename above).

**Marking several notes.** `Space` marks the note or folder under the
cursor (again to unmark) and steps down one row; section rows cannot be
marked. Marked rows show a thin bar (`▎`) in the
gutter and are drawn bold, and the footer leads with `<n> marked`. With
marks present, `d` and `m` act on the marked set with one prompt and
one confirm: `d` asks `delete 2 notes and 1 folder (3 notes inside) from
personal, public? y/n` (with `and other files` and `(not recoverable)` as
for a single delete), `m` asks `move 3 items to <scope>/<folder>_` and puts
every item in that folder under its own name. A move that
changes any item's scope asks first, naming each warning once. A marked
folder together with notes inside it acts once, on the folder. A set that
cannot work as a whole is refused before anything happens, naming the first
problem: a section, a `docs` row or a folder holding another section, items
from different projects for `m`, two items with the same name, or a
name already taken at the destination. Once a confirmed set runs, an item
that fails stays where it was and the rest go on; the footer reports
`deleted 2, failed 1: ideas/ (...)` or `moved 2, failed 1: ...`. The marks
clear after the action runs, and `n`, `Esc` or any other key at the confirm
keeps them. `n`, `N` and `r` ignore marks and act on the cursor row. Marks
live only for the session and are never saved; a marked row that is renamed,
moved or deleted loses its mark.

**Preview.** The tree's preview pane shows a markdown note (`.md`, any
case) rendered by default: headings styled by level, emphasis, strong and
strikethrough, inline code, code blocks with their language tag, bullet,
numbered and task lists, block quotes with a bar, horizontal rules, and links
as their text with the url dimmed after it. Tables show as aligned columns
with a bold header: a table wider than the pane shrinks its widest columns
and wraps their cells, and one that cannot fit even then is cut off with
`…`. A footnote reference shows as `[1]`, `[2]` in order of first use, and
the footnotes follow the note under a short rule. Raw HTML shows as its
source text; an image shows as `[image: <alt text>]`. The text wraps to the pane
width, each continuation line indented 2 columns past the line's text; code
block lines wrap by character and keep their indentation. A
todo document (a `TODO.md`, or any note in the global `_todos` store, the
notes `@todo` matches) previews with the todoz board's row look: its
checkbox lines draw as the board draws them, with the tag dots, the tree
lines by depth, the checkbox glyphs and colours per state, done todos dimmed
and long todos wrapped 2 columns past their text, while its headings and prose stay
rendered markdown. The preview is read-only: no cursor, no hover. `p`
is the one preview toggle: it switches a markdown note between rendered and
raw, and a code file between highlighted and plain. The footer hint names
the view `p` switches to (`plain` for raw markdown or unhighlighted code,
`pretty` for rendered markdown or highlighted code) and shows only while a file with a language is
selected. The choice holds for every file until the browser closes and is
never saved. Other files always show raw.

**Syntax highlighting.** The preview highlights code with tree-sitter
grammars built into the binary: Rust, Python, Kotlin, Java, C, TOML, JSON,
Bash and Markdown. In a rendered note, a fenced code block is highlighted
when its tag is one of `rust`/`rs`, `python`/`py`, `kotlin`/`kt`, `java`, `c`,
`toml`, `json`, `bash`/`sh`/`shell` or `markdown`/`md` (any case; anything after
a comma or space, as in `rust,ignore`, is ignored); other tags show plain. A
raw note and any file with a matching extension (`.rs`, `.py`, `.kt`, `.kts`,
`.java`, `.c`, `.h`, `.toml`, `.json`, `.sh`, `.bash`, `.md`) is highlighted
whole, unless `p` switched it to plain. Files over 1 MB are shown plain to
keep selection fast.

While a file is selected, the preview pane's bottom border shows its suffix
at the left, lowercase and bold (`.rs`, `.md`, `.ts`), or `file` when it has
none, and its path relative to its section root at the right, dim
(`ideas/plan.md`, or just the name at the root). The suffix takes its
language's colour while the renderer or highlighter is on for the file, and
stays plain bold while `p` has it off or the suffix has no grammar. A file
over the limit reads `.rs (not highlighted, large)`, and a grammar that
failed to load reads `.rs (highlighter unavailable)`. On a narrow pane the
path is cut from the left with `…` so the file name stays, and gives way
before the suffix. The pane's title shows the file name and then the
section root, with `~` for the home directory (`~/notez/personal/notez`).
Folder and section rows show neither. A markdown note's dates follow its
suffix: `due 2026-10-20` (red once overdue), `on 2026-11-02 14:00` for an
event, and a dimmed `created 2026-10-01` when there is room. A date that
does not fit is left out whole rather than cut, and dates drop before the
note's path does.

**Keys.** In both the board and the tree, the footer shows the keys for the
current mode (browsing, filter, tags, focus, text entry such as rename, a
new note or a new todo, a delete confirmation, `:` command) and lights the ones whose mode is on, such as `f`
while a section is focused. In tag, text-entry and `:` command modes the
tag legend, prompt or command comes first and the keys follow in the space
left; the rename, due and edit popups leave the footer to the keys alone. On the `:` command line, `Esc` (or Backspace past the `:`) only closes
it; `:q`, `:wq`, `:qa` or `:q!` then Enter quits at once. `q` asks first:
a small `quit? y/n` box opens over the list, `y` quits, `n` or `Esc` closes
it, and every other key does nothing while it shows. While a sync runs the
box adds `a sync is running; quitting waits for it`; the quit then waits
for that sync, as before. Ctrl-c quits without asking. With the editor pane
open and the tree or the preview focused, `q` asks the same, then the
editor's unsaved-changes question if there are any. While browsing the tree,
`Esc` clears the marks if there are any (and does nothing else), otherwise
clears the filter, otherwise does nothing: `Esc` never quits (use `q` or
`:q`). In the tree, `J`/`K` (or Shift+Down/Up) scroll the preview pane a line and PgDn/PgUp a page; plain
`j`/`k` and Down/Up move the cursor. The mouse wheel scrolls the pane under
the pointer: three lines of the preview, or the list's cursor a row.
Shift+Down/Up need a terminal that sends them as distinct keys: Ghostty,
kitty, iTerm2
and tmux (with its default `xterm-keys`) do; macOS Terminal.app has no
default mapping for them, so use `J`/`K` there or add the mappings
`\033[1;2B` and `\033[1;2A` in its keyboard settings. `?` opens a help overlay
listing every key of that view; `?` or `Esc` closes it, and `j`/`k` scroll
it on a short terminal.

**Filter and scope.** `/` filters the tree and the todo board. With a
filter active, `/` reopens it with the cursor at the end, so you can add to
it; Esc clears it. Its text
words match fuzzily, as a case-insensitive subsequence (`flz` finds
`fleetz`), and the matched characters are lit in each row; several words
must all match. `#tag` words filter by tag as before: several of them must
all match, and one word such as `#13` matches tag 1 or tag 3. The tree keeps
its order while filtering, and a filter that matches nothing shows a single
`no matches` row. In the tree, `0` drops the `#tag` words from the filter
and keeps its text, and `s` cycles the view scope: first the locations all,
scratch (the current repository's `.notez/`), project (the current
repository's personal, public and docs sections) and global (the vault's
global notes), then the document types private, public, docs and todo
described below. A note or folder created or moved where the scope hides it,
in a hidden section or as a row a type stop leaves out, switches the view to
a location that shows it, and marks on hidden rows are dropped. The header
names the active scope before the note count; `f` still focuses a single section inside any
scope, and the todo board has no scope cycle.

**Document types.** In the tree, the filter also takes `@type` words:
`@todo` (every `TODO.md` and the `_todos` store), `@private` (personal
sections), `@public`, `@global`, `@docs`, `@scratch` and `@pinz` (reserved
for Pinz, it matches nothing yet). Several of them match any of their types,
and together they must match along with the text and `#tag` words; an
unknown `@word` is plain text. Sections with no row of the type are hidden.
The type stops of `s` get there with one key and no typing, and `@type`
words narrow whatever `s` shows:
`@public` on the project scope shows the project's public notes. `0` keeps
the `@type` words; edit the filter or cycle `s` back to all to drop them.

**Panes.** The tree's list and preview are two panes with a split you can
move: `<` and `>` narrow and widen the list by 5 points, `=` resets it to
50/50, and dragging the `⠿` grip on the border between them resizes it
directly (the grip lights while you drag). Neither pane gets narrower than
it can use. `1` focuses the list and `2` the preview, `Tab` switches between
them, and clicking a pane focuses it; the focused pane has the lit border
and its number lit in its title. With the preview focused, `j`/`k` (or
Down/Up) scroll it a line and PgDn/PgUp a page, the keys that act on the
list's cursor row do nothing, and the footer shows the preview's keys. `2`
on the focused preview folds it and the list takes the full width; `2`
again unfolds and focuses it. Opening a prompt, the filter, tag mode or the
`:` line moves focus back to the list. On a terminal too narrow for both
panes the preview folds on its own and comes back when there is room again;
meanwhile `2` and `Tab` do nothing, and a preview you folded yourself stays
folded. The split, focus and fold are not saved between runs, and a folded
preview reads nothing from disk.

**Pane headers.** Each pane names itself on its top border after its
number: ` 1 files `, ` 2 preview ` (` 3 preview ` while editing) and
` 2 editor · name.md `. The preview keeps the tag dots, file name and
section root after its header, and the editor its `modified` marker. On a
pane too narrow for all of it the section root goes first, then the header
word, then the file name is cut.

**Inspector.** `i` shows or hides a details panel at the bottom of the file
pane, for the row under the cursor, or for the file being edited. It is on
when the browser opens and hides on its own when the pane is too short to
leave the list six rows. For a file it shows the section-relative path, the
section root, the type (`@todo`, `@private` and so on, or the section when
it has none), the size with line and word counts, the modified time, the
note dates (created, due, on) and the tags. For a folder it shows the path,
the root, the section, how many notes and folders it holds, their total
size and the modified time. Nothing is read on a redraw: one `stat` tells
whether the row changed, a file is read for its counts only up to 1 MiB,
and a folder with more than 2000 notes is not sized.

**Editor pane.** `e` or Enter on a file edits it inside the tree with vim keys. The
body becomes three panes: the tree (1), the editor (2) and the preview (3),
which shows the buffer live and follows the cursor's line. The editor opens
in normal mode; the footer leads with a mode badge (NORMAL, INSERT, VISUAL,
V-LINE, COMMAND, SEARCH) and the keys of that mode. The gutter shows each
line's distance from the cursor line, long lines wrap at word breaks, and
the title shows `modified` while there are unsaved changes.

| Keys | What they do |
|---|---|
| `h j k l`, arrows, `w b e` (`W B E`), `0 ^ $`, `gg G`, `{ }`, Ctrl-d / Ctrl-u / Ctrl-f / Ctrl-b | move; a count repeats (`3w`, `12G`) |
| `i a I A o O`, `s S` | insert mode; Esc or Ctrl-c returns to normal |
| `x X r J ~ D C Y` | the usual single-key edits |
| `d c y > <` | operators: with a motion (`dw`, `c$`, `y}`), doubled for lines (`dd`, `3yy`, `>>`), or on `iw aw i" a" i' a'` |
| `p P` | put the last yank or delete after / before the cursor |
| `u`, Ctrl-r | undo, redo; one insert session is one step |
| `v V` | select characters / lines, then `y d c > < J p`; `o` jumps to the other end |
| `/ ? n N` | search (plain text, case-insensitive until the pattern has an uppercase letter); Esc or `:noh` clears the highlight |
| `:w`, `:q`, `:wq` / `:x` / `ZZ`, `:q!` / `ZQ`, `:12` | save, close, save and close, close without saving, go to a line |
| Ctrl-s | save, in any mode |
| `q`, Enter | close the pane; asks when there are unsaved changes. Enter in the tree opens the pane, so it toggles |
| Ctrl-w `h` / `l` / `w`, Tab, Shift-Tab | move focus between the three panes |
| Ctrl-w `<` / `>` / `=` | move the editor's right border; reset the split |
| Ctrl-w `v` | switch between vim keys and plain typing |

Vim keys can be turned off: Ctrl-w `v`, or a click on the `vim` / `plain`
label at the right end of the editor's top border. With plain typing, keys
type and the arrows, Home, End, PgUp and PgDn move. Ctrl-s saves, Ctrl-z
(or Ctrl-u) undoes and Ctrl-y (or Ctrl-r) redoes, a word or a run of
deletes at a time. Esc closes the pane and asks first when there are unsaved
changes. Tab types, so the pane keys all go through Ctrl-w. The choice
lasts for the session and applies to every file opened after it; switching
keeps the text, the cursor and the undo history.

Unsaved changes are never dropped silently. `:q` refuses while there are
any. `q`, Enter, Ctrl-c (which quits the browser), and `e` on another file ask
first: `s` saves, `d` discards, Esc keeps editing. A yank also goes to the
system clipboard. There is no `.` repeat, no macros and no named registers;
`o` in the tree still opens the file in your editor command.

The panes start at 1/5, 2/5, 2/5. With the tree or the preview focused,
`1` `2` `3` focus a pane, Tab and Shift-Tab cycle, Esc returns to the
editor, `<` and `>` move the focused pane's border (the tree's right border,
or the border between editor and preview) and `=` resets the split. Both
borders have a grip you can drag. A border stops where a pane would fall
under its minimum width. Under 66 columns the preview is dropped, and under
45 the editor takes the whole body. The split lasts for the session.

With the tree focused, `j`/`k`, `h`/`l`, `i` and the mouse wheel still work,
and `e` or Enter on another file edits that one instead. Keys that create,
rename, move or delete wait until the editor is closed. Clicking a pane
focuses it, a click in the editor places the cursor, and the wheel scrolls
the pane under the pointer. A file that is not UTF-8 text is refused.

**notez add** writes a public note to the repo's `notez/` (`-p` for a
private one under `~/notez/personal/<project>/`). **notez quick** (or
`notez add quick ...`) writes a private quick note to `00_quick-notes/`.
A scope flag followed by words is the short form: `notez -g call the bank`
is `notez -g quick call the bank`, and likewise for `-p` and `-l`. Quoting
the title works too: `notez -g "call the bank"`. With plain words, a quoted
argument is the body (`notez -g bank "call before noon"`); with no plain
words, the first quoted argument is the title. A first
word that names a subcommand runs it (`notez -g tree`); use `quick` to title
a note with such a word. Words without a scope flag are an error, so a
mistyped subcommand never becomes a note. Words starting with `-` go after
`--` (`notez -g -- -x marks`). A new note never overwrites an existing
file: if `<title>.md` is taken, it gets `-2`, `-3` and so on before the
extension. Only quick notes carry the date in the name
(`YYYY-MM-DD-<title>.md`); every other note is named after its title, and its
`Date:` header records when it was made.

`notez add --in <dir>` targets a subdirectory (global root by default,
the current scope's root with `--in-local`); bare `--in` opens an fzf
picker over every folder, nested ones included (`work`, `work/meetings`),
skipping dot-folders and `_todos`. A first word ending in `/` is the
shorthand: `notez add work/meetings/ standup notes` is `notez add --in
work/meetings standup notes`, and `notez add / standup notes` opens the
picker. A typed folder resolves segment by segment: an existing folder, else
the first one whose name contains the segment, else it is created
(`notez add ref/kot/ x` lands in `reference/kotlin-notes` when those exist).
To start a title with a word ending in `/`, pass a target so the title is
kept as typed: `notez add --in . tcp/` writes `tcp/` to the global root
(`--in-local --in .` for the scope root). `.` and `..` never walk out of the
root: `--in ../x` is refused. Scratch writes (`-l`) auto-gitignore `.notez/` in the repo.

`notez add --due <date>` and `--on <datetime>` date the new note: they put a
frontmatter block at the top of the file with `due:` (a deadline) and
`event:` (the day the note is about), and `notez agenda` then lists it.
`--due` takes `YYYY-MM-DD`, or `+3d` / `+1w` / `+2m` / `+1y` (days, weeks,
months, years) counted from today; `--on` takes
`YYYY-MM-DD` or `YYYY-MM-DDTHH:MM`. `notez add --due +1w --on
2026-11-02T14:00 launch review`, run on 2026-11-04, writes:

```markdown
---
due: 2026-11-11
event: 2026-11-02T14:00
---
# launch review
```

A value that does not parse is refused and no file is written.

**Auto sync.** When an interactive session ends (`notez tree`, `todo`, `edit`,
`logz`, or `add` that opened the editor), notez commits the vault, runs
`git pull --rebase` and pushes, like `notez sync` but silent unless something
happened. Offline, no upstream or a conflict never fails the command. When the
remote cannot be reached (offline, a missing remote, an expired credential),
your notes are committed locally and nothing is printed; the next sync that
reaches the remote pushes them. A conflict, a failed commit or a push the
remote rejects aborts any rebase, leaves your notes as local commits and prints
a one-line warning. `notez sync` still reports an unreachable remote. Pass
`--no-sync` to skip the exit sync. Only `~/notez` syncs; a project's public
`notez/` folder is never touched.

**Pull on open.** `notez tree` (and bare `notez`), `notez todo` with no item
and `notez edit` also pull before they open, so you see the merged vault:
pending changes are committed, then `git pull --rebase` runs, without a push.
Offline or no upstream opens the local notes silently. A conflict aborts the
rebase, opens the local notes with a warning in the footer (repeated on stderr
when you quit, or after the editor for `edit`), and skips the exit sync so
nothing is pushed over it; resolve it with `notez sync`. `add`, `quick`, `log`,
`logz` and `todo "item"` never pull, and `--no-sync` skips the pull too.

**Sync in a session.** `S` in the tree or the todo board runs the exit sync
now, without quitting: it first saves what quit would save (tag edits in the
tree, unsaved board edits), then commits, pulls and pushes on a background
thread, so the view stays usable. The header shows `syncing`, then the
result (`synced`, `offline` or `no upstream`, or `pull stopped` with git's
first line in the footer). After `synced`, a short wave crosses the file
list or the item list once, left to right; it never holds up a key. When
the sync changed files the view reloads as with `R`, the cursor staying on its row; tags pulled from another machine
show, and tags set while the sync ran are kept. `S` again while one runs
says `sync already running`, and quitting waits for it before the exit
sync. `S` does nothing, with a one-line reason, when the opening pull
stopped, with `--no-sync`, or when the vault is not a git repository or has
no upstream. A sync that stops in the session can be retried with `S`; the
exit sync then stops at the same pull and says so, as it does after a
conflict. There is no periodic background sync.

**Header.** The tree and the todo board open with one header line above
the panes: the view and its path on the left; on the right the vault's
sync state from that opening pull (`synced`, `offline`, `no upstream`,
`pull stopped` or `sync off` with `--no-sync`; `syncing` and then the
new result after `S`), the number of uncommitted
vault files (`3 uncommitted`, or `clean`), and the note count in the tree
or the open and done counts on the board. Nothing in it reaches the
network: the uncommitted count is a local `git status`, taken again only
after something changes files (editing, creating, renaming, deleting or
moving a note, a reload and a sync), not on every key, and never while a
sync runs. Tags and board checks are saved when you quit or press `S`, so
they show in the count from the next session or sync. A
vault that is not a git repository shows no sync state and no count. On a
narrow terminal the header drops the path first, then the counts, the
uncommitted count and the sync state; it never wraps.

**notez edit [term]** (alias `editz`) opens an existing note. Candidates come
from the scope model, so it sees exactly the notes the rest of the tool
considers in scope; a term matching one note skips the picker.

**notez rename [term] [title]** retitles a note found the same way as `edit`.
A `YYYY-MM-DD-` prefix, if the note has one (quick notes), is kept, the title is slugified into the filename, and
a leading `# heading` is rewritten to match. Omit the title to be prompted. It
refuses to overwrite an existing note.

**notez cp [term]** copies a note's content to the clipboard and **notez cpwd
[term]** copies its absolute path; the note is found the same way as `edit`,
and neither prints anything. The clipboard tool is `pbcopy` on macOS and
`wl-copy`, else `xclip -selection clipboard`, on Linux; with none installed
the command fails naming the tools to install.

**notez nav** picks a directory in the vault and opens it, with `personal/`
expanded one level so every project is one hop away.

**notez logz** / `logs` / `zlogs` opens the daily-logs directory for the
current scope, creating it on first use.

Still stubbed (exits 1 with a clear message): `demo`, a screenshot helper
from the legacy CLI, not ported by decision.

`notez migrate-from-legacy` (with `--dry-run`) is the one-time port of a
notez-cli layout: numbered `NN_project` mirror dirs move to `personal/<project>/`,
repo-private symlink targets are materialized as real files, public-store links
are dropped (those files already live in the repo), and the projects are
attached to the per-machine registry.

```bash
./install.sh            # release build, ~/.local/bin/notez, codesign, alias symlinks
notez --help
```

Run `install.sh` on every machine after pulling. The vault layout assumes both
machines run the same binary; see `docs/handover-2026-09-02-small-machine.md`.

**Version.** `notez --version` prints the version and the git sha it was built
from. [CHANGELOG.md](CHANGELOG.md) lists the changes and
[docs/versioning.md](docs/versioning.md) has the versioning policy.

See [DESIGN.md](DESIGN.md) for the architecture, scope model, and test-scenario matrix. Core logic is covered by unit tests (`cargo test`).

## Roadmap

Planned, not yet built (details in [DESIGN.md](DESIGN.md) → *Open questions and future work*):

- **Dates & calendar** - a design exists in [docs/design-nz47-dates.md](docs/design-nz47-dates.md): frontmatter dates on notes, `@date` tokens on todo lines and a `notez agenda` command. It is awaiting the owner's decision.
- **Scope migration** - move a note or todo between scopes (e.g. `personal → public`) without losing history.

## License

MIT.
