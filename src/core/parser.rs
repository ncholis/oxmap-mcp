//! AST extraction: symbol definitions and identifier sites.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Serialize;
use tree_sitter::{Node, Parser};

use super::CoreError;
use super::language::Lang;
use super::sfc;

/// What a definition is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Class,
    Trait,
    Interface,
    Enum,
    Type,
    Module,
    Const,
    /// A Svelte or Vue file, named after the file.
    Component,
}

impl SymbolKind {
    fn is_callable(self) -> bool {
        matches!(self, Self::Function | Self::Method)
    }

    fn is_container(self) -> bool {
        matches!(
            self,
            Self::Struct | Self::Class | Self::Trait | Self::Interface | Self::Module | Self::Enum
        )
    }
}

/// A function or method body that the skeletonizer may collapse.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Body {
    pub start_byte: usize,
    pub end_byte: usize,
    /// 1-based.
    pub start_line: usize,
    /// 1-based, inclusive.
    pub end_line: usize,
    /// Indentation-delimited (Python) rather than a brace block.
    pub indented: bool,
}

/// One definition found in a file.
#[derive(Debug, Clone, Serialize)]
pub struct Symbol {
    pub name: String,
    /// Enclosing type, trait, class, impl target or module.
    pub parent: Option<String>,
    pub kind: SymbolKind,
    /// Declaration text up to the body, whitespace collapsed.
    pub signature: String,
    /// 1-based line where leading doc comments and attributes start.
    pub start_line: usize,
    /// 1-based line of the declaration itself.
    pub line: usize,
    /// 1-based, inclusive.
    pub end_line: usize,
    #[serde(skip)]
    pub start_byte: usize,
    #[serde(skip)]
    pub end_byte: usize,
    #[serde(skip)]
    pub body: Option<Body>,
}

impl Symbol {
    /// `Parent::name` for Rust, `Parent.name` elsewhere, or just `name`.
    pub fn qualified(&self, lang: Lang) -> String {
        match &self.parent {
            Some(p) => format!("{p}{}{}", lang.member_separator(), self.name),
            None => self.name.clone(),
        }
    }
}

/// An identifier leaf in the AST.
#[derive(Debug, Clone, Serialize)]
pub struct Ident {
    pub name: String,
    /// 1-based.
    pub line: usize,
    /// 1-based, in bytes.
    pub column: usize,
    /// True when this identifier is the name of a definition.
    pub is_definition: bool,
}

/// A parsed source file.
#[derive(Debug, Clone)]
pub struct ParsedFile {
    pub path: PathBuf,
    pub lang: Lang,
    pub source: String,
    pub symbols: Vec<Symbol>,
    pub idents: Vec<Ident>,
}

impl ParsedFile {
    /// Number of lines in the source.
    pub fn line_count(&self) -> usize {
        self.source.lines().count()
    }
}

