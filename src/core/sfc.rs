//! Single-file components (`.svelte`, `.vue`): only `<script>` blocks are parsed.

use std::ops::Range;
use std::path::Path;

use super::language::Lang;

/// The script blocks of a component.
pub(crate) struct Scripts {
    /// Byte ranges of each block's content, in order.
    pub ranges: Vec<Range<usize>>,
    /// Grammar chosen from the `lang` attribute.
    pub lang: Lang,
}

pub(crate) fn scripts(source: &str) -> Scripts {
    let lower = source.to_ascii_lowercase();
    let mut ranges = Vec::new();
    let mut lang = Lang::Tsx;
    let mut pos = 0;
    while let Some(open) = lower[pos..].find('<').map(|i| pos + i) {
        let rest = &lower[open..];
        if rest.starts_with("<!--") {
            pos = rest.find("-->").map_or(lower.len(), |i| open + i + 3);
            continue;
        }
        let is_script = rest
            .strip_prefix("<script")
            .is_some_and(|r| r.starts_with(|c: char| c == '>' || c == '/' || c.is_whitespace()));
        if !is_script {
            pos = open + 1;
            continue;
        }
        let Some(tag_end) = tag_end(&lower, open) else {
            break;
        };
        let tag = &lower[open..tag_end];
        if tag.ends_with('/') {
            pos = tag_end + 1;
            continue;
        }
        if tag.contains("lang=\"ts\"") || tag.contains("lang='ts'") {
            lang = Lang::TypeScript;
        }
        let start = tag_end + 1;
        let end = lower[start..]
            .find("</script")
            .map_or(lower.len(), |i| start + i);
        ranges.push(start..end);
        pos = end + 1;
    }
    Scripts { ranges, lang }
}

/// Position of the `>` closing the tag at `open`, skipping quoted attribute values.
fn tag_end(s: &str, open: usize) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.bytes().enumerate().skip(open) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b'>' => return Some(i),
            None => {}
        }
    }
    None
}

/// Blanks everything outside the scripts, keeping byte offsets and line numbers.
pub(crate) fn mask(source: &str, ranges: &[Range<usize>]) -> String {
    let mut out: Vec<u8> = source
        .bytes()
        .map(|b| if b == b'\n' || b == b'\r' { b } else { b' ' })
        .collect();
    for r in ranges {
        out[r.clone()].copy_from_slice(&source.as_bytes()[r.clone()]);
    }
    // Ranges start and end next to ASCII tag delimiters, so no character is split.
    String::from_utf8(out).unwrap_or_default()
}

/// The name other files import a component by: `my-button.vue` is `MyButton`.
pub(crate) fn component_name(path: &Path) -> Option<String> {
    let stem = path.file_stem()?.to_str()?;
    let name: String = if stem.contains('-') {
        stem.split('-')
            .flat_map(|part| {
                let mut chars = part.chars();
                chars
                    .next()
                    .map(|c| c.to_ascii_uppercase())
                    .into_iter()
                    .chain(chars)
            })
            .collect()
    } else {
        stem.to_string()
    };
    // Route files such as `+page.svelte` are never imported by name.
    let valid = name.starts_with(char::is_alphabetic)
        && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    valid.then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_scripts_and_keeps_offsets() {
        let src = "<!-- <script>no</script> -->\n<script setup lang=\"ts\" generic=\"T extends A<B>\">\nconst a = 1\n</script>\n<p>é</p>\n";
        let s = scripts(src);
        assert_eq!(s.lang, Lang::TypeScript);
        assert_eq!(s.ranges.len(), 1);
        assert_eq!(&src[s.ranges[0].clone()], "\nconst a = 1\n");
        let m = mask(src, &s.ranges);
        assert_eq!(m.len(), src.len());
        assert_eq!(m.trim(), "const a = 1");
    }

    #[test]
    fn names_components() {
        let name = |p: &str| component_name(Path::new(p));
        assert_eq!(name("a/my-button.vue").as_deref(), Some("MyButton"));
        assert_eq!(name("Card.svelte").as_deref(), Some("Card"));
        assert_eq!(name("+page.svelte"), None);
    }
}
