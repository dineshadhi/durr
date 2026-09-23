# durr

A CLI tool for managing git worktrees across multiple repositories, organized by ticket.

If you work on tickets that span several repos at once, `durr` automates the tedious parts: creating branches, setting up worktrees, checking status, and cleaning up when you're done.

## How it works

`durr` uses two directories:

- **repos_dir** -- where your git repositories live
- **trees_dir** -- where worktrees are created, organized by ticket

When you start work on a ticket, `durr` creates a directory structure like this:

```
trees_dir/
  TICKET-123/
    repo-a/      # git worktree of repo-a on branch <prefix>/TICKET-123
    repo-b/      # git worktree of repo-b on branch <prefix>/TICKET-123
    AGENDA.md    # (optional) copied template files
```

Each worktree gets its own branch named `<branch_prefix>/<ticket_id>`.

## Install

```sh
# From source
cargo install --path .

# Or just build
cargo build --release
# Binary at ./target/release/durr
```

Requires Rust 1.85+ and `git` on your PATH.

## Quick start

```sh
# Generate a config file at ~/.config/durr/config.toml
durr init

# Edit it to point to your directories
$EDITOR ~/.config/durr/config.toml

# Start working on a ticket
durr new TICKET-123

# Check on things
durr list
durr status TICKET-123

# Done with the ticket
durr close TICKET-123
```

## Commands

### `durr init`

Creates a default config file at `~/.config/durr/config.toml`.

### `durr new [TICKET_ID]`

Start work on a new ticket. Prompts for the ticket ID if not provided and asks for a short description.

1. Asks for a short ticket description
2. Scans `repos_dir` for git repositories
3. Presents a multi-select to choose which repos to include
4. Copies any configured template files into the ticket directory
5. Creates a branch and worktree for each selected repo
6. Configures each branch to track `origin/<branch>` (same name as the local branch)
7. Selects a configured Zellij layout, applies it from the ticket directory, and names the tab `TICKET-ID: short description`

### `durr edit [TICKET_ID]`

Add or remove repositories from an existing ticket.

Shows all available repos as a toggle list, with repos already in the ticket pre-checked. Toggle repos on/off with space, confirm with enter. `durr` diffs the before and after state to determine what to add and what to remove.

Removed repos with unpushed changes will prompt for confirmation before deletion.

Auto-detects the ticket ID if you're inside a ticket worktree directory.

### `durr status [TICKET_ID]`

Shows detailed git status for each worktree in a ticket:

- Current branch
- Working tree status (clean or list of changed files)
- Commits ahead/behind remote
- Last commit summary

Auto-detects the ticket ID if you're inside a ticket worktree directory.

### `durr list`

Lists all active tickets with a summary:

```
TICKET                         REPOS    STATUS
TICKET-123                     3        clean
TICKET-456                     2        1 dirty
```

### `durr dir <TICKET_ID>`

Prints the ticket's worktree directory path. Useful for shell composition:

```sh
cd $(durr dir TICKET-123)
```

### `durr push`

Run this from inside a ticket's repository worktree. It force-pushes only the current repository's branch to `origin`; other repositories in the ticket are not touched.

Before prompting, `durr` fetches `origin` and warns if `origin/main` or `origin/master` contains commits missing from the current branch. The push confirmation defaults to "no" when a rebase is needed.

### `durr close [TICKET_ID]`

Tears down a ticket. For each worktree:

1. Checks for unpushed changes (uncommitted work + unpushed commits)
2. If dirty, asks for confirmation before proceeding
3. Removes the git worktree and deletes the branch
4. Cleans up the ticket directory if all worktrees were removed

### `durr mr [TICKET_ID]`

Shows merge/pull request links and status for each repo in a ticket.
Automatically detects whether each repo is hosted on **GitHub** or **GitLab**
from the origin remote URL and uses the appropriate CLI (`gh` or `glab`).

For each MR/PR found, displays:

- Title
- Status (`open`, `merged`, or `closed`)
- URL (clickable in most terminals)
- Reviewers (if assigned)
- Unresolved threads / review status
- CI pipeline status (`passed`, `failed`, `running`), and names of failed jobs/checks if any

Use `durr mr all` to list MRs/PRs across every active ticket at once.

Requires [`gh`](https://cli.github.com/) and/or
[`glab`](https://gitlab.com/gitlab-org/cli) to be installed and authenticated,
depending on where your repos are hosted. Auto-detects the ticket ID if you're
inside a ticket worktree directory.

## Configuration

Config file: `~/.config/durr/config.toml`

```toml
# Directory containing your git repositories
repos_dir = "/home/user/repos"

# Directory where worktrees are created
trees_dir = "/home/user/trees"

# Branch prefix: branches are named <branch_prefix>/<ticket_id>
branch_prefix = "username"

# Files to copy into the ticket directory on `durr new`
copy_files = ["/home/user/templates/AGENDA.md"]

# Repository names to ignore (excluded from all commands)
ignored_repos = ["scratch", "archived-project"]

# Named Zellij layout files available to `durr new`
[layouts]
coding = "/home/user/.config/zellij/layouts/coding.kdl"
review = "/home/user/.config/zellij/layouts/review.kdl"
```

### `layouts`

Each entry maps the name shown by `durr new` to a Zellij `.kdl` layout file. When one layout is configured, it is applied automatically. When multiple layouts are configured, `durr new` prompts you to choose one. If the section is empty or omitted, layout setup is skipped.

### `copy_files`

Files listed in `copy_files` are copied into the ticket directory root when
running `durr new`. This is useful for seeding every ticket with shared
workflow documents that don't belong to any single repo.

A good use case is providing workflow instructions to an LLM-based coding
assistant. For example, you might maintain an `AGENDA.md` that describes how
to coordinate changes across multiple repositories -- things like the order
of operations, which repo to change first, how to handle shared types, or
how to test cross-repo changes. When this file lives in the ticket directory
alongside the worktrees, tools like Cursor, Copilot, or similar agents can
pick it up as local context, giving the LLM a structured understanding of
your multi-repo workflow without repeating yourself every session.

All fields are optional. Defaults:

| Field | Default |
|---|---|
| `repos_dir` | `~/repos` |
| `trees_dir` | `~/trees` |
| `branch_prefix` | your OS username, or `user` as fallback |
| `copy_files` | `[]` |
| `ignored_repos` | `[]` |
| `[layouts]` | `{}` |

## Dependencies

- [clap](https://github.com/clap-rs/clap) -- CLI argument parsing
- [dialoguer](https://github.com/console-rs/dialoguer) -- interactive prompts
- [console](https://github.com/console-rs/console) -- terminal styling
- [serde](https://github.com/serde-rs/serde) + [toml](https://github.com/toml-rs/toml) -- config file parsing
- [dirs](https://github.com/dirs-dev/dirs-rs) -- home directory resolution

## License

MIT