/// Reads and parses one file.
pub fn parse_file(path: &Path) -> Result<ParsedFile, CoreError> {
    let lang = Lang::from_path(path).ok_or_else(|| CoreError::Unsupported(path.to_path_buf()))?;
    let source = std::fs::read_to_string(path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let mut parser = Parser::new();
    parse_with(&mut parser, path.to_path_buf(), lang, source)
}

/// Parses in-memory source with a given language.
pub fn parse_source(path: PathBuf, lang: Lang, source: String) -> Result<ParsedFile, CoreError> {
    parse_with(&mut Parser::new(), path, lang, source)
}

fn parse_with(
    parser: &mut Parser,
    path: PathBuf,
    lang: Lang,
    source: String,
) -> Result<ParsedFile, CoreError> {
    // Components are parsed with everything but their scripts blanked out.
    let component = matches!(lang, Lang::Svelte | Lang::Vue);
    let (code, syntax) = if component {
        let scripts = sfc::scripts(&source);
        (
            Cow::Owned(sfc::mask(&source, &scripts.ranges)),
            scripts.lang,
        )
    } else {
        (Cow::Borrowed(source.as_str()), lang)
    };
    parser
        .set_language(&syntax.grammar())
        .map_err(|_| CoreError::Parse(path.clone()))?;
    let tree = parser
        .parse(code.as_ref(), None)
        .ok_or_else(|| CoreError::Parse(path.clone()))?;
    let mut ex = Extractor {
        src: code.as_bytes(),
        lang: syntax,
        symbols: Vec::new(),
        name_sites: HashSet::new(),
    };
    ex.visit(tree.root_node(), None);
    let idents = collect_idents(tree.root_node(), code.as_bytes(), syntax, &ex.name_sites);
    let mut symbols = ex.symbols;
    if component && let Some(name) = sfc::component_name(&path) {
        symbols.insert(0, component_symbol(name, &source));
    }
    drop(code);
    Ok(ParsedFile {
        path,
        lang,
        source,
        symbols,
        idents,
    })
}

/// Gives importers of a component something to reference.
fn component_symbol(name: String, source: &str) -> Symbol {
    Symbol {
        signature: format!("component {name}"),
        name,
        parent: None,
        kind: SymbolKind::Component,
        start_line: 1,
        line: 1,
        end_line: source.lines().count().max(1),
        start_byte: 0,
        end_byte: source.len(),
        body: None,
    }
}

/// In-memory parse cache keyed by path and modification time.
///
/// Used by the long-lived `serve` process; nothing is written to disk.
#[derive(Debug, Default)]
pub struct ParseCache {
    entries: Mutex<HashMap<PathBuf, (SystemTime, Arc<ParsedFile>)>>,
}

impl ParseCache {
    pub fn new() -> Self {
        Self::default()
    }

    fn get(&self, path: &Path, mtime: SystemTime) -> Option<Arc<ParsedFile>> {
        let map = self.entries.lock().expect("cache mutex poisoned");
        map.get(path)
            .filter(|(t, _)| *t == mtime)
            .map(|(_, f)| Arc::clone(f))
    }

    fn put(&self, path: PathBuf, mtime: SystemTime, file: Arc<ParsedFile>) {
        let mut map = self.entries.lock().expect("cache mutex poisoned");
        map.insert(path, (mtime, file));
    }
}

/// Parses many files on all cores. Unreadable or unparsable files are skipped.
pub fn parse_many(paths: &[PathBuf], cache: Option<&ParseCache>) -> Vec<Arc<ParsedFile>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    let chunk = paths.len().div_ceil(threads);
    let mut out: Vec<Arc<ParsedFile>> = std::thread::scope(|s| {
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    let mut parser = Parser::new();
                    part.iter()
                        .filter_map(|p| parse_cached(&mut parser, p, cache).ok())
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| h.join().unwrap_or_default())
            .collect()
    });
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Parses one file, reusing the cached result while its mtime is unchanged.
pub fn parse_file_cached(
    path: &Path,
    cache: Option<&ParseCache>,
) -> Result<Arc<ParsedFile>, CoreError> {
    parse_cached(&mut Parser::new(), path, cache)
}

fn parse_cached(
    parser: &mut Parser,
    path: &Path,
    cache: Option<&ParseCache>,
) -> Result<Arc<ParsedFile>, CoreError> {
    let lang = Lang::from_path(path).ok_or_else(|| CoreError::Unsupported(path.to_path_buf()))?;
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    if let (Some(c), Some(t)) = (cache, mtime)
        && let Some(hit) = c.get(path, t)
    {
        return Ok(hit);
    }
    let source = std::fs::read_to_string(path).map_err(|source| CoreError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let parsed = Arc::new(parse_with(parser, path.to_path_buf(), lang, source)?);
    if let (Some(c), Some(t)) = (cache, mtime) {
        c.put(path.to_path_buf(), t, Arc::clone(&parsed));
    }
    Ok(parsed)
}

struct Extractor<'a> {
    src: &'a [u8],
    lang: Lang,
    symbols: Vec<Symbol>,
    /// Start bytes of identifier nodes that name a definition.
    name_sites: HashSet<usize>,
}

