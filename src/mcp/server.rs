//! Newline-delimited JSON-RPC 2.0 MCP server.
//!
//! Only JSON-RPC messages are written to the output stream. Diagnostics go to stderr.

use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::core::{self, MapOptions, ParseCache, RefKind};

const PROTOCOL_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;

/// MCP server state. Holds an in-memory parse cache for the session.
#[derive(Debug, Default)]
pub struct Server {
    cache: ParseCache,
}

/// Runs the server on the process's stdin and stdout until stdin closes.
pub fn serve_stdio() -> io::Result<()> {
    let server = Server::default();
    server.run(io::stdin().lock(), io::stdout().lock())
}

impl Server {
    pub fn new() -> Self {
        Self::default()
    }

    /// Reads one JSON-RPC message per line and writes one response per request.
    pub fn run(&self, input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        eprintln!("oxmap-mcp {} serving on stdio", env!("CARGO_PKG_VERSION"));
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(msg) => self.handle(&msg),
                Err(e) => Some(error(
                    Value::Null,
                    PARSE_ERROR,
                    &format!("parse error: {e}"),
                )),
            };
            if let Some(reply) = reply {
                serde_json::to_writer(&mut output, &reply)?;
                output.write_all(b"\n")?;
                output.flush()?;
            }
        }
        Ok(())
    }

    /// Handles one message. Returns `None` for notifications.
    pub fn handle(&self, msg: &Value) -> Option<Value> {
        let id = msg.get("id").cloned();
        let Some(method) = msg.get("method").and_then(Value::as_str) else {
            // A response from the client, or garbage. Only answer if it had an id.
            return id.map(|id| error(id, INVALID_REQUEST, "missing method"));
        };
        let Some(id) = id else {
            if method != "notifications/initialized" {
                eprintln!("oxmap-mcp: ignoring notification {method}");
            }
            return None;
        };
        let params = msg.get("params").cloned().unwrap_or(Value::Null);
        Some(match method {
            "initialize" => ok(id, initialize(&params)),
            "ping" => ok(id, json!({})),
            "tools/list" => ok(id, json!({ "tools": tool_definitions() })),
            "tools/call" => match self.call_tool(&params) {
                Ok(result) => ok(id, result),
                Err(message) => error(id, INVALID_PARAMS, &message),
            },
            _ => error(id, METHOD_NOT_FOUND, &format!("method not found: {method}")),
        })
    }

    /// Protocol errors (unknown tool, bad arguments) are `Err`. Tool failures are
    /// reported inside the result with `isError: true`.
    fn call_tool(&self, params: &Value) -> Result<Value, String> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or("missing tool name")?;
        let empty = json!({});
        let args = params.get("arguments").unwrap_or(&empty);
        let started = std::time::Instant::now();
        let outcome = match name {
            "get_repo_map" => self.repo_map(args)?,
            "get_file_skeleton" => self.file_skeleton(args)?,
            "read_symbol" => self.read_symbol(args)?,
            "find_references" => self.find_references(args)?,
            "get_changes" => self.changes(args)?,
            _ => return Err(format!("unknown tool: {name}")),
        };
        let (text, is_error) = match outcome {
            Ok(text) => (text, false),
            Err(text) => (text, true),
        };
        eprintln!(
            "oxmap-mcp: {name} {:.2} ms{}",
            started.elapsed().as_secs_f64() * 1000.0,
            if is_error { " (error)" } else { "" }
        );
        Ok(json!({
            "content": [{ "type": "text", "text": text }],
            "isError": is_error,
        }))
    }

    fn repo_map(&self, args: &Value) -> Result<Result<String, String>, String> {
        let root = opt_path(args, "path")?;
        let max_tokens = opt_max_tokens(args)?;
        let focus = match args.get("focus_files") {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|v| v.as_str().map(PathBuf::from))
                .collect::<Option<Vec<_>>>()
                .ok_or("focus_files must be an array of strings")?,
            Some(_) => return Err("focus_files must be an array of strings".into()),
        };
        let opts = MapOptions { max_tokens, focus };
        Ok(match core::repo_map(&root, &opts, Some(&self.cache)) {
            Ok(map) if map.total_files == 0 => Err(format!(
                "no supported source files under {}",
                root.display()
            )),
            Ok(map) => Ok(map.text),
            Err(e) => Err(e.to_string()),
        })
    }

    fn find_references(&self, args: &Value) -> Result<Result<String, String>, String> {
        let root = opt_path(args, "path")?;
        let symbol = req_str(args, "symbol_name")?;
        Ok(
            match core::find_references(&root, symbol, Some(&self.cache)) {
                Ok(refs) if refs.is_empty() => Err(format!("no references to `{symbol}`")),
                Ok(refs) => Ok(format_refs(&refs)),
                Err(e) => Err(e.to_string()),
            },
        )
    }

    fn changes(&self, args: &Value) -> Result<Result<String, String>, String> {
        let root = opt_path(args, "path")?;
        let base = match args.get("base") {
            None | Some(Value::Null) => "HEAD",
            Some(_) => req_str(args, "base")?,
        };
        let max_tokens = opt_max_tokens(args)?;
        Ok(core::changes(&root, base, max_tokens, Some(&self.cache))
            .map(|c| c.text)
            .map_err(|e| e.to_string()))
    }

    fn file_skeleton(&self, args: &Value) -> Result<Result<String, String>, String> {
        let path = req_str(args, "file_path")?;
        Ok(core::file_skeleton(Path::new(path), Some(&self.cache))
            .map(|s| format_skeleton(&s))
            .map_err(|e| e.to_string()))
    }

    fn read_symbol(&self, args: &Value) -> Result<Result<String, String>, String> {
        let path = req_str(args, "file_path")?;
        let symbol = req_str(args, "symbol_name")?;
        Ok(
            match core::read_symbol(Path::new(path), symbol, Some(&self.cache)) {
                Ok(blocks) if blocks.is_empty() => {
                    Err(format!("symbol `{symbol}` not found in {path}"))
                }
                Ok(blocks) => Ok(format_blocks(&blocks)),
                Err(e) => Err(e.to_string()),
            },
        )
    }
}

