//! Protocol-agnostic engine: discovery, parsing, ranking, skeletons and lookups.
//!
//! Nothing here touches the CLI or MCP layers, and nothing is written to disk.

pub mod budget;
pub mod changes;
pub mod graph;
pub mod language;
pub mod parser;
mod sfc;
pub mod skeleton;
pub mod walker;

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

pub use budget::estimate_tokens;
pub use changes::{ChangeKind, Changes, FileChange, SymbolChange, changes};
pub use graph::RepoGraph;
pub use language::Lang;
pub use parser::{Ident, ParseCache, ParsedFile, Symbol, SymbolKind, parse_file};
pub use skeleton::Skeleton;

/// Errors from the core engine.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("path not found: {0}")]
    NotFound(PathBuf),
    #[error("unsupported file type: {0}")]
    Unsupported(PathBuf),
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse {0}")]
    Parse(PathBuf),
    #[error("git: {0}")]
    Git(String),
}

/// Symbols listed per file in a repo map before the budget is even considered.
const MAX_SYMBOLS_PER_FILE: usize = 12;

/// Options for [`repo_map`].
#[derive(Debug, Clone)]
pub struct MapOptions {
    pub max_tokens: usize,
    /// Files to rank higher, relative to the root or absolute.
    pub focus: Vec<PathBuf>,
}

impl Default for MapOptions {
    fn default() -> Self {
        Self {
            max_tokens: 2000,
            focus: Vec::new(),
        }
    }
}