impl Extractor<'_> {
    fn text(&self, node: Node) -> &str {
        node.utf8_text(self.src).unwrap_or("")
    }

    /// Walks declarations. Function bodies are not entered: locals are noise.
    fn visit(&mut self, node: Node, parent: Option<&str>) {
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        for child in children {
            self.visit_node(child, child, parent);
        }
    }

    /// `range` is the node whose span the symbol covers (e.g. an `export` wrapper).
    fn visit_node(&mut self, node: Node, range: Node, parent: Option<&str>) {
        let kind = node.kind();
        match (self.lang, kind) {
            // Wrappers: the inner declaration owns the name, the wrapper owns the span.
            (Lang::TypeScript | Lang::Tsx, "export_statement") => {
                match node.child_by_field_name("declaration") {
                    Some(decl) => self.visit_node(decl, range, parent),
                    None => self.visit(node, parent),
                }
            }
            (Lang::Python, "decorated_definition") => {
                if let Some(def) = node.child_by_field_name("definition") {
                    self.visit_node(def, range, parent);
                }
            }
            (Lang::Rust, "impl_item") => {
                let target = node.child_by_field_name("type").map(|t| self.type_name(t));
                if let Some(body) = node.child_by_field_name("body") {
                    self.visit(body, target.as_deref().or(parent));
                }
            }
            (Lang::Go, "method_declaration") => {
                let recv = node
                    .child_by_field_name("receiver")
                    .and_then(|r| first_of_kind(r, "type_identifier"))
                    .map(|n| self.text(n).to_string());
                self.define(node, range, recv.as_deref(), SymbolKind::Method);
            }
            (Lang::Go, "type_declaration") => {
                let mut cursor = node.walk();
                let specs: Vec<Node> = node
                    .named_children(&mut cursor)
                    .filter(|c| matches!(c.kind(), "type_spec" | "type_alias"))
                    .collect();
                let single = specs.len() == 1;
                for spec in specs {
                    let k = match spec.child_by_field_name("type").map(|t| t.kind()) {
                        Some("struct_type") => SymbolKind::Struct,
                        Some("interface_type") => SymbolKind::Interface,
                        _ => SymbolKind::Type,
                    };
                    self.define(spec, if single { range } else { spec }, parent, k);
                }
            }
            (Lang::TypeScript | Lang::Tsx, "lexical_declaration" | "variable_declaration") => {
                let mut cursor = node.walk();
                let decls: Vec<Node> = node
                    .named_children(&mut cursor)
                    .filter(|c| c.kind() == "variable_declarator")
                    .collect();
                for decl in decls {
                    let is_fn = decl.child_by_field_name("value").is_some_and(|v| {
                        matches!(
                            v.kind(),
                            "arrow_function" | "function_expression" | "function"
                        )
                    });
                    if is_fn {
                        self.define(decl, range, parent, SymbolKind::Function);
                    }
                }
            }
            // Cases and properties are not listed as symbols.
            (Lang::Php, "enum_case" | "property_declaration") => {}
            _ => match self.kind_of(kind) {
                Some(k) => self.define(node, range, parent, k),
                None => self.visit(node, parent),
            },
        }
    }

    fn kind_of(&self, kind: &str) -> Option<SymbolKind> {
        use SymbolKind::*;
        Some(match (self.lang, kind) {
            (Lang::Rust, "function_item" | "function_signature_item") => Function,
            (Lang::Rust, "struct_item" | "union_item") => Struct,
            (Lang::Rust, "enum_item") => Enum,
            (Lang::Rust, "trait_item") => Trait,
            (Lang::Rust, "type_item") => Type,
            (Lang::Rust, "mod_item") => Module,
            (Lang::Rust, "const_item" | "static_item") => Const,
            (Lang::Rust, "macro_definition") => Function,
            (Lang::Php, "function_definition") => Function,
            (Lang::Php, "method_declaration") => Method,
            (Lang::Php, "class_declaration") => Class,
            (Lang::Php, "interface_declaration") => Interface,
            (Lang::Php, "trait_declaration") => Trait,
            (Lang::Php, "enum_declaration") => Enum,
            (Lang::Python, "function_definition") => Function,
            (Lang::Python, "class_definition") => Class,
            (Lang::Go, "function_declaration") => Function,
            (
                Lang::TypeScript | Lang::Tsx,
                "function_declaration" | "generator_function_declaration",
            ) => Function,
            (Lang::TypeScript | Lang::Tsx, "method_definition" | "abstract_method_signature") => {
                Method
            }
            (Lang::TypeScript | Lang::Tsx, "class_declaration" | "abstract_class_declaration") => {
                Class
            }
            (Lang::TypeScript | Lang::Tsx, "interface_declaration") => Interface,
            (Lang::TypeScript | Lang::Tsx, "type_alias_declaration") => Type,
            (Lang::TypeScript | Lang::Tsx, "enum_declaration") => Enum,
            _ => return None,
        })
    }

    fn define(&mut self, node: Node, range: Node, parent: Option<&str>, kind: SymbolKind) {
        let Some(name_node) = node.child_by_field_name("name") else {
            return self.visit(node, parent);
        };
        let name = self.text(name_node).to_string();
        self.name_sites.insert(name_node.start_byte());
        let kind = if kind == SymbolKind::Function && parent.is_some() {
            SymbolKind::Method
        } else {
            kind
        };

        // Arrow functions keep their body on the declarator's value.
        let fn_node = match node.child_by_field_name("value") {
            Some(v) if kind.is_callable() => v,
            _ => node,
        };
        let body_node = fn_node.child_by_field_name("body");
        let signature = self.signature(range, body_node);
        let body = body_node
            .filter(|_| kind.is_callable())
            .and_then(|b| self.collapsible(b));

        let doc = self.doc_start(range);
        self.symbols.push(Symbol {
            name: name.clone(),
            parent: parent.map(str::to_string),
            kind,
            signature,
            start_line: doc.start_position().row + 1,
            line: range.start_position().row + 1,
            end_line: range.end_position().row + 1,
            start_byte: doc.start_byte(),
            end_byte: range.end_byte(),
            body,
        });

        if kind.is_container()
            && let Some(b) = node.child_by_field_name("body")
        {
            self.visit(b, Some(&name));
        }
    }

    /// Declaration text up to the body, on one line.
    fn signature(&self, range: Node, body: Option<Node>) -> String {
        let end = body
            .map(|b| b.start_byte())
            .filter(|&e| e > range.start_byte())
            .unwrap_or_else(|| {
                let start = range.start_byte();
                let rest = &self.src[start..range.end_byte()];
                start + rest.iter().position(|&c| c == b'\n').unwrap_or(rest.len())
            });
        let raw = String::from_utf8_lossy(&self.src[range.start_byte()..end]);
        let mut sig = raw
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .replace("( ", "(")
            .replace(", )", ")")
            .replace(",)", ")")
            .replace(" )", ")");
        if let Some(stripped) = sig.strip_suffix('{') {
            sig = stripped.trim_end().to_string();
        }
        truncate_chars(&sig, 200)
    }

    /// The part of a body worth collapsing, or `None` if it is a one-liner.
    fn collapsible(&self, body: Node) -> Option<Body> {
        let indented = self.lang == Lang::Python;
        let mut start = body;
        if indented {
            // Keep a leading docstring visible.
            let mut cursor = body.walk();
            let stmts: Vec<Node> = body.named_children(&mut cursor).collect();
            let has_doc = stmts.first().is_some_and(|s| {
                s.kind() == "expression_statement"
                    && s.named_child(0).is_some_and(|c| c.kind() == "string")
            });
            if has_doc {
                start = *stmts.get(1)?;
            }
        } else if !matches!(
            body.kind(),
            "block" | "statement_block" | "compound_statement"
        ) {
            return None; // expression-bodied arrow function
        }
        let b = Body {
            start_byte: start.start_byte(),
            end_byte: body.end_byte(),
            start_line: start.start_position().row + 1,
            end_line: body.end_position().row + 1,
            indented,
        };
        (b.end_line > b.start_line).then_some(b)
    }

    /// First node of the contiguous comment/attribute run directly above `node`.
    fn doc_start<'t>(&self, node: Node<'t>) -> Node<'t> {
        let mut first = node;
        while let Some(prev) = first.prev_sibling() {
            // Rust line comments include their newline, so they end at column 0 of the next row.
            let end = prev.end_position();
            let last_row = end.row - usize::from(end.column == 0);
            let adjacent = last_row + 1 >= first.start_position().row;
            let inner = self.text(prev).starts_with("//!") || self.text(prev).starts_with("/*!");
            if !adjacent || inner || !self.lang.is_doc_node(prev.kind()) {
                break;
            }
            first = prev;
        }
        first
    }

    /// `Foo` from `Foo<T>`, `a::b::Foo` or `&Foo`.
    fn type_name(&self, node: Node) -> String {
        let inner = match node.kind() {
            "generic_type" => node.child_by_field_name("type"),
            "scoped_type_identifier" => node.child_by_field_name("name"),
            _ => None,
        };
        match inner {
            Some(n) => self.type_name(n),
            None => self.text(node).to_string(),
        }
    }
}

