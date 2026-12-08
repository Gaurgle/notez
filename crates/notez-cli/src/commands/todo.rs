//! `notez todo` / `todoz`: todo manager.
//!
//! `todoz "text"` quick-adds to the scope's TODO.md. Without an item the
//! interactive board TUI opens: `-g` shows the full aggregated board
//! (global + `_todos` categories + every registered project's scopes).
//! Bare `todoz` in a project shows every store of that project: public,
//! personal, and scratch when `.notez/` exists. Personal todos live in the
//! vault, never in the repo, so showing them does not publish them. `-p`
//! or `-l` narrows the board to that one store. Project boards also show
//! read-only TODOs scanned from the code.

use std::path::PathBuf;

use anyhow::{Context, Result};

use notez_core::config::{Config, ProjectRegistry};
use notez_core::core::{Project, Scope, resolve};
use notez_core::todo::{self, CheckState, Task};
use notez_core::util::tilde;

use crate::tui::header::SyncState;
use crate::tui::todo::{BoardContext, run_board};

/// Quick-add `item`, or open the board when there is none. `all_stores`
/// opens the project board with every store; a quick add still writes to
/// `scope` only. `warning`, if any, shows in the board's footer and `sync`
/// in its header; a quick add ignores both.
pub fn run(
    item: Option<String>,
    scope: Scope,
    all_stores: bool,
    config: &Config,
    warning: Option<&str>,
    sync: SyncState,
) -> Result<()> {
    match item {
        Some(text) => quick_add(text, scope, config),
        None => launch_tui(scope, all_stores, config, warning, sync),
    }
}

/// Append `- [ ] <text>` to the scope's `TODO.md`, creating it (with a
/// `# TODO` header) if missing.
fn quick_add(text: String, scope: Scope, config: &Config) -> Result<()> {
    let dir = resolve::root(scope, config)?;
    std::fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create {}", dir.display()))?;
    if scope == Scope::Local {
        notez_core::core::project::ensure_scratch_gitignored(&dir);
    }

    let path = dir.join(resolve::TODO_FILE);
    // Only a missing file starts fresh; an existing but unreadable one is
    // never replaced.
    let mut content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "# TODO\n".to_string(),
        Err(e) => {
            return Err(e).with_context(|| {
                format!("could not read {}, nothing was changed", path.display())
            });
        }
    };
    if !content.ends_with('\n') {
        content.push('\n');
    }
    content.push_str("- [ ] ");
    content.push_str(&text);
    content.push('\n');
    std::fs::write(&path, content)
        .with_context(|| format!("failed to write {}", path.display()))?;

    println!("Added to {}", tilde::contract(&path));
    Ok(())
}

/// Assemble the board for the scope, run the TUI, persist only the files
/// the user actually changed (a quit with no edits writes nothing, and
/// untouched files keep any non-todo text they carry).
fn launch_tui(
    scope: Scope,
    all_stores: bool,
    config: &Config,
    warning: Option<&str>,
    sync: SyncState,
) -> Result<()> {
    let (items, mut ctx) = build_board(scope, all_stores, config)?;
    ctx.warning = warning.map(str::to_string);
    ctx.sync = sync;
    let outcome = run_board(items, &ctx, config)?;
    todo::save_todos_for(&outcome.items, &outcome.dirty)
        .with_context(|| format!("failed to save {} files", resolve::TODO_FILE))?;
    Ok(())
}

fn build_board(
    scope: Scope,
    all_stores: bool,
    config: &Config,
) -> Result<(Vec<Task>, BoardContext)> {
    if scope == Scope::Global {
        let registry = ProjectRegistry::load().unwrap_or_default();
        let items = todo::load_board(config, &registry);
        let ctx = BoardContext {
            global: true,
            title: "todoz (global)".to_string(),
            path_display: tilde::contract(&config.notez_root_path()),
            warning: None,
            sync: SyncState::Off,
        };
        return Ok((items, ctx));
    }

    let project = Project::try_detect();
    let mut items = Vec::new();
    let (title, path_display) = match project {
        // Project board: every store of the project, each under its own
        // synthesized header so the TUI always has a section to add into.
        // Scratch joins only when `.notez/` exists, so the board never
        // creates an un-ignored scratch dir.
        Some(p) if all_stores => {
            for store in [Scope::Public, Scope::Personal, Scope::Local] {
                let root = resolve::root(store, config)?;
                if store == Scope::Local && !root.is_dir() {
                    continue;
                }
                let label = format!("{} ({})", p.name, store.label());
                push_store(&mut items, &root, label, store.to_string());
            }
            (format!("todoz ({})", p.name), tilde::contract(&p.root))
        }
        // Single-scope board: one synthesized header + that scope's TODO.md.
        project => {
            let root = resolve::root(scope, config)?;
            let (name, label) = match project {
                Some(p) => {
                    let label = format!("{} ({})", p.name, scope.label());
                    (p.name, label)
                }
                None => (scope.to_string(), scope.label().to_string()),
            };
            push_store(&mut items, &root, label, name.clone());
            (format!("{} todoz ({})", scope.icon(), name), tilde::contract(&root))
        }
    };

    // Read-only TODOs scanned from the project's code, shown under their
    // own section. Never serialized (is_code_todo).
    let code_todos = scan_code_todos();
    if !code_todos.is_empty() {
        items.push(Task {
            text: format!("\u{f121} code TODOs  ({} found)", code_todos.len()),
            state: CheckState::Unchecked,
            source: PathBuf::new(),
            section: "code".to_string(),
            is_header: true,
            depth: 0,
            has_subtasks: false,
            collapsed: false,
            is_code_todo: true,
            flags: 0,
            due: None,
        });
        items.extend(code_todos);
    }

    let ctx = BoardContext {
        global: false,
        title,
        path_display,
        warning: None,
        sync: SyncState::Off,
    };
    Ok((items, ctx))
}

