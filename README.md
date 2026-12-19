![oxmap-mcp](assets/banner.svg)

[![Rust 2024](https://img.shields.io/badge/rust-2024_edition-F74C00?style=flat&logo=rust&logoColor=white)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![License: MIT](https://img.shields.io/badge/license-MIT-E3A008?style=flat)](LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/ncholis/oxmap-mcp/ci.yml?branch=main&style=flat&label=CI)](https://github.com/ncholis/oxmap-mcp/actions/workflows/ci.yml)
[![MCP stdio](https://img.shields.io/badge/MCP-stdio-1E2430?style=flat)](https://modelcontextprotocol.io)
[![Listed on Rustyard](https://rustyard.store/badge.svg)](https://rustyard.store/apps/oxmap-mcp/)

oxmap-mcp parses a repository with tree-sitter, ranks files by PageRank over the symbol reference graph, and returns maps, skeletons and single symbols sized to a token budget. Coding agents call it over MCP to find the right code before they read whole files.

It is one native binary. It creates no index folder, cache file or database in your repository; the only command that writes a file is [`init`](#use-it-every-time), and only when you run it. Parses live in memory and, during a `serve` session, are reused until a file's mtime changes.

```text
                    stdio, JSON-RPC 2.0
  AI agent  <------------------------------->  oxmap-mcp serve
  (Claude Code,                                  |
   Cursor, Codex)                                v
                     walker ----> tree-sitter ----> pagerank ----> budget
                     .gitignore   definitions,      A -> B when A   greedy fit
                     aware,       identifiers,      uses a symbol   to max_tokens
                     parallel     doc comments      defined in B
```

Languages: Rust, TypeScript, TSX, JavaScript/JSX (TSX grammar), Python, Go, and from 0.1.1 PHP, Svelte and Vue.

Limits:

- Svelte and Vue: only `<script>` blocks are parsed. A handler used only in markup (`on:click={save}`, `@click="save"`) shows no reference, so check the template before deleting anything. Skeletons collapse markup and style.
- Blade templates are not analyzed.
- JavaScript functions assigned to properties (`module.exports.name = function`) are not listed as symbols.

## Benchmark

Measured at v0.1.0 on this repository (12 files, 2,297 lines) with the release build on Windows 11, 16 threads. Tokens are estimated as characters / 4, the same estimator the tool uses for its budget.

| Request | Original tokens | oxmap tokens | Saved |
| --- | ---: | ---: | ---: |
| `map .` (whole repo, default budget 2000) | 19,242 | 1,089 | 94.3% |
| `skeleton src/core/parser.rs` | 5,193 | 1,817 | 65.0% |
| `skeleton src/mcp/server.rs` | 3,755 | 876 | 76.7% |
| `skeleton src/core/mod.rs` | 2,741 | 1,360 | 50.4% |
| `skeleton src/core/graph.rs` | 1,323 | 441 | 66.7% |
| `symbol src/core/parser.rs ParseCache::get` | 5,193 | 84 | 98.4% |

Skeleton output includes the line-number gutter, so these savings are what an agent actually receives.

| Tool call | First call | Repeat call in one `serve` session |
| --- | ---: | ---: |
| `read_symbol` | 0.2 ms | 0.1 ms |
| `get_file_skeleton` | 7.6 ms | 0.4 ms |
| `find_references` | 5.4 ms | 6.6 ms |
| `get_repo_map` | 20.5 ms | 7.4 ms |

Repeat calls reuse cached parses, so they cost the directory walk and the ranking. Single-file tools stay under 5 ms. A one-shot `oxmap-mcp map .` from the shell takes about 16 ms here. Times are logged to stderr by `serve`; reproduce them with the commands in [CLI reference](#cli-reference).

## Installation

From crates.io:

```sh
cargo install oxmap-mcp
```

Prebuilt binaries for Linux x86_64, Windows x86_64 and macOS arm64, plus a `oxmap-mcp.mcpb` bundle for Claude Desktop, are attached to each [GitHub release](https://github.com/ncholis/oxmap-mcp/releases).

From source:

```sh
git clone https://github.com/ncholis/oxmap-mcp
cd oxmap-mcp
cargo install --path .
```

Requires Rust 1.85 or later. The binary is about 7 MB with all grammars linked in.

## MCP setup

The server reads the working directory as the default repository root. Clients that do not start it inside your project (Claude Desktop, for one) should pass absolute paths in tool arguments.

Claude Code:

```sh
claude mcp add oxmap -- oxmap-mcp serve
```

Claude Desktop: open `oxmap-mcp.mcpb` from a release, or add this to `claude_desktop_config.json`:

```json
{
  "mcpServers": {
    "oxmap": { "command": "oxmap-mcp", "args": ["serve"] }
  }
}
```

Cursor, in `.cursor/mcp.json`:

```json
{
  "mcpServers": {
    "oxmap": { "command": "oxmap-mcp", "args": ["serve"] }
  }
}
```

Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.oxmap]
command = "oxmap-mcp"
args = ["serve"]
```

## Check that it works

1. Start a new agent session. A session that was already open does not see the new server.
2. Check the connection. Claude Code: `claude mcp list` should show `oxmap` as connected. Cursor: Settings > MCP should list `oxmap` with 5 tools.
3. Send this prompt:

   > Use oxmap get_repo_map on this project.

   It works if the agent makes a tool call named `get_repo_map` and gets back files with `rank=` values.

If it fails, run `oxmap-mcp --version`. A "command not found" means the binary is not on your `PATH`.

## How to call it

You do not type tool calls yourself. Ask in plain language and name oxmap when you want to be sure it is used:

| Goal | Prompt |
| --- | --- |
| Learn a project | "Use oxmap to explain the structure of this repo." |
| Outline a big file | "Use oxmap to show the skeleton of `src/core/parser.rs`." |
| Read one function | "Use oxmap read_symbol for `RepoGraph::rank` in `src/core/graph.rs`." |
| Check impact | "Use oxmap to find every use of `estimate_tokens`." |

## Use it every time

Registering the server only makes the tools available; the agent decides when to call them. To have it prefer oxmap without being asked, add the instructions to your agent's rules file (0.1.1 and later):

```sh
oxmap-mcp init                    # ./CLAUDE.md, this project (Claude Code)
oxmap-mcp init --global           # ~/.claude/CLAUDE.md, every project
oxmap-mcp init --agents           # ./AGENTS.md (Codex, Cursor and others)
oxmap-mcp init --agents --global  # ~/.codex/AGENTS.md
```

The block sits between `<!-- oxmap:start -->` and `<!-- oxmap:end -->`. Running `init` again refreshes it and leaves the rest of the file alone; delete the block to undo. Instructions make use much more consistent, but no rules file can force a tool call.

To see how often Claude Code actually called each tool in the last 7 days (PowerShell):

```powershell
Get-ChildItem "$HOME\.claude\projects" -Recurse -Filter *.jsonl | Where-Object LastWriteTime -gt (Get-Date).AddDays(-7) | Select-String -Pattern '"name":"(mcp__oxmap__\w+|Read|Grep)"' -AllMatches | ForEach-Object Matches | ForEach-Object { $_.Groups[1].Value } | Group-Object -NoElement | Sort-Object Count -Descending
```

## Tools

| Tool | Arguments | Returns |
| --- | --- | --- |
| `get_repo_map` | `path?`, `max_tokens?` (default 2000, min 64), `focus_files?` | Files by PageRank, each with its most-referenced definitions and line numbers, cut to the budget. Focus files and their direct neighbours rank higher. |
| `get_file_skeleton` | `file_path` | The file with imports, docs, types and signatures kept, bodies collapsed to `{ /* ... N lines */ }` or `# ... N lines`, original line numbers, and a token-savings header. |
| `read_symbol` | `file_path`, `symbol_name` | One definition with its doc comments and attributes. Accepts `name`, `Type::method` or `Class.method`; every match is returned when a name is ambiguous. |
| `find_references` | `symbol_name`, `path?` | Every identifier with that name from the syntax tree, as `file:line:col  def\|ref  source line`. Comments and strings never match. |
| `get_changes` | `path?`, `base?` (default `HEAD`), `max_tokens?` | Definitions added, changed or removed since `base`, untracked files included, with the places that use the changed and removed ones (matched by name within one language, and flagged when the name has another definition). Needs `git` on `PATH`. |

Bad arguments come back as JSON-RPC errors (`-32602`). A missing file, unknown symbol or empty result comes back as a normal tool result with `isError: true`, so the agent can read the message and retry.

## Using it from an AI agent

After [MCP setup](#mcp-setup), ask in plain language. The agent picks the tool.

| You ask | The agent calls |
| --- | --- |
| "Give me an overview of this repo." | `get_repo_map` |
| "What is in `src/mcp/server.rs`?" | `get_file_skeleton` |
| "Show me `RepoGraph::rank`." | `read_symbol` |
| "What breaks if I change `estimate_tokens`?" | `get_repo_map`, `find_references`, `read_symbol` |
| "What did my edits touch?" | `get_changes` |

If the agent reads whole files anyway, say "use oxmap" or run [`oxmap-mcp init`](#use-it-every-time).

### Walkthrough

The request: "I want a better token estimator. What does that touch?" The calls below are one way an agent can answer it. The tool output is real, taken from this repository.

**1. Orient.** `get_repo_map {"max_tokens": 300, "focus_files": ["src/core/budget.rs"]}`

```text
src/core/parser.rs  rank=0.2948
 17  pub enum SymbolKind
 45  pub struct Body
 58  pub struct Symbol
...
src/core/budget.rs  rank=0.1338
10  pub struct Budget
16    pub fn new(max_tokens: usize) -> Self
29    pub fn push(&mut self, line: &str) -> bool
```

**2. Find the blast radius.** `find_references {"symbol_name": "estimate_tokens"}`

```text
src/core/budget.rs:4:8  def  pub fn estimate_tokens(text: &str) -> usize {
src/core/budget.rs:25:21  ref  self.used + estimate_tokens(line) < self.max
src/core/budget.rs:33:22  ref  self.used += estimate_tokens(line) + 1;
src/core/budget.rs:49:20  ref  assert_eq!(estimate_tokens(""), 0);
src/core/budget.rs:50:20  ref  assert_eq!(estimate_tokens("abcd"), 1);
src/core/budget.rs:51:20  ref  assert_eq!(estimate_tokens("abcde"), 2);
src/core/mod.rs:16:17  ref  pub use budget::estimate_tokens;
src/core/mod.rs:202:27  ref  estimated_tokens: estimate_tokens(&text),
src/core/skeleton.rs:5:20  ref  use super::budget::estimate_tokens;
src/core/skeleton.rs:76:27  ref  let original_tokens = estimate_tokens(src);
src/core/skeleton.rs:77:27  ref  let skeleton_tokens = estimate_tokens(&text);
```

**3. Read only the function.** `read_symbol {"file_path": "src/core/budget.rs", "symbol_name": "estimate_tokens"}`

```text
estimate_tokens  function  lines 3-6
3 | /// Rough token count: about four characters per token for code and English.
4 | pub fn estimate_tokens(text: &str) -> usize {
5 |     text.chars().count().div_ceil(4)
6 | }
```

**What the agent now knows:** the change is one function in `budget.rs`. It affects the budget check, the repo map total and the skeleton savings figures, and three assertions pin the current formula. The three calls returned about 520 tokens. Reading `budget.rs`, `mod.rs` and `skeleton.rs` in full costs about 4,260.

### On the wire

Each call is one JSON-RPC line on stdin and one line back on stdout:

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"read_symbol","arguments":{"file_path":"src/core/budget.rs","symbol_name":"estimate_tokens"}}}
```

```json
{"id":3,"jsonrpc":"2.0","result":{"content":[{"text":"estimate_tokens  function  lines 3-6\n3 | /// Rough token count: ...","type":"text"}],"isError":false}}
```

## CLI reference

```text
oxmap-mcp map [PATH] [--max-tokens 2000] [--focus <FILE>...] [--json]
oxmap-mcp skeleton <FILE> [--json]
oxmap-mcp symbol <FILE> <SYMBOL> [--json]
oxmap-mcp refs [PATH] <SYMBOL> [--json]
oxmap-mcp changes [PATH] [--base HEAD] [--max-tokens 2000] [--json]
oxmap-mcp init [--global] [--agents]
oxmap-mcp serve
```

Exit codes: `0` success, `1` nothing found (no files, unknown symbol, missing path), `2` error. Summaries and timings go to stderr, so stdout can be piped.

```console
$ oxmap-mcp map . --max-tokens 300
src/core/parser.rs  rank=0.2736
 17  pub enum SymbolKind
 45  pub struct Body
 58  pub struct Symbol
 81    pub fn qualified(&self, lang: Lang) -> String
103  pub struct ParsedFile
113    pub fn line_count(&self) -> usize
130  pub fn parse_source(path: PathBuf, lang: Lang, source: String) -> Result<ParsedFile, CoreError>
168  pub struct ParseCache
173    pub fn new() -> Self
177    fn get(&self, path: &Path, mtime: SystemTime) -> Option<Arc<ParsedFile>>
258    fn text(&self, node: Node) -> &str
417    fn signature(&self, range: Node, body: Option<Node>) -> String
src/core/language.rs  rank=0.1530
10  pub enum Lang
21    pub fn from_path(path: &Path) -> Option<Self>
34    pub fn grammar(self) -> tree_sitter::Language
45    pub fn member_separator(self) -> &'static str
53    pub(crate) fn identifier_kinds(self) -> &'static [&'static str]
65    pub(crate) fn is_doc_node(self, kind: &str) -> bool
79    fn maps_extensions()
src/core/mod.rs  rank=0.1308
 24  pub enum CoreError
 43  pub struct MapOptions
 50    fn default() -> Self
106  pub enum RefKind
3/12 files, ~266 tokens  (14.7 ms)
```

```console
$ oxmap-mcp skeleton src/core/budget.rs
src/core/budget.rs  63 -> 35 lines, ~106 of 375 tokens saved
 1 | //! Token estimation and greedy fitting of output into a token budget.
 2 |
 3 | /// Rough token count: about four characters per token for code and English.
 4 | pub fn estimate_tokens(text: &str) -> usize { /* ... 1 line */ }
 7 |
 8 | /// Counts lines against a token budget.
 9 | #[derive(Debug)]
10 | pub struct Budget {
11 |     max: usize,
12 |     used: usize,
13 | }
14 |
15 | impl Budget {
16 |     pub fn new(max_tokens: usize) -> Self { /* ... 4 lines */ }
22 |
23 |     /// Would `line` (plus its newline) fit?
24 |     pub fn fits(&self, line: &str) -> bool { /* ... 1 line */ }
27 |
28 |     /// Charges `line` if it fits. Returns whether it was charged.
29 |     pub fn push(&mut self, line: &str) -> bool { /* ... 5 lines */ }
...
```

```console
$ oxmap-mcp symbol src/core/parser.rs ParseCache::get
ParseCache::get  method  lines 177-182
177 |     fn get(&self, path: &Path, mtime: SystemTime) -> Option<Arc<ParsedFile>> {
178 |         let map = self.entries.lock().expect("cache mutex poisoned");
179 |         map.get(path)
180 |             .filter(|(t, _)| *t == mtime)
181 |             .map(|(_, f)| Arc::clone(f))
182 |     }
```

```console
$ oxmap-mcp refs src Budget
core/budget.rs:10:12  def  pub struct Budget {
core/budget.rs:15:6  ref  impl Budget {
core/budget.rs:56:21  ref  let mut b = Budget::new(10);
core/mod.rs:134:30  ref  let mut budget = budget::Budget::new(opts.max_tokens);
1 definitions, 3 references  (13.6 ms)
```

## Agent workflow

[`oxmap-mcp init`](#use-it-every-time) writes the short rules for you. For Claude Code there is also a fuller skill in [`skills/oxmap/SKILL.md`](skills/oxmap/SKILL.md): copy it to `~/.claude/skills/oxmap/`.

## Library usage

`oxmap_mcp::core` has no CLI or protocol code and can be used on its own:

```rust
use std::path::Path;
use oxmap_mcp::core::{self, MapOptions};

fn main() -> Result<(), core::CoreError> {
    let opts = MapOptions { max_tokens: 1000, focus: vec!["src/core/graph.rs".into()] };
    let map = core::repo_map(Path::new("."), &opts, None)?;
    print!("{}", map.text);

    let skeleton = core::file_skeleton(Path::new("src/core/parser.rs"), None)?;
    println!("saved ~{} tokens", skeleton.estimated_tokens_saved);

    for block in core::read_symbol(Path::new("src/core/graph.rs"), "RepoGraph::rank", None)? {
        print!("{}", block.code);
    }
    Ok(())
}
```

Pass a `core::ParseCache` instead of `None` to reuse parses across calls in a long-running process.

## How ranking works

Every file becomes a node. For each identifier in file A that names a definition in file B, the edge A -> B gains weight `1 / n`, where `n` is the number of files defining that name, so common names like `new` count for little. PageRank runs 20 iterations with damping 0.85. Focus files get a larger share of the teleport vector and their direct neighbours a smaller one. Within a file, definitions are ordered by how often other files reference them, and the map is filled greedily until `max_tokens` is reached.

## Development

```sh
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## License

MIT © 2026 ncholis. See [LICENSE](LICENSE).

## Community

[Contribute](CONTRIBUTING.md) · [Code of conduct](CODE_OF_CONDUCT.md) · [Security](SECURITY.md) · [Changes](CHANGELOG.md)

[Support](SUPPORT.md) · [Ko-fi](https://ko-fi.com/ncholis) · [Saweria](https://saweria.co/ncholis)

## Trademarks and forks

[Branding and independent builds](TRADEMARK.md)
