//! HTTPS authentication, server list, and live `vParam` discovery from `Game*.swf`.

use crate::ProtocolError;
use crate::wire::FALLBACK_CLIENT_VERSION;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swf::avm2::read::Reader;
use swf::avm2::types::{AbcFile, ConstantPool, DefaultValue, Multiname, Op, Trait, TraitKind};

pub const DEFAULT_BASE_URL: &str = "https://game.aq.com";
const REFERER: &str = "https://game.aq.com/game/gamefiles/";
const REQUESTED_WITH: &str = "ShockwaveFlash/32.0.0.371";
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// Shorter than `bot::api::servers::wait_for_server_list`'s default 15 s timeout so a stalled
/// login HTTP request usually fails inside the current attempt; lower user-configured
/// `login_timeout` values are additionally protected by `login_gen` invalidation in
/// `LiveDriver::on_reset_connection`.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(12);
const SWF_TIMEOUT: Duration = Duration::from_secs(60);
/// Hard cap on downloaded `Game*.swf` size (32 MiB).
const MAX_SWF_DOWNLOAD_BYTES: usize = 32 * 1024 * 1024;
/// Hard cap on uncompressed SWF length declared in the header (64 MiB).
const MAX_SWF_UNCOMPRESSED_BYTES: u32 = 64 * 1024 * 1024;

/// A server entry returned by `api/login/now` or `api/data/servers`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServerEntry {
    #[serde(rename = "sName")]
    pub name: String,
    #[serde(rename = "sIP")]
    pub ip: String,
    #[serde(rename = "iPort", deserialize_with = "de_u16")]
    pub port: u16,
    #[serde(rename = "bOnline", default, deserialize_with = "de_bool_flag")]
    pub online: bool,
    #[serde(rename = "iCount", default, deserialize_with = "de_i64")]
    pub count: i64,
    #[serde(rename = "iMax", default, deserialize_with = "de_i64")]
    pub max: i64,
    #[serde(rename = "bUpg", default, deserialize_with = "de_bool_flag")]
    pub upgrade: bool,
    #[serde(rename = "iLevel", default, deserialize_with = "de_i64")]
    pub min_level: i64,
    #[serde(rename = "accessLevel", default, deserialize_with = "de_i64")]
    pub access_level: i64,
}

/// Successful response from `POST /game/api/login/now`.
#[derive(Clone, PartialEq)]
pub struct LoginInfo {
    pub token: String,
    pub username: String,
    pub user_id: i64,
    pub level: i64,
    pub upgrade_days: i64,
    pub servers: Vec<ServerEntry>,
    /// Raw JSON `login` object for `objLogin` / `loginInfo` projection.
    pub raw_login: Value,
}

impl std::fmt::Debug for LoginInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginInfo")
            .field("token", &"<redacted>")
            .field("username", &self.username)
            .field("user_id", &self.user_id)
            .field("level", &self.level)
            .field("upgrade_days", &self.upgrade_days)
            .field("servers", &self.servers)
            .field("raw_login", &"<redacted>")
            .finish()
    }
}

/// Cached `vParam` version saved in `<data>/protocol-version.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedVersion {
    s_file: String,
    client_version: String,
}

/// Builds a `reqwest::Client` configured with AQW's expected browser `User-Agent`.
pub fn http_client() -> Result<reqwest::Client, ProtocolError> {
    http_client_with_proxy(None)
}

/// Builds a `reqwest::Client` configured with AQW's expected browser `User-Agent` and an optional
/// fail-closed outbound proxy.
pub fn http_client_with_proxy(
    proxy: Option<&crate::proxy::ProxyConfig>,
) -> Result<reqwest::Client, ProtocolError> {
    let mut builder = reqwest::Client::builder()
        .user_agent(turu_bot::GAME_USER_AGENT)
        .timeout(HTTP_TIMEOUT);
    if let Some(cfg) = proxy {
        builder = cfg.apply_reqwest(builder)?;
    }
    Ok(builder.build()?)
}

