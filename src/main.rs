mod config;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use clap::{Parser, Subcommand};
use console::style;
use dialoguer::{Confirm, Input, MultiSelect, Select, theme::ColorfulTheme};

use config::{Config, VmTarget};

fn make_theme() -> ColorfulTheme {
    ColorfulTheme {
        checked_item_prefix: style("[*]".to_string()).for_stderr().green(),
        unchecked_item_prefix: style("[ ]".to_string()).for_stderr().dim(),
        ..ColorfulTheme::default()
    }
}

#[derive(Parser)]
#[command(name = "durr", about = "Developer workflow helper")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Create branches and worktrees for a new ticket
    New {
        /// Ticket ID (prompted interactively if omitted)
        ticket_id: Option<String>,
    },
    /// Print the worktree directory for a ticket
    Dir {
        /// Ticket ID
        ticket_id: String,
    },
    /// Remove worktrees and clean up a ticket
    Close {
        /// Ticket ID (prompted interactively if omitted)
        ticket_id: Option<String>,
    },
    /// Add or remove repositories from a ticket
    Edit {
        /// Ticket ID (prompted interactively if omitted)
        ticket_id: Option<String>,
    },
    /// List all active tickets
    List,
    /// Show git status for each worktree in a ticket
    Status {
        /// Ticket ID (prompted interactively if omitted)
        ticket_id: Option<String>,
    },
    /// Show merge request links and status for a ticket
    Mr {
        /// Ticket ID (prompted interactively if omitted)
        ticket_id: Option<String>,
    },
    /// Push the current ticket worktree branch to origin
    Push,
    /// Pull latest changes for all repos (or a specific one)
    Sync {
        /// Repository name (syncs all if omitted)
        repo: Option<String>,
    },
    /// Rsync worktrees to remote VM (must be inside a ticket directory)
    Vm,
    /// Create the default config file
    Init,
}

fn discover_repos(base: &Path, ignored: &[String]) -> Vec<String> {
    let mut repos = Vec::new();
    let entries = match fs::read_dir(base) {
        Ok(e) => e,
        Err(err) => {
            eprintln!("Failed to read {}: {}", base.display(), err);
            return repos;
        }
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() && path.join(".git").exists() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if !ignored.contains(&name.to_string()) {
                    repos.push(name.to_string());
                }
            }
        }
    }

    repos.sort();
    repos
}

fn run_git(repo_path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo_path)
        .output()
        .map_err(|e| format!("Failed to run git: {}", e))?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn select_layout(cfg: &Config, theme: &ColorfulTheme) -> Option<(String, PathBuf)> {
    let layouts: Vec<_> = cfg.layouts.iter().collect();

    match layouts.len() {
        0 => {
            println!(
                "{}",
                style("No Zellij layouts configured; skipping layout setup.").yellow()
            );
            None
        }
        1 => {
            let (name, path) = layouts[0];
            println!("Using Zellij layout: {}", style(name).cyan());
            Some((name.clone(), path.clone()))
        }
        _ => {
            let names: Vec<_> = layouts.iter().map(|(name, _)| name.as_str()).collect();
            let selection = Select::with_theme(theme)
                .with_prompt("Select Zellij layout")
                .items(&names)
                .default(0)
                .interact()
                .expect("Failed to select Zellij layout");
            let (name, path) = layouts[selection];
            Some((name.clone(), path.clone()))
        }
    }
}

fn apply_layout(layout_path: &Path, ticket_dir: &Path, tab_name: &str) -> Result<(), String> {
    if env::var_os("ZELLIJ").is_none() {
        return Err("not running inside Zellij".to_string());
    }

    if !layout_path.is_file() {
        return Err(format!("layout not found at {}", layout_path.display()));
    }

    let mut layout = fs::read_to_string(&layout_path)
        .map_err(|e| format!("failed to read {}: {}", layout_path.display(), e))?;
    let layout_body = layout
        .find('{')
        .ok_or_else(|| format!("invalid layout at {}", layout_path.display()))?;
    let cwd = serde_json::to_string(ticket_dir.to_string_lossy().as_ref())
        .map_err(|e| format!("failed to encode ticket directory: {}", e))?;
    layout.insert_str(layout_body + 1, &format!("\n    cwd {}", cwd));

    let applied_layout = env::temp_dir().join(format!(
        "durr-layout-{}.kdl",
        std::process::id()
    ));
    fs::write(&applied_layout, layout)
        .map_err(|e| format!("failed to write temporary Zellij layout: {}", e))?;

    let rename_status = Command::new("zellij")
        .args(["action", "rename-tab", tab_name])
        .current_dir(ticket_dir)
        .status()
        .map_err(|e| format!("failed to rename Zellij tab: {}", e))?;

    if !rename_status.success() {
        return Err(format!("renaming the Zellij tab exited with {}", rename_status));
    }

    let status = Command::new("zellij")
        .args(["action", "override-layout", "--apply-only-to-active-tab"])
        .arg(&applied_layout)
        .current_dir(ticket_dir)
        .status()
        .map_err(|e| format!("failed to run Zellij: {}", e));
    let _ = fs::remove_file(applied_layout);
    let status = status?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("Zellij exited with {}", status))
    }
}

/// Point the local branch at origin using the same branch name, without pushing.
fn configure_origin_branch(worktree_path: &Path, branch_name: &str) {
    let remote_key = format!("branch.{}.remote", branch_name);
    let merge_key = format!("branch.{}.merge", branch_name);
    let merge_ref = format!("refs/heads/{}", branch_name);

    if let Err(e) = run_git(worktree_path, &["config", &remote_key, "origin"]) {
        eprintln!(
            "  {} Failed to set origin remote: {}",
            style("x").red(),
            e
        );
        return;
    }

    match run_git(worktree_path, &["config", &merge_key, &merge_ref]) {
        Ok(_) => {
            println!(
                "  {} Tracking origin/{}",
                style("✓").green(),
                branch_name
            );
        }
        Err(e) => {
            eprintln!(
                "  {} Failed to set origin branch: {}",
                style("x").red(),
                e
            );
        }
    }
}

/// Prompt for a ticket ID if not provided as an argument.
fn resolve_ticket_id(ticket_id_arg: Option<String>, theme: &ColorfulTheme) -> String {
    match ticket_id_arg {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => {
            let id: String = Input::with_theme(theme)
                .with_prompt("Ticket ID")
                .interact_text()
                .expect("Failed to read ticket ID");
            let id = id.trim().to_string();
            if id.is_empty() {
                eprintln!("{}", style("Ticket ID cannot be empty.").red());
                std::process::exit(1);
            }
            id
        }
    }
}

/// Try to detect the ticket ID from the current working directory.
/// If cwd is inside <trees_dir>/<ticket_id>/..., return that ticket_id.
fn detect_ticket_from_cwd(cfg: &Config) -> Option<String> {
    let cwd = env::current_dir().ok()?;
    let trees_dir = cfg.trees_dir.canonicalize().ok()?;
    let cwd_canon = cwd.canonicalize().ok()?;

    let relative = cwd_canon.strip_prefix(&trees_dir).ok()?;
    let ticket_id = relative.iter().next()?.to_str()?.to_string();

    if cfg.trees_dir.join(&ticket_id).is_dir() {
        Some(ticket_id)
    } else {
        None
    }
}

