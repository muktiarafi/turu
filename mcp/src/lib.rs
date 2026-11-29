//! `turu-mcp`: an MCP server over stdio that lets an AI agent (Claude Code, Gemini CLI, any MCP
//! client) read and, in later milestones, play AQW through Turu (docs/AQW_MCP_PROPOSAL.md,
//! docs/MCP.md).
//!
//! It's a sidecar: it holds no game and no state of its own, only the agent token of each Turu it
//! may reach (`--api`'s `TURU_AGENT_TOKEN`), and answers each tool from Turu's control API. The
//! rules (what the agent may do, when, how often) are the engine's, so holding this server's
//! token gets around none of them. Clients may start it several times per session; any of them
//! answers the same.
//!
//! M2's tools only read: `status`, `inventory`, `map_info`, `quest`, `find_scripts`,
//! `script_info` and `logs`; resources `turu://status`, `turu://inventory` and `turu://api`.
//! Every tool answers JSON whose first field is a one-line `summary`.

pub mod api;
pub mod config;
pub mod server;
pub mod summary;

pub use config::Config;
pub use server::TuruMcp;
