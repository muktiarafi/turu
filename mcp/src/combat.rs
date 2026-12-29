//! The `combat` tool: one attack or one skill at a time, and the action bar to choose from. For
//! what `hunt` and `skills start` can't do: opening on one monster of several, or holding a skill
//! for the right moment. Each press is one of the changes Turu allows a minute, so a plain farm
//! stays `hunt`'s.
//!
//! Turu looks before it presses (`turu_bot::by_hand`) and answers why nothing happened, which is
//! passed on as it is.

use crate::act::NameOrId;
use crate::server::{TuruMcp, answer, bad_request, bounded, didnt, failed};
use crate::summary;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::CallToolResult;
use rmcp::service::{RequestContext, RoleServer};
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;
use turu_api_types::{Attack, SkillBar, SkillUse};

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CombatAction {
    /// The action bar: each slot's skill, its mana, cooldown and whom it lands on.
    Bar,
    /// Attack one `monster` in your cell (it becomes the target, and the auto attack goes on).
    Attack,
    /// Use the skill in `slot` once.
    UseSkill,
    /// Stop the auto attack and drop the target.
    CancelTarget,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct CombatArgs {
    /// Which bot: its name in turu-mcp's config, or `<name>/<n>` for a desktop's tab (`tabs`
    /// lists them); the first when left out.
    pub tab: Option<String>,
    pub action: CombatAction,
    /// `attack`: its name (or a part of it), its `mapId` from `map_info`, or `*` for any (the
    /// default).
    pub monster: Option<NameOrId>,
    /// `use_skill`: 1 to 4, the class's skills, or 5, the potion.
    pub slot: Option<i64>,
}

impl TuruMcp {
    async fn combat_now(&self, args: CombatArgs) -> CallToolResult {
        let bot = match self.bot_for(args.tab.as_deref()) {
            Ok(bot) => bot,
            Err(e) => return bad_request(e),
        };
        let bot = &bot;
        match args.action {
            CombatAction::Bar => match self.api.get::<SkillBar>(bot, "/skills/bar", &[]).await {
                Ok(bar) => answer(summary::skill_bar(&bar), bar),
                Err(e) => failed(&e),
            },
            CombatAction::Attack => {
                let monster = args.monster.map_or_else(|| "*".into(), |m| m.text());
                let query = [("monster", monster)];
                match self
                    .api
                    .post::<Attack>(bot, "/combat/attack", &query, None)
                    .await
                {
                    Ok(attack) if attack.attacked => answer(summary::attack(&attack), attack),
                    Ok(attack) => didnt(summary::attack(&attack), attack),
                    Err(e) => failed(&e),
                }
            }
            CombatAction::UseSkill => {
                let Some(slot) = args.slot.filter(|s| (1..=5).contains(s)) else {
                    return bad_request("use_skill needs slot, 1 to 5".into());
                };
                let query = [("index", slot.to_string())];
                match self
                    .api
                    .post::<SkillUse>(bot, "/skills/use", &query, None)
                    .await
                {
                    Ok(skill) if skill.used => answer(summary::skill_use(&skill), skill),
                    Ok(skill) => didnt(summary::skill_use(&skill), skill),
                    Err(e) => failed(&e),
                }
            }
            CombatAction::CancelTarget => {
                match self
                    .api
                    .post::<Value>(bot, "/combat/cancel-target", &[], None)
                    .await
                {
                    Ok(body) => {
                        // The skills running in the background may have taken one again.
                        let summary = match body["target"]["name"].as_str() {
                            Some(name) => format!(
                                "Dropped the target, but {} is targeted again (`skills` `stop` \
                                 ends the skills running).",
                                name.trim()
                            ),
                            None => "Stopped attacking; no target.".into(),
                        };
                        answer(summary, body)
                    }
                    Err(e) => failed(&e),
                }
            }
        }
    }
}

#[tool_router(router = combat_router, vis = "pub(crate)")]
impl TuruMcp {
    /// Fight by hand, one press at a time: the action `bar`, `attack` one `monster` in your cell,
    /// `use_skill` in a `slot`, `cancel_target`. When nothing happened it says why (no target, no
    /// mana, not ready, dead). Each press counts against the changes a minute, so farm with
    /// `hunt`, or let `skills` `start` press them. `stop` doesn't end an attack: `cancel_target`
    /// or `exit_combat` does.
    #[tool]
    async fn combat(
        &self,
        Parameters(args): Parameters<CombatArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> CallToolResult {
        bounded(&ctx, self.combat_now(args)).await
    }
}