fn detect_worktree_from_cwd(cfg: &Config) -> Option<(String, String, std::path::PathBuf)> {
    let cwd = env::current_dir().ok()?.canonicalize().ok()?;
    let trees_dir = cfg.trees_dir.canonicalize().ok()?;
    let relative = cwd.strip_prefix(&trees_dir).ok()?;
    let mut components = relative.components();
    let ticket_id = components.next()?.as_os_str().to_str()?.to_string();
    let repo_name = components.next()?.as_os_str().to_str()?.to_string();
    let worktree_path = trees_dir.join(&ticket_id).join(&repo_name);

    if worktree_path.join(".git").exists() {
        Some((ticket_id, repo_name, worktree_path))
    } else {
        None
    }
}

fn handle_new(cfg: &Config, ticket_id_arg: Option<String>) {
    let theme = make_theme();
    let ticket_id = resolve_ticket_id(ticket_id_arg, &theme);
    let short_description: String = Input::with_theme(&theme)
        .with_prompt("Short description")
        .interact_text()
        .expect("Failed to read short description");
    let short_description = short_description.trim().to_string();
    if short_description.is_empty() {
        eprintln!("{}", style("Short description cannot be empty.").red());
        std::process::exit(1);
    }

    let selected_layout = select_layout(cfg, &theme);
    if let Some((name, path)) = &selected_layout {
        if !path.is_file() {
            eprintln!(
                "{}",
                style(format!(
                    "Zellij layout '{}' was not found at {}",
                    name,
                    path.display()
                ))
                .red()
            );
            std::process::exit(1);
        }
    }

    let branch_name = format!("{}/{}", cfg.branch_prefix, ticket_id);
    let tab_name = format!("{}: {}", ticket_id, short_description);

    // Discover repos and ask which to use
    let repos = discover_repos(&cfg.repos_dir, &cfg.ignored_repos);

    if repos.is_empty() {
        eprintln!(
            "{}",
            style(format!(
                "No git repositories found in {}",
                cfg.repos_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    let selections = MultiSelect::with_theme(&theme)
        .with_prompt("Select repositories")
        .items(&repos)
        .interact()
        .expect("Failed to get selections");

    if selections.is_empty() {
        eprintln!("{}", style("No repositories selected.").yellow());
        std::process::exit(0);
    }

    let selected_repos: Vec<&String> = selections.iter().map(|&i| &repos[i]).collect();

    // Copy configured files into the ticket directory
    let ticket_dir = cfg.trees_dir.join(&ticket_id);
    if !cfg.copy_files.is_empty() {
        if let Err(e) = fs::create_dir_all(&ticket_dir) {
            eprintln!(
                "  {} Failed to create ticket directory {}: {}",
                style("x").red(),
                ticket_dir.display(),
                e
            );
            std::process::exit(1);
        }

        for src in &cfg.copy_files {
            if !src.exists() {
                eprintln!(
                    "  {} Source file not found: {}",
                    style("x").red(),
                    src.display()
                );
                continue;
            }
            let file_name = match src.file_name() {
                Some(name) => name,
                None => {
                    eprintln!(
                        "  {} Invalid file path: {}",
                        style("x").red(),
                        src.display()
                    );
                    continue;
                }
            };
            let dest = ticket_dir.join(file_name);
            if dest.exists() {
                println!(
                    "  {} {} already exists, skipping",
                    style("!").yellow(),
                    dest.display()
                );
                continue;
            }
            match fs::copy(src, &dest) {
                Ok(_) => {
                    println!(
                        "  {} Copied {} -> {}",
                        style("✓").green(),
                        src.display(),
                        dest.display()
                    );
                }
                Err(e) => {
                    eprintln!(
                        "  {} Failed to copy {}: {}",
                        style("x").red(),
                        src.display(),
                        e
                    );
                }
            }
        }
    }

    for repo_name in &selected_repos {
        let repo_path = cfg.repos_dir.join(repo_name);
        let worktree_path = cfg.trees_dir.join(&ticket_id).join(repo_name);

        println!(
            "\n{}",
            style(format!("--- {} ---", repo_name)).bold().cyan()
        );

        // Create the worktree parent directory if needed
        if let Some(parent) = worktree_path.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                eprintln!(
                    "  {} Failed to create directory {}: {}",
                    style("x").red(),
                    parent.display(),
                    e
                );
                continue;
            }
        }

        // Warn and skip if worktree directory already exists
        if worktree_path.exists() {
            println!(
                "  {} Worktree already exists at {}",
                style("!").yellow(),
                worktree_path.display()
            );
            continue;
        }

        // Create branch + worktree in one step
        match run_git(
            &repo_path,
            &[
                "worktree",
                "add",
                "-b",
                &branch_name,
                worktree_path.to_str().unwrap(),
            ],
        ) {
            Ok(_) => {
                println!(
                    "  {} Branch '{}' created",
                    style("✓").green(),
                    branch_name
                );
                println!(
                    "  {} Worktree at {}",
                    style("✓").green(),
                    worktree_path.display()
                );
                configure_origin_branch(&worktree_path, &branch_name);
            }
            Err(e) => {
                if e.contains("already exists") {
                    println!(
                        "  {} Branch '{}' already exists, using it",
                        style("!").yellow(),
                        branch_name
                    );
                    match run_git(
                        &repo_path,
                        &[
                            "worktree",
                            "add",
                            worktree_path.to_str().unwrap(),
                            &branch_name,
                        ],
                    ) {
                        Ok(_) => {
                            println!(
                                "  {} Worktree at {}",
                                style("✓").green(),
                                worktree_path.display()
                            );
                            configure_origin_branch(&worktree_path, &branch_name);
                        }
                        Err(e2) => {
                            eprintln!("  {} Worktree failed: {}", style("x").red(), e2);
                        }
                    }
                } else {
                    eprintln!("  {} {}", style("x").red(), e);
                }
            }
        }
    }

    println!("\n{}", style("Done!").green().bold());

    if let Some((layout_name, layout_path)) = selected_layout {
        if let Err(e) = apply_layout(&layout_path, &ticket_dir, &tab_name) {
            eprintln!(
                "{}",
                style(format!("Could not apply '{}' layout: {}", layout_name, e)).yellow()
            );
        }
    }
}

fn handle_dir(cfg: &Config, ticket_id: String) {
    let ticket_dir = cfg.trees_dir.join(&ticket_id);

    if !ticket_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!(
                "No worktree directory found for ticket '{}' at {}",
                ticket_id,
                ticket_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    println!("{}", ticket_dir.display());
}

/// Check if a worktree has unpushed changes (uncommitted changes or commits not pushed to remote).
fn has_unpushed_changes(worktree_path: &Path) -> bool {
    if let Ok(status) = run_git(worktree_path, &["status", "--porcelain"]) {
        if !status.is_empty() {
            return true;
        }
    }

    if let Ok(log) = run_git(worktree_path, &["log", "@{u}..HEAD", "--oneline"]) {
        if !log.is_empty() {
            return true;
        }
    }

    false
}

fn handle_close(cfg: &Config, ticket_id_arg: Option<String>) {
    let theme = make_theme();
    let ticket_id = resolve_ticket_id(ticket_id_arg, &theme);
    let ticket_dir = cfg.trees_dir.join(&ticket_id);

    if !ticket_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!(
                "No worktree directory found for ticket '{}' at {}",
                ticket_id,
                ticket_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    let branch_name = format!("{}/{}", cfg.branch_prefix, ticket_id);

    let entries: Vec<_> = match fs::read_dir(&ticket_dir) {
        Ok(e) => e.flatten().filter(|e| e.path().is_dir()).collect(),
        Err(e) => {
            eprintln!(
                "{}",
                style(format!("Failed to read {}: {}", ticket_dir.display(), e)).red()
            );
            std::process::exit(1);
        }
    };

    if entries.is_empty() {
        println!(
            "{}",
            style("No worktrees found in ticket directory.").yellow()
        );
    }

    let mut all_removed = true;

    for entry in &entries {
        let worktree_path = entry.path();
        let repo_name_str = entry.file_name().to_string_lossy().to_string();

        println!(
            "\n{}",
            style(format!("--- {} ---", repo_name_str)).bold().cyan()
        );

        if has_unpushed_changes(&worktree_path) {
            println!(
                "  {} Worktree has unpushed changes!",
                style("!").yellow()
            );

            let proceed = Confirm::with_theme(&theme)
                .with_prompt(format!(
                    "  {} has unpushed changes. Proceed with deletion?",
                    repo_name_str
                ))
                .default(false)
                .interact()
                .expect("Failed to get confirmation");

            if !proceed {
                println!("  {} Skipped", style("-").blue());
                all_removed = false;
                continue;
            }
        }

        let repo_path = cfg.repos_dir.join(&repo_name_str);
        if repo_path.is_dir() {
            match run_git(
                &repo_path,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    worktree_path.to_str().unwrap(),
                ],
            ) {
                Ok(_) => {
                    println!("  {} Worktree removed", style("✓").green());
                }
                Err(e) => {
                    eprintln!(
                        "  {} Failed to remove worktree: {}",
                        style("x").red(),
                        e
                    );
                    if let Err(e2) = fs::remove_dir_all(&worktree_path) {
                        eprintln!(
                            "  {} Failed to delete directory: {}",
                            style("x").red(),
                            e2
                        );
                        all_removed = false;
                        continue;
                    }
                    println!("  {} Directory deleted (fallback)", style("✓").green());
                }
            }

            match run_git(&repo_path, &["branch", "-D", &branch_name]) {
                Ok(_) => {
                    println!("  {} Branch '{}' deleted", style("✓").green(), branch_name);
                }
                Err(e) => {
                    println!(
                        "  {} Could not delete branch '{}': {}",
                        style("!").yellow(),
                        branch_name,
                        e
                    );
                }
            }
        } else {
            eprintln!(
                "  {} Parent repo '{}' not found, removing directory only",
                style("!").yellow(),
                repo_name_str
            );
            if let Err(e) = fs::remove_dir_all(&worktree_path) {
                eprintln!(
                    "  {} Failed to delete directory: {}",
                    style("x").red(),
                    e
                );
                all_removed = false;
            } else {
                println!("  {} Directory deleted", style("✓").green());
            }
        }
    }

    if all_removed {
        if let Err(e) = fs::remove_dir_all(&ticket_dir) {
            eprintln!(
                "\n{}",
                style(format!(
                    "Failed to remove ticket directory {}: {}",
                    ticket_dir.display(),
                    e
                ))
                .red()
            );
        } else {
            println!(
                "\n  {} Ticket directory {} removed",
                style("✓").green(),
                ticket_dir.display()
            );
        }
    } else {
        println!(
            "\n{}",
            style(format!(
                "Some worktrees were skipped. Ticket directory {} was kept.",
                ticket_dir.display()
            ))
            .yellow()
        );
    }

    println!("\n{}", style("Done!").green().bold());
}

fn handle_list(cfg: &Config) {
    let trees_dir = &cfg.trees_dir;

    if !trees_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!("Trees directory does not exist: {}", trees_dir.display())).red()
        );
        std::process::exit(1);
    }

    let mut tickets: Vec<_> = match fs::read_dir(trees_dir) {
        Ok(e) => e
            .flatten()
            .filter(|e| e.path().is_dir())
            .collect(),
        Err(e) => {
            eprintln!(
                "{}",
                style(format!("Failed to read {}: {}", trees_dir.display(), e)).red()
            );
            std::process::exit(1);
        }
    };

    if tickets.is_empty() {
        println!("{}", style("No active tickets.").yellow());
        return;
    }

    tickets.sort_by_key(|e| e.file_name());

    println!(
        "{:<30} {:<8} {}",
        style("TICKET").bold(),
        style("REPOS").bold(),
        style("STATUS").bold(),
    );

    for entry in &tickets {
        let ticket_id = entry.file_name().to_string_lossy().to_string();
        let ticket_dir = entry.path();

        // Count worktree subdirectories
        let worktrees: Vec<_> = fs::read_dir(&ticket_dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().is_dir())
            .collect();

        let repo_count = worktrees.len();

        // Check if any worktree has unpushed changes
        let dirty_count = worktrees
            .iter()
            .filter(|e| has_unpushed_changes(&e.path()))
            .count();

        let status = if dirty_count > 0 {
            style(format!("{} dirty", dirty_count)).yellow().to_string()
        } else {
            style("clean".to_string()).green().to_string()
        };

        println!("{:<30} {:<8} {}", ticket_id, repo_count, status);
    }
}

