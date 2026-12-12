mod init;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use clap::{Parser, Subcommand};
use serde::Serialize;

use oxmap_mcp::core::{self, CoreError, MapOptions};
use oxmap_mcp::mcp::server::{format_blocks, format_refs, format_skeleton};

/// AST repo maps, code skeletons, and symbol lookup in one Rust binary.
#[derive(Parser)]
#[command(name = "oxmap-mcp", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Rank files by PageRank and print the top of the map within a token budget.
    Map {
        /// Repository root.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Upper bound on output size, in estimated tokens.
        #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(u64).range(64..))]
        max_tokens: u64,
        /// File to rank higher, with its direct neighbours. Repeatable.
        #[arg(long = "focus", value_name = "FILE")]
        focus: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Print a file outline with bodies collapsed and line numbers kept.
    Skeleton {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Print one symbol's source: `name`, `Type::method` or `Class.method`.
    Symbol {
        file: PathBuf,
        symbol: String,
        #[arg(long)]
        json: bool,
    },
    /// Find definitions and references of an identifier: `refs [PATH] <SYMBOL>`.
    Refs {
        #[arg(value_name = "[PATH] SYMBOL", num_args = 1..=2, required = true)]
        args: Vec<String>,
        #[arg(long)]
        json: bool,
    },
    /// List symbols that differ from a git ref, and who uses them.
    Changes {
        /// Repository root.
        #[arg(default_value = ".")]
        path: PathBuf,
        /// Git ref to compare the working tree against.
        #[arg(long, default_value = "HEAD")]
        base: String,
        /// Upper bound on output size, in estimated tokens.
        #[arg(long, default_value_t = 2000, value_parser = clap::value_parser!(u64).range(64..))]
        max_tokens: u64,
        #[arg(long)]
        json: bool,
    },
    /// Tell agents to use oxmap: add instructions to CLAUDE.md in this directory.
    Init {
        /// Write the user-wide file instead of the one in this directory.
        #[arg(long)]
        global: bool,
        /// Write AGENTS.md (Codex and others) instead of CLAUDE.md.
        #[arg(long)]
        agents: bool,
    },
    /// Run the MCP server over stdio.
    Serve,
}

/// What a command produced: printable text, JSON, and whether it found anything.
struct Output {
    text: String,
    json: serde_json::Value,
    empty: bool,
    note: String,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let as_json = match &cli.command {
        Command::Map { json, .. }
        | Command::Skeleton { json, .. }
        | Command::Symbol { json, .. }
        | Command::Refs { json, .. }
        | Command::Changes { json, .. } => *json,
        Command::Init { global, agents } => return run_init(*global, *agents),
        Command::Serve => {
            return match oxmap_mcp::mcp::serve_stdio() {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("oxmap-mcp: {e}");
                    ExitCode::from(2)
                }
            };
        }
    };
    let started = Instant::now();
    match run(cli.command) {
        Ok(out) => {
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&out.json).unwrap_or_default()
                );
            } else {
                print!("{}", out.text);
            }
            if !out.note.is_empty() {
                eprintln!("{}  ({:.1} ms)", out.note, ms(started));
            }
            if out.empty {
                ExitCode::from(1)
            } else {
                ExitCode::SUCCESS
            }
        }
        Err(e @ CoreError::NotFound(_)) => {
            eprintln!("oxmap-mcp: {e}");
            ExitCode::from(1)
        }
        Err(e) => {
            eprintln!("oxmap-mcp: {e}");
            ExitCode::from(2)
        }
    }
}

fn run_init(global: bool, agents: bool) -> ExitCode {
    let written = init::target(global, agents).and_then(|p| Ok((init::write(&p)?, p)));
    match written {
        Ok((changed, path)) => {
            let verb = if changed {
                "wrote"
            } else {
                "already up to date:"
            };
            println!("{verb} {}", path.display());
            println!("Next: register the server once, then start a new agent session.");
            println!("  claude mcp add --scope user oxmap -- oxmap-mcp serve");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("oxmap-mcp: init failed: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(command: Command) -> Result<Output, CoreError> {
    Ok(match command {
        Command::Map {
            path,
            max_tokens,
            focus,
            ..
        } => {
            let opts = MapOptions {
                max_tokens: max_tokens as usize,
                focus,
            };
            let map = core::repo_map(&path, &opts, None)?;
            Output {
                note: format!(
                    "{}/{} files, ~{} tokens",
                    map.shown_files, map.total_files, map.estimated_tokens
                ),
                empty: map.total_files == 0,
                text: map.text.clone(),
                json: to_json(&map),
            }
        }
        Command::Skeleton { file, .. } => {
            let s = core::file_skeleton(&file, None)?;
            Output {
                text: format_skeleton(&s),
                note: String::new(),
                empty: false,
                json: to_json(&s),
            }
        }
        Command::Symbol { file, symbol, .. } => {
            let blocks = core::read_symbol(&file, &symbol, None)?;
            Output {
                note: if blocks.is_empty() {
                    format!("symbol `{symbol}` not found in {}", file.display())
                } else {
                    String::new()
                },
                empty: blocks.is_empty(),
                text: format_blocks(&blocks),
                json: to_json(&blocks),
            }
        }
        Command::Refs { args, .. } => {
            let (path, symbol) = match args.as_slice() {
                [symbol] => (PathBuf::from("."), symbol.as_str()),
                [path, symbol] => (PathBuf::from(path), symbol.as_str()),
                _ => unreachable!("clap enforces 1..=2 arguments"),
            };
            let refs = core::find_references(&path, symbol, None)?;
            let defs = refs
                .iter()
                .filter(|r| r.kind == core::RefKind::Definition)
                .count();
            Output {
                note: format!("{} definitions, {} references", defs, refs.len() - defs),
                empty: refs.is_empty(),
                text: format_refs(&refs),
                json: to_json(&refs),
            }
        }
        Command::Changes {
            path,
            base,
            max_tokens,
            ..
        } => {
            let c = core::changes(&path, &base, max_tokens as usize, None)?;
            Output {
                note: String::new(),
                empty: c.files.is_empty() && c.unparsed.is_empty(),
                text: c.text.clone(),
                json: to_json(&c),
            }
        }
        Command::Init { .. } | Command::Serve => unreachable!("handled in main"),
    })
}

fn to_json(value: &impl Serialize) -> serde_json::Value {
    serde_json::to_value(value).unwrap_or_default()
}

fn ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}
