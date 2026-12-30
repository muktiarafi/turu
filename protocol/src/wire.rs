//! SmartFoxServer wire protocol builders, parser, and packet classifiers for AQW.

use crate::ProtocolError;
use serde_json::Value;

/// SmartFoxServer client token and zone used by AQW's live client.
pub const CLIENT_TOKEN: &str = "SPIDER#0001";
pub const ZONE: &str = "zone_master";
pub const API_VERSION: &str = "166";
/// Fallback client version used only when live SWF discovery and disk cache are unavailable.
pub const FALLBACK_CLIENT_VERSION: &str = "5.01";

/// A parsed SmartFoxServer frame.
#[derive(Debug, Clone, PartialEq)]
pub enum Packet {
    /// `<msg t='sys'><body action='...' r='...'>...</body></msg>`
    Sys {
        action: Option<String>,
        room: Option<i64>,
        raw: String,
    },
    /// `%xt%<cmd>%<room>%<args...>%`
    Xt {
        cmd: String,
        room: i64,
        args: Vec<String>,
        raw: String,
    },
    /// `{"t":"xt","b":{"r":...,"o":{...}}}`
    Json {
        cmd: Option<String>,
        room: Option<i64>,
        data: Value,
        raw: String,
    },
    /// Unrecognized or malformed frame.
    Bad { raw: String },
}

/// SmartFoxServer version check message (without trailing NUL). `rs='1'` says this client can
/// resume a dropped connection ([`crate::resume`]).
pub fn ver_chk() -> String {
    format!(
        "<msg t='sys'><body action='verChk' r='0'><ver v='{API_VERSION}' rs='1' /></body></msg>"
    )
}

/// Validates a field embedded inside XML CDATA (rejects `]]>`, NUL, and CR/LF).
fn validate_cdata_field(label: &str, value: &str) -> Result<(), ProtocolError> {
    if value.is_empty() {
        return Err(ProtocolError::Invalid(format!("{label} must not be empty")));
    }
    if value.contains("]]>") || value.bytes().any(|b| b == 0 || b == b'\r' || b == b'\n') {
        return Err(ProtocolError::Invalid(format!(
            "{label} contains forbidden characters"
        )));
    }
    Ok(())
}

/// SmartFoxServer XML login message (without trailing NUL).
pub fn login_msg(
    username: &str,
    token: &str,
    client_version: &str,
) -> Result<String, ProtocolError> {
    validate_cdata_field("username", username)?;
    validate_cdata_field("token", token)?;
    validate_cdata_field("client_version", client_version)?;
    if username.contains('~') || client_version.contains('~') {
        return Err(ProtocolError::Invalid(
            "username and client_version must not contain '~'".into(),
        ));
    }
    Ok(format!(
        "<msg t='sys'><body action='login' r='0'><login z='{ZONE}'>\
         <nick><![CDATA[{CLIENT_TOKEN}~{username}~{client_version}]]></nick>\
         <pword><![CDATA[{token}]]></pword></login></body></msg>"
    ))
}

/// Builds an AQW `%xt%zm%<cmd>%<room>%<args...>%` packet (without trailing NUL).
///
/// As in `SmartFoxClient.sendXtMessage`, `[]` ends at the room (`%1%`), while one empty argument
/// is still an argument (`%1%%`).
pub fn xt(cmd: &str, args: &[&str], room: i64) -> String {
    let mut packet = format!("%xt%zm%{cmd}%{room}%");
    for arg in args {
        packet.push_str(arg);
        packet.push('%');
    }
    packet
}