fn handle_status(cfg: &Config, ticket_id_arg: Option<String>) {
    let ticket_id = match ticket_id_arg {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => match detect_ticket_from_cwd(cfg) {
            Some(id) => {
                println!("Detected ticket: {}\n", style(&id).cyan());
                id
            }
            None => {
                let theme = make_theme();
                let id: String = Input::with_theme(&theme)
                    .with_prompt("Ticket ID")
                    .interact_text()
                    .expect("Failed to read ticket ID");
                let id = id.trim().to_string();
                if id.is_empty() {
                    eprintln!("{}", style("Ticket ID cannot be empty.").red());
                    std::process::exit(1);
                }
                id
            }
        },
    };
    let ticket_dir = cfg.trees_dir.join(&ticket_id);

    if !ticket_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!(
                "No worktree directory found for ticket '{}' at {}",
                ticket_id,
                ticket_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    let mut entries: Vec<_> = match fs::read_dir(&ticket_dir) {
        Ok(e) => e.flatten().filter(|e| e.path().is_dir()).collect(),
        Err(e) => {
            eprintln!(
                "{}",
                style(format!("Failed to read {}: {}", ticket_dir.display(), e)).red()
            );
            std::process::exit(1);
        }
    };

    if entries.is_empty() {
        println!(
            "{}",
            style("No worktrees found for this ticket.").yellow()
        );
        return;
    }

    entries.sort_by_key(|e| e.file_name());

    for entry in &entries {
        let worktree_path = entry.path();
        let repo_name = entry.file_name().to_string_lossy().to_string();

        println!(
            "\n{}",
            style(format!("--- {} ---", repo_name)).bold().cyan()
        );

        // Branch name
        match run_git(&worktree_path, &["branch", "--show-current"]) {
            Ok(branch) => println!("  Branch: {}", style(&branch).green()),
            Err(_) => println!("  Branch: {}", style("unknown").red()),
        }

        // Uncommitted changes
        match run_git(&worktree_path, &["status", "--porcelain"]) {
            Ok(status) if status.is_empty() => {
                println!("  Working tree: {}", style("clean").green());
            }
            Ok(status) => {
                let lines: Vec<&str> = status.lines().collect();
                println!(
                    "  Working tree: {}",
                    style(format!("{} changed file(s)", lines.len())).yellow()
                );
                for line in &lines {
                    println!("    {}", line);
                }
            }
            Err(e) => {
                println!("  Working tree: {}", style(format!("error: {}", e)).red());
            }
        }

        // Ahead/behind remote
        match run_git(
            &worktree_path,
            &["rev-list", "--left-right", "--count", "@{u}...HEAD"],
        ) {
            Ok(counts) => {
                let parts: Vec<&str> = counts.split_whitespace().collect();
                if parts.len() == 2 {
                    let behind: usize = parts[0].parse().unwrap_or(0);
                    let ahead: usize = parts[1].parse().unwrap_or(0);

                    let ahead_str = if ahead > 0 {
                        style(format!("{} ahead", ahead)).yellow().to_string()
                    } else {
                        style("0 ahead".to_string()).green().to_string()
                    };

                    let behind_str = if behind > 0 {
                        style(format!("{} behind", behind)).yellow().to_string()
                    } else {
                        style("0 behind".to_string()).green().to_string()
                    };

                    println!("  Remote: {}, {}", ahead_str, behind_str);
                }
            }
            Err(_) => {
                println!(
                    "  Remote: {}",
                    style("no upstream tracking branch").dim()
                );
            }
        }

        // Last commit
        match run_git(
            &worktree_path,
            &["log", "-1", "--format=%h %s (%ar)"],
        ) {
            Ok(log) if !log.is_empty() => {
                println!("  Last commit: {}", log);
            }
            _ => {}
        }
    }
}

fn handle_edit(cfg: &Config, ticket_id_arg: Option<String>) {
    let theme = make_theme();
    let ticket_id = match ticket_id_arg {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => match detect_ticket_from_cwd(cfg) {
            Some(id) => {
                println!("Detected ticket: {}\n", style(&id).cyan());
                id
            }
            None => {
                let id: String = Input::with_theme(&theme)
                    .with_prompt("Ticket ID")
                    .interact_text()
                    .expect("Failed to read ticket ID");
                let id = id.trim().to_string();
                if id.is_empty() {
                    eprintln!("{}", style("Ticket ID cannot be empty.").red());
                    std::process::exit(1);
                }
                id
            }
        },
    };
    let ticket_dir = cfg.trees_dir.join(&ticket_id);
    let branch_name = format!("{}/{}", cfg.branch_prefix, ticket_id);

    if !ticket_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!(
                "No worktree directory found for ticket '{}' at {}",
                ticket_id,
                ticket_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    // Discover all available repos
    let all_repos = discover_repos(&cfg.repos_dir, &cfg.ignored_repos);
    if all_repos.is_empty() {
        eprintln!(
            "{}",
            style(format!(
                "No git repositories found in {}",
                cfg.repos_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    // Find which repos are currently in this ticket
    let existing: Vec<String> = fs::read_dir(&ticket_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();

    // Pre-select repos that are already in the ticket
    let defaults: Vec<bool> = all_repos
        .iter()
        .map(|r| existing.contains(r))
        .collect();

    let selections = MultiSelect::with_theme(&theme)
        .with_prompt("Toggle repositories (space to toggle, enter to confirm)")
        .items(&all_repos)
        .defaults(&defaults)
        .interact()
        .expect("Failed to get selections");

    let selected: Vec<&String> = selections.iter().map(|&i| &all_repos[i]).collect();

    // Determine what to add and what to remove
    let to_add: Vec<&String> = selected
        .iter()
        .filter(|r| !existing.contains(r))
        .copied()
        .collect();

    let to_remove: Vec<&String> = existing
        .iter()
        .filter(|r| !selected.contains(r))
        .collect();

    if to_add.is_empty() && to_remove.is_empty() {
        println!("{}", style("No changes.").yellow());
        return;
    }

    // --- Add new repos ---
    for repo_name in &to_add {
        let repo_path = cfg.repos_dir.join(repo_name.as_str());
        let worktree_path = ticket_dir.join(repo_name.as_str());

        println!(
            "\n{}",
            style(format!("--- {} [adding] ---", repo_name)).bold().cyan()
        );

        if worktree_path.exists() {
            println!(
                "  {} Worktree already exists at {}",
                style("!").yellow(),
                worktree_path.display()
            );
            continue;
        }

        match run_git(
            &repo_path,
            &[
                "worktree",
                "add",
                "-b",
                &branch_name,
                worktree_path.to_str().unwrap(),
            ],
        ) {
            Ok(_) => {
                println!(
                    "  {} Branch '{}' created",
                    style("✓").green(),
                    branch_name
                );
                println!(
                    "  {} Worktree at {}",
                    style("✓").green(),
                    worktree_path.display()
                );
                configure_origin_branch(&worktree_path, &branch_name);
            }
            Err(e) => {
                if e.contains("already exists") {
                    println!(
                        "  {} Branch '{}' already exists, using it",
                        style("!").yellow(),
                        branch_name
                    );
                    match run_git(
                        &repo_path,
                        &[
                            "worktree",
                            "add",
                            worktree_path.to_str().unwrap(),
                            &branch_name,
                        ],
                    ) {
                        Ok(_) => {
                            println!(
                                "  {} Worktree at {}",
                                style("✓").green(),
                                worktree_path.display()
                            );
                            configure_origin_branch(&worktree_path, &branch_name);
                        }
                        Err(e2) => {
                            eprintln!("  {} Worktree failed: {}", style("x").red(), e2);
                        }
                    }
                } else {
                    eprintln!("  {} {}", style("x").red(), e);
                }
            }
        }
    }

    // --- Remove unchecked repos ---
    for repo_name in &to_remove {
        let worktree_path = ticket_dir.join(repo_name.as_str());

        println!(
            "\n{}",
            style(format!("--- {} [removing] ---", repo_name)).bold().cyan()
        );

        // Check for unpushed changes
        if has_unpushed_changes(&worktree_path) {
            println!(
                "  {} Worktree has unpushed changes!",
                style("!").yellow()
            );

            let proceed = Confirm::with_theme(&theme)
                .with_prompt(format!(
                    "  {} has unpushed changes. Proceed with removal?",
                    repo_name
                ))
                .default(false)
                .interact()
                .expect("Failed to get confirmation");

            if !proceed {
                println!("  {} Skipped", style("-").blue());
                continue;
            }
        }

        let repo_path = cfg.repos_dir.join(repo_name.as_str());
        if repo_path.is_dir() {
            match run_git(
                &repo_path,
                &[
                    "worktree",
                    "remove",
                    "--force",
                    worktree_path.to_str().unwrap(),
                ],
            ) {
                Ok(_) => {
                    println!("  {} Worktree removed", style("✓").green());
                }
                Err(e) => {
                    eprintln!(
                        "  {} Failed to remove worktree: {}",
                        style("x").red(),
                        e
                    );
                    if let Err(e2) = fs::remove_dir_all(&worktree_path) {
                        eprintln!(
                            "  {} Failed to delete directory: {}",
                            style("x").red(),
                            e2
                        );
                        continue;
                    }
                    println!("  {} Directory deleted (fallback)", style("✓").green());
                }
            }

            match run_git(&repo_path, &["branch", "-D", &branch_name]) {
                Ok(_) => {
                    println!(
                        "  {} Branch '{}' deleted",
                        style("✓").green(),
                        branch_name
                    );
                }
                Err(e) => {
                    println!(
                        "  {} Could not delete branch '{}': {}",
                        style("!").yellow(),
                        branch_name,
                        e
                    );
                }
            }
        } else {
            eprintln!(
                "  {} Parent repo '{}' not found, removing directory only",
                style("!").yellow(),
                repo_name
            );
            if let Err(e) = fs::remove_dir_all(&worktree_path) {
                eprintln!(
                    "  {} Failed to delete directory: {}",
                    style("x").red(),
                    e
                );
            } else {
                println!("  {} Directory deleted", style("✓").green());
            }
        }
    }

    println!("\n{}", style("Done!").green().bold());
}

enum Platform {
    GitHub,
    GitLab,
    Unknown,
}

/// Detect whether a repo is hosted on GitHub or GitLab from its origin URL.
fn detect_platform(repo_path: &Path) -> Platform {
    if let Ok(url) = run_git(repo_path, &["remote", "get-url", "origin"]) {
        let url_lower = url.to_lowercase();
        if url_lower.contains("github.com") || url_lower.contains("github.") {
            Platform::GitHub
        } else if url_lower.contains("gitlab.com") || url_lower.contains("gitlab.") {
            Platform::GitLab
        } else {
            Platform::Unknown
        }
    } else {
        Platform::Unknown
    }
}

fn run_cli(cmd: &str, repo_path: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new(cmd)
        .args(args)
        .current_dir(repo_path)
        .output()
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                format!(
                    "{} CLI not found. Install it first.",
                    cmd
                )
            } else {
                format!("Failed to run {}: {}", cmd, e)
            }
        })?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

fn print_gitlab_mrs(repo_path: &Path, branch_name: &str) {
    match run_cli(
        "glab",
        repo_path,
        &[
            "mr", "list",
            "--source-branch", branch_name,
            "--all",
            "--output", "json",
        ],
    ) {
        Ok(json_str) if json_str.is_empty() || json_str == "[]" => {
            println!("  {} No merge request found", style("-").dim());
        }
        Ok(json_str) => {
            match serde_json::from_str::<Vec<serde_json::Value>>(&json_str) {
                Ok(mrs) if mrs.is_empty() => {
                    println!("  {} No merge request found", style("-").dim());
                }
                Ok(mrs) => {
                    for mr in &mrs {
                        let title = mr["title"].as_str().unwrap_or("(no title)");
                        let url = mr["web_url"].as_str().unwrap_or("(no url)");
                        let state = mr["state"].as_str().unwrap_or("unknown");
                        let iid = mr["iid"].as_u64();
                        let project_id = mr["project_id"].as_u64();

                        let state_display = match state {
                            "opened" => style("open").green().to_string(),
                            "merged" => style("merged").magenta().to_string(),
                            "closed" => style("closed").red().to_string(),
                            other => style(other).dim().to_string(),
                        };

                        println!("  {} {}", style("MR").bold(), title);
                        println!("     Status: {}", state_display);
                        println!("     {}", style(url).underlined());

                        if let Some(reviewers) = mr["reviewers"].as_array() {
                            if !reviewers.is_empty() {
                                let names: Vec<&str> = reviewers
                                    .iter()
                                    .filter_map(|r| r["username"].as_str())
                                    .collect();
                                if !names.is_empty() {
                                    println!("     Reviewers: {}", names.join(", "));
                                }
                            }
                        }

                        if let (Some(pid), Some(mr_iid)) = (project_id, iid) {
                            // Unresolved threads
                            let disc_path = format!(
                                "projects/{}/merge_requests/{}/discussions",
                                pid, mr_iid
                            );
                            match run_cli("glab", repo_path, &["api", &disc_path]) {
                                Ok(disc_json) => {
                                    if let Ok(discussions) =
                                        serde_json::from_str::<Vec<serde_json::Value>>(&disc_json)
                                    {
                                        let unresolved_count = discussions
                                            .iter()
                                            .filter(|d| {
                                                if let Some(notes) = d["notes"].as_array() {
                                                    notes.iter().any(|n| {
                                                        n["resolvable"].as_bool() == Some(true)
                                                            && n["resolved"].as_bool()
                                                                == Some(false)
                                                    })
                                                } else {
                                                    false
                                                }
                                            })
                                            .count();

                                        if unresolved_count == 0 {
                                            println!(
                                                "     Threads: {}",
                                                style("all resolved").green()
                                            );
                                        } else {
                                            println!(
                                                "     Threads: {}",
                                                style(format!(
                                                    "{} unresolved",
                                                    unresolved_count
                                                ))
                                                .yellow()
                                            );
                                        }
                                    }
                                }
                                Err(_) => {}
                            }

                            // CI pipeline status -- fetch via single MR endpoint
                            // since glab mr list does not include head_pipeline
                            let mr_api_path = format!(
                                "projects/{}/merge_requests/{}",
                                pid, mr_iid
                            );
                            match run_cli("glab", repo_path, &["api", &mr_api_path]) {
                                Ok(mr_detail_json) => {
                                    if let Ok(mr_detail) =
                                        serde_json::from_str::<serde_json::Value>(
                                            &mr_detail_json,
                                        )
                                    {
                                        if let Some(pipeline) =
                                            mr_detail.get("head_pipeline")
                                        {
                                            if pipeline.is_null() {
                                                println!(
                                                    "     CI: {}",
                                                    style("no pipeline").dim()
                                                );
                                            } else {
                                                let pipeline_status = pipeline["status"]
                                                    .as_str()
                                                    .unwrap_or("unknown");
                                                let pipeline_id = pipeline["id"].as_u64();

                                                let ci_display = match pipeline_status {
                                                    "success" => {
                                                        style("passed").green().to_string()
                                                    }
                                                    "failed" => {
                                                        style("failed").red().to_string()
                                                    }
                                                    "running" => {
                                                        style("running").blue().to_string()
                                                    }
                                                    "pending" => {
                                                        style("pending").yellow().to_string()
                                                    }
                                                    "canceled" | "cancelled" => {
                                                        style("canceled").dim().to_string()
                                                    }
                                                    "skipped" => {
                                                        style("skipped").dim().to_string()
                                                    }
                                                    other => style(other).dim().to_string(),
                                                };

                                                println!("     CI: {}", ci_display);

                                                // If failed, fetch jobs to show which failed
                                                if pipeline_status == "failed" {
                                                    if let Some(pl_id) = pipeline_id {
                                                        let jobs_path = format!(
                                                            "projects/{}/pipelines/{}/jobs?per_page=100",
                                                            pid, pl_id
                                                        );
                                                        match run_cli(
                                                            "glab",
                                                            repo_path,
                                                            &["api", &jobs_path],
                                                        ) {
                                                            Ok(jobs_json) => {
                                                                if let Ok(jobs) =
                                                                    serde_json::from_str::<
                                                                        Vec<serde_json::Value>,
                                                                    >(
                                                                        &jobs_json
                                                                    )
                                                                {
                                                                    let failed_jobs: Vec<&str> =
                                                                        jobs.iter()
                                                                            .filter(|j| {
                                                                                j["status"]
                                                                                    .as_str()
                                                                                    == Some(
                                                                                        "failed",
                                                                                    )
                                                                            })
                                                                            .filter_map(|j| {
                                                                                j["name"].as_str()
                                                                            })
                                                                            .collect();

                                                                    if !failed_jobs.is_empty() {
                                                                        println!(
                                                                            "     Failed jobs ({}): {}",
                                                                            style(
                                                                                failed_jobs.len()
                                                                            )
                                                                            .red(),
                                                                            failed_jobs.join(", ")
                                                                        );
                                                                    }
                                                                }
                                                            }
                                                            Err(_) => {}
                                                        }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                Err(_) => {}
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!(
                        "  {} Failed to parse glab output: {}",
                        style("x").red(),
                        e
                    );
                }
            }
        }
        Err(e) => {
            eprintln!("  {} {}", style("x").red(), e);
        }
    }
}

fn print_github_prs(repo_path: &Path, branch_name: &str) {
    match run_cli(
        "gh",
        repo_path,
        &[
            "pr", "list",
            "--head", branch_name,
            "--state", "all",
            "--json", "title,url,state,number,reviewRequests,reviews,reviewDecision,statusCheckRollup",
        ],
    ) {
        Ok(json_str) if json_str.is_empty() || json_str == "[]" => {
            println!("  {} No pull request found", style("-").dim());
        }
        Ok(json_str) => {
            match serde_json::from_str::<Vec<serde_json::Value>>(&json_str) {
                Ok(prs) if prs.is_empty() => {
                    println!("  {} No pull request found", style("-").dim());
                }
                Ok(prs) => {
                    for pr in &prs {
                        let title = pr["title"].as_str().unwrap_or("(no title)");
                        let url = pr["url"].as_str().unwrap_or("(no url)");
                        let state = pr["state"].as_str().unwrap_or("unknown");
                        let number = pr["number"].as_u64().unwrap_or(0);

                        let state_display = match state {
                            "OPEN" => style("open").green().to_string(),
                            "MERGED" => style("merged").magenta().to_string(),
                            "CLOSED" => style("closed").red().to_string(),
                            other => style(other).dim().to_string(),
                        };

                        println!("  {} #{} {}", style("PR").bold(), number, title);
                        println!("     Status: {}", state_display);
                        println!("     {}", style(url).underlined());

                        // Reviewers from reviewRequests
                        if let Some(requests) = pr["reviewRequests"].as_array() {
                            if !requests.is_empty() {
                                let names: Vec<&str> = requests
                                    .iter()
                                    .filter_map(|r| r["login"].as_str())
                                    .collect();
                                if !names.is_empty() {
                                    println!("     Reviewers: {}", names.join(", "));
                                }
                            }
                        }

                        // Review decision (GitHub's overall review status)
                        if let Some(decision) = pr["reviewDecision"].as_str() {
                            let decision_display = match decision {
                                "APPROVED" => style("approved").green().to_string(),
                                "CHANGES_REQUESTED" => {
                                    style("changes requested").yellow().to_string()
                                }
                                "REVIEW_REQUIRED" => {
                                    style("review required").yellow().to_string()
                                }
                                other => style(other).dim().to_string(),
                            };
                            println!("     Review: {}", decision_display);
                        }

                        // Fetch unresolved review threads via gh api (REST)
                        let api_path = format!(
                            "repos/{{owner}}/{{repo}}/pulls/{}/reviews",
                            number
                        );
                        match run_cli("gh", repo_path, &["api", &api_path]) {
                            Ok(reviews_json) => {
                                if let Ok(reviews) =
                                    serde_json::from_str::<Vec<serde_json::Value>>(&reviews_json)
                                {
                                    let pending = reviews
                                        .iter()
                                        .filter(|r| {
                                            r["state"].as_str() == Some("CHANGES_REQUESTED")
                                        })
                                        .count();

                                    if pending > 0 {
                                        println!(
                                            "     Threads: {}",
                                            style(format!(
                                                "{} review(s) requesting changes",
                                                pending
                                            ))
                                            .yellow()
                                        );
                                    } else {
                                        println!(
                                            "     Threads: {}",
                                            style("all resolved").green()
                                        );
                                    }
                                }
                            }
                            Err(_) => {}
                        }

                        // CI / status checks
                        if let Some(checks) = pr["statusCheckRollup"].as_array() {
                            if checks.is_empty() {
                                println!("     CI: {}", style("no checks").dim());
                            } else {
                                let failed: Vec<&serde_json::Value> = checks
                                    .iter()
                                    .filter(|c| {
                                        // Check runs use "conclusion", status checks use "state"
                                        c["conclusion"].as_str() == Some("FAILURE")
                                            || c["conclusion"].as_str() == Some("failure")
                                            || c["state"].as_str() == Some("FAILURE")
                                            || c["state"].as_str() == Some("failure")
                                    })
                                    .collect();

                                let pending: Vec<&serde_json::Value> = checks
                                    .iter()
                                    .filter(|c| {
                                        c["status"].as_str() == Some("IN_PROGRESS")
                                            || c["status"].as_str() == Some("QUEUED")
                                            || c["status"].as_str() == Some("PENDING")
                                            || c["state"].as_str() == Some("PENDING")
                                    })
                                    .collect();

                                if !failed.is_empty() {
                                    println!(
                                        "     CI: {}",
                                        style(format!(
                                            "failed ({}/{} checks passed)",
                                            checks.len() - failed.len(),
                                            checks.len()
                                        ))
                                        .red()
                                    );

                                    let failed_names: Vec<&str> = failed
                                        .iter()
                                        .filter_map(|c| {
                                            c["name"].as_str().or(c["context"].as_str())
                                        })
                                        .collect();

                                    if !failed_names.is_empty() {
                                        println!(
                                            "     Failed checks ({}): {}",
                                            style(failed_names.len()).red(),
                                            failed_names.join(", ")
                                        );
                                    }
                                } else if !pending.is_empty() {
                                    println!(
                                        "     CI: {}",
                                        style(format!(
                                            "running ({} pending)",
                                            pending.len()
                                        ))
                                        .blue()
                                    );
                                } else {
                                    println!("     CI: {}", style("passed").green());
                                }
                            }
                        }
                    }
                }
                Err(e) => {
                    eprintln!(
                        "  {} Failed to parse gh output: {}",
                        style("x").red(),
                        e
                    );
                }
            }
        }
        Err(e) => {
            eprintln!("  {} {}", style("x").red(), e);
        }
    }
}

/// Print MR/PR info for a single repo worktree.
fn print_mr_for_repo(cfg: &Config, worktree_path: &Path, repo_name: &str, branch_name: &str) {
    let repo_path = cfg.repos_dir.join(repo_name);

    let effective_path = if repo_path.is_dir() {
        repo_path.clone()
    } else {
        worktree_path.to_path_buf()
    };

    match detect_platform(&effective_path) {
        Platform::GitLab => print_gitlab_mrs(&effective_path, branch_name),
        Platform::GitHub => print_github_prs(&effective_path, branch_name),
        Platform::Unknown => {
            eprintln!(
                "  {} Could not detect platform from remote URL",
                style("!").yellow()
            );
        }
    }
}

/// Print MRs for all repos in a single ticket.
fn print_mrs_for_ticket(cfg: &Config, ticket_id: &str) {
    let ticket_dir = cfg.trees_dir.join(ticket_id);
    let branch_name = format!("{}/{}", cfg.branch_prefix, ticket_id);

    let mut entries: Vec<_> = match fs::read_dir(&ticket_dir) {
        Ok(e) => e.flatten().filter(|e| e.path().is_dir()).collect(),
        Err(e) => {
            eprintln!(
                "{}",
                style(format!("Failed to read {}: {}", ticket_dir.display(), e)).red()
            );
            return;
        }
    };

    if entries.is_empty() {
        println!(
            "  {}",
            style("No worktrees found for this ticket.").yellow()
        );
        return;
    }

    entries.sort_by_key(|e| e.file_name());

    for entry in &entries {
        let worktree_path = entry.path();
        let repo_name = entry.file_name().to_string_lossy().to_string();

        println!(
            "\n{}",
            style(format!("  --- {} ---", repo_name)).bold().cyan()
        );

        print_mr_for_repo(cfg, &worktree_path, &repo_name, &branch_name);
    }
}

fn handle_mr(cfg: &Config, ticket_id_arg: Option<String>) {
    // Check for "all" keyword
    if let Some(ref id) = ticket_id_arg {
        if id.trim().eq_ignore_ascii_case("all") {
            let trees_dir = &cfg.trees_dir;

            if !trees_dir.is_dir() {
                eprintln!(
                    "{}",
                    style(format!(
                        "Trees directory does not exist: {}",
                        trees_dir.display()
                    ))
                    .red()
                );
                std::process::exit(1);
            }

            let mut tickets: Vec<_> = match fs::read_dir(trees_dir) {
                Ok(e) => e.flatten().filter(|e| e.path().is_dir()).collect(),
                Err(e) => {
                    eprintln!(
                        "{}",
                        style(format!("Failed to read {}: {}", trees_dir.display(), e)).red()
                    );
                    std::process::exit(1);
                }
            };

            if tickets.is_empty() {
                println!("{}", style("No active tickets.").yellow());
                return;
            }

            tickets.sort_by_key(|e| e.file_name());

            for ticket_entry in &tickets {
                let tid = ticket_entry.file_name().to_string_lossy().to_string();
                println!(
                    "\n{}",
                    style(format!("=== {} ===", tid)).bold().yellow()
                );
                print_mrs_for_ticket(cfg, &tid);
            }

            return;
        }
    }

    // Single ticket mode
    let ticket_id = match ticket_id_arg {
        Some(id) if !id.trim().is_empty() => id.trim().to_string(),
        _ => match detect_ticket_from_cwd(cfg) {
            Some(id) => {
                println!("Detected ticket: {}\n", style(&id).cyan());
                id
            }
            None => {
                let theme = make_theme();
                let id: String = Input::with_theme(&theme)
                    .with_prompt("Ticket ID")
                    .interact_text()
                    .expect("Failed to read ticket ID");
                let id = id.trim().to_string();
                if id.is_empty() {
                    eprintln!("{}", style("Ticket ID cannot be empty.").red());
                    std::process::exit(1);
                }
                id
            }
        },
    };

    let ticket_dir = cfg.trees_dir.join(&ticket_id);

    if !ticket_dir.is_dir() {
        eprintln!(
            "{}",
            style(format!(
                "No worktree directory found for ticket '{}' at {}",
                ticket_id,
                ticket_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    print_mrs_for_ticket(cfg, &ticket_id);
}

fn remote_base_branch(worktree_path: &Path) -> Option<String> {
    if let Ok(branch) = run_git(
        worktree_path,
        &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"],
    ) && (branch == "origin/main" || branch == "origin/master")
    {
        return Some(branch);
    }

    ["origin/main", "origin/master"]
        .into_iter()
        .find(|branch| {
            run_git(
                worktree_path,
                &["rev-parse", "--verify", "--quiet", branch],
            )
            .is_ok()
        })
        .map(str::to_string)
}

fn commits_missing_from_base(worktree_path: &Path) -> Option<(String, usize)> {
    if let Err(e) = run_git(worktree_path, &["fetch", "origin"]) {
        eprintln!(
            "  {} Could not refresh origin before checking for a rebase: {}",
            style("!").yellow(),
            e
        );
        return None;
    }

    let base_branch = match remote_base_branch(worktree_path) {
        Some(branch) => branch,
        None => {
            eprintln!(
                "  {} Could not find origin/main or origin/master; skipping rebase check",
                style("!").yellow()
            );
            return None;
        }
    };

    match run_git(
        worktree_path,
        &["rev-list", "--count", &format!("HEAD..{}", base_branch)],
    ) {
        Ok(count) => count
            .parse::<usize>()
            .ok()
            .filter(|count| *count > 0)
            .map(|count| (base_branch, count)),
        Err(e) => {
            eprintln!(
                "  {} Could not check whether a rebase is needed: {}",
                style("!").yellow(),
                e
            );
            None
        }
    }
}

fn handle_push(cfg: &Config) {
    let theme = make_theme();
    let (ticket_id, repo_name, worktree_path) = match detect_worktree_from_cwd(cfg) {
        Some(worktree) => worktree,
        None => {
            eprintln!(
                "{}",
                style("Run `durr push` from inside a repository worktree in a ticket directory.")
                    .red()
            );
            std::process::exit(1);
        }
    };

    println!(
        "Ticket: {}\nRepository: {}\n",
        style(ticket_id).cyan(),
        style(repo_name).bold()
    );

    let branch = match run_git(&worktree_path, &["branch", "--show-current"]) {
        Ok(branch) if !branch.is_empty() => branch,
        Ok(_) => {
            eprintln!("{}", style("Detached HEAD; cannot push.").red());
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("{}", style(format!("Could not determine branch: {}", e)).red());
            std::process::exit(1);
        }
    };

    let needs_rebase = commits_missing_from_base(&worktree_path);
    if let Some((base_branch, count)) = &needs_rebase {
        eprintln!(
            "\n{} {} has {} commit(s) not present in {}. Rebase before pushing.",
            style("WARNING:").yellow().bold(),
            base_branch,
            count,
            branch
        );
    }

    let cmd = format!("git push --force -u origin {}", branch);
    let proceed = Confirm::with_theme(&theme)
        .with_prompt(format!("Run `{}`?", cmd))
        .default(needs_rebase.is_none())
        .interact()
        .expect("Failed to get confirmation");

    if !proceed {
        println!("{}", style("Push skipped.").blue());
        return;
    }

    match run_git(&worktree_path, &["push", "--force", "-u", "origin", &branch]) {
        Ok(output) => {
            println!("{} Pushed to origin/{}", style("✓").green(), branch);
            if !output.is_empty() {
                for line in output.lines() {
                    println!("  {}", style(line).dim());
                }
            }
        }
        Err(e) => {
            eprintln!("{} Push failed: {}", style("x").red(), e);
        }
    }
}

fn handle_sync(cfg: &Config, repo_arg: Option<String>) {
    let is_single = repo_arg.is_some();
    let repos = match repo_arg {
        Some(name) => {
            let name = name.trim().to_string();
            let repo_path = cfg.repos_dir.join(&name);
            if !repo_path.is_dir() || !repo_path.join(".git").exists() {
                eprintln!(
                    "{}",
                    style(format!("Repository '{}' not found in {}", name, cfg.repos_dir.display()))
                        .red()
                );
                std::process::exit(1);
            }
            vec![name]
        }
        None => discover_repos(&cfg.repos_dir, &cfg.ignored_repos),
    };

    if repos.is_empty() {
        eprintln!(
            "{}",
            style(format!(
                "No git repositories found in {}",
                cfg.repos_dir.display()
            ))
            .red()
        );
        std::process::exit(1);
    }

    // Report ignored repos when syncing all
    if !is_single && !cfg.ignored_repos.is_empty() {
        // Only list ignored repos that actually exist in the directory
        let ignored_present: Vec<&String> = cfg
            .ignored_repos
            .iter()
            .filter(|name| cfg.repos_dir.join(name).is_dir())
            .collect();

        if !ignored_present.is_empty() {
            println!(
                "Ignoring: {}\n",
                style(ignored_present.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")).dim()
            );
        }
    }

    println!(
        "Syncing {} repo(s) in {}\n",
        repos.len(),
        cfg.repos_dir.display()
    );

    let mut failed = 0;

    for repo_name in &repos {
        let repo_path = cfg.repos_dir.join(repo_name);

        print!("  {} ... ", style(repo_name).bold());

        match run_git(&repo_path, &["pull"]) {
            Ok(output) => {
                if output.contains("Already up to date") || output.contains("Already up-to-date") {
                    println!("{}", style("up to date").dim());
                } else {
                    println!("{}", style("pulled").green());
                }
            }
            Err(e) => {
                println!("{}", style("failed").red());
                eprintln!("    {}", style(e).red());
                failed += 1;
            }
        }
    }

    println!();
    if failed > 0 {
        println!(
            "{}",
            style(format!(
                "{}/{} repo(s) failed to sync.",
                failed,
                repos.len()
            ))
            .yellow()
        );
    } else {
        println!("{}", style("All repos synced.").green().bold());
    }
}

fn handle_vm(cfg: &Config) {
    // Parse VM config
    let vm_str = match &cfg.vm {
        Some(s) if !s.trim().is_empty() => s.clone(),
        _ => {
            eprintln!(
                "{}",
                style("No VM configured. Set 'vm' in ~/.config/durr/config.toml").red()
            );
            eprintln!(
                "{}",
                style("Example: vm = \"ssh user@host:/remote/path\"").dim()
            );
            std::process::exit(1);
        }
    };

    let vm = match VmTarget::parse(&vm_str) {
        Some(v) => v,
        None => {
            eprintln!(
                "{}",
                style(format!(
                    "Invalid vm config: \"{}\"\nExpected format: \"ssh user@host:/remote/path\"",
                    vm_str
                ))
                .red()
            );
            std::process::exit(1);
        }
    };

    // Must be inside a ticket worktree
    let ticket_id = match detect_ticket_from_cwd(cfg) {
        Some(id) => id,
        None => {
            eprintln!(
                "{}",
                style("Not inside a ticket directory. Run this from within a ticket's worktree.").red()
            );
            std::process::exit(1);
        }
    };

    let ticket_dir = cfg.trees_dir.join(&ticket_id);

    // Collect worktree directories
    let mut entries: Vec<_> = match fs::read_dir(&ticket_dir) {
        Ok(e) => e.flatten().filter(|e| e.path().is_dir()).collect(),
        Err(e) => {
            eprintln!(
                "{}",
                style(format!("Failed to read {}: {}", ticket_dir.display(), e)).red()
            );
            std::process::exit(1);
        }
    };

    if entries.is_empty() {
        println!(
            "{}",
            style("No worktrees found for this ticket.").yellow()
        );
        return;
    }

    entries.sort_by_key(|e| e.file_name());

    println!(
        "Ticket: {}\nSyncing {} repo(s) to {}:{}\n",
        style(&ticket_id).cyan(),
        entries.len(),
        style(&vm.user_host).bold(),
        style(&vm.dir).bold()
    );

    let mut failed = 0;

    for entry in &entries {
        let worktree_path = entry.path();
        let repo_name = entry.file_name().to_string_lossy().to_string();

        let remote_dest = format!(
            "{}:{}/{}/",
            vm.user_host,
            vm.dir.trim_end_matches('/'),
            repo_name
        );

        print!("  {} ... ", style(&repo_name).bold());

        let local_src = format!("{}/", worktree_path.display());

        let output = Command::new("rsync")
            .args([
                "-az",
                "--delete",
                "--exclude", ".git",
                &local_src,
                &remote_dest,
            ])
            .output();

        match output {
            Ok(result) if result.status.success() => {
                println!("{}", style("synced").green());
            }
            Ok(result) => {
                let stderr = String::from_utf8_lossy(&result.stderr);
                println!("{}", style("failed").red());
                eprintln!("    {}", style(stderr.trim()).red());
                failed += 1;
            }
            Err(e) => {
                if e.kind() == std::io::ErrorKind::NotFound {
                    eprintln!(
                        "\n{}",
                        style("rsync not found. Please install rsync.").red()
                    );
                    std::process::exit(1);
                }
                println!("{}", style("failed").red());
                eprintln!("    {}", style(e).red());
                failed += 1;
            }
        }
    }

    println!();
    if failed > 0 {
        println!(
            "{}",
            style(format!(
                "{}/{} repo(s) failed to sync to VM.",
                failed,
                entries.len()
            ))
            .yellow()
        );
    } else {
        println!("{}", style("All repos synced to VM.").green().bold());
    }
}

fn handle_init() {
    let path = Config::path();

    if path.exists() {
        println!(
            "{} Config file already exists at {}",
            style("!").yellow(),
            path.display()
        );
        return;
    }

    match Config::write_default() {
        Ok(()) => {
            println!(
                "{} Config file created at {}",
                style("✓").green(),
                path.display()
            );
            println!("Edit it to set your repos_dir, trees_dir, and branch_prefix.");
        }
        Err(e) => {
            eprintln!("{}", style(e).red());
            std::process::exit(1);
        }
    }
}

fn main() {
    let cli = Cli::parse();

    match cli.command {
        Commands::Init => handle_init(),
        _ => {}
    }

    // All commands except Init need the config
    let cfg = match cli.command {
        Commands::Init => return,
        _ => Config::load(),
    };

    match cli.command {
        Commands::New { ticket_id } => handle_new(&cfg, ticket_id),
        Commands::Dir { ticket_id } => handle_dir(&cfg, ticket_id),
        Commands::Close { ticket_id } => handle_close(&cfg, ticket_id),
        Commands::Edit { ticket_id } => handle_edit(&cfg, ticket_id),
        Commands::List => handle_list(&cfg),
        Commands::Status { ticket_id } => handle_status(&cfg, ticket_id),
        Commands::Mr { ticket_id } => handle_mr(&cfg, ticket_id),
        Commands::Push => handle_push(&cfg),
        Commands::Sync { repo } => handle_sync(&cfg, repo),
        Commands::Vm => handle_vm(&cfg),
        Commands::Init => unreachable!(),
    }
}
