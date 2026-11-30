//! Asking the user before a gated tool runs (docs/AQW_MCP_PROPOSAL.md, M6): through MCP
//! elicitation, a yes/no form showing what the call will do, whole.
//!
//! * **Protocol 2026-07-28** (Claude Code and `agy`, M0): servers send no requests, so the first
//!   call answers an `InputRequiredResult` with the question and a `requestState`; the client asks
//!   the user and calls again with the answer and that state. The state is the call itself (tool
//!   and arguments), so the answer is checked against the call it was given for, by whichever
//!   `turu-mcp` process gets the retry (clients restart it mid-session): a retry whose arguments
//!   changed is refused.
//! * **Older sessions** (`initialize`): an elicitation request, cancelled when the call is
//!   cancelled or nobody answers within [`LEGACY_WAIT`].
//!
//! Only an accepted form with `confirm: true` lets the call through. A decline, a cancel (what
//! headless clients answer), a missing or unreadable answer, a client that declared no form
//! elicitation, and a stale state are refusals: nobody there means no.
//!
//! The threat is the model, which is given the tools' arguments only: the answer and the state
//! are the client's (protocol fields the model doesn't write), and the question is composed here
//! from the arguments, never from text the model adds for the user.

use crate::server::refusal;
use rmcp::model::{
    CallToolResponse, ClientResult, ElicitRequest, ElicitRequestParams, InputRequest,
    InputRequests, InputRequiredResult, InputResponses, ProtocolVersion, ServerRequest,
};
use rmcp::service::{PeerRequestOptions, RequestContext, RoleServer};
use serde_json::{Value, json};
use std::time::Duration;

/// What a `requestState` of ours starts with.
const STATE: &str = "turu-confirm-v1:";
/// The key of the answer among the client's input responses.
const KEY: &str = "confirm";
/// How long an older session's question waits for the user.
pub const LEGACY_WAIT: Duration = Duration::from_secs(120);

/// Whether a gated call may go ahead.
pub(crate) enum Gate {
    /// The user confirmed it.
    Go,
    /// Answer this instead: the question (2026-07-28) or a refusal.
    Answer(Box<CallToolResponse>),
}

/// The call a confirmation is for: the tool and its arguments, as JSON with its keys sorted, so
/// the same call gives the same state in any process (whatever order `serde_json` keeps maps in).
pub(crate) fn call_of(tool: &str, args: &impl serde::Serialize) -> String {
    let args = serde_json::to_value(args).unwrap_or(Value::Null);
    sorted(json!({ "tool": tool, "args": args })).to_string()
}