/// Push a synthesized `label` header for the store at `root`, then the
/// rows of its `TODO.md` under `section`.
fn push_store(items: &mut Vec<Task>, root: &std::path::Path, label: String, section: String) {
    let path = root.join(resolve::TODO_FILE);
    items.push(Task {
        text: label,
        state: CheckState::Unchecked,
        source: path.clone(),
        section: section.clone(),
        is_header: true,
        depth: 0,
        has_subtasks: false,
        collapsed: false,
        is_code_todo: false,
        flags: 0,
        due: None,
    });
    items.extend(todo::load_single_todo(&path, &section));
}

/// Scan the current directory's code for `TODO` comments via `rg` (fallback
/// `grep`) and return them as read-only board rows.
fn scan_code_todos() -> Vec<Task> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut results = Vec::new();

    let output = std::process::Command::new("rg")
        .args([
            "--line-number",
            "--no-heading",
            "--glob",
            "!.notez/**",
            "--glob",
            "!notez/**",
            "--glob",
            "!node_modules/**",
            "--glob",
            "!target/**",
            "--glob",
            "!.git/**",
            "--glob",
            "!*.md",
            r"(?://|#|--|/\*|<!--)\s*TODO\b",
        ])
        .current_dir(&cwd)
        .output();

    let lines = match output {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
        _ => {
            let o = std::process::Command::new("grep")
                .args([
                    "-rn",
                    "--include=*.rs",
                    "--include=*.ts",
                    "--include=*.js",
                    "--include=*.py",
                    "--include=*.go",
                    "--include=*.java",
                    "--include=*.kt",
                    "--include=*.c",
                    "--include=*.cpp",
                    "--include=*.h",
                    "--include=*.sh",
                    "--include=*.toml",
                    "--include=*.yaml",
                    "--include=*.yml",
                    "TODO",
                ])
                .current_dir(&cwd)
                .output();
            match o {
                Ok(o) => String::from_utf8_lossy(&o.stdout).to_string(),
                Err(_) => return results,
            }
        }
    };

    for line in lines.lines() {
        // rg/grep format: file:line:content
        let parts: Vec<&str> = line.splitn(3, ':').collect();
        if parts.len() < 3 {
            continue;
        }
        let file = parts[0];
        let line_num = parts[1];
        let content = parts[2].trim();

        let todo_text = content
            .trim_start_matches("//")
            .trim_start_matches('#')
            .trim_start_matches("--")
            .trim_start_matches("/*")
            .trim_start_matches("<!--")
            .trim()
            .trim_start_matches("TODO")
            .trim_start_matches(':')
            .trim();

        let short_file = std::path::Path::new(file)
            .file_name()
            .map(|f| f.to_string_lossy().to_string())
            .unwrap_or_else(|| file.to_string());
        // Truncate on a char boundary; a byte slice can split a multi-byte
        // char (å, ö) and panic.
        let truncated: String = if todo_text.chars().count() > 60 {
            let head: String = todo_text.chars().take(60).collect();
            format!("{}\u{2026}", head.trim_end())
        } else {
            todo_text.to_string()
        };
        let display = if truncated.is_empty() {
            format!("{}:{}", short_file, line_num)
        } else {
            format!("{}:{} {}", short_file, line_num, truncated)
        };

        results.push(Task {
            text: display,
            state: CheckState::Unchecked,
            source: PathBuf::from(file),
            section: "code".to_string(),
            is_header: false,
            depth: 0,
            has_subtasks: false,
            collapsed: false,
            is_code_todo: true,
            flags: 0,
            due: None,
        });
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn config_in(root: &std::path::Path) -> Config {
        let mut c = Config::defaults();
        c.paths.notez_root = root.to_string_lossy().into_owned();
        c
    }

    #[test]
    fn quick_add_creates_todo_with_header() {
        let dir = tempdir().unwrap();
        let config = config_in(dir.path());

        quick_add("first item".into(), Scope::Global, &config).unwrap();

        let content = std::fs::read_to_string(dir.path().join("TODO.md")).unwrap();
        assert_eq!(content, "# TODO\n- [ ] first item\n");
    }

    #[test]
    fn quick_add_appends_without_clobbering() {
        let dir = tempdir().unwrap();
        let config = config_in(dir.path());
        std::fs::write(dir.path().join("TODO.md"), "# TODO\n- [x] done #prio").unwrap();

        quick_add("next".into(), Scope::Global, &config).unwrap();

        let content = std::fs::read_to_string(dir.path().join("TODO.md")).unwrap();
        assert_eq!(content, "# TODO\n- [x] done #prio\n- [ ] next\n");
    }

    #[test]
    fn quick_add_leaves_unreadable_todo_untouched_and_errors() {
        let dir = tempdir().unwrap();
        let config = config_in(dir.path());
        let path = dir.path().join("TODO.md");
        let bytes = [0xff, 0xfe, 0x00, 0x41];
        std::fs::write(&path, bytes).unwrap();

        let err = quick_add("next".into(), Scope::Global, &config).unwrap_err();

        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let message = format!("{err:#}");
        assert!(message.contains(&path.display().to_string()), "{message}");
        assert!(message.contains("nothing was changed"), "{message}");
    }

    #[test]
    fn global_board_builds_with_global_context() {
        let dir = tempdir().unwrap();
        let config = config_in(dir.path());
        std::fs::write(dir.path().join("TODO.md"), "# TODO\n\n- [ ] a\n").unwrap();

        let (items, ctx) = build_board(Scope::Global, false, &config).unwrap();
        assert!(ctx.global);
        assert!(items.iter().any(|t| t.is_header && t.text == "NOTEZ"));
        assert!(items.iter().any(|t| !t.is_header && t.text == "a"));
    }

    /// Bare `todoz` in a project shows the public and personal stores
    /// together, plus scratch when `.notez/` exists. A scope flag narrows
    /// the board to that one store.
    #[test]
    #[serial_test::serial]
    fn project_board_unions_public_personal_and_existing_scratch() {
        let vault = tempdir().unwrap();
        let repo = tempdir().unwrap();
        std::process::Command::new("git")
            .args(["init", "-q"])
            .current_dir(repo.path())
            .status()
            .unwrap();
        let config = config_in(vault.path());
        let saved = std::env::current_dir().unwrap();
        std::env::set_current_dir(repo.path()).unwrap();

        let public = resolve::root(Scope::Public, &config).unwrap();
        let personal = resolve::root(Scope::Personal, &config).unwrap();
        std::fs::create_dir_all(&public).unwrap();
        std::fs::create_dir_all(&personal).unwrap();
        std::fs::write(public.join("TODO.md"), "# TODO\n- [ ] pub item\n").unwrap();
        std::fs::write(personal.join("TODO.md"), "# TODO\n- [ ] priv item\n").unwrap();

        let (no_scratch, _) = build_board(Scope::Public, true, &config).unwrap();
        std::fs::create_dir_all(repo.path().join(".notez")).unwrap();
        let (union, ctx) = build_board(Scope::Public, true, &config).unwrap();
        let (narrowed, _) = build_board(Scope::Public, false, &config).unwrap();
        std::env::set_current_dir(saved).unwrap();

        let headers = |items: &[Task]| {
            items
                .iter()
                .filter(|t| t.is_header && !t.is_code_todo)
                .map(|t| t.section.clone())
                .collect::<Vec<_>>()
        };
        let texts = |items: &[Task]| {
            items
                .iter()
                .filter(|t| !t.is_header && !t.is_code_todo)
                .map(|t| t.text.clone())
                .collect::<Vec<_>>()
        };
        assert!(!ctx.global);
        assert_eq!(headers(&no_scratch), ["public", "personal"]);
        assert_eq!(headers(&union), ["public", "personal", "local"]);
        assert_eq!(texts(&union), ["pub item", "priv item"]);
        let priv_row = union.iter().find(|t| t.text == "priv item").unwrap();
        assert_eq!(priv_row.source, personal.join("TODO.md"));
        assert_eq!(texts(&narrowed), ["pub item"]);
    }
}