/// Parses a SmartFoxServer message (inflating AQW 5.0 `'Z'`-compressed frames via
/// [`turu_bot::capture::unpack`] first).
pub fn parse(raw: &str) -> Packet {
    let unpacked = turu_bot::capture::unpack(raw);
    let msg = unpacked.as_deref().unwrap_or(raw);
    if msg.starts_with('{') {
        return match serde_json::from_str::<Value>(msg) {
            Ok(root) => {
                let room = root
                    .get("b")
                    .and_then(|b| b.get("r"))
                    .and_then(Value::as_i64);
                let data = root
                    .get("b")
                    .and_then(|b| b.get("o"))
                    .cloned()
                    .unwrap_or(root);
                let cmd = data.get("cmd").and_then(Value::as_str).map(str::to_owned);
                Packet::Json {
                    cmd,
                    room,
                    data,
                    raw: msg.to_owned(),
                }
            }
            Err(_) => Packet::Bad {
                raw: msg.to_owned(),
            },
        };
    }
    if msg.starts_with('%') && msg.len() >= 2 {
        let trimmed = msg.strip_prefix('%').unwrap_or(msg);
        let trimmed = trimmed.strip_suffix('%').unwrap_or(trimmed);
        let mut parts = trimmed.split('%');
        if parts.next() != Some("xt") {
            return Packet::Bad {
                raw: msg.to_owned(),
            };
        }
        let Some(cmd) = parts.next().filter(|s| !s.is_empty()) else {
            return Packet::Bad {
                raw: msg.to_owned(),
            };
        };
        let room = parts
            .next()
            .and_then(|r| r.parse::<i64>().ok())
            .unwrap_or(-1);
        let args = parts.map(str::to_owned).collect();
        return Packet::Xt {
            cmd: cmd.to_owned(),
            room,
            args,
            raw: msg.to_owned(),
        };
    }
    if msg.starts_with('<') {
        let action = extract_xml_attr(msg, "action");
        let room = extract_xml_attr(msg, "r").and_then(|r| r.parse::<i64>().ok());
        return Packet::Sys {
            action,
            room,
            raw: msg.to_owned(),
        };
    }
    Packet::Bad {
        raw: msg.to_owned(),
    }
}

/// Extracts `attr='...'` or `attr="..."` from a small SmartFox XML `<msg>` frame.
fn extract_xml_attr(xml: &str, attr: &str) -> Option<String> {
    let bytes = xml.as_bytes();
    let needle = attr.as_bytes();
    let mut i = 0;
    while i + needle.len() + 2 < bytes.len() {
        if &bytes[i..i + needle.len()] == needle
            && (i == 0 || bytes[i - 1].is_ascii_whitespace())
            && bytes[i + needle.len()] == b'='
        {
            let quote = bytes[i + needle.len() + 1];
            if quote == b'\'' || quote == b'"' {
                let start = i + needle.len() + 2;
                if let Some(rel_end) = bytes[start..].iter().position(|&b| b == quote) {
                    return Some(xml[start..start + rel_end].to_owned());
                }
            }
        }
        i += 1;
    }
    None
}

/// Whether a server warning/notice text indicates rate limiting ("Please slow down").
pub fn is_slow_down(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("slow down") || lower.contains("too soon")
}

/// Extracts the `%xt%zm%<cmd>%...` command name from an outbound packet.
pub fn outbound_cmd(msg: &str) -> Option<&str> {
    let rest = msg.strip_prefix("%xt%zm%")?;
    rest.split('%').next().filter(|s| !s.is_empty())
}

/// Requests the server always answers (used by the liveness watchdog).
pub fn expects_reply(msg: &str) -> bool {
    let Some(cmd) = outbound_cmd(msg) else {
        return false;
    };
    if cmd == "cmd" {
        // `%xt%zm%cmd%<room>%tfer%...`
        return msg.split('%').nth(5) == Some("tfer");
    }
    matches!(
        cmd,
        "getQuests"
            | "acceptQuest"
            | "loadShop"
            | "loadBank"
            | "retrieveUserData"
            | "tryQuestComplete"
            | "loadHairShop"
            | "buyItem"
            | "sellItem"
            | "bankFromInv"
            | "bankToInv"
    )
}

/// Outbound actions for which AQW's client clears its AFK flag (`World.afkPostpone`).
pub fn is_afk_action(msg: &str) -> bool {
    let Some(cmd) = outbound_cmd(msg) else {
        return false;
    };
    if cmd == "cmd" {
        return msg.split('%').nth(5) == Some("tfer");
    }
    matches!(
        cmd,
        "gar" | "moveToCell" | "restRequest" | "resPlayerTimed" | "aggroMon" | "mv"
    )
}

/// Whether an outbound packet is a consumable/scroll cast (`gar` with `i1>`, e.g. taunt scrolls),
/// which takes priority over queued attacks.
pub fn is_priority_scroll(msg: &str) -> bool {
    let Some(rest) = msg.strip_prefix("%xt%zm%gar%") else {
        return false;
    };
    // `%xt%zm%gar%<room>%<actId>%i1>...%`
    let mut parts = rest.split('%');
    let _room = parts.next();
    let _act_id = parts.next();
    parts.next().is_some_and(|spec| spec.starts_with("i1>"))
}

/// Whether an outbound packet is a movement command (`mv`), which takes priority and supersedes
/// stale queued walks.
pub fn is_walk(msg: &str) -> bool {
    msg.starts_with("%xt%zm%mv%")
}