fn sorted(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(entries.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn refused(summary: impl Into<String>) -> Gate {
    Gate::Answer(Box::new(
        refusal(summary.into(), Some("not_confirmed")).into(),
    ))
}

/// The yes/no form.
fn question(message: &str) -> ElicitRequestParams {
    ElicitRequestParams::FormElicitationParams {
        meta: None,
        message: message.into(),
        requested_schema: serde_json::from_value(json!({
            "type": "object",
            "properties": {
                "confirm": { "type": "boolean", "description": "Let the agent do this" }
            },
            "required": ["confirm"]
        }))
        .unwrap_or_else(|e| unreachable!("a fixed schema: {e}")),
    }
}

/// What the user answered: `None` for a yes, else why it's a no.
fn judged(answer: Option<&Value>) -> Option<&'static str> {
    let Some(answer) = answer else {
        return Some("the client sent no answer");
    };
    match (answer["action"].as_str(), answer["content"][KEY].as_bool()) {
        (Some("accept"), Some(true)) => None,
        (Some("accept"), Some(false)) => Some("the user said no"),
        (Some("accept"), None) => Some("the answer couldn't be read"),
        (Some("decline"), _) => Some("the user declined"),
        (Some("cancel"), _) => Some("the question was cancelled (nobody there to answer?)"),
        _ => Some("the answer couldn't be read"),
    }
}

/// Whether the client said it can show a form (an empty `elicitation` means form, as the spec
/// has it).
fn can_ask(ctx: &RequestContext<RoleServer>) -> bool {
    ctx.client_capabilities()
        .and_then(|c| c.elicitation)
        .is_some_and(|e| e.form.is_some() || e.url.is_none())
}

/// What a client sent back with a retry (2026-07-28): our state and the user's answer.
pub(crate) struct Retry {
    pub state: Option<String>,
    pub responses: Option<InputResponses>,
}

/// Asks the user to confirm `message` before the call `call` (from [`call_of`]) runs.
pub(crate) async fn ask(
    ctx: &RequestContext<RoleServer>,
    call: &str,
    message: &str,
    retry: Retry,
) -> Gate {
    let Retry { state, responses } = retry;
    let expected = format!("{STATE}{call}");
    let inline = ctx
        .protocol_version()
        .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
    if inline {
        return match state {
            None if !can_ask(ctx) => refused(
                "This tool needs the user's confirmation, and this client can't ask (it declared \
                 no form elicitation): Turu refuses it.",
            ),
            None => {
                let mut requests = InputRequests::new();
                requests.insert(
                    KEY.to_owned(),
                    InputRequest::Elicitation(ElicitRequest::new(question(message))),
                );
                Gate::Answer(Box::new(
                    InputRequiredResult::new(Some(requests), Some(expected)).into(),
                ))
            }
            Some(state) if state != expected => refused(
                "This confirmation was given for another call (its arguments changed): call the \
                 tool again to ask the user.",
            ),
            Some(_) => match judged(responses.as_ref().and_then(|r| r.get(KEY))) {
                None => Gate::Go,
                Some(why) => refused(format!("Not done: {why}.")),
            },
        };
    }
    if !can_ask(ctx) {
        return refused(
            "This tool needs the user's confirmation, and this client can't ask (it declared no \
             form elicitation): Turu refuses it.",
        );
    }
    legacy(ctx, message).await
}

/// An older session's elicitation request, cancelled with the call or after [`LEGACY_WAIT`].
async fn legacy(ctx: &RequestContext<RoleServer>, message: &str) -> Gate {
    let request = ServerRequest::ElicitRequest(ElicitRequest::new(question(message)));
    let mut handle = match ctx
        .peer
        .send_cancellable_request(request, PeerRequestOptions::no_options())
        .await
    {
        Ok(handle) => handle,
        Err(e) => return refused(format!("The user couldn't be asked: {e}.")),
    };
    enum Ended {
        Answered(Option<ClientResult>),
        Cancelled,
        TimedOut,
    }
    let ended = tokio::select! {
        answer = &mut handle.rx => Ended::Answered(answer.ok().and_then(Result::ok)),
        () = ctx.ct.cancelled() => Ended::Cancelled,
        () = tokio::time::sleep(LEGACY_WAIT) => Ended::TimedOut,
    };
    match ended {
        Ended::Answered(Some(ClientResult::ElicitResult(result))) => {
            let answer = serde_json::to_value(&result).ok();
            match judged(answer.as_ref()) {
                None => Gate::Go,
                Some(why) => refused(format!("Not done: {why}.")),
            }
        }
        Ended::Answered(_) => refused("Not done: the answer couldn't be read."),
        Ended::Cancelled => {
            let _ = handle
                .cancel(Some("the tool call was cancelled".into()))
                .await;
            refused("Not done: the call was cancelled.")
        }
        Ended::TimedOut => {
            let _ = handle.cancel(Some("nobody answered in time".into())).await;
            refused(format!(
                "Not done: nobody answered within {} s.",
                LEGACY_WAIT.as_secs()
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_accepted_yes_goes() {
        assert_eq!(
            judged(Some(
                &json!({ "action": "accept", "content": { "confirm": true } })
            )),
            None
        );
        for answer in [
            json!({ "action": "accept", "content": { "confirm": false } }),
            json!({ "action": "accept", "content": { "confirm": "true" } }),
            json!({ "action": "accept" }),
            json!({ "action": "decline" }),
            json!({ "action": "cancel" }),
            json!({ "action": "ACCEPT", "content": { "confirm": true } }),
            json!("yes"),
        ] {
            assert!(judged(Some(&answer)).is_some(), "{answer}");
        }
        assert!(judged(None).is_some());
    }

    #[test]
    fn a_call_is_the_same_whatever_the_order_it_was_built_in() {
        let a = call_of(
            "sell",
            &json!({ "item": "Questwalker Junk", "quantity": 2 }),
        );
        let b = call_of(
            "sell",
            &json!({ "quantity": 2, "item": "Questwalker Junk" }),
        );
        assert_eq!(a, b);
        assert_ne!(
            a,
            call_of(
                "sell",
                &json!({ "item": "Questwalker Junk", "quantity": 3 })
            )
        );
        assert_ne!(
            a,
            call_of(
                "discard",
                &json!({ "item": "Questwalker Junk", "quantity": 2 })
            )
        );
    }
}
