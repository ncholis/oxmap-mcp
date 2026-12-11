//! End to end: temp project -> map -> skeleton -> read_symbol -> find_references,
//! through the library and through the `serve` binary.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use oxmap_mcp::core::{self, MapOptions, RefKind};
use serde_json::{Value, json};
use tempfile::TempDir;

fn project() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let files: &[(&str, &str)] = &[
        (
            "src/store.rs",
            r#"use std::collections::HashMap;

/// Key-value store used by every handler.
pub struct Store {
    items: HashMap<String, String>,
}

impl Store {
    /// Creates an empty store.
    pub fn new() -> Self {
        Store {
            items: HashMap::new(),
        }
    }

    pub fn get(&self, key: &str) -> Option<&String> {
        // Store lookups never allocate.
        self.items.get(key)
    }
}
"#,
        ),
        (
            "src/handler.rs",
            r#"use crate::store::Store;

pub fn handle(store: &Store, key: &str) -> String {
    let note = "Store is mentioned in this string";
    match store.get(key) {
        Some(v) => v.clone(),
        None => note.to_string(),
    }
}
"#,
        ),
        (
            "src/main.rs",
            r#"mod handler;
mod store;

fn main() {
    let s = store::Store::new();
    println!("{}", handler::handle(&s, "k"));
}
"#,
        ),
        (
            "web/client.ts",
            r#"export interface Options {
  retries: number;
}

export class Client {
  constructor(private opts: Options) {}

  fetch(url: string): Promise<string> {
    const n = this.opts.retries;
    return Promise.resolve(url + n);
  }
}

export const makeClient = (opts: Options) => {
  const c = new Client(opts);
  return c;
};
"#,
        ),
        (
            "tools/report.py",
            r#"import json


class Report:
    """Collects rows."""

    def render(self, rows):
        """Render rows as JSON."""
        data = [r for r in rows]
        return json.dumps(data)
"#,
        ),
        ("README.md", "Store is not code.\n"),
        ("target/ignored.rs", "pub struct Store;\n"),
        (".gitignore", "target/\n"),
    ];
    for (path, body) in files {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, body).unwrap();
    }
    dir
}

#[test]
fn map_skeleton_symbol_refs() {
    let dir = project();
    let root = dir.path();

    // Map: the store is referenced by the others, so it ranks first.
    let map = core::repo_map(root, &MapOptions::default(), None).unwrap();
    assert_eq!(
        map.total_files, 5,
        "gitignored and non-code files are skipped"
    );
    assert_eq!(map.files[0].path, "src/store.rs");
    assert!(map.text.contains("pub struct Store"));
    assert!(map.estimated_tokens <= 2000);

    // A tight budget truncates.
    let small = MapOptions {
        max_tokens: 64,
        focus: vec![],
    };
    let tiny = core::repo_map(root, &small, None).unwrap();
    assert!(tiny.shown_files < tiny.total_files);
    assert!(tiny.estimated_tokens <= 64);

    // Focus lifts a file that nothing references.
    let focus = MapOptions {
        max_tokens: 2000,
        focus: vec!["tools/report.py".into()],
    };
    let focused = core::repo_map(root, &focus, None).unwrap();
    assert_eq!(focused.files[0].path, "tools/report.py");

    // Skeleton keeps signatures and docs, collapses bodies, keeps line numbers.
    let sk = core::file_skeleton(&root.join("src/store.rs"), None).unwrap();
    assert!(
        sk.text
            .contains(" 3 | /// Key-value store used by every handler.")
    );
    assert!(
        sk.text
            .contains("10 |     pub fn new() -> Self { /* ... 3 lines */ }")
    );
    assert!(!sk.text.contains("HashMap::new()"));
    assert!(sk.skeleton_lines < sk.original_lines);

    let py = core::file_skeleton(&root.join("tools/report.py"), None).unwrap();
    assert!(py.text.contains("\"\"\"Render rows as JSON.\"\"\""));
    assert!(py.text.contains("# ... 2 lines"));

    let ts = core::file_skeleton(&root.join("web/client.ts"), None).unwrap();
    assert!(
        ts.text
            .contains("fetch(url: string): Promise<string> { /* ... 2 lines */ }")
    );

    // read_symbol by qualified name returns doc comment and exact range.
    let blocks = core::read_symbol(&root.join("src/store.rs"), "Store::new", None).unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].start_line, 9);
    assert_eq!(blocks[0].end_line, 14);
    assert!(
        blocks[0]
            .code
            .starts_with(" 9 |     /// Creates an empty store.")
    );

    let method = core::read_symbol(&root.join("web/client.ts"), "Client.fetch", None).unwrap();
    assert_eq!(method.len(), 1);
    assert!(method[0].code.contains("this.opts.retries"));

    let missing = core::read_symbol(&root.join("src/store.rs"), "Nope", None).unwrap();
    assert!(missing.is_empty());

    // find_references: AST only, so the comment, string and README do not count.
    let refs = core::find_references(root, "Store", None).unwrap();
    let defs: Vec<_> = refs
        .iter()
        .filter(|r| r.kind == RefKind::Definition)
        .collect();
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].file_path, "src/store.rs");
    assert_eq!((defs[0].line, defs[0].column), (4, 12));
    assert!(refs.iter().all(|r| !r.snippet.contains("mentioned")));
    assert!(refs.iter().all(|r| !r.snippet.contains("lookups")));
    assert!(refs.iter().any(|r| r.file_path == "src/handler.rs"));
    assert!(refs.iter().all(|r| !r.file_path.starts_with("target")));

    // Nothing was written into the project.
    let mut entries: Vec<_> = walk(root);
    entries.sort();
    assert_eq!(entries.len(), 8);
}

fn walk(dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p.display().to_string());
        }
    }
    out
}

#[test]
fn serve_speaks_only_json_rpc_on_stdout() {
    let dir = project();
    let root = dir.path().to_string_lossy().to_string();
    let file = dir
        .path()
        .join("src/store.rs")
        .to_string_lossy()
        .to_string();
    let requests = [
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"get_repo_map","arguments":{"path":root,"max_tokens":500}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"get_file_skeleton","arguments":{"file_path":file}}}),
        json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"read_symbol","arguments":{"file_path":file,"symbol_name":"Store.get"}}}),
        json!({"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"find_references","arguments":{"path":root,"symbol_name":"handle"}}}),
        json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"read_symbol","arguments":{"file_path":file,"symbol_name":"Missing"}}}),
    ];

    let mut child = Command::new(env!("CARGO_BIN_EXE_oxmap-mcp"))
        .arg("serve")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        for r in &requests {
            writeln!(stdin, "{r}").unwrap();
        }
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());

    let stdout = String::from_utf8(out.stdout).unwrap();
    let replies: Vec<Value> = stdout
        .lines()
        .map(|l| serde_json::from_str(l).expect("stdout line is not JSON"))
        .collect();
    assert_eq!(
        replies.len(),
        7,
        "one reply per request, none for notifications"
    );
    for (reply, id) in replies.iter().zip([1, 2, 3, 4, 5, 6, 7]) {
        assert_eq!(reply["jsonrpc"], "2.0");
        assert_eq!(reply["id"], id);
    }
    let text = |i: usize| replies[i]["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text(2).starts_with("src/store.rs"));
    assert!(text(3).contains("{ /* ... 3 lines */ }"));
    assert!(text(4).contains("self.items.get(key)"));
    assert!(text(5).contains("src/handler.rs:3:8  def"));
    assert_eq!(replies[6]["result"]["isError"], true);
    assert!(String::from_utf8_lossy(&out.stderr).contains("serving on stdio"));
}
