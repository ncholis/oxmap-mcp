---
name: oxmap
description: Navigate a codebase with the oxmap MCP tools before reading whole files. Use when exploring an unfamiliar repository, locating where something is defined or used, or reading a large file, whenever get_repo_map, get_file_skeleton, read_symbol or find_references are available.
---

# Reading code with oxmap

Full-file reads are the most expensive way to learn a codebase. oxmap answers the same questions from the syntax tree at a fraction of the tokens. Use it in this order.

## 1. Orient: `get_repo_map`

Call once at the start of a task, and again when the task moves to a different area.

- Pass `focus_files` with the files you are editing or the user mentioned. They and their direct neighbours rank higher.
- Keep `max_tokens` at the default 2000. Raise it only if the files you need are missing from the map.
- Files at the top are the ones most of the code depends on. Read their skeletons first.

## 2. Outline: `get_file_skeleton`

Call this instead of reading a file when you need to know what is in it.

- The output keeps original line numbers, so you can cite `file:line` directly.
- Collapsed bodies read `{ /* ... N lines */ }` or `# ... N lines`. Expand one with `read_symbol`, not with a full read.
- Skip it for files under about 100 lines; just read those.

## 3. Zoom in: `read_symbol`

Pull one function, method or type with its doc comments.

- Use `Type::method` (Rust) or `Class.method` (Python, TypeScript, Go) to pick one method out of many with the same name.
- An ambiguous name returns every match. Qualify it if that is noisy.

## 4. Impact: `find_references`

Call before renaming, changing a signature, or deleting a definition.

- Hits come from identifiers in the syntax tree, so comments and string literals never match.
- `def` marks a definition site and `ref` a use. The match is by name only: check that a `ref` really points at the definition you mean when the name is common.

## When to read the whole file

Read the full file only when you are about to edit it, or when the skeleton and symbols leave a real question open. Say which question that is before you read.

## 5. After editing: `get_changes`

Call once your edits are in, and before reviewing someone else's diff.

- Lists definitions added, changed or removed since `base` (default `HEAD`), untracked files included.
- `signature` on a changed line means callers may break: check every `used by` site.
- `used by` matches by name. `(name defined elsewhere too)` means confirm each site really means this definition.
- Edits outside any definition show as `changes outside symbols`; read that file's diff.
