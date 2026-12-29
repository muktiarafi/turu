//! The `loadouts` tool: the gear sets the user saved in Turu (this account's, the army's, and
//! CoreBots Options' gear for a role), and putting one on whole. It saves none: that would write
//! over the user's.

use crate::server::{TuruMcp, answer, bad_request, bounded, didnt, failed};
use crate::summary;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use turu_api_types::{EquipReport, Loadouts};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LoadoutAction {
    /// The sets this character can put on, and where each item is.
    List,
    /// Put on the set `name`, items from the bank included.
    Equip,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct LoadoutArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    pub action: LoadoutAction,
    /// `equip`: the set's `id` from `list` (`account:Farm`, `cbo:Solo`), or its name.
    pub name: Option<String>,
}

/// `POST /loadout/equip`'s answer.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct LoadoutEquipped {
    name: String,
    source: String,
    #[serde(flatten)]
    report: EquipReport,
}

impl TuruMcp {
    async fn loadouts_now(&self, args: LoadoutArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            LoadoutAction::List => match self.api.get::<Loadouts>(bot, "/loadouts", &[]).await {
                Ok(sets) => answer(summary::loadouts(&sets), sets),
                Err(e) => failed(&e),
            },
            LoadoutAction::Equip => {
                let name = args.name.unwrap_or_default().trim().to_owned();
                if name.is_empty() {
                    return bad_request("equip needs name".into());
                }
                let query = [("name", name)];
                match self
                    .api
                    .post::<LoadoutEquipped>(bot, "/loadout/equip", &query, None)
                    .await
                {
                    Ok(done) => {
                        let what = format!("{} ({})", done.name, done.source);
                        let said = format!("{what}: {}", summary::equip(&what, &done.report));
                        // Some of it on is a set put on with gaps, which the summary names.
                        if done.report.equipped.is_empty() && done.report.already_worn.is_empty() {
                            didnt(said, done)
                        } else {
                            answer(said, done)
                        }
                    }
                    Err(e) => failed(&e),
                }
            }
        }
    }
}

#[tool_router(router = loadout_router, vis = "pub(crate)")]
impl TuruMcp {
    /// The gear sets the user saved: `list` them (with where each item is), or `equip` one whole,
    /// out of combat first and from the bank if needed. One call instead of an `equip` per item.
    #[tool(annotations(destructive_hint = false))]
    async fn loadouts(
        &self,
        Parameters(args): Parameters<LoadoutArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.loadouts_now(args)).await
    }
}
