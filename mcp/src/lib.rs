//! `turu-mcp`: an MCP server over stdio that lets an AI agent (Claude Code, Gemini CLI, any MCP
//! client) read and play AQW through Turu (docs/AQW_MCP_PROPOSAL.md, docs/MCP.md).
//!
//! It's a sidecar: it holds no game and no state of its own, only the agent token of each Turu it
//! may reach (`--api`'s `TURU_AGENT_TOKEN`), and answers each tool from Turu's control API. The
//! rules (what the agent may do, when, how often) are the engine's, so holding this server's
//! token gets around none of them. Clients may start it several times per session; any of them
//! answers the same.
//!
//! The reads (M2): `status`, `inventory`, `map_info`, `quest`, `find_scripts`, `script_info` and
//! `logs`; resources `turu://status`, `turu://inventory` and `turu://api`. The direct actions
//! (M3a, `act`): `move_to`, `quests`, `drops`, `get_map_item`, `equip`, `bank`, `shop`, `skills`,
//! `boosts`, `settings`, `rest`, `exit_combat` and `stop`; runs (M3b): `hunt`, `enhance`. Jobs
//! (M4, `jobs`): `run_script`, `wait_job`, `job_status`; resource `turu://docs/core`; prompts
//! (`prompts`). The wiki (M5, `wiki`): `wiki_page`, `wiki_search`, and `quest`'s check against a
//! wiki quest page. The gated tools (M6, `gated`, confirmed by the user through `confirm`): `sell`,
//! `discard`, `relogin`, `send_packet`, `flash_call`, `snippet`, `run_goal`, and `shop`'s AC
//! purchases, each listed only when the config's `allow` turns it on. Several bots (M7, `army`): `tab` names
//! a configured bot or a desktop's tab (`<name>/<n>`), `tabs` lists them, and the gated `army`
//! sends one action to several. By hand (M9): `combat`, `loadouts`, `login`, and the gated
//! `send_chat`. Every tool answers
//! JSON whose first field is a one-line `summary`; long lists of rows are trimmed (`trim`).

mod act;
pub mod api;
mod army;
mod chat;
mod combat;
pub mod config;
mod confirm;
mod gated;
pub mod jobs;
mod loadouts;
pub mod prompts;
pub mod server;
pub mod summary;
mod trim;
pub mod wiki;

pub use config::Config;
pub use server::TuruMcp;
