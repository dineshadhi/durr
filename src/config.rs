use std::fs;
use std::path::PathBuf;

use console::style;
use serde::Deserialize;

fn default_branch_prefix() -> String {
    std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_string())
}

fn default_repos_dir() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join("repos"))
        .unwrap_or_else(|| PathBuf::from("./repos"))
}

fn default_trees_dir() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join("trees"))
        .unwrap_or_else(|| PathBuf::from("./trees"))
}

#[derive(Debug, Deserialize)]
pub struct Config {
    #[serde(default = "default_repos_dir")]
    pub repos_dir: PathBuf,

    #[serde(default = "default_trees_dir")]
    pub trees_dir: PathBuf,

    #[serde(default = "default_branch_prefix")]
    pub branch_prefix: String,

    /// Files to copy into the ticket directory on `durr new`
    #[serde(default)]
    pub copy_files: Vec<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            repos_dir: default_repos_dir(),
            trees_dir: default_trees_dir(),
            branch_prefix: default_branch_prefix(),
            copy_files: Vec::new(),
        }
    }
}

impl Config {
    /// Config file path: ~/.config/durr/config.toml
    pub fn path() -> PathBuf {
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".config")
            .join("durr")
            .join("config.toml")
    }

    /// Load config from file. Falls back to defaults if the file doesn't exist.
    /// Prints an error and exits if the file exists but is malformed.
    pub fn load() -> Self {
        let path = Self::path();

        if !path.exists() {
            eprintln!(
                "{}",
                style(format!(
                    "No config file found at {}. Using defaults.\nRun 'durr init' to create one.",
                    path.display()
                ))
                .yellow()
            );
            return Self::default();
        }

        let contents = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(e) => {
                eprintln!(
                    "{}",
                    style(format!(
                        "Failed to read config at {}: {}",
                        path.display(),
                        e
                    ))
                    .red()
                );
                std::process::exit(1);
            }
        };

        match toml::from_str::<Config>(&contents) {
            Ok(cfg) => cfg,
            Err(e) => {
                eprintln!(
                    "{}",
                    style(format!("Invalid config at {}: {}", path.display(), e)).red()
                );
                std::process::exit(1);
            }
        }
    }

    /// Write the default config file to disk.
    pub fn write_default() -> Result<(), String> {
        let path = Self::path();

        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
        }

        let default = Self::default();
        let contents = format!(
            r#"# durr configuration
# See: durr --help

# Directory containing your git repositories
repos_dir = "{}"

# Directory where worktrees are created: <trees_dir>/<ticket_id>/<repo>
trees_dir = "{}"

# Branch prefix: branches are created as <branch_prefix>/<ticket_id>
branch_prefix = "{}"

# Files to copy into the ticket directory on `durr new`
# Example: copy_files = ["/path/to/AGENDA.md", "/path/to/NOTES.md"]
copy_files = []
"#,
            default.repos_dir.display(),
            default.trees_dir.display(),
            default.branch_prefix,
        );

        fs::write(&path, contents)
            .map_err(|e| format!("Failed to write {}: {}", path.display(), e))?;

        Ok(())
    }
}
