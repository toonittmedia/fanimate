//! Finding the agents installed on this computer.
//!
//! The search path is looked through first, then the folders installers use,
//! because a program started from the desktop often gets a shorter path than
//! a terminal does. On Windows an npm install is a `.cmd` file that starts
//! the real program: that one is found and started directly, so no console
//! window opens and stopping it stops the agent itself.

use std::path::{Path, PathBuf};

use super::AgentKind;

/// A program to start, with what has to come before its own arguments.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub path: PathBuf,
    pub before: Vec<String>,
}

impl Program {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            before: Vec::new(),
        }
    }
}

/// The agent as installed here, or `None`.
pub fn find(kind: AgentKind) -> Option<Program> {
    find_in(kind, &folders())
}

fn find_in(kind: AgentKind, folders: &[PathBuf]) -> Option<Program> {
    folders.iter().find_map(|dir| in_folder(kind, dir))
}

fn in_folder(kind: AgentKind, dir: &Path) -> Option<Program> {
    let name = kind.command();
    if !cfg!(windows) {
        let path = dir.join(name);
        return path.is_file().then(|| Program::new(path));
    }
    let exe = dir.join(format!("{name}.exe"));
    if exe.is_file() {
        return Some(Program::new(exe));
    }
    let shim = dir.join(format!("{name}.cmd"));
    if !shim.is_file() {
        return None;
    }
    let package = match kind {
        AgentKind::Claude => dir.join("node_modules/@anthropic-ai/claude-code"),
        AgentKind::Codex => dir.join("node_modules/@openai/codex"),
        AgentKind::OpenCode => {
            let npm = dir.join("node_modules/opencode-ai");
            let found =
                below(&npm, "opencode.exe", 6).or_else(|| in_pnpm(dir, "opencode-windows-", "opencode.exe"));
            return Some(Program::new(found.unwrap_or(shim)));
        }
        AgentKind::Antigravity | AgentKind::Grok => return Some(Program::new(shim)),
    };
    Some(below(&package, &format!("{name}.exe"), 9).map_or_else(|| Program::new(shim), Program::new))
}

/// A program in pnpm's global store, whose packages are folders named
/// `package@version` side by side. The newest one wins, and a build for older
/// processors (`-baseline`) is used only when there is no other.
fn in_pnpm(dir: &Path, package: &str, name: &str) -> Option<PathBuf> {
    let list = |dir: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    let mut found: Vec<PathBuf> = list(&dir.join("global"))
        .iter()
        .flat_map(|version| list(&version.join(".pnpm")))
        .filter(|p| {
            p.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with(package))
        })
        .collect();
    found.sort_by_key(|p| {
        let baseline = p.to_string_lossy().contains("-baseline");
        let made = p.metadata().and_then(|m| m.modified()).ok();
        (baseline, std::cmp::Reverse(made))
    });
    found.iter().find_map(|p| below(p, name, 5))
}

/// A file somewhere below a folder, nearest first.
fn below(dir: &Path, name: &str, depth: usize) -> Option<PathBuf> {
    let mut level = vec![dir.to_path_buf()];
    for _ in 0..depth {
        let mut next = Vec::new();
        for folder in level {
            let candidate = folder.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
            next.extend(
                std::fs::read_dir(&folder)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| p.is_dir()),
            );
        }
        next.sort();
        level = next;
    }
    None
}

/// Every folder to look in, the search path first.
fn folders() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    let env = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let home = env(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    if let Some(home) = home {
        for sub in [
            ".local/bin",
            ".bun/bin",
            ".volta/bin",
            ".npm-global/bin",
            "bin",
            ".opencode/bin",
            ".grok/bin",
        ] {
            all.push(home.join(sub));
        }
    }
    if cfg!(windows) {
        all.extend(env("APPDATA").map(|d| d.join("npm")));
        if let Some(local) = env("LOCALAPPDATA") {
            all.push(local.join("agy/bin"));
            all.push(local.join("pnpm"));
        }
    } else {
        all.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
    }
    // an empty entry means the current folder, which is not a place to run programs from
    all.retain(|d| d.is_absolute());
    let mut seen = std::collections::HashSet::new();
    all.retain(|d| seen.insert(d.clone()));
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_found_in_the_first_folder_that_has_it() {
        let root = std::env::temp_dir().join(format!("fanimate-find-{}", std::process::id()));
        let (a, b) = (root.join("a"), root.join("b"));
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let folders = [a, b.clone()];
        assert_eq!(find_in(AgentKind::Claude, &folders), None);
        let file = b.join(if cfg!(windows) { "claude.exe" } else { "claude" });
        std::fs::write(&file, "").unwrap();
        assert_eq!(find_in(AgentKind::Claude, &folders), Some(Program::new(file)));
        assert_eq!(find_in(AgentKind::Codex, &folders), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn an_npm_shim_leads_to_the_program_behind_it() {
        let root = std::env::temp_dir().join(format!("fanimate-shim-{}", std::process::id()));
        let deep = root.join("node_modules/@openai/codex/node_modules/@openai/codex-win32-x64/vendor/x/bin");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(root.join("codex.cmd"), "").unwrap();
        let shim = find_in(AgentKind::Codex, std::slice::from_ref(&root)).unwrap();
        assert_eq!(
            shim.path,
            root.join("codex.cmd"),
            "nothing behind it: the shim itself"
        );
        std::fs::write(deep.join("codex.exe"), "").unwrap();
        let real = find_in(AgentKind::Codex, std::slice::from_ref(&root)).unwrap();
        assert!(real.path.ends_with("codex.exe"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn a_pnpm_install_leads_to_the_program_for_this_processor() {
        let root = std::env::temp_dir().join(format!("fanimate-pnpm-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("opencode.CMD"), "").unwrap();
        for name in ["opencode-windows-x64-baseline", "opencode-windows-x64"] {
            let bin = root.join(format!("global/5/.pnpm/{name}@1.2.3/node_modules/{name}/bin"));
            std::fs::create_dir_all(&bin).unwrap();
            std::fs::write(bin.join("opencode.exe"), "").unwrap();
        }
        let found = find_in(AgentKind::OpenCode, std::slice::from_ref(&root)).unwrap();
        assert!(found.path.ends_with("opencode-windows-x64/bin/opencode.exe"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