/// Text form of a skeleton, as shown to agents and on the CLI.
pub fn format_skeleton(s: &core::Skeleton) -> String {
    format!(
        "{}  {} -> {} lines, ~{} of {} tokens saved\n{}",
        s.path,
        s.original_lines,
        s.skeleton_lines,
        s.estimated_tokens_saved,
        s.original_tokens,
        s.text
    )
}

/// Text form of `read_symbol` results.
pub fn format_blocks(blocks: &[core::SymbolBlock]) -> String {
    blocks
        .iter()
        .map(|b| {
            let kind = serde_json::to_value(b.kind).unwrap_or_default();
            format!(
                "{}  {}  lines {}-{}\n{}",
                b.name,
                kind.as_str().unwrap_or(""),
                b.start_line,
                b.end_line,
                b.code
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Text form of `find_references` results: `path:line:col  def|ref  snippet`.
pub fn format_refs(refs: &[core::Reference]) -> String {
    refs.iter()
        .map(|r| {
            let tag = match r.kind {
                RefKind::Definition => "def",
                RefKind::Reference => "ref",
            };
            format!(
                "{}:{}:{}  {tag}  {}\n",
                r.file_path, r.line, r.column, r.snippet
            )
        })
        .collect()
}

fn initialize(params: &Value) -> Value {
    let requested = params.get("protocolVersion").and_then(Value::as_str);
    let version = requested
        .filter(|v| PROTOCOL_VERSIONS.contains(v))
        .unwrap_or(PROTOCOL_VERSIONS[0]);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": "oxmap-mcp", "version": env!("CARGO_PKG_VERSION") },
        "instructions": "Call get_repo_map first to see which files matter, get_file_skeleton before reading a whole file, and read_symbol to pull one function or type."
    })
}

/// JSON Schemas for the five tools.
pub fn tool_definitions() -> Value {
    json!([
        {
            "name": "get_repo_map",
            "title": "Repository map",
            "description": "Ranked overview of a repository: files ordered by PageRank over the symbol reference graph, each with its key definitions and line numbers, cut to fit max_tokens. Use it first to decide which files to open.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Repository root or subdirectory. Defaults to the server's working directory." },
                    "max_tokens": { "type": "integer", "minimum": 64, "default": 2000, "description": "Upper bound on the size of the map." },
                    "focus_files": { "type": "array", "items": { "type": "string" }, "description": "Files you are working on. They and their direct neighbours rank higher." }
                },
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "get_file_skeleton",
            "title": "File skeleton",
            "description": "Outline of one file with original line numbers: imports, doc comments, types and signatures kept, function bodies collapsed to `{ /* ... N lines */ }` or `# ... N lines`. Read this before reading a whole file.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "Path to a .rs, .ts, .tsx, .js, .jsx, .py, .go, .php, .svelte or .vue file." }
                },
                "required": ["file_path"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "read_symbol",
            "title": "Read symbol",
            "description": "Source of one definition with its doc comments and line numbers. Accepts `name`, `Type::method` or `Class.method`. All matches are returned when the name is ambiguous.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "file_path": { "type": "string", "description": "File that defines the symbol." },
                    "symbol_name": { "type": "string", "description": "For example `parse`, `Parser::parse` or `Parser.parse`." }
                },
                "required": ["file_path", "symbol_name"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "find_references",
            "title": "Find references",
            "description": "Every identifier with this name across the repository, from the syntax tree (comments and strings are ignored). In .svelte and .vue files only <script> blocks are searched, so check the markup before treating a symbol as unused. Each hit is marked def or ref, with file:line:column and the source line.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "symbol_name": { "type": "string", "description": "Identifier to find. For `Type::method` only `method` is matched." },
                    "path": { "type": "string", "description": "Repository root or subdirectory. Defaults to the server's working directory." }
                },
                "required": ["symbol_name"],
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        },
        {
            "name": "get_changes",
            "title": "Changed symbols",
            "description": "Functions, methods and types that differ between a git ref and the working tree (untracked files included), each marked added, changed or removed, with the places that use the changed and removed ones. Call it after editing, or before reviewing a diff. Needs git. Users are matched by name.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Repository root or subdirectory. Defaults to the server's working directory." },
                    "base": { "type": "string", "default": "HEAD", "description": "Git ref to compare against, for example `main`." },
                    "max_tokens": { "type": "integer", "minimum": 64, "default": 2000, "description": "Upper bound on the size of the report." }
                },
                "additionalProperties": false
            },
            "annotations": { "readOnlyHint": true, "openWorldHint": false }
        }
    ])
}

