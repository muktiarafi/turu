//! `turu-mcp [--config <file>]`: Turu's MCP server over stdio (docs/MCP.md). Stdout carries the
//! protocol only; messages for people go to stderr.

use rmcp::ServiceExt;
use std::path::PathBuf;
use turu_mcp::{Config, TuruMcp};

const USAGE: &str = "\
usage: turu-mcp [--config <file>]

Turu's MCP server, over stdio: an MCP client (Claude Code, Gemini CLI, ...) starts it.
Without --config (or TURU_MCP_CONFIG), it reaches one Turu at TURU_API_URL
(default http://127.0.0.1:9091) with the agent token in TURU_AGENT_TOKEN.
See docs/MCP.md.";

fn config() -> Result<Config, String> {
    let mut args = std::env::args().skip(1);
    let mut file = std::env::var_os("TURU_MCP_CONFIG").map(PathBuf::from);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => match args.next() {
                Some(path) => file = Some(path.into()),
                None => return Err("--config needs a file".into()),
            },
            "-h" | "--help" => {
                eprintln!("{USAGE}");
                std::process::exit(0);
            }
            "-V" | "--version" => {
                eprintln!("turu-mcp {}", env!("CARGO_PKG_VERSION"));
                std::process::exit(0);
            }
            other => return Err(format!("unknown argument {other}\n{USAGE}")),
        }
    }
    match file {
        Some(file) => Config::load(&file),
        None => Config::from_env(),
    }
}

#[tokio::main]
async fn main() {
    let config = match config() {
        Ok(config) => config,
        Err(e) => {
            eprintln!("turu-mcp: {e}");
            std::process::exit(2);
        }
    };
    let service = match TuruMcp::new(config).serve(rmcp::transport::stdio()).await {
        Ok(service) => service,
        Err(e) => {
            eprintln!("turu-mcp: couldn't start: {e}");
            std::process::exit(1);
        }
    };
    if let Err(e) = service.waiting().await {
        eprintln!("turu-mcp: {e}");
        std::process::exit(1);
    }
}
