//! File extension to tree-sitter grammar mapping.

use std::path::Path;

use serde::Serialize;

/// A source language oxmap can parse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Rust,
    TypeScript,
    /// TSX grammar. Also used for `.js`, `.jsx`, `.mjs` and `.cjs`.
    Tsx,
    Python,
    Go,
    Php,
    /// Single-file components: the `<script>` blocks are parsed as TypeScript or TSX.
    Svelte,
    Vue,
}

impl Lang {
    /// Detects the language from a file extension.
    pub fn from_path(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "rs" => Self::Rust,
            "ts" | "mts" | "cts" => Self::TypeScript,
            "tsx" | "js" | "jsx" | "mjs" | "cjs" => Self::Tsx,
            "py" | "pyi" => Self::Python,
            "go" => Self::Go,
            "php" => Self::Php,
            "svelte" => Self::Svelte,
            "vue" => Self::Vue,
            _ => return None,
        })
    }

    /// The tree-sitter grammar for this language.
    pub fn grammar(self) -> tree_sitter::Language {
        match self {
            Self::Rust => tree_sitter_rust::LANGUAGE.into(),
            Self::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
            Self::Tsx | Self::Svelte | Self::Vue => tree_sitter_typescript::LANGUAGE_TSX.into(),
            Self::Php => tree_sitter_php::LANGUAGE_PHP.into(),
            Self::Python => tree_sitter_python::LANGUAGE.into(),
            Self::Go => tree_sitter_go::LANGUAGE.into(),
        }
    }

    /// Separator used when printing `Parent<sep>member`.
    pub fn member_separator(self) -> &'static str {
        match self {
            Self::Rust | Self::Php => "::",
            _ => ".",
        }
    }

    /// Leaf node kinds that name something in code (never comments or strings).
    pub(crate) fn identifier_kinds(self) -> &'static [&'static str] {
        match self {
            Self::Rust => &["identifier", "type_identifier", "field_identifier"],
            Self::Python => &["identifier"],
            Self::Go => &["identifier", "type_identifier", "field_identifier"],
            Self::Php => &["name"],
            Self::TypeScript | Self::Tsx | Self::Svelte | Self::Vue => {
                &["identifier", "type_identifier", "property_identifier"]
            }
        }
    }

    /// Node kinds treated as comments when collecting doc comments.
    pub(crate) fn is_doc_node(self, kind: &str) -> bool {
        match self {
            Self::Rust => matches!(kind, "line_comment" | "block_comment" | "attribute_item"),
            Self::TypeScript | Self::Tsx | Self::Svelte | Self::Vue => {
                matches!(kind, "comment" | "decorator")
            }
            Self::Python | Self::Go | Self::Php => kind == "comment",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_extensions() {
        assert_eq!(Lang::from_path(Path::new("a/b.rs")), Some(Lang::Rust));
        assert_eq!(Lang::from_path(Path::new("x.JSX")), Some(Lang::Tsx));
        assert_eq!(Lang::from_path(Path::new("x.ts")), Some(Lang::TypeScript));
        assert_eq!(Lang::from_path(Path::new("x.md")), None);
        assert_eq!(Lang::from_path(Path::new("Makefile")), None);
    }
}