/// A ranked, token-budgeted overview of a repository.
#[derive(Debug, Clone, Serialize)]
pub struct RepoMap {
    pub root: String,
    pub total_files: usize,
    pub shown_files: usize,
    pub estimated_tokens: usize,
    pub files: Vec<MapFile>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapFile {
    pub path: String,
    pub rank: f64,
    pub symbols: Vec<MapSymbol>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MapSymbol {
    pub name: String,
    pub kind: SymbolKind,
    pub line: usize,
    pub signature: String,
}

/// One symbol's source, with line numbers.
#[derive(Debug, Clone, Serialize)]
pub struct SymbolBlock {
    pub name: String,
    pub kind: SymbolKind,
    pub start_line: usize,
    pub end_line: usize,
    pub code: String,
}

/// One identifier site found by [`find_references`].
#[derive(Debug, Clone, Serialize)]
pub struct Reference {
    pub file_path: String,
    pub line: usize,
    pub column: usize,
    pub kind: RefKind,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Definition,
    Reference,
}

/// Ranks every supported file under `root` and renders the top of the ranking.
pub fn repo_map(
    root: &Path,
    opts: &MapOptions,
    cache: Option<&ParseCache>,
) -> Result<RepoMap, CoreError> {
    let files = load(root, cache)?;
    let graph = RepoGraph::build(&files);
    let rels: Vec<PathBuf> = files.iter().map(|f| rel_path(root, &f.path)).collect();
    let focus: Vec<usize> = opts
        .focus
        .iter()
        .filter_map(|f| focus_rel(root, f))
        .flat_map(|f| {
            let rels = &rels;
            (0..rels.len()).filter(move |&i| rels[i].ends_with(&f))
        })
        .collect();
    let ranks = graph.rank(&focus);

    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by(|&a, &b| ranks[b].total_cmp(&ranks[a]).then(a.cmp(&b)));

    let mut budget = budget::Budget::new(opts.max_tokens);
    let mut shown = Vec::new();
    for &i in &order {
        let file = &files[i];
        let path = slash(&rels[i]);
        if !budget.push(&format!("{path}  rank={:.4}", ranks[i])) {
            break;
        }
        let refs = &graph.inbound_refs[i];
        // Modules add nothing their members don't already show.
        let mut picks: Vec<&Symbol> = file
            .symbols
            .iter()
            .filter(|s| s.kind != SymbolKind::Module)
            .collect();
        let used = |s: &Symbol| refs.get(&s.name).copied().unwrap_or(0.0);
        picks.sort_by(|a, b| {
            used(b)
                .total_cmp(&used(a))
                .then(a.parent.is_some().cmp(&b.parent.is_some()))
                .then(a.line.cmp(&b.line))
        });
        let width = file.line_count().to_string().len();
        let mut kept: Vec<(&Symbol, String)> = Vec::new();
        for s in picks.into_iter().take(MAX_SYMBOLS_PER_FILE) {
            let indent = if s.parent.is_some() { "    " } else { "  " };
            let line = format!("{:>width$}{indent}{}", s.line, s.signature);
            if budget.push(&line) {
                kept.push((s, line));
            }
        }
        kept.sort_by_key(|(s, _)| s.line);
        shown.push((i, path, kept));
    }

    // Render with symbols in source order. Token cost matches what was charged.
    let mut text = String::new();
    let mut out_files = Vec::new();
    for (i, path, kept) in &shown {
        text.push_str(&format!("{path}  rank={:.4}\n", ranks[*i]));
        for (_, line) in kept {
            text.push_str(line);
            text.push('\n');
        }
        out_files.push(MapFile {
            path: path.clone(),
            rank: ranks[*i],
            symbols: kept
                .iter()
                .map(|(s, _)| MapSymbol {
                    name: s.qualified(files[*i].lang),
                    kind: s.kind,
                    line: s.line,
                    signature: s.signature.clone(),
                })
                .collect(),
        });
    }
    let hidden = files.len() - shown.len();
    let more = format!("... {hidden} more files (raise max_tokens or pass focus files)");
    if hidden > 0 && budget.push(&more) {
        text.push_str(&more);
        text.push('\n');
    }
    Ok(RepoMap {
        root: root.display().to_string(),
        total_files: files.len(),
        shown_files: shown.len(),
        estimated_tokens: estimate_tokens(&text),
        files: out_files,
        text,
    })
}

/// Skeleton of one file.
pub fn file_skeleton(path: &Path, cache: Option<&ParseCache>) -> Result<Skeleton, CoreError> {
    let file = parse_existing(path, cache)?;
    Ok(skeleton::skeletonize(&file, &slash(path)))
}

/// Source of every symbol in `path` matching `query`.
///
/// `query` is `name`, `Parent::name` or `Parent.name`. Doc comments and
/// attributes directly above the symbol are included. An empty result means no match.
pub fn read_symbol(
    path: &Path,
    query: &str,
    cache: Option<&ParseCache>,
) -> Result<Vec<SymbolBlock>, CoreError> {
    let file = parse_existing(path, cache)?;
    let (parent, name) = split_query(query);
    Ok(file
        .symbols
        .iter()
        .filter(|s| s.name == name && parent.is_none_or(|p| s.parent.as_deref() == Some(p)))
        .map(|s| SymbolBlock {
            name: s.qualified(file.lang),
            kind: s.kind,
            start_line: s.start_line,
            end_line: s.end_line,
            code: {
                // Start at the beginning of the line so indentation survives.
                let line_start = file.source[..s.start_byte].rfind('\n').map_or(0, |i| i + 1);
                skeleton::number_lines(&file.source[line_start..s.end_byte], s.start_line)
            },
        })
        .collect())
}

/// Every identifier named like `symbol` under `root`, from the AST (comments and
/// strings never match). Sorted by file, then position.
pub fn find_references(
    root: &Path,
    symbol: &str,
    cache: Option<&ParseCache>,
) -> Result<Vec<Reference>, CoreError> {
    let (_, name) = split_query(symbol);
    let files = load(root, cache)?;
    let mut out = Vec::new();
    for f in &files {
        let lines: Vec<&str> = f.source.lines().collect();
        let path = slash(&rel_path(root, &f.path));
        for id in f.idents.iter().filter(|i| i.name == name) {
            let snippet = lines.get(id.line - 1).map_or("", |l| l.trim());
            out.push(Reference {
                file_path: path.clone(),
                line: id.line,
                column: id.column,
                kind: if id.is_definition {
                    RefKind::Definition
                } else {
                    RefKind::Reference
                },
                snippet: parser::truncate_chars(snippet, 160),
            });
        }
    }
    Ok(out)
}

/// Discovers and parses every supported file under `root` (or `root` itself if it is a file).
pub fn load(
    root: &Path,
    cache: Option<&ParseCache>,
) -> Result<Vec<std::sync::Arc<ParsedFile>>, CoreError> {
    if !root.exists() {
        return Err(CoreError::NotFound(root.to_path_buf()));
    }
    let paths = walker::discover(root);
    Ok(parser::parse_many(&paths, cache))
}

fn parse_existing(
    path: &Path,
    cache: Option<&ParseCache>,
) -> Result<std::sync::Arc<ParsedFile>, CoreError> {
    if !path.is_file() {
        return Err(CoreError::NotFound(path.to_path_buf()));
    }
    parser::parse_file_cached(path, cache)
}

/// Splits `A::b`, `A.b` or `b` into `(parent, name)`.
fn split_query(query: &str) -> (Option<&str>, &str) {
    let parts: Vec<&str> = query
        .split("::")
        .flat_map(|p| p.split('.'))
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .collect();
    match parts.as_slice() {
        [] => (None, query.trim()),
        [name] => (None, name),
        [.., parent, name] => (Some(parent), name),
    }
}

fn rel_path(root: &Path, path: &Path) -> PathBuf {
    let rel = path.strip_prefix(root).unwrap_or(path);
    if rel.as_os_str().is_empty() {
        // `root` is the file itself.
        return path.file_name().map(PathBuf::from).unwrap_or_default();
    }
    without_curdir(rel)
}

/// A focus path made relative to `root`, for suffix matching against file paths.
fn focus_rel(root: &Path, focus: &Path) -> Option<PathBuf> {
    if focus.is_absolute() {
        let abs = focus.canonicalize().ok()?;
        let root = root.canonicalize().ok()?;
        return abs.strip_prefix(&root).ok().map(Path::to_path_buf);
    }
    let rel = without_curdir(focus);
    (!rel.as_os_str().is_empty()).then_some(rel)
}

fn without_curdir(p: &Path) -> PathBuf {
    p.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect()
}

fn slash(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_queries() {
        assert_eq!(split_query("Foo::bar"), (Some("Foo"), "bar"));
        assert_eq!(split_query("a.B.c"), (Some("B"), "c"));
        assert_eq!(split_query("x"), (None, "x"));
    }
}