fn first_of_kind<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    if node.kind() == kind {
        return Some(node);
    }
    let mut cursor = node.walk();
    let children: Vec<Node<'t>> = node.named_children(&mut cursor).collect();
    children.into_iter().find_map(|c| first_of_kind(c, kind))
}

fn collect_idents(root: Node, src: &[u8], lang: Lang, name_sites: &HashSet<usize>) -> Vec<Ident> {
    let kinds = lang.identifier_kinds();
    let mut out = Vec::new();
    let mut cursor = root.walk();
    // Iterative pre-order walk; avoids recursion depth limits on deep expressions.
    'walk: loop {
        let node = cursor.node();
        if node.child_count() == 0
            && kinds.contains(&node.kind())
            // PHP variables (`$user`) are not references to a symbol called `user`.
            && !(lang == Lang::Php && node.parent().is_some_and(|p| p.kind() == "variable_name"))
            && let Ok(name) = node.utf8_text(src)
        {
            let pos = node.start_position();
            out.push(Ident {
                name: name.to_string(),
                line: pos.row + 1,
                column: pos.column + 1,
                is_definition: name_sites.contains(&node.start_byte()),
            });
        }
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.goto_next_sibling() {
                continue 'walk;
            }
            if !cursor.goto_parent() {
                break 'walk;
            }
        }
    }
    out
}

pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}...", &s[..i]),
        None => s.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(lang: Lang, src: &str) -> ParsedFile {
        parse_source(PathBuf::from("t"), lang, src.to_string()).unwrap()
    }

    #[test]
    fn rust_impl_methods_get_parent() {
        let f = parse(
            Lang::Rust,
            "/// A point.\npub struct P { x: i32 }\nimpl P {\n    pub fn new() -> Self {\n        P { x: 0 }\n    }\n}\n",
        );
        let names: Vec<_> = f.symbols.iter().map(|s| s.qualified(Lang::Rust)).collect();
        assert_eq!(names, ["P", "P::new"]);
        assert_eq!(f.symbols[0].start_line, 1);
        assert_eq!(f.symbols[0].line, 2);
        assert_eq!(f.symbols[1].kind, SymbolKind::Method);
        assert_eq!(f.symbols[1].signature, "pub fn new() -> Self");
        assert!(f.symbols[1].body.is_some());
    }

    #[test]
    fn docs_stop_at_blank_lines_and_module_docs() {
        let f = parse(
            Lang::Rust,
            "//! Module.\n\n/// A.\nfn a() {}\n// stray\n\nfn b() {}\n//! inner\nfn c() {}\n",
        );
        let starts: Vec<_> = f.symbols.iter().map(|s| s.start_line).collect();
        assert_eq!(starts, [3, 7, 9]);
    }

    #[test]
    fn python_class_and_docstring() {
        let f = parse(
            Lang::Python,
            "class A:\n    def run(self):\n        \"\"\"Doc.\"\"\"\n        x = 1\n        return x\n",
        );
        assert_eq!(f.symbols[1].qualified(Lang::Python), "A.run");
        let body = f.symbols[1].body.unwrap();
        assert_eq!(body.start_line, 4);
    }

    #[test]
    fn identifiers_skip_comments_and_strings() {
        let f = parse(
            Lang::Go,
            "package m\n// Foo here\nfunc Foo() { s := \"Foo\"; _ = s }\n",
        );
        let foos: Vec<_> = f.idents.iter().filter(|i| i.name == "Foo").collect();
        assert_eq!(foos.len(), 1);
        assert!(foos[0].is_definition);
    }
}