/// Logs in via `POST <base_url>/game/api/login/now?ran=<rand>` using `application/x-www-form-urlencoded`
/// (matching Flash's `URLVariables`).
pub async fn login(
    client: &reqwest::Client,
    base_url: &str,
    username: &str,
    password: &str,
) -> Result<LoginInfo, ProtocolError> {
    let base = base_url.trim_end_matches('/');
    let ran: f64 = rand::random();
    let url = format!("{base}/game/api/login/now?ran={ran}");
    let resp = client
        .post(&url)
        .header("Referer", REFERER)
        .header("X-Requested-With", REQUESTED_WITH)
        .timeout(LOGIN_TIMEOUT)
        .form(&[("user", username), ("pass", password), ("option", "1")])
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(ProtocolError::LoginFailed(format!(
            "HTTP {status}: {}",
            snippet(&body)
        )));
    }
    let root: Value = serde_json::from_str(&body).map_err(|e| {
        ProtocolError::LoginFailed(format!(
            "HTTP {status}: invalid JSON ({e}): {}",
            snippet(&body)
        ))
    })?;
    let login_obj = root.get("login").unwrap_or(&root);
    let success = value_as_i64(login_obj.get("bSuccess")).unwrap_or(0) == 1;
    if !success {
        let msg = login_obj
            .get("sMsg")
            .or_else(|| login_obj.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("unknown reason");
        return Err(ProtocolError::LoginFailed(msg.to_owned()));
    }
    let token = login_obj
        .get("sToken")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ProtocolError::LoginFailed("missing sToken in login response".into()))?
        .to_owned();
    let resolved_user = login_obj
        .get("unm")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(username)
        .to_owned();
    let servers = parse_server_list(root.get("servers").or_else(|| login_obj.get("servers")));
    Ok(LoginInfo {
        token,
        username: resolved_user,
        user_id: value_as_i64(login_obj.get("userid")).unwrap_or(0),
        level: value_as_i64(login_obj.get("iLevel")).unwrap_or(1),
        upgrade_days: value_as_i64(login_obj.get("iUpgDays")).unwrap_or(-1),
        servers,
        raw_login: login_obj.clone(),
    })
}

