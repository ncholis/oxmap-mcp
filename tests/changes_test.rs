//! `get_changes`: symbols that differ between a git ref and the working tree.

use std::fs;
use std::path::Path;
use std::process::Command;

use oxmap_mcp::core::{self, ChangeKind, Changes};
use tempfile::TempDir;

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {args:?}");
}

fn write(dir: &Path, path: &str, body: &str) {
    let full = dir.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, body).unwrap();
}

const STORE: &str = "pub struct Store;

impl Store {
    pub fn get(&self) -> u32 {
        1
    }

    pub fn gone(&self) {}
}
";

fn repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    write(d, "src/store.rs", STORE);
    write(
        d,
        "src/use.rs",
        "fn run(s: Store) {\n    s.get();\n    s.gone();\n}\n",
    );
    write(
        d,
        "web/a.ts",
        "export class A {\n  f() {\n    return 1;\n  }\n}\n",
    );
    write(d, "README.md", "one\n");
    git(d, &["init", "-q"]);
    git(d, &["add", "-A"]);
    git(d, &["commit", "-qm", "init"]);
    dir
}

/// `path name kind` for every changed symbol.
fn rows(c: &Changes) -> Vec<String> {
    c.files
        .iter()
        .flat_map(|f| {
            f.symbols
                .iter()
                .map(move |s| format!("{} {} {:?}", f.path, s.name, s.change))
        })
        .collect()
}

#[test]
fn clean_tree_has_no_changes() {
    let dir = repo();
    let c = core::changes(dir.path(), "HEAD", 2000, None).unwrap();
    assert!(c.files.is_empty() && c.unparsed.is_empty());
    assert_eq!(c.text, "no changes since HEAD\n");
}

#[test]
fn reports_changed_added_removed_and_users() {
    let dir = repo();
    let d = dir.path();
    write(
        d,
        "src/store.rs",
        &STORE
            .replace("-> u32", "-> u64")
            .replace("    pub fn gone(&self) {}\n", ""),
    );
    write(
        d,
        "web/a.ts",
        "export class A {\n  f() {\n    return 2;\n  }\n}\n",
    );
    write(d, "src/new.rs", "pub fn fresh() {}\n");
    write(d, "README.md", "two\n");

    let c = core::changes(d, "HEAD", 2000, None).unwrap();
    // The class and struct around a changed method are not reported themselves.
    assert_eq!(
        rows(&c),
        [
            "src/new.rs fresh Added",
            "src/store.rs Store::get Changed",
            "src/store.rs Store::gone Removed",
            "web/a.ts A.f Changed",
        ]
    );
    let get = &c.files[1].symbols[0];
    assert!(get.signature_changed);
    assert_eq!(get.used_by, ["src/use.rs:2"]);
    assert_eq!(c.files[1].symbols[1].used_by, ["src/use.rs:3"]);
    assert!(!c.files[2].symbols[0].signature_changed);
    assert_eq!(c.files[2].symbols[0].change, ChangeKind::Changed);
    assert_eq!(c.unparsed, ["README.md"]);
    assert!(c.text.contains("changed  Store::get (4-6)  signature"));
    assert!(c.text.contains("used by: src/use.rs:2"));
}

#[test]
fn paths_are_relative_to_a_subdirectory() {
    let dir = repo();
    let d = dir.path();
    write(
        d,
        "src/store.rs",
        &STORE.replace("        1\n", "        2\n"),
    );
    let c = core::changes(&d.join("src"), "HEAD", 2000, None).unwrap();
    assert_eq!(rows(&c), ["store.rs Store::get Changed"]);
}

#[test]
fn line_endings_and_edits_outside_symbols() {
    let dir = repo();
    let d = dir.path();
    write(d, "src/store.rs", &STORE.replace('\n', "\r\n"));
    write(
        d,
        "src/use.rs",
        "use x::Store;\nfn run(s: Store) {\n    s.get();\n    s.gone();\n}\n",
    );
    let c = core::changes(d, "HEAD", 2000, None).unwrap();
    assert!(rows(&c).is_empty());
    assert!(c.text.contains("src/use.rs\n  changes outside symbols"));
}

#[test]
fn output_respects_budget() {
    let dir = repo();
    let many: String = (0..100).map(|i| format!("pub fn f{i}() {{}}\n")).collect();
    write(dir.path(), "src/many.rs", &many);
    let c = core::changes(dir.path(), "HEAD", 64, None).unwrap();
    assert!(core::estimate_tokens(&c.text) <= 64);
    assert!(c.text.contains("more lines"));
}

#[test]
fn rejects_bad_base() {
    let dir = repo();
    let d = dir.path();
    // A leading dash would be read by git as an option.
    assert!(core::changes(d, "--output=pwned", 2000, None).is_err());
    assert!(!d.join("pwned").exists());
    assert!(core::changes(d, "no-such-ref", 2000, None).is_err());
}

#[test]
fn used_by_stays_in_one_language_and_flags_shared_names() {
    let dir = repo();
    let d = dir.path();
    write(d, "tools/x.py", "def run(s):\n    s.get()\n");
    write(
        d,
        "src/store.rs",
        &STORE.replace("        1\n", "        2\n"),
    );

    let c = core::changes(d, "HEAD", 2000, None).unwrap();
    let get = &c.files[0].symbols[0];
    assert_eq!(
        get.used_by,
        ["src/use.rs:2"],
        "the Python call is not a user"
    );
    assert!(!get.ambiguous);

    write(d, "src/other.rs", "pub fn get() {}\n");
    let c = core::changes(d, "HEAD", 2000, None).unwrap();
    let get = &c.files[1].symbols[0];
    assert!(get.ambiguous);
    assert!(
        c.text
            .contains("used by (name defined elsewhere too): src/use.rs:2")
    );
}

#[test]
fn deleted_and_renamed_files() {
    let dir = repo();
    let d = dir.path();
    git(d, &["mv", "src/store.rs", "src/kept.rs"]);
    fs::remove_file(d.join("web/a.ts")).unwrap();

    let c = core::changes(d, "HEAD", 2000, None).unwrap();
    let rows = rows(&c);
    for row in [
        "src/kept.rs Store::get Added",
        "src/store.rs Store::get Removed",
        "web/a.ts A.f Removed",
    ] {
        assert!(rows.iter().any(|r| r == row), "{row} missing in {rows:?}");
    }
    // The name still exists in the renamed file.
    let old = c.files.iter().find(|f| f.path == "src/store.rs").unwrap();
    assert!(old.symbols.iter().all(|s| s.name == "Store" || s.ambiguous));
}
