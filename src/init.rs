//! `oxmap-mcp init`: adds agent instructions to CLAUDE.md or AGENTS.md.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

const START: &str = "<!-- oxmap:start -->";
const END: &str = "<!-- oxmap:end -->";

const RULES: &str = "## Reading code with oxmap
- Start a task with the oxmap `get_repo_map` tool (pass the files you are editing as `focus_files`).
- Call `get_file_skeleton` before reading any file over ~150 lines.
- Use `read_symbol` to pull one function or type; read the full file only to edit it.
- Use `find_references` before renaming or changing a signature.
- After editing, call `get_changes` to see which symbols changed and who uses them.
- For file types oxmap does not parse, read the files as usual.";

/// The instruction file to write: in the current directory, or the user-wide one.
pub fn target(global: bool, agents: bool) -> io::Result<PathBuf> {
    let name = if agents { "AGENTS.md" } else { "CLAUDE.md" };
    if !global {
        return Ok(PathBuf::from(name));
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .filter(|h| !h.is_empty())
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "home directory is not set"))?;
    let dir = if agents { ".codex" } else { ".claude" };
    Ok(PathBuf::from(home).join(dir).join(name))
}

/// Adds or refreshes the oxmap block in `path`, leaving all other content alone.
/// Returns false when the file was already up to date.
pub fn write(path: &Path) -> io::Result<bool> {
    let old = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e),
    };
    let new = merge(&old)?;
    if new == old {
        return Ok(false);
    }
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, new)?;
    Ok(true)
}

fn merge(old: &str) -> io::Result<String> {
    let eol = if old.contains("\r\n") { "\r\n" } else { "\n" };
    let block = format!("{START}\n{RULES}\n{END}").replace('\n', eol);
    match (old.find(START), old.find(END)) {
        (Some(a), Some(b)) if a < b => Ok(format!("{}{block}{}", &old[..a], &old[b + END.len()..])),
        (None, None) => {
            let gap = if old.is_empty() {
                String::new()
            } else if old.ends_with('\n') {
                eol.to_string()
            } else {
                eol.repeat(2)
            };
            Ok(format!("{old}{gap}{block}{eol}"))
        }
        _ => Err(io::Error::new(
            ErrorKind::InvalidData,
            format!("found only one of `{START}` / `{END}`; fix the file by hand"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_once_and_keeps_other_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested/CLAUDE.md");
        assert!(write(&path).unwrap());
        assert!(!write(&path).unwrap(), "second run changes nothing");

        fs::write(&path, "# Mine\r\nkeep this").unwrap();
        assert!(write(&path).unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# Mine\r\nkeep this\r\n\r\n<!-- oxmap:start -->\r\n"));
        assert_eq!(text.matches(START).count(), 1);
    }

    #[test]
    fn refreshes_old_block_in_place() {
        let old = format!("a\n{START}\nstale\n{END}\nb\n");
        let new = merge(&old).unwrap();
        assert!(new.starts_with("a\n") && new.ends_with("\nb\n"));
        assert!(!new.contains("stale"));
    }

    #[test]
    fn refuses_broken_markers() {
        assert!(merge(&format!("{START}\nhalf")).is_err());
        assert!(merge(&format!("{END}\n{START}")).is_err());
    }
}
