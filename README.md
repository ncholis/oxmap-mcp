![oxmap-mcp](assets/banner.svg)

[![Rust 2024](https://img.shields.io/badge/rust-2024_edition-F74C00?style=flat&logo=rust&logoColor=white)](https://doc.rust-lang.org/edition-guide/rust-2024/)
[![License: MIT](https://img.shields.io/badge/license-MIT-E3A008?style=flat)](LICENSE)
[![CI](https://img.shields.io/github/actions/workflow/status/ncholis/oxmap-mcp/ci.yml?branch=main&style=flat&label=CI)](https://github.com/ncholis/oxmap-mcp/actions/workflows/ci.yml)
[![MCP stdio](https://img.shields.io/badge/MCP-stdio-1E2430?style=flat)](https://modelcontextprotocol.io)

oxmap-mcp parses a repository with tree-sitter, ranks files by PageRank over the symbol reference graph, and returns maps, skeletons and single symbols sized to a token budget. Coding agents call it over MCP to find the right code before they read whole files.

It is one native binary. It writes nothing to your repository: no index folder, no cache file, no database. Parses live in memory and, during a `serve` session, are reused until a file's mtime changes.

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

Languages: Rust, TypeScript, TSX, JavaScript/JSX (TSX grammar), Python, Go.

## Benchmark

Measured on this repository (12 files, 2,297 lines) with the release build on Windows 11, 16 threads. Tokens are estimated as characters / 4, the same estimator the tool uses for its budget.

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

## Tools

| Tool | Arguments | Returns |
| --- | --- | --- |
| `get_repo_map` | `path?`, `max_tokens?` (default 2000, min 64), `focus_files?` | Files by PageRank, each with its most-referenced definitions and line numbers, cut to the budget. Focus files and their direct neighbours rank higher. |
| `get_file_skeleton` | `file_path` | The file with imports, docs, types and signatures kept, bodies collapsed to `{ /* ... N lines */ }` or `# ... N lines`, original line numbers, and a token-savings header. |
| `read_symbol` | `file_path`, `symbol_name` | One definition with its doc comments and attributes. Accepts `name`, `Type::method` or `Class.method`; every match is returned when a name is ambiguous. |
| `find_references` | `symbol_name`, `path?` | Every identifier with that name from the syntax tree, as `file:line:col  def\|ref  source line`. Comments and strings never match. |

Bad arguments come back as JSON-RPC errors (`-32602`). A missing file, unknown symbol or empty result comes back as a normal tool result with `isError: true`, so the agent can read the message and retry.

## CLI reference

```text
oxmap-mcp map [PATH] [--max-tokens 2000] [--focus <FILE>...] [--json]
oxmap-mcp skeleton <FILE> [--json]
oxmap-mcp symbol <FILE> <SYMBOL> [--json]
oxmap-mcp refs [PATH] <SYMBOL> [--json]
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

[`skills/oxmap/SKILL.md`](skills/oxmap/SKILL.md) is a ready-made skill. Copy it to `~/.claude/skills/oxmap/` (Claude Code) or adapt it as a Cursor rule. Or put the short version in `CLAUDE.md` / `AGENTS.md`:

```markdown
## Reading code
- Start with `get_repo_map` (pass the files you are editing as `focus_files`).
- Call `get_file_skeleton` before reading any file over ~150 lines.
- Use `read_symbol` to pull one function or type; read the full file only to edit it.
- Use `find_references` before renaming or changing a signature.
```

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
