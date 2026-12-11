//! PHP, Svelte and Vue end to end.

use std::fs;

use oxmap_mcp::core::{self, MapOptions, RefKind};

const PHP: &str = r#"<?php

namespace App;

/** Sends mail. */
class Mailer
{
    public function send(string $to): bool
    {
        $mailer = $to;
        return true;
    }
}

interface Notifies
{
    public function notify(): void;
}

enum Channel
{
    case Mail;

    public function label(): string
    {
        $x = 'Mailer';
        return $x;
    }
}
"#;

const CONTROLLER: &str = r#"<?php

use App\Mailer;

function register(Mailer $m)
{
    // Mailer in a comment
    return $m->send('a@b.test');
}
"#;

const BUTTON: &str = r#"<script lang="ts">
  export let label: string;

  /** Handles clicks. */
  function onClick(): void {
    console.log(label);
  }
</script>

<button on:click={onClick}>
  {label}
</button>

<style>
  button {
    color: red;
  }
</style>
"#;

const PAGE: &str = r#"<template>
  <div>
    <ActionButton />
  </div>
</template>

<script setup>
import ActionButton from './action-button.svelte'

const save = () => {
  return ActionButton
}
</script>
"#;

#[test]
fn php_svelte_vue() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, body) in [
        ("Mailer.php", PHP),
        ("register.php", CONTROLLER),
        ("action-button.svelte", BUTTON),
        ("Page.vue", PAGE),
    ] {
        fs::write(root.join(name), body).unwrap();
    }

    // PHP: skeleton, qualified lookup, references that ignore comments, strings and variables.
    let sk = core::file_skeleton(&root.join("Mailer.php"), None).unwrap();
    assert!(sk.text.contains("class Mailer"), "{}", sk.text);
    assert!(sk.text.contains("/* ... 2 lines */"), "{}", sk.text);
    assert!(!sk.text.contains("$mailer = $to"));
    for query in ["Mailer::send", "Channel.label", "Notifies::notify"] {
        let found = core::read_symbol(&root.join("Mailer.php"), query, None).unwrap();
        assert_eq!(found.len(), 1, "{query}");
    }
    let refs = core::find_references(root, "Mailer", None).unwrap();
    assert_eq!(
        refs.iter()
            .filter(|r| r.kind == RefKind::Definition)
            .count(),
        1
    );
    assert_eq!(
        refs.iter()
            .filter(|r| r.file_path == "register.php")
            .count(),
        2
    );
    assert!(refs.iter().all(|r| !r.snippet.starts_with("$x")));
    assert!(
        core::find_references(root, "mailer", None)
            .unwrap()
            .is_empty()
    );

    // Svelte: script is parsed with real line numbers, markup and style are collapsed.
    let sk = core::file_skeleton(&root.join("action-button.svelte"), None).unwrap();
    assert!(
        sk.text
            .contains(" 5 |   function onClick(): void { /* ... 1 line */ }"),
        "{}",
        sk.text
    );
    assert!(
        sk.text.contains("10 | <!-- ... 9 lines of markup -->"),
        "{}",
        sk.text
    );
    assert!(!sk.text.contains("color: red"));
    let block = core::read_symbol(&root.join("action-button.svelte"), "onClick", None).unwrap();
    assert_eq!((block[0].start_line, block[0].end_line), (4, 7));

    // Vue: markup before the script collapses too.
    let sk = core::file_skeleton(&root.join("Page.vue"), None).unwrap();
    assert!(
        sk.text.contains("1 | <!-- ... 5 lines of markup -->"),
        "{}",
        sk.text
    );
    assert!(
        sk.text.contains("const save = () => { /* ... 1 line */ }"),
        "{}",
        sk.text
    );

    // Importing a component creates a dependency edge to its file.
    let map = core::repo_map(root, &MapOptions::default(), None).unwrap();
    assert_eq!(map.total_files, 4);
    let rank = |p: &str| map.files.iter().find(|f| f.path == p).unwrap().rank;
    assert!(rank("action-button.svelte") > rank("Page.vue"));
}