/// Fetches the character's bank items via AQW 5.0's HTTPS endpoint
/// `POST <base_url>/game/api/char/bank?v=<rand>`.
pub async fn fetch_bank(
    client: &reqwest::Client,
    base_url: &str,
    char_id: i64,
    token: &str,
) -> Result<Vec<Value>, ProtocolError> {
    if char_id <= 0 || token.is_empty() {
        return Err(ProtocolError::Invalid(
            "missing CharID or sToken for api/char/bank".into(),
        ));
    }
    let base = base_url.trim_end_matches('/');
    let ran: f64 = rand::random();
    let url = format!("{base}/game/api/char/bank?v={ran}");
    let resp = client
        .post(&url)
        .header("Referer", REFERER)
        .header("X-Requested-With", REQUESTED_WITH)
        .header("ccid", char_id.to_string())
        .header("token", token)
        .form(&[("layout", r#"{"cat":"all"}"#)])
        .send()
        .await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(ProtocolError::HttpStatus {
            status: status.as_u16(),
            body: snippet(&body),
        });
    }
    let parsed: Value = serde_json::from_str(&body)?;
    if let Some(arr) = parsed.as_array() {
        Ok(arr.clone())
    } else if let Some(arr) = parsed.get("items").and_then(Value::as_array) {
        Ok(arr.clone())
    } else {
        Err(ProtocolError::Invalid(format!(
            "unexpected api/char/bank shape: {}",
            snippet(&body)
        )))
    }
}

/// Fetches the public server list from `GET <base_url>/game/api/data/servers`.
pub async fn fetch_servers(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<Vec<ServerEntry>, ProtocolError> {
    let base = base_url.trim_end_matches('/');
    let url = format!("{base}/game/api/data/servers");
    let resp = client.get(&url).header("Referer", REFERER).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(ProtocolError::HttpStatus {
            status: status.as_u16(),
            body: snippet(&body),
        });
    }
    let val: Value = serde_json::from_str(&body)?;
    Ok(parse_server_list(Some(&val)))
}

/// Fetches `sFile` (e.g. `Game4000r1.swf`) from `GET <base_url>/game/api/data/gameversion`.
pub async fn fetch_gameversion(
    client: &reqwest::Client,
    base_url: &str,
) -> Result<String, ProtocolError> {
    let base = base_url.trim_end_matches('/');
    let url = format!("{base}/game/api/data/gameversion");
    let resp = client.get(&url).header("Referer", REFERER).send().await?;
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        return Err(ProtocolError::HttpStatus {
            status: status.as_u16(),
            body: snippet(&body),
        });
    }
    let val: Value = serde_json::from_str(&body)?;
    let s_file = val
        .get("sFile")
        .and_then(Value::as_str)
        .ok_or_else(|| ProtocolError::Invalid("gameversion response missing sFile".into()))?;
    if !is_valid_swf_filename(s_file) {
        return Err(ProtocolError::Invalid(format!(
            "unexpected sFile in gameversion: {s_file:?}"
        )));
    }
    Ok(s_file.to_owned())
}

/// Resolves the live AQW client `vParam` version:
/// 1. Queries `api/data/gameversion` for `sFile`.
/// 2. If `data_dir/protocol-version.json` already matches `sFile`, returns the cached version.
/// 3. Otherwise downloads `<base_url>/game/gamefiles/<sFile>` (bounded to 32 MiB), extracts
///    `vParam` on a blocking thread via [`extract_vparam_from_swf`], and persists the cache.
/// 4. Falls back to the validated cached version or [`FALLBACK_CLIENT_VERSION`] on error.
pub async fn resolve_vparam(
    client: &reqwest::Client,
    base_url: &str,
    data_dir: Option<&Path>,
) -> String {
    let cached = match data_dir.map(Path::to_path_buf) {
        Some(dir) => tokio::task::spawn_blocking(move || load_cached_vparam(&dir))
            .await
            .ok()
            .flatten(),
        None => None,
    };
    let s_file = match fetch_gameversion(client, base_url).await {
        Ok(f) => f,
        Err(e) => {
            tracing::warn!("protocol: couldn't fetch gameversion ({e}); using fallback vParam");
            return cached
                .map(|c| c.client_version)
                .unwrap_or_else(|| FALLBACK_CLIENT_VERSION.to_owned());
        }
    };
    if let Some(ref c) = cached
        && c.s_file == s_file
    {
        return c.client_version.clone();
    }
    let base = base_url.trim_end_matches('/');
    let swf_url = format!("{base}/game/gamefiles/{s_file}");
    match download_bounded(client, &swf_url, MAX_SWF_DOWNLOAD_BYTES).await {
        Ok(bytes) => {
            let s_file_owned = s_file.clone();
            let dir_owned = data_dir.map(Path::to_path_buf);
            let extracted = tokio::task::spawn_blocking(move || {
                let version = extract_vparam_from_swf(&bytes)?;
                if let Some(dir) = dir_owned {
                    save_cached_vparam(&dir, &s_file_owned, &version);
                }
                Some(version)
            })
            .await
            .ok()
            .flatten();
            if let Some(version) = extracted {
                return version;
            }
            tracing::warn!("protocol: vParam not found in {s_file}; using fallback");
        }
        Err(e) => tracing::warn!("protocol: couldn't download {s_file} ({e}); using fallback"),
    }
    cached
        .map(|c| c.client_version)
        .unwrap_or_else(|| FALLBACK_CLIENT_VERSION.to_owned())
}

async fn download_bounded(
    client: &reqwest::Client,
    url: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, ProtocolError> {
    let mut resp = client
        .get(url)
        .header("Referer", REFERER)
        .timeout(SWF_TIMEOUT)
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        return Err(ProtocolError::HttpStatus {
            status: status.as_u16(),
            body: String::new(),
        });
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes as u64
    {
        return Err(ProtocolError::Invalid(format!(
            "SWF exceeds {max_bytes} byte limit ({len} bytes)"
        )));
    }
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await? {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(ProtocolError::Invalid(format!(
                "SWF exceeded {max_bytes} byte limit"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// Validates that `s_file` is a plain SWF filename (`[A-Za-z0-9._-]+.swf`, no path traversal).
pub fn is_valid_swf_filename(s_file: &str) -> bool {
    !s_file.is_empty()
        && s_file.len() <= 128
        && s_file.ends_with(".swf")
        && !s_file.contains("..")
        && s_file
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Validates that `s` looks like an AQW `vParam` version (`<digits>.<digits>`, e.g. `"5.01"`).
pub fn is_valid_vparam(s: &str) -> bool {
    if s.len() > 16 {
        return false;
    }
    let Some((major, minor)) = s.split_once('.') else {
        return false;
    };
    !major.is_empty()
        && !minor.is_empty()
        && major.bytes().all(|b| b.is_ascii_digit())
        && minor.bytes().all(|b| b.is_ascii_digit())
}

/// Extracts `Game.vParam` (e.g. `"5.01"`) from a `Game*.swf` binary (`FWS`, `CWS`, or `ZWS`/LZMA)
/// without executing Flash:
///
/// 1. Checks ABC `TraitKind::Slot` / `TraitKind::Const` default string values named `vParam`.
/// 2. Falls back to streaming ABC method bodies (`cinit`/`iinit`) for `PushString` followed by
///    `SetProperty` / `InitProperty` on `vParam` (ignoring `DebugLine` / `CoerceS`).
pub fn extract_vparam_from_swf(swf_bytes: &[u8]) -> Option<String> {
    if swf_bytes.len() < 8 {
        return None;
    }
    let uncompressed_len = u32::from_le_bytes(swf_bytes[4..8].try_into().ok()?);
    if uncompressed_len > MAX_SWF_UNCOMPRESSED_BYTES {
        tracing::warn!("protocol: rejecting SWF with {uncompressed_len} byte uncompressed header");
        return None;
    }
    let buf = swf::decompress_swf(swf_bytes).ok()?;
    let parsed = swf::parse_swf(&buf).ok()?;
    for tag in &parsed.tags {
        let abc = match tag {
            swf::Tag::DoAbc(data) => *data,
            swf::Tag::DoAbc2(do_abc) => do_abc.data,
            _ => continue,
        };
        let Ok(file) = Reader::new(abc).read() else {
            continue;
        };
        if let Some(v) = vparam_from_abc(&file) {
            return Some(v);
        }
    }
    None
}

fn vparam_from_abc(file: &AbcFile) -> Option<String> {
    let pool = &file.constant_pool;
    // Pass 1: Slot / Const traits with a default string value.
    let trait_lists = file
        .classes
        .iter()
        .map(|c| c.traits.as_slice())
        .chain(file.instances.iter().map(|i| i.traits.as_slice()))
        .chain(file.scripts.iter().map(|s| s.traits.as_slice()));
    for traits in trait_lists {
        if let Some(v) = vparam_from_traits(pool, traits) {
            return Some(v);
        }
    }
    // Pass 2: Stream bytecode looking for PushString -> [DebugLine/CoerceS] -> SetProperty/InitProperty.
    for body in &file.method_bodies {
        let mut reader = Reader::new(&body.code);
        let mut last_string: Option<u32> = None;
        while let Ok(op) = reader.read_op() {
            match op {
                Op::PushString { value } => last_string = Some(value.0),
                Op::DebugLine { .. } | Op::CoerceS => {}
                Op::SetProperty { index } | Op::InitProperty { index } => {
                    if let Some(str_idx) = last_string.take()
                        && multiname_eq(pool, index.0, "vParam")
                        && let Some(s) = pool_string(pool, str_idx)
                        && is_valid_vparam(&s)
                    {
                        return Some(s);
                    }
                }
                _ => last_string = None,
            }
        }
    }
    None
}

fn vparam_from_traits(pool: &ConstantPool, traits: &[Trait]) -> Option<String> {
    for tr in traits {
        if !multiname_eq(pool, tr.name.0, "vParam") {
            continue;
        }
        let default = match &tr.kind {
            TraitKind::Slot { value, .. } | TraitKind::Const { value, .. } => value.as_ref(),
            _ => None,
        };
        if let Some(DefaultValue::String(idx)) = default
            && let Some(s) = pool_string(pool, idx.0)
            && is_valid_vparam(&s)
        {
            return Some(s);
        }
    }
    None
}

fn pool_string(pool: &ConstantPool, index: u32) -> Option<String> {
    pool.strings
        .get((index as usize).checked_sub(1)?)
        .map(|b| String::from_utf8_lossy(b).into_owned())
}

fn multiname_eq(pool: &ConstantPool, index: u32, wanted: &str) -> bool {
    let Some(idx) = (index as usize).checked_sub(1) else {
        return false;
    };
    let Some(mn) = pool.multinames.get(idx) else {
        return false;
    };
    let name_idx = match mn {
        Multiname::QName { name, .. }
        | Multiname::QNameA { name, .. }
        | Multiname::RTQName { name }
        | Multiname::RTQNameA { name }
        | Multiname::Multiname { name, .. }
        | Multiname::MultinameA { name, .. } => name.0,
        _ => return false,
    };
    pool_string(pool, name_idx).is_some_and(|s| s == wanted)
}

fn parse_server_list(val: Option<&Value>) -> Vec<ServerEntry> {
    let Some(Value::Array(items)) = val else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        match serde_json::from_value::<ServerEntry>(item.clone()) {
            Ok(entry) => out.push(entry),
            Err(e) => tracing::warn!("protocol: skipping malformed server entry ({e})"),
        }
    }
    out
}

fn snippet(body: &str) -> String {
    body.chars().take(200).collect()
}

fn cache_path(data_dir: &Path) -> PathBuf {
    data_dir.join("protocol-version.json")
}

fn load_cached_vparam(data_dir: &Path) -> Option<CachedVersion> {
    let text = std::fs::read_to_string(cache_path(data_dir)).ok()?;
    let cached: CachedVersion = serde_json::from_str(&text).ok()?;
    if !is_valid_vparam(&cached.client_version) || !is_valid_swf_filename(&cached.s_file) {
        return None;
    }
    Some(cached)
}

fn save_cached_vparam(data_dir: &Path, s_file: &str, version: &str) {
    let path = cache_path(data_dir);
    let nonce: u64 = rand::random();
    let tmp = data_dir.join(format!(
        "protocol-version.{}.{nonce:016x}.tmp",
        std::process::id()
    ));
    let payload = CachedVersion {
        s_file: s_file.to_owned(),
        client_version: version.to_owned(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&payload)
        && std::fs::create_dir_all(data_dir).is_ok()
        && std::fs::write(&tmp, json).is_ok()
        && std::fs::rename(&tmp, &path).is_err()
    {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn value_as_i64(val: Option<&Value>) -> Option<i64> {
    match val? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse::<i64>().ok(),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

fn de_i64<'de, D: serde::Deserializer<'de>>(d: D) -> Result<i64, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(value_as_i64(Some(&v)).unwrap_or(0))
}

fn de_u16<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
    let v = Value::deserialize(d)?;
    let port = value_as_i64(Some(&v))
        .and_then(|n| u16::try_from(n).ok())
        .filter(|&p| p > 0)
        .ok_or_else(|| serde::de::Error::custom(format!("invalid server port: {v}")))?;
    Ok(port)
}

fn de_bool_flag<'de, D: serde::Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    let v = Value::deserialize(d)?;
    Ok(match v {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use swf::avm2::types::*;

    fn swf_with_abc(file: AbcFile, compression: swf::Compression, do_abc2: bool) -> Vec<u8> {
        let mut abc_bytes = Vec::new();
        swf::avm2::write::Writer::new(&mut abc_bytes)
            .write(file)
            .unwrap();
        let tags = if do_abc2 {
            vec![swf::Tag::DoAbc2(swf::DoAbc2 {
                flags: swf::DoAbc2Flag::LAZY_INITIALIZE,
                name: swf::SwfStr::from_utf8_str("frame1"),
                data: &abc_bytes,
            })]
        } else {
            vec![swf::Tag::DoAbc(&abc_bytes)]
        };
        let header = swf::Header {
            compression,
            ..swf::Header::default_with_swf_version(14)
        };
        let mut out = Vec::new();
        swf::write_swf(&header, &tags, &mut out).unwrap();
        out
    }

    fn base_abc(strings: &[&str]) -> AbcFile {
        let mut pool_strings = vec![b"".to_vec()];
        pool_strings.extend(strings.iter().map(|s| s.as_bytes().to_vec()));
        AbcFile {
            major_version: 46,
            minor_version: 16,
            constant_pool: ConstantPool {
                ints: vec![],
                uints: vec![],
                doubles: vec![],
                strings: pool_strings,
                namespaces: vec![Namespace::Package(Index::new(1))],
                namespace_sets: vec![],
                multinames: (0..strings.len())
                    .map(|i| Multiname::QName {
                        namespace: Index::new(1),
                        name: Index::new(i as u32 + 2),
                    })
                    .collect(),
            },
            methods: vec![Method {
                name: Index::new(0),
                params: vec![],
                return_type: Index::new(0),
                flags: MethodFlags::empty(),
                body: None,
            }],
            metadata: vec![],
            instances: vec![],
            classes: vec![],
            scripts: vec![],
            method_bodies: vec![],
        }
    }

    #[test]
    fn extracts_vparam_from_slot_trait_in_zlib_and_lzma_swfs() {
        let mut file = base_abc(&["vParam", "5.01"]);
        file.instances.push(Instance {
            name: Index::new(1),
            super_name: Index::new(0),
            protected_namespace: None,
            interfaces: vec![],
            init_method: Index::new(0),
            traits: vec![],
            is_sealed: false,
            is_final: false,
            is_interface: false,
        });
        file.classes.push(Class {
            init_method: Index::new(0),
            traits: vec![Trait {
                name: Index::new(1), // vParam
                kind: TraitKind::Slot {
                    slot_id: 1,
                    type_name: Index::new(0),
                    value: Some(DefaultValue::String(Index::new(3))), // "5.01"
                },
                metadata: vec![],
                is_final: false,
                is_override: false,
            }],
        });
        for compression in [
            swf::Compression::None,
            swf::Compression::Zlib,
            swf::Compression::Lzma,
        ] {
            let swf = swf_with_abc(file.clone(), compression, false);
            assert_eq!(extract_vparam_from_swf(&swf).as_deref(), Some("5.01"));
        }
    }

    #[test]
    fn extracts_vparam_from_doabc2_initproperty_with_coerce_and_debug_line() {
        let mut file = base_abc(&["vParam", "5.12"]);
        let mut code = Vec::new();
        let mut w = swf::avm2::write::Writer::new(&mut code);
        w.write_op(&Op::PushString {
            value: Index::new(3), // "5.12"
        })
        .unwrap();
        w.write_op(&Op::CoerceS).unwrap();
        w.write_op(&Op::DebugLine { line_num: 42 }).unwrap();
        w.write_op(&Op::InitProperty {
            index: Index::new(1), // vParam
        })
        .unwrap();
        w.write_op(&Op::ReturnVoid).unwrap();
        file.method_bodies.push(MethodBody {
            method: Index::new(0),
            max_stack: 2,
            num_locals: 1,
            init_scope_depth: 0,
            max_scope_depth: 1,
            code,
            exceptions: vec![],
            traits: vec![],
        });
        let swf = swf_with_abc(file, swf::Compression::Zlib, true);
        assert_eq!(extract_vparam_from_swf(&swf).as_deref(), Some("5.12"));
    }

    #[test]
    fn rejects_invalid_vparam_filenames_malformed_swfs_and_bad_ports() {
        assert!(is_valid_vparam("5.01"));
        assert!(is_valid_vparam("4.372"));
        assert!(!is_valid_vparam(""));
        assert!(!is_valid_vparam("5"));
        assert!(!is_valid_vparam("5.0.1"));
        assert!(!is_valid_vparam("5.01a"));

        assert!(is_valid_swf_filename("Game4000r1.swf"));
        assert!(!is_valid_swf_filename("../evil.swf"));
        assert!(!is_valid_swf_filename("dir/Game.swf"));
        assert!(!is_valid_swf_filename("Game.swf?x=1"));
        assert!(!is_valid_swf_filename("Game.txt"));

        assert!(extract_vparam_from_swf(b"not a swf").is_none());
        // Oversize uncompressed header (100 MiB) rejected before decompression.
        let mut bomb = *b"CWS\x0e\x00\x00\x00\x00";
        bomb[4..8].copy_from_slice(&(100u32 * 1024 * 1024).to_le_bytes());
        assert!(extract_vparam_from_swf(&bomb).is_none());

        // ServerEntry rejects port 0 or non-numeric port, while parse_server_list keeps valid ones.
        let raw = serde_json::json!([
            {"sName": "Twig", "sIP": "127.0.0.1", "iPort": "5588", "bOnline": 1, "iCount": 10, "iMax": 1500},
            {"sName": "Broken", "sIP": "127.0.0.1", "iPort": 0, "bOnline": 1},
            {"sName": "AlsoBroken", "sIP": "127.0.0.1", "iPort": "abc", "bOnline": 1}
        ]);
        let parsed = parse_server_list(Some(&raw));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "Twig");
        assert_eq!(parsed[0].port, 5588);
    }

    #[test]
    fn cache_rejects_corrupted_version_and_round_trips_valid() {
        let dir = tempfile::tempdir().unwrap();
        save_cached_vparam(dir.path(), "Game4000r1.swf", "5.01");
        let loaded = load_cached_vparam(dir.path()).expect("valid cache");
        assert_eq!(loaded.s_file, "Game4000r1.swf");
        assert_eq!(loaded.client_version, "5.01");

        std::fs::write(
            cache_path(dir.path()),
            r#"{"s_file":"Game4000r1.swf","client_version":"bad]]>"}"#,
        )
        .unwrap();
        assert!(load_cached_vparam(dir.path()).is_none());
    }

    #[test]
    fn login_info_debug_redacts_token_and_raw_login() {
        let info = LoginInfo {
            token: "super-secret-token".into(),
            username: "Questwalker".into(),
            user_id: 1,
            level: 100,
            upgrade_days: 0,
            servers: Vec::new(),
            raw_login: serde_json::json!({ "sToken": "super-secret-token" }),
        };
        let dbg = format!("{info:?}");
        assert!(!dbg.contains("super-secret-token"));
        assert!(dbg.contains("<redacted>"));
    }
}
