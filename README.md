# notez

![Rust](https://img.shields.io/badge/rust-stable-dea584?logo=rust)
![Platform](https://img.shields.io/badge/platform-macOS%20·%20Linux-lightgrey)
![License](https://img.shields.io/badge/License-MIT-green)
![TUI](https://img.shields.io/badge/TUI-ratatui-cba6f7)

Local-first notes and todos from the terminal. Plain markdown files in git,
with one tool that knows which notes belong to the project, which are private
and which are scratch.

![notez tree browser with a markdown preview](docs/screenshots/tree.png)

notez is the rewrite of [notez-cli](https://github.com/Gaurgle/notez-cli),
which is deprecated. The desktop app, [epoz](https://github.com/Gaurgle/epoz),
builds on the same core, so notes and todos round-trip between `notez`, your
editor and epoz.

## Features

- **Four scopes, one flag each.** Public notes are committed with the project.
  Personal notes live in your own notez repo and sync across your machines.
  Global notes belong to no project. Scratch notes stay on this machine.
- **A tree browser.** `notez` shows every scope and every project in one view,
  with a preview pane, tags, a filter and an editor pane with vim keys.
- **A todo board.** `todoz` has subtasks, tags, due dates, folds and
  drag-to-reorder. A preview card shows the progress of each list.
- **An agenda.** `notez agenda` lists the notes and todos that are due in the
  next days, across every scope. `--json` prints it for other tools.
- **Sync that does not get in the way.** notez pulls when a session opens and
  commits, pulls and pushes when it ends. Offline, it commits locally and
  pushes later. It never commits in a project repository.
- **Portable between machines.** No symlinks and no absolute paths on disk.
  Each machine has its own registry of projects.
- **Search.** `notez search` reads every note source, and the `docs/` folder
  of each project.
- **Plain files.** Notes are markdown and todos are `TODO.md` checklists. Any
  editor can read and write them.

## A closer look

**The todo board.** Subtasks, tags and due dates on the left. On the right, a
card with the progress of the selected list.

![todoz board with a progress card](docs/screenshots/todo.png)

**The agenda.** Everything with a date, across every scope.

![notez agenda output](docs/screenshots/agenda.png)

The screenshots use a demo vault.

## Scopes

| Flag | Scope | Where | Synced |
|------|-------|-------|--------|
| *(none)* | Public, this project | `./notez/` | With the project repo |
| `-p` | Personal, this project | `~/notez/personal/<project>/` | Across your machines |
| `-g` | Personal, global | `~/notez/` | Across your machines |
| `-l` | Scratch | `./.notez/` (gitignored) | Never |

Outside a repository, the default scope is `~/notez/`.

## Install

You need the Rust toolchain and `git`.

```bash
git clone https://github.com/Gaurgle/notez.git
cd notez
./install.sh
```

The script builds a release binary, puts `notez` in `~/.local/bin/` and adds
the alias names (`todoz`, `treez`, `logz`, `editz`, `findz` and more) as
symlinks. Run it on every machine after you pull, so that all machines run the
same version.

Then create the default config:

```bash
notez setup
```

## Usage

```bash
notez                          # the tree browser, on this project
notez add standup notes        # a public note in this project
notez -p add ideas             # a personal note for this project
notez quick call the bank      # a private quick note
notez log fixed the build      # a line in today's log
todoz                          # the todo board
todoz "write the release notes"    # add a todo and exit
notez agenda --days 14         # what is due in the next two weeks
notez search coroutine         # full-text search
notez sync                     # commit, pull and push the vault
```

| Command | What it does |
|---------|--------------|
| `notez`, `notez tree` | Open the tree browser |
| `notez add [title]` | Create a note. `--in <dir>` picks a folder, `--due` and `--on` date it |
| `notez quick [title]` | Create a private quick note |
| `notez edit [term]` | Open a note that matches the term |
| `notez rename [term] [title]` | Change the title of a note |
| `notez log <message>` | Add a line to today's log |
| `notez todo`, `todoz` | Open the todo board, or add one todo |
| `notez agenda` | List what is due |
| `notez search <term>` | Search every note |
| `notez attach`, `detach`, `list` | Manage the projects on this machine |
| `notez sync` | Sync the vault now |

`notez --help` lists every command.

## Keys

In the tree and on the board, the footer shows the keys for the current view.

| Key | Tree | Todo board |
|-----|------|------------|
| `n` `N` | New note, new folder | |
| `e`, `Enter` | Edit in the editor pane | `e` edits the text |
| `r` `d` | Rename, delete | `d` deletes |
| `Space` | Mark several rows | Check |
| `m` | Move | Mark several todos |
| `J` `K` | Scroll the preview | Move the todo, or all marked todos |
| `s` `S` | `s` shows the next scope | Add a subtask, make it a subtask of another todo |
| `D` | | Set a due date |
| `a` | | Mark almost done |
| `/` | Filter | Filter |
| `yy` `yp` | Copy the content, copy the path | Copy the row, copy the path |
| `p` | | Show or hide the preview |
| `R` | Reload from disk | Reload from disk |
| `S` / `r` | `S` syncs now | `r` syncs now |

Every key and every prompt is in the [manual](docs/manual.md).

## Repository layout

```
crates/notez-core/   scopes, aggregation, the todo model, tags (no UI)
crates/notez-cli/    the notez binary and its alias names
```

## More

- [docs/manual.md](docs/manual.md): every command, key and behavior in detail
- [DESIGN.md](DESIGN.md): the storage model, the scope model and the test
  scenarios
- [CHANGELOG.md](CHANGELOG.md) and [docs/versioning.md](docs/versioning.md):
  what changed, and what each version bump means
- [docs/architecture.md](docs/architecture.md): the code map

Personal project, used daily. Planned work is in [DESIGN.md](DESIGN.md), under
"Open questions and future work".

## License

MIT
