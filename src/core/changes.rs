//! Symbol-level diff between a git ref and the working tree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::Serialize;

use super::budget::{Budget, estimate_tokens};
use super::parser::{self, ParseCache, ParsedFile, Symbol, SymbolKind};
use super::{CoreError, Lang, rel_path, slash, walker};

/// Call sites listed per symbol before "+N more".
const MAX_USES: usize = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeKind {
    Added,
    Changed,
    Removed,
}

#[derive(Debug, Clone, Serialize)]
pub struct SymbolChange {
    pub name: String,
    pub kind: SymbolKind,
    pub change: ChangeKind,
    pub signature_changed: bool,
    /// Lines in the working tree, or in the base version for removed symbols.
    pub start_line: usize,
    pub end_line: usize,
    /// `path:line` of identifiers with this name, for changed and removed symbols.
    pub used_by: Vec<String>,
    /// Another definition has this name, so some of `used_by` may mean that one.
    pub ambiguous: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct FileChange {
    pub path: String,
    /// Empty when the file differs only outside any definition.
    pub symbols: Vec<SymbolChange>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Changes {
    pub base: String,
    pub files: Vec<FileChange>,
    /// Changed files that are not parsed (unsupported type or too large).
    pub unparsed: Vec<String>,
    pub text: String,
}

/// Symbols under `root` that differ between `base` and the working tree,
/// including untracked files. Needs `git` on `PATH`.
///
/// "Used by" is matched by name within the same language (TypeScript, JavaScript,
/// Svelte and Vue count as one).
pub fn changes(
    root: &Path,
    base: &str,
    max_tokens: usize,
    cache: Option<&ParseCache>,
) -> Result<Changes, CoreError> {
    if !root.is_dir() {
        return Err(CoreError::NotFound(root.to_path_buf()));
    }
    // A leading dash would be read by git as an option, some of which write files.
    if base.starts_with('-') {
        return Err(CoreError::Git(format!("invalid base ref: {base}")));
    }
    // `--relative` and `ls-files` both report paths relative to `root`.
    let tracked = git(
        root,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--relative",
            "-z",
            base,
            "--",
        ],
    )?;
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut paths: Vec<&str> = tracked
        .split('\0')
        .chain(untracked.split('\0'))
        .filter(|p| !p.is_empty())
        .collect();
    paths.sort_unstable();
    paths.dedup();

    let mut files = Vec::new();
    let mut unparsed = Vec::new();
    for path in paths {
        let full = root.join(path);
        let too_big = full
            .metadata()
            .is_ok_and(|m| m.len() > walker::MAX_FILE_BYTES);
        let Some(lang) = Lang::from_path(&full).filter(|_| !too_big) else {
            unparsed.push(path.to_string());
            continue;
        };
        // A file missing on one side was added or deleted.
        let old = git(root, &["show", &format!("{base}:./{path}")])
            .ok()
            .and_then(|src| parser::parse_source(PathBuf::from(path), lang, src).ok());
        let new = parser::parse_file(&full).ok();
        if old.is_none() && new.is_none() {
            unparsed.push(path.to_string());
            continue;
        }
        let symbols = diff_symbols(old.as_ref(), new.as_ref());
        let same_text = matches!((&old, &new), (Some(o), Some(n))
            if o.source.lines().map(str::trim_end).eq(n.source.lines().map(str::trim_end)));
        if !same_text {
            files.push(FileChange {
                path: path.to_string(),
                symbols,
            });
        }
    }
    add_uses(root, &mut files, cache)?;
    let text = render(base, &files, &unparsed, max_tokens);
    Ok(Changes {
        base: base.to_string(),
        files,
        unparsed,
        text,
    })
}

fn git(root: &Path, args: &[&str]) -> Result<String, CoreError> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .map_err(|e| CoreError::Git(format!("cannot run git: {e}")))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(CoreError::Git(err.lines().next().unwrap_or("").to_string()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A symbol's lines minus the definitions nested in it, so that editing a method
/// does not also report its class.
fn own_text(file: &ParsedFile, s: &Symbol) -> String {
    let mut inner: Vec<(usize, usize)> = file
        .symbols
        .iter()
        .filter(|c| {
            c.start_byte >= s.start_byte
                && c.end_byte <= s.end_byte
                && c.end_byte - c.start_byte < s.end_byte - s.start_byte
        })
        .map(|c| (c.start_byte, c.end_byte))
        .collect();
    inner.sort_unstable();
    let mut out = String::new();
    let mut at = s.start_byte;
    for (start, end) in inner {
        if start >= at {
            out.push_str(&file.source[at..start]);
        }
        at = at.max(end);
    }
    out.push_str(&file.source[at..s.end_byte]);
    out.lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn diff_symbols(old: Option<&ParsedFile>, new: Option<&ParsedFile>) -> Vec<SymbolChange> {
    type Groups<'a> = BTreeMap<String, Vec<(&'a Symbol, String)>>;
    fn group(file: Option<&ParsedFile>) -> Groups<'_> {
        let mut map = Groups::new();
        if let Some(f) = file {
            for s in &f.symbols {
                map.entry(s.qualified(f.lang))
                    .or_default()
                    .push((s, own_text(f, s)));
            }
        }
        map
    }
    let change = |name: &str, s: &Symbol, change, signature_changed| SymbolChange {
        name: name.to_string(),
        kind: s.kind,
        change,
        signature_changed,
        start_line: s.start_line,
        end_line: s.end_line,
        used_by: Vec::new(),
        ambiguous: false,
    };

    let mut before = group(old);
    let mut out = Vec::new();
    for (name, mut now) in group(new) {
        let mut was = before.remove(&name).unwrap_or_default();
        // Same name can occur twice (two trait impls); drop exact matches first.
        now.retain(|(_, text)| match was.iter().position(|(_, t)| t == text) {
            Some(i) => {
                was.remove(i);
                false
            }
            None => true,
        });
        let mut was = was.into_iter();
        for (s, _) in now {
            out.push(match was.next() {
                Some((o, _)) => change(&name, s, ChangeKind::Changed, o.signature != s.signature),
                None => change(&name, s, ChangeKind::Added, false),
            });
        }
        out.extend(was.map(|(o, _)| change(&name, o, ChangeKind::Removed, false)));
    }
    for (name, was) in before {
        out.extend(
            was.into_iter()
                .map(|(o, _)| change(&name, o, ChangeKind::Removed, false)),
        );
    }
    out.sort_by_key(|c| c.start_line);
    out
}

fn add_uses(
    root: &Path,
    files: &mut [FileChange],
    cache: Option<&ParseCache>,
) -> Result<(), CoreError> {
    let touched = |s: &SymbolChange| s.change != ChangeKind::Added;
    if !files.iter().any(|f| f.symbols.iter().any(touched)) {
        return Ok(());
    }
    let repo: Vec<Arc<ParsedFile>> = super::load(root, cache)?;
    for file in files {
        let lang = Lang::from_path(Path::new(&file.path));
        let same = |f: &&Arc<ParsedFile>| lang.is_some_and(|l| family(f.lang) == family(l));
        for sym in file.symbols.iter_mut().filter(|s| touched(s)) {
            let name = sym.name.rsplit(['.', ':']).next().unwrap_or(&sym.name);
            // A changed symbol is still one of the definitions; a removed one is not.
            let others = repo
                .iter()
                .filter(same)
                .flat_map(|f| &f.symbols)
                .filter(|s| s.name == name)
                .count();
            sym.ambiguous = others > usize::from(sym.change == ChangeKind::Changed);
            for f in repo.iter().filter(same) {
                let path = slash(&rel_path(root, &f.path));
                for id in f.idents.iter().filter(|i| i.name == name) {
                    // Skip definitions and the symbol's own body (recursion).
                    let inside = sym.change == ChangeKind::Changed
                        && path == file.path
                        && (sym.start_line..=sym.end_line).contains(&id.line);
                    let site = format!("{path}:{}", id.line);
                    if !id.is_definition && !inside && sym.used_by.last() != Some(&site) {
                        sym.used_by.push(site);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Languages that can call each other share a family.
fn family(lang: Lang) -> Lang {
    match lang {
        Lang::Tsx | Lang::Svelte | Lang::Vue => Lang::TypeScript,
        other => other,
    }
}

fn render(base: &str, files: &[FileChange], unparsed: &[String], max_tokens: usize) -> String {
    let mut lines = Vec::new();
    for f in files {
        lines.push(f.path.clone());
        if f.symbols.is_empty() {
            lines.push("  changes outside symbols".to_string());
        }
        for s in &f.symbols {
            let name = &s.name;
            lines.push(match s.change {
                ChangeKind::Removed => format!("  removed  {name}"),
                ChangeKind::Added => {
                    format!("  added    {name} ({}-{})", s.start_line, s.end_line)
                }
                ChangeKind::Changed => format!(
                    "  changed  {name} ({}-{}){}",
                    s.start_line,
                    s.end_line,
                    if s.signature_changed {
                        "  signature"
                    } else {
                        ""
                    }
                ),
            });
            if !s.used_by.is_empty() {
                let shown = s.used_by[..s.used_by.len().min(MAX_USES)].join(", ");
                let more = s.used_by.len().saturating_sub(MAX_USES);
                let more = if more > 0 {
                    format!(", +{more} more")
                } else {
                    String::new()
                };
                let note = if s.ambiguous {
                    " (name defined elsewhere too)"
                } else {
                    ""
                };
                lines.push(format!("           used by{note}: {shown}{more}"));
            }
        }
    }
    if !unparsed.is_empty() {
        lines.push(format!("not parsed: {}", unparsed.join(", ")));
    }
    if lines.is_empty() {
        return format!("no changes since {base}\n");
    }

    let mut text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    if estimate_tokens(&text) > max_tokens {
        // Keep room for the trailer line.
        let mut budget = Budget::new(max_tokens.saturating_sub(16));
        let kept = lines.iter().take_while(|l| budget.push(l)).count();
        text = lines[..kept].iter().map(|l| format!("{l}\n")).collect();
        text.push_str(&format!(
            "... {} more lines (raise max_tokens)\n",
            lines.len() - kept
        ));
    }
    text
}