/// Whether an outbound packet is an `aggroMon` pull.
pub fn is_aggro(msg: &str) -> bool {
    msg.starts_with("%xt%zm%aggroMon%")
}

/// Packets dropped first if the outbound queue ever reaches its cap.
pub fn is_queue_filler(msg: &str) -> bool {
    is_aggro(msg) || is_walk(msg)
}

/// Parses `afk:true` / `afk:false` from a `uotls` CSV payload (`"k:v,k:v"`).
pub fn parse_uotls_afk(csv: &str) -> Option<bool> {
    for pair in csv.split(',') {
        if let Some((k, v)) = pair.split_once(':')
            && k == "afk"
        {
            return match v {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            };
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_and_validates_wire_messages() {
        assert_eq!(
            ver_chk(),
            "<msg t='sys'><body action='verChk' r='0'><ver v='166' rs='1' /></body></msg>"
        );
        assert_eq!(
            login_msg("Questwalker", "tok123", "5.01").unwrap(),
            "<msg t='sys'><body action='login' r='0'><login z='zone_master'>\
             <nick><![CDATA[SPIDER#0001~Questwalker~5.01]]></nick>\
             <pword><![CDATA[tok123]]></pword></login></body></msg>"
        );
        assert!(login_msg("bad]]>name", "tok", "5.01").is_err());
        assert!(login_msg("bad~name", "tok", "5.01").is_err());
        assert!(login_msg("user", "tok\0x", "5.01").is_err());
        assert!(matches!(parse("%xt%"), Packet::Bad { .. }));
        assert!(matches!(parse("%xt%%"), Packet::Bad { .. }));
        // Both as AQW's client sends them.
        assert_eq!(xt("firstJoin", &[], 1), "%xt%zm%firstJoin%1%");
        assert_eq!(xt("restRequest", &[""], 1), "%xt%zm%restRequest%1%%");
        assert_eq!(
            xt("moveToCell", &["r2", "Left"], 42),
            "%xt%zm%moveToCell%42%r2%Left%"
        );
    }

    #[test]
    fn parses_sys_xt_json_and_compressed_frames() {
        assert_eq!(
            parse("<msg t='sys'><body action='joinOK' r='7'></body></msg>"),
            Packet::Sys {
                action: Some("joinOK".into()),
                room: Some(7),
                raw: "<msg t='sys'><body action='joinOK' r='7'></body></msg>".into(),
            }
        );
        assert_eq!(
            parse("%xt%loginResponse%-1%true%12345%Questwalker%"),
            Packet::Xt {
                cmd: "loginResponse".into(),
                room: -1,
                args: vec!["true".into(), "12345".into(), "Questwalker".into()],
                raw: "%xt%loginResponse%-1%true%12345%Questwalker%".into(),
            }
        );
        let raw_json = r#"{"t":"xt","b":{"r":5,"o":{"cmd":"moveToArea","strMapName":"battleon"}}}"#;
        let compressed = String::from_utf8(turu_bot::capture::pack(raw_json)).unwrap();
        match parse(&compressed) {
            Packet::Json {
                cmd, room, data, ..
            } => {
                assert_eq!(cmd.as_deref(), Some("moveToArea"));
                assert_eq!(room, Some(5));
                assert_eq!(data["strMapName"], "battleon");
            }
            other => panic!("expected Json, got {other:?}"),
        }
    }

    #[test]
    fn classifies_outbound_packets() {
        assert!(is_priority_scroll("%xt%zm%gar%1%5%i1>m:1%wvz%"));
        assert!(!is_priority_scroll("%xt%zm%gar%1%5%a1>m:1%wvz%"));
        assert!(is_walk("%xt%zm%mv%1%100%200%8%"));
        assert!(is_aggro("%xt%zm%aggroMon%1%3%"));
        assert!(expects_reply("%xt%zm%cmd%1%tfer%Questwalker%battleon-1%"));
        assert!(expects_reply("%xt%zm%retrieveUserData%1%42%"));
        assert!(!expects_reply("%xt%zm%gar%1%5%a1>m:1%wvz%"));
        assert!(is_afk_action("%xt%zm%gar%1%5%a1>m:1%wvz%"));
        assert!(is_afk_action("%xt%zm%cmd%1%tfer%Questwalker%battleon-1%"));
        assert_eq!(parse_uotls_afk("intHP:500,afk:true,intMP:100"), Some(true));
        assert_eq!(parse_uotls_afk("afk:false"), Some(false));
        assert_eq!(parse_uotls_afk("intHP:500"), None);
    }
}