fn req_str<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("`{key}` is required and must be a non-empty string"))
}

fn opt_max_tokens(args: &Value) -> Result<usize, String> {
    match args.get("max_tokens") {
        None | Some(Value::Null) => Ok(2000),
        Some(v) => v
            .as_u64()
            .filter(|&n| n >= 64)
            .map(|n| n as usize)
            .ok_or_else(|| "max_tokens must be an integer >= 64".to_string()),
    }
}

fn opt_path(args: &Value, key: &str) -> Result<PathBuf, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(PathBuf::from(".")),
        Some(Value::String(s)) if !s.trim().is_empty() => Ok(PathBuf::from(s)),
        Some(_) => Err(format!("`{key}` must be a non-empty string")),
    }
}

fn ok(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(lines: &str) -> Vec<Value> {
        let mut out = Vec::new();
        Server::new().run(lines.as_bytes(), &mut out).unwrap();
        String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }

    #[test]
    fn initialize_list_and_unknown_method() {
        let replies = roundtrip(concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"nope"}"#,
            "\n",
            "not json\n",
        ));
        assert_eq!(replies.len(), 4);
        assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(replies[1]["result"]["tools"].as_array().unwrap().len(), 5);
        assert_eq!(replies[2]["error"]["code"], METHOD_NOT_FOUND);
        assert_eq!(replies[3]["error"]["code"], PARSE_ERROR);
    }

    #[test]
    fn tool_failure_sets_is_error() {
        let replies = roundtrip(concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"get_file_skeleton","arguments":{"file_path":"does/not/exist.rs"}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"read_symbol","arguments":{}}}"#,
            "\n",
        ));
        assert_eq!(replies[0]["result"]["isError"], true);
        assert_eq!(replies[1]["error"]["code"], INVALID_PARAMS);
    }
}
