//! Code skeletons: signatures, types, imports and docs kept; bodies collapsed.

use serde::Serialize;

use super::budget::estimate_tokens;
use super::language::Lang;
use super::parser::{Body, ParsedFile};
use super::sfc;

/// A collapsed view of one file.
#[derive(Debug, Clone, Serialize)]
pub struct Skeleton {
    pub path: String,
    pub language: Lang,
    /// Skeleton with original line numbers.
    pub text: String,
    pub original_lines: usize,
    pub skeleton_lines: usize,
    pub original_tokens: usize,
    pub skeleton_tokens: usize,
    pub estimated_tokens_saved: usize,
}

/// Builds the skeleton of a parsed file. `display_path` is echoed in the result.
pub fn skeletonize(file: &ParsedFile, display_path: &str) -> Skeleton {
    let src = file.source.as_str();
    let mut bodies: Vec<Body> = file.symbols.iter().filter_map(|s| s.body).collect();
    let mut markup = Vec::new();
    if matches!(file.lang, Lang::Svelte | Lang::Vue) {
        markup = markup_blocks(src);
        bodies.extend(&markup);
    }
    bodies.sort_by_key(|b| b.start_byte);

    let mut rows: Vec<(usize, String)> = Vec::new();
    let mut cur = String::new();
    let mut cur_line = 1;
    let mut src_line = 1;
    let mut pos = 0;

    for body in bodies {
        if body.start_byte < pos {
            continue; // nested inside a body already collapsed
        }
        let placeholder = if markup.contains(&body) {
            let n = body.end_line - body.start_line + 1;
            format!("<!-- ... {n} {} of markup -->", plural(n))
        } else if body.indented {
            let n = body.end_line - body.start_line + 1;
            format!("# ... {n} {}", plural(n))
        } else {
            let n = body.end_line - body.start_line - 1;
            if n == 0 {
                continue;
            }
            format!("{{ /* ... {n} {} */ }}", plural(n))
        };
        emit(
            &src[pos..body.start_byte],
            &mut cur,
            &mut cur_line,
            &mut src_line,
            &mut rows,
        );
        cur.push_str(&placeholder);
        src_line = body.end_line;
        pos = body.end_byte;
    }
    emit(
        &src[pos..],
        &mut cur,
        &mut cur_line,
        &mut src_line,
        &mut rows,
    );
    if !cur.is_empty() {
        rows.push((cur_line, cur));
    }

    let width = digits(file.line_count().max(1));
    let text: String = rows
        .iter()
        .map(|(n, line)| format_line(*n, line, width))
        .collect();
    let original_tokens = estimate_tokens(src);
    let skeleton_tokens = estimate_tokens(&text);
    Skeleton {
        path: display_path.to_string(),
        language: file.lang,
        original_lines: file.line_count(),
        skeleton_lines: rows.len(),
        original_tokens,
        skeleton_tokens,
        estimated_tokens_saved: original_tokens.saturating_sub(skeleton_tokens),
        text,
    }
}

/// Template and style regions of a component that are long enough to collapse.
fn markup_blocks(src: &str) -> Vec<Body> {
    let mut gaps = Vec::new();
    let mut from = 0;
    for r in sfc::scripts(src).ranges {
        // Stop before `<script ...>` and resume after `</script>`.
        let open = src[..r.start].to_ascii_lowercase().rfind("<script");
        gaps.push(from..open.unwrap_or(r.start));
        from = src[r.end..].find('>').map_or(src.len(), |i| r.end + i + 1);
    }
    gaps.push(from..src.len());

    let line_of = |byte: usize| src[..byte].matches('\n').count() + 1;
    gaps.into_iter()
        .filter_map(|gap| {
            let text = src.get(gap.clone())?;
            let start = gap.start + (text.len() - text.trim_start().len());
            let end = gap.start + text.trim_end().len();
            if end <= start {
                return None;
            }
            let (start_line, end_line) = (line_of(start), line_of(end));
            (end_line - start_line >= 2).then_some(Body {
                start_byte: start,
                end_byte: end,
                start_line,
                end_line,
                indented: false,
            })
        })
        .collect()
}

/// Appends `text` to the current row, closing a row at each newline.
fn emit(
    text: &str,
    cur: &mut String,
    cur_line: &mut usize,
    src_line: &mut usize,
    rows: &mut Vec<(usize, String)>,
) {
    for (i, part) in text.split('\n').enumerate() {
        if i > 0 {
            rows.push((*cur_line, std::mem::take(cur)));
            *src_line += 1;
            *cur_line = *src_line;
        }
        cur.push_str(part.trim_end_matches('\r'));
    }
}

/// Prefixes each line of `text` with its line number, starting at `first_line`.
pub fn number_lines(text: &str, first_line: usize) -> String {
    let last = first_line + text.lines().count().saturating_sub(1);
    let width = digits(last);
    text.lines()
        .enumerate()
        .map(|(i, l)| format_line(first_line + i, l.trim_end_matches('\r'), width))
        .collect()
}

fn format_line(n: usize, line: &str, width: usize) -> String {
    if line.is_empty() {
        format!("{n:>width$} |\n")
    } else {
        format!("{n:>width$} | {line}\n")
    }
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "line" } else { "lines" }
}

fn digits(n: usize) -> usize {
    n.to_string().len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::parser::parse_source;
    use std::path::PathBuf;

    #[test]
    fn collapses_rust_bodies_and_keeps_line_numbers() {
        let src = "use std::fmt;\n\n/// Adds.\nfn add(a: i32, b: i32) -> i32 {\n    let c = a + b;\n    c\n}\n\nfn tail() {}\n";
        let f = parse_source(PathBuf::from("a.rs"), Lang::Rust, src.into()).unwrap();
        let s = skeletonize(&f, "a.rs");
        let want = "1 | use std::fmt;\n2 |\n3 | /// Adds.\n4 | fn add(a: i32, b: i32) -> i32 { /* ... 2 lines */ }\n8 |\n9 | fn tail() {}\n";
        assert_eq!(s.text, want);
        assert_eq!(s.original_lines, 9);
        assert_eq!(s.skeleton_lines, 6);
    }

    #[test]
    fn collapses_python_after_docstring() {
        let src = "def f(x):\n    \"\"\"Doc.\"\"\"\n    y = x\n    return y\n\nprint(1)\n";
        let f = parse_source(PathBuf::from("a.py"), Lang::Python, src.into()).unwrap();
        let s = skeletonize(&f, "a.py");
        let want =
            "1 | def f(x):\n2 |     \"\"\"Doc.\"\"\"\n3 |     # ... 2 lines\n5 |\n6 | print(1)\n";
        assert_eq!(s.text, want);
    }
}
