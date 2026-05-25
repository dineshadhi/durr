mod config;

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

use clap::{Parser, Subcommand};
use console::style;
use dialoguer::{Confirm, Input, MultiSelect, theme::ColorfulTheme};

use config::Config;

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
    /// Create the default config file
    Init,
}

fn discover_repos(base: &Path) -> Vec<String> {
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
                repos.push(name.to_string());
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

fn handle_new(cfg: &Config, ticket_id_arg: Option<String>) {
    let theme = make_theme();
    let ticket_id = resolve_ticket_id(ticket_id_arg, &theme);
    let branch_name = format!("{}/{}", cfg.branch_prefix, ticket_id);

    // Discover repos and ask which to use
    let repos = discover_repos(&cfg.repos_dir);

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
    let all_repos = discover_repos(&cfg.repos_dir);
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
        Commands::Init => unreachable!(),
    }
}
