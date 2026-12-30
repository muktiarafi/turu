//! Typed dotted-path router over [`WorldState`] (`getGameObject`, `getGameObjectS`,
//! `setGameObject`, `deleteGameObjectKey`, `selectArrayObjects`, `selectArrayObjectsWhere`,
//! `getMany`).

use super::WorldState;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Resolves a dotted Flash path on `WorldState` (matching `GameCalls.as` `getGameObject`).
pub fn resolve_path(state: &WorldState, path: &str) -> Option<Value> {
    let parts: Vec<&str> = path.split('.').filter(|s| !s.is_empty()).collect();
    let (&root, rest) = parts.split_first()?;
    let val = match root {
        "world" => resolve_world(state, rest)?,
        "sfc" => resolve_sfc(state, rest)?,
        "ui" => resolve_ui(state, rest)?,
        "stage" => resolve_stage(state, rest)?,
        "mcLogin" => resolve_mc_login(state, rest)?,
        "mcConnDetail" => resolve_mc_conn_detail(state, rest)?,
        "litePreference" => resolve_pref(&state.lite_pref, rest)?,
        "userPreference" => resolve_pref(&state.user_pref, rest)?,
        "uoPref" => walk_map(&state.uo_pref, rest)?,
        "serialCmd" => match rest {
            ["servers"] => Value::Array(state.servers.clone()),
            ["servers", idx, tail @ ..] => {
                let i: usize = idx.parse().ok()?;
                walk_value(state.servers.get(i)?, tail)?
            }
            _ => return None,
        },
        "loginInfo" => walk_value(&state.login_info, rest)?,
        "objLogin" => walk_value(&state.obj_login, rest)?,
        "objServerInfo" => walk_value(&state.obj_server_info, rest)?,
        "serverIP" if rest.is_empty() => Value::String(state.server_ip.clone()),
        _ => return None,
    };
    Some(val)
}

/// Resolves a single literal key on the object at `path` (`getGameObjectKey`), without splitting
/// `key` on `.` and returning `None` for empty keys.
pub fn resolve_key(state: &WorldState, path: &str, key: &str) -> Option<Value> {
    if key.is_empty() {
        return None;
    }
    // Fast paths avoid cloning large map objects just to look up a single key.
    match path {
        "world.questTree" => return state.quest_tree.get(key).cloned(),
        "world.invTree" => return resolve_inv_tree(state, &[key]),
        "world.uoTree" => return state.uo_tree.get(key).cloned(),
        "world.myAvatar.objData" => return state.my_obj_data.get(key).cloned(),
        "litePreference.data" => return state.lite_pref.get(key).cloned(),
        "litePreference.data.dOptions" => {
            return state
                .lite_pref
                .get("dOptions")
                .and_then(Value::as_object)
                .and_then(|o| o.get(key))
                .cloned();
        }
        "userPreference.data" => return state.user_pref.get(key).cloned(),
        "uoPref" => return state.uo_pref.get(key).cloned(),
        _ => {}
    }
    let parent = resolve_path(state, path)?;
    match parent {
        Value::Object(mut obj) => obj.remove(key),
        _ => None,
    }
}

/// Resolves a static class path (`getGameObjectS`).
pub fn resolve_static_path(state: &WorldState, path: &str) -> Option<Value> {
    resolve_path(state, path)
}

/// Writes a value to a supported Flash path (`setGameObject`).
pub fn set_path(state: &mut WorldState, path: &str, value: Value) {
    match path {
        "world.WALKSPEED" => {
            if let Some(sp) = value.as_f64() {
                state.walk_speed = sp;
            }
        }
        "world.visible" => {
            if let Some(v) = value.as_bool() {
                state.world_visible = v;
            }
        }
        "world.questTree" => {
            if let Some(obj) = value.as_object() {
                state.quest_tree = obj.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
                state.rev_quests += 1;
            }
        }
        "stage.frameRate" => {
            if let Some(fps) = value.as_f64() {
                state.stage_frame_rate = fps;
            }
        }
        "stage.quality" => {
            if let Some(q) = value.as_str() {
                state.stage_quality = q.to_owned();
            }
        }
        "ui.mcFPS.visible" => {
            if let Some(v) = value.as_bool() {
                state.show_fps = v;
            }
        }
        "ui.mcPopup.currentLabel" => {
            if let Some(lbl) = value.as_str() {
                state.popup_label = lbl.to_owned();
            }
        }
        "ui.monsterIcon.redX.visible" => {
            if let Some(v) = value.as_bool() {
                state.monsters_hidden = v;
            }
        }
        "litePreference.data.dOptions" => {
            if value.is_object() {
                state.lite_pref.insert("dOptions".into(), value);
            }
        }
        _ => {
            if let Some(key) = path.strip_prefix("litePreference.data.dOptions.") {
                if !key.is_empty() && !key.contains('.') {
                    lite_doptions_mut(state).insert(key.to_owned(), value);
                }
            } else if let Some(key) = path.strip_prefix("litePreference.data.") {
                if !key.is_empty() && !key.contains('.') {
                    state.lite_pref.insert(key.to_owned(), value);
                }
            } else if let Some(key) = path.strip_prefix("userPreference.data.") {
                state.user_pref.insert(key.to_owned(), value);
            } else if let Some(key) = path.strip_prefix("uoPref.") {
                state.uo_pref.insert(key.to_owned(), value);
            } else if let Some(sub) = path.strip_prefix("world.myAvatar.objData.") {
                set_nested_map(&mut state.my_obj_data, sub, value);
            }
        }
    }
}

/// Sets a key on a map object at `path` (`setGameObjectKey`).
pub fn set_key(state: &mut WorldState, path: &str, key: &str, value: Value) {
    match path {
        "world.questTree" => {
            state.quest_tree.insert(key.to_owned(), value);
            state.rev_quests += 1;
        }
        "litePreference.data" => {
            if !key.is_empty() && (key != "dOptions" || value.is_object()) {
                state.lite_pref.insert(key.to_owned(), value);
            }
        }
        "litePreference.data.dOptions" => {
            if !key.is_empty() {
                lite_doptions_mut(state).insert(key.to_owned(), value);
            }
        }
        "userPreference.data" => {
            state.user_pref.insert(key.to_owned(), value);
        }
        "uoPref" => {
            state.uo_pref.insert(key.to_owned(), value);
        }
        "world.myAvatar.objData" => {
            if !key.is_empty() {
                state.my_obj_data.insert(key.to_owned(), value);
            }
        }
        _ => {
            if !key.is_empty()
                && let Some(sub) = path.strip_prefix("world.myAvatar.objData.")
                && let Some(target) = ensure_nested_map_mut(&mut state.my_obj_data, sub)
            {
                target.insert(key.to_owned(), value);
            }
        }
    }
}

/// Deletes a key on a map object at `path` (`deleteGameObjectKey`).
pub fn delete_key(state: &mut WorldState, path: &str, key: &str) {
    match path {
        "world.questTree" => {
            state.quest_tree.remove(key);
            state.rev_quests += 1;
        }
        "litePreference.data" => {
            state.lite_pref.remove(key);
        }
        "litePreference.data.dOptions" => {
            if let Some(obj) = state
                .lite_pref
                .get_mut("dOptions")
                .and_then(Value::as_object_mut)
            {
                obj.remove(key);
            }
        }
        "userPreference.data" => {
            state.user_pref.remove(key);
        }
        "uoPref" => {
            state.uo_pref.remove(key);
        }
        "world.myAvatar.objData" => {
            state.my_obj_data.remove(key);
        }
        _ => {
            if let Some(sub) = path.strip_prefix("world.myAvatar.objData.")
                && let Some(target) = get_nested_map_mut(&mut state.my_obj_data, sub)
            {
                target.remove(key);
            }
        }
    }
}

/// `GameCalls.as` `selectArrayObjects(path, selector)`.
pub fn select_array_objects(state: &WorldState, path: &str, selector: &str) -> Option<Vec<Value>> {
    let Value::Array(items) = resolve_path(state, path)? else {
        return None;
    };
    let sel_parts: Vec<&str> = selector.split('.').filter(|s| !s.is_empty()).collect();
    Some(
        items
            .iter()
            .map(|item| walk_value(item, &sel_parts).unwrap_or(Value::Null))
            .collect(),
    )
}

/// `GameCalls.as` `selectArrayObjectsWhere(path, filter)` with loose matching.
pub fn select_array_objects_where(
    state: &WorldState,
    path: &str,
    filter: &BTreeMap<String, Value>,
) -> Option<Vec<Value>> {
    let Value::Array(items) = resolve_path(state, path)? else {
        return None;
    };
    Some(
        items
            .into_iter()
            .filter(|item| !item.is_null() && matches_all(item, filter))
            .collect(),
    )
}

/// `GameCalls.as` `getMany(map)` where `map` maps alias -> dotted path.
pub fn get_many(state: &WorldState, entries: &BTreeMap<String, String>) -> Value {
    let mut out = Map::new();
    for (alias, path) in entries {
        out.insert(
            alias.clone(),
            resolve_path(state, path).unwrap_or(Value::Null),
        );
    }
    Value::Object(out)
}

fn resolve_world(state: &WorldState, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        return state
            .connected
            .then(|| json!({ "strMapName": state.str_map_name }));
    };
    match head {
        "strMapName" => Some(Value::String(state.str_map_name.clone())),
        "strAreaName" => Some(Value::String(state.str_area_name.clone())),
        "strMapFileName" => Some(Value::String(state.str_map_file_name.clone())),
        "strFrame" => Some(Value::String(state.str_frame.clone())),
        "strPad" => Some(Value::String(state.str_pad.clone())),
        "curRoom" => Some(json!(state.cur_room)),
        "areaId" => Some(json!(state.area_id)),
        "WALKSPEED" => Some(json!(state.walk_speed)),
        "visible" => Some(Value::Bool(state.world_visible)),
        "mapLoadInProgress" => Some(Value::Bool(state.map_load_in_progress)),
        "partyMembers" => Some(json!(state.party_members)),
        "partyOwner" => Some(Value::String(state.party_owner.clone())),
        "partyID" => Some(json!(state.party_id)),
        "lockdownPots" => Some(json!(state.potion_locked())),
        "spawnPoint" => {
            let (cell, pad) = &state.spawn_point;
            walk_value(&json!({ "strFrame": cell, "strPad": pad }), tail)
        }
        "areaUsers" => {
            let users: Vec<Value> = state
                .uo_tree
                .values()
                .filter_map(|u| u.get("strUsername").cloned())
                .collect();
            Some(Value::Array(users))
        }
        "myAvatar" => resolve_my_avatar(state, tail),
        "uoTree" => resolve_btree(&state.uo_tree, tail),
        "monTree" => resolve_i64_btree(&state.mon_tree, tail),
        "avatars" => match tail {
            [] => {
                let all: Map<String, Value> = state
                    .avatars
                    .keys()
                    .copied()
                    .chain([state.uid])
                    .filter_map(|uid| Some((uid.to_string(), state.avatar(uid)?)))
                    .collect();
                Some(Value::Object(all))
            }
            [uid, sub @ ..] => walk_value(&state.avatar(uid.parse().ok()?)?, sub),
        },
        "monsters" => resolve_world_monsters(state, tail),
        "players" => resolve_world_players(state, tail),
        "questTree" => resolve_btree(&state.quest_tree, tail),
        "invTree" => resolve_inv_tree(state, tail),
        "shopinfo" => walk_value(state.shop_info.as_ref()?, tail),
        "hairshopinfo" => walk_value(state.hair_shop_info.as_ref()?, tail),
        "bankinfo" => match tail {
            [] => Some(json!({ "items": state.bank_items, "Count": state.bank_count })),
            ["items", sub @ ..] => resolve_slice(&state.bank_items, sub),
            ["Count"] => Some(json!(state.bank_count)),
            _ => None,
        },
        "actions" => match tail {
            ["active", sub @ ..] => resolve_slice(&state.active_skills, sub),
            ["passive", sub @ ..] => resolve_slice(&state.passive_skills, sub),
            [] => Some(json!({ "active": state.active_skills, "passive": state.passive_skills })),
            _ => None,
        },
        "map" => match tail {
            ["currentLabel"] => Some(Value::String(state.str_frame.clone())),
            ["currentScene", "labels"] => {
                let labels: Vec<Value> = state
                    .map_labels
                    .iter()
                    .map(|l| json!({ "name": l }))
                    .collect();
                Some(Value::Array(labels))
            }
            _ => None,
        },
        "lock" => resolve_locks(state, tail),
        _ => None,
    }
}

fn monster_pmc(mon: &Value) -> Value {
    let x = mon
        .get("x")
        .filter(|v| v.as_f64().is_some_and(f64::is_finite))
        .cloned()
        .unwrap_or_else(|| json!(0));
    let y = mon
        .get("y")
        .filter(|v| v.as_f64().is_some_and(f64::is_finite))
        .cloned()
        .unwrap_or_else(|| json!(0));
    json!({ "x": x, "y": y })
}

fn build_monster_object(state: &WorldState, mon: &Value) -> Value {
    let mid = super::inv_cat::val_i64(mon.get("MonMapID"));
    let data_leaf = state.mon_tree.get(&mid).cloned().unwrap_or(Value::Null);
    json!({
        "objData": mon,
        "dataLeaf": data_leaf,
        "pMC": monster_pmc(mon),
    })
}

fn resolve_world_monsters(state: &WorldState, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        let out: Vec<Value> = state
            .monsters
            .iter()
            .map(|m| build_monster_object(state, m))
            .collect();
        return Some(Value::Array(out));
    };
    if head == "length" {
        return tail.is_empty().then(|| json!(state.monsters.len()));
    }
    let idx: usize = head.parse().ok()?;
    let mon = state.monsters.get(idx)?;
    match tail {
        [] => Some(build_monster_object(state, mon)),
        ["objData", sub @ ..] => walk_value(mon, sub),
        ["dataLeaf", sub @ ..] => {
            let mid = super::inv_cat::val_i64(mon.get("MonMapID"));
            match state.mon_tree.get(&mid) {
                Some(leaf) => walk_value(leaf, sub),
                None if sub.is_empty() => Some(Value::Null),
                None => None,
            }
        }
        ["pMC", sub @ ..] => walk_value(&monster_pmc(mon), sub),
        _ => None,
    }
}

fn build_player_object(state: &WorldState, leaf: &Value) -> Value {
    let uid = super::inv_cat::val_i64(leaf.get("entID"));
    let str_frame = leaf.get("strFrame").and_then(Value::as_str).unwrap_or("");
    let str_username = leaf
        .get("strUsername")
        .and_then(Value::as_str)
        .unwrap_or("");
    let obj_data = if uid > 0 && uid == state.uid {
        Value::Object(state.my_obj_data.clone())
    } else {
        state
            .avatars
            .get(&uid)
            .cloned()
            .unwrap_or_else(|| leaf.clone())
    };
    json!({
        "uid": uid,
        "strUsername": str_username,
        "strFrame": str_frame,
        "dataLeaf": leaf,
        "objData": obj_data,
    })
}

fn resolve_world_players(state: &WorldState, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        let out: Vec<Value> = state
            .uo_tree
            .values()
            .map(|leaf| build_player_object(state, leaf))
            .collect();
        return Some(Value::Array(out));
    };
    if head == "length" {
        return tail.is_empty().then(|| json!(state.uo_tree.len()));
    }
    let idx: usize = head.parse().ok()?;
    let leaf = state.uo_tree.values().nth(idx)?;
    let player = build_player_object(state, leaf);
    walk_value(&player, tail)
}

fn resolve_inv_tree(state: &WorldState, tail: &[&str]) -> Option<Value> {
    if let Some((&id_str, rest)) = tail.split_first() {
        let id = id_str.parse::<i64>().ok()?;
        if id <= 0 || id.to_string() != id_str {
            return None;
        }
        let item = state
            .items
            .iter()
            .chain(&state.house_items)
            .chain(&state.temp_items)
            .find(|it| super::inv_cat::val_i64(it.get("ItemID")) == id)?;
        return walk_value(item, rest);
    }
    let mut map = Map::new();
    for it in state
        .temp_items
        .iter()
        .chain(&state.house_items)
        .chain(&state.items)
    {
        let id = super::inv_cat::val_i64(it.get("ItemID"));
        if id > 0 {
            map.insert(id.to_string(), it.clone());
        }
    }
    Some(Value::Object(map))
}

fn resolve_my_avatar(state: &WorldState, rest: &[&str]) -> Option<Value> {
    if !state.connected && state.my_obj_data.is_empty() && state.items.is_empty() {
        return None;
    }
    let Some((&head, tail)) = rest.split_first() else {
        return Some(json!({ "uid": state.uid, "pnm": state.me_key() }));
    };
    match head {
        "uid" => Some(json!(state.uid)),
        "pnm" => Some(Value::String(state.me_key())),
        "objData" => walk_map(&state.my_obj_data, tail),
        "dataLeaf" => {
            let leaf = state.uo_tree.get(&state.me_key())?;
            walk_value(leaf, tail)
        }
        "items" => resolve_slice(&state.items, tail),
        "tempitems" => resolve_slice(&state.temp_items, tail),
        "houseitems" => resolve_slice(&state.house_items, tail),
        "factions" => resolve_slice(&state.factions, tail),
        "iBankCount" => Some(json!(state.bank_count)),
        "invLoaded" => Some(Value::Bool(state.inv_loaded)),
        "target" => resolve_target(state, tail),
        "pMC" => match tail {
            ["x"] => Some(json!(state.avatar_x)),
            ["y"] => Some(json!(state.avatar_y)),
            ["pname", "tg", "text"] => Some(Value::String(
                state
                    .my_obj_data
                    .get("guild")
                    .and_then(|g| g.get("Name"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned(),
            )),
            [] => Some(json!({ "x": state.avatar_x, "y": state.avatar_y })),
            _ => None,
        },
        _ => None,
    }
}

fn resolve_target(state: &WorldState, tail: &[&str]) -> Option<Value> {
    if let Some(mid) = state.target_mon_map_id {
        if mid <= 0 {
            return None;
        }
        let mon = state
            .monsters
            .iter()
            .find(|m| super::inv_cat::val_i64(m.get("MonMapID")) == mid)?;
        let target_val = json!({
            "npcType": "monster",
            "objData": mon,
            "dataLeaf": state.mon_tree.get(&mid).cloned().unwrap_or(Value::Null),
        });
        return walk_value(&target_val, tail);
    }
    let uid = state.target_player_uid?;
    if uid <= 0 {
        return None;
    }
    let (obj_data, data_leaf) = if uid == state.uid {
        let leaf = state
            .uo_tree
            .get(&state.me_key())
            .or_else(|| {
                state
                    .uo_tree
                    .values()
                    .find(|u| super::inv_cat::val_i64(u.get("entID")) == uid)
            })
            .cloned();
        let obj = if !state.my_obj_data.is_empty() {
            Some(Value::Object(state.my_obj_data.clone()))
        } else {
            state.avatars.get(&uid).cloned().or_else(|| leaf.clone())
        };
        (obj, leaf)
    } else {
        let avatar = state.avatars.get(&uid).cloned();
        let leaf = avatar
            .as_ref()
            .and_then(|av| av.get("strUsername").and_then(Value::as_str))
            .filter(|s| !s.is_empty())
            .and_then(|name| state.uo_tree.get(&name.to_lowercase()))
            .or_else(|| {
                state
                    .uo_tree
                    .values()
                    .find(|u| super::inv_cat::val_i64(u.get("entID")) == uid)
            })
            .cloned();
        let obj = avatar.or_else(|| leaf.clone());
        (obj, leaf)
    };
    if obj_data.is_none() && data_leaf.is_none() {
        return None;
    }
    let target_val = json!({
        "npcType": "player",
        "objData": obj_data.unwrap_or(Value::Null),
        "dataLeaf": data_leaf.unwrap_or(Value::Null),
    });
    walk_value(&target_val, tail)
}

fn resolve_locks(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        [] => {
            let mut m = Map::new();
            for (k, v) in &state.locks {
                m.insert(k.clone(), json!({ "ts": v.ts, "cd": v.cd }));
            }
            Some(Value::Object(m))
        }
        [name] => {
            let l = state.locks.get(*name)?;
            Some(json!({ "ts": l.ts, "cd": l.cd }))
        }
        [name, "ts"] => Some(json!(state.locks.get(*name)?.ts)),
        [name, "cd"] => Some(json!(state.locks.get(*name)?.cd)),
        _ => None,
    }
}

fn resolve_sfc(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        [] => Some(json!({
            "isConnected": state.connected,
            "myUserId": state.uid,
            "myUserName": state.username,
        })),
        ["isConnected"] => Some(Value::Bool(state.connected)),
        ["myUserId"] => Some(json!(state.uid)),
        ["myUserName"] => Some(Value::String(state.username.clone())),
        _ => None,
    }
}

fn resolve_ui(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        ["mcInterface", "areaList", "title", "t1", "text"] => {
            Some(Value::String(state.str_area_name.clone()))
        }
        ["mcPopup", "currentLabel"] => Some(Value::String(state.popup_label.clone())),
        ["monsterIcon", "redX", "visible"] => Some(Value::Bool(state.monsters_hidden)),
        ["mcFPS", "visible"] => Some(Value::Bool(state.show_fps)),
        _ => None,
    }
}

fn resolve_stage(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        ["frameRate"] => Some(json!(state.stage_frame_rate)),
        ["quality"] => Some(Value::String(state.stage_quality.clone())),
        _ => None,
    }
}

fn resolve_mc_login(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        ["visible"] => Some(Value::Bool(state.mc_login_visible)),
        ["warning", "visible"] => Some(Value::Bool(state.kicked)),
        ["sl", "iList"] => (state.mc_login_visible && !state.servers.is_empty())
            .then(|| json!({ "numChildren": state.servers.len() })),
        ["sl", "iList", "numChildren"] => Some(json!(if state.mc_login_visible {
            state.servers.len()
        } else {
            0
        })),
        _ => None,
    }
}

fn resolve_mc_conn_detail(state: &WorldState, rest: &[&str]) -> Option<Value> {
    match rest {
        ["stage"] => state.conn_detail_visible.then_some(Value::Bool(true)),
        ["stage", "frameRate"] => state
            .conn_detail_visible
            .then(|| json!(state.stage_frame_rate)),
        ["txtDetail", "text"] => Some(Value::String(state.conn_detail_text.clone())),
        _ => None,
    }
}

fn lite_doptions_mut(state: &mut WorldState) -> &mut Map<String, Value> {
    let needs_init = !state
        .lite_pref
        .get("dOptions")
        .is_some_and(Value::is_object);
    if needs_init {
        state
            .lite_pref
            .insert("dOptions".into(), Value::Object(Map::new()));
    }
    state
        .lite_pref
        .get_mut("dOptions")
        .and_then(Value::as_object_mut)
        .expect("dOptions initialized as object above")
}

fn ensure_nested_map_mut<'a>(
    mut cur: &'a mut Map<String, Value>,
    subpath: &str,
) -> Option<&'a mut Map<String, Value>> {
    let parts: Vec<&str> = subpath.split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    for part in parts {
        let needs_init = !cur.get(part).is_some_and(Value::is_object);
        if needs_init {
            cur.insert(part.to_owned(), Value::Object(Map::new()));
        }
        cur = cur.get_mut(part)?.as_object_mut()?;
    }
    Some(cur)
}

fn get_nested_map_mut<'a>(
    mut cur: &'a mut Map<String, Value>,
    subpath: &str,
) -> Option<&'a mut Map<String, Value>> {
    let parts: Vec<&str> = subpath.split('.').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return None;
    }
    for part in parts {
        cur = cur.get_mut(part)?.as_object_mut()?;
    }
    Some(cur)
}

fn set_nested_map(root: &mut Map<String, Value>, subpath: &str, value: Value) {
    let parts: Vec<&str> = subpath.split('.').filter(|s| !s.is_empty()).collect();
    let Some((&last, parents)) = parts.split_last() else {
        return;
    };
    let mut cur = root;
    for &part in parents {
        let needs_init = !cur.get(part).is_some_and(Value::is_object);
        if needs_init {
            cur.insert(part.to_owned(), Value::Object(Map::new()));
        }
        let Some(next) = cur.get_mut(part).and_then(Value::as_object_mut) else {
            return;
        };
        cur = next;
    }
    cur.insert(last.to_owned(), value);
}

fn resolve_pref(map: &Map<String, Value>, rest: &[&str]) -> Option<Value> {
    match rest {
        ["data", tail @ ..] => walk_map(map, tail),
        _ => None,
    }
}

fn resolve_btree(map: &BTreeMap<String, Value>, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        let mut obj = Map::new();
        for (k, v) in map {
            obj.insert(k.clone(), v.clone());
        }
        return Some(Value::Object(obj));
    };
    let val = map.get(head)?;
    walk_value(val, tail)
}

fn resolve_i64_btree(map: &BTreeMap<i64, Value>, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        let mut obj = Map::new();
        for (k, v) in map {
            obj.insert(k.to_string(), v.clone());
        }
        return Some(Value::Object(obj));
    };
    let id: i64 = head.parse().ok()?;
    let val = map.get(&id)?;
    walk_value(val, tail)
}

fn resolve_slice(slice: &[Value], rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        return Some(Value::Array(slice.to_vec()));
    };
    if head == "length" && tail.is_empty() {
        return Some(json!(slice.len()));
    }
    let idx: usize = head.parse().ok()?;
    walk_value(slice.get(idx)?, tail)
}

fn walk_map(map: &Map<String, Value>, rest: &[&str]) -> Option<Value> {
    let Some((&head, tail)) = rest.split_first() else {
        return Some(Value::Object(map.clone()));
    };
    let val = map.get(head)?;
    walk_value(val, tail)
}

fn walk_value(mut cur: &Value, parts: &[&str]) -> Option<Value> {
    for (i, &part) in parts.iter().enumerate() {
        match cur {
            Value::Object(obj) => cur = obj.get(part)?,
            Value::Array(arr) => {
                if part == "length" {
                    return (i + 1 == parts.len()).then(|| json!(arr.len()));
                }
                let idx: usize = part.parse().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur.clone())
}

fn matches_all(item: &Value, filter: &BTreeMap<String, Value>) -> bool {
    let Some(obj) = item.as_object() else {
        return false;
    };
    for (key, want) in filter {
        let have = obj.get(key);
        match want {
            Value::Bool(b) => {
                if truthy(have) != *b {
                    return false;
                }
            }
            Value::Number(n) => {
                let want_f = n.as_f64().unwrap_or(f64::NAN);
                let have_f = have.and_then(|v| {
                    v.as_f64()
                        .or_else(|| v.as_str().and_then(|s| s.trim().parse::<f64>().ok()))
                });
                if have_f != Some(want_f) {
                    return false;
                }
            }
            _ => {
                if loose_name(have) != loose_name(Some(want)) {
                    return false;
                }
            }
        }
    }
    true
}

fn truthy(val: Option<&Value>) -> bool {
    match val {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(s)) => {
            let t = s.trim();
            t == "1" || t.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

fn loose_name(val: Option<&Value>) -> String {
    let raw = match val {
        Some(Value::String(s)) => s.as_str(),
        Some(Value::Number(n)) => return n.to_string(),
        Some(Value::Bool(b)) => return b.to_string(),
        _ => return String::new(),
    };
    raw.trim()
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
        .to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn walk_value_rejects_trailing_segments_after_length() {
        let arr = json!([10, 20, 30]);
        assert_eq!(walk_value(&arr, &["length"]), Some(json!(3)));
        assert_eq!(walk_value(&arr, &["length", "foo"]), None);
        assert_eq!(walk_value(&arr, &["1"]), Some(json!(20)));
    }

    #[test]
    fn resolve_key_fast_paths_match_maps() {
        let mut state = WorldState::new();
        state
            .quest_tree
            .insert("123".into(), json!({ "QuestID": 123, "sName": "Demo" }));
        assert_eq!(
            resolve_key(&state, "world.questTree", "123"),
            Some(json!({ "QuestID": 123, "sName": "Demo" }))
        );
        assert_eq!(resolve_key(&state, "world.questTree", ""), None);
    }

    #[test]
    fn resolve_mc_conn_detail_stage_frame_rate_tracks_visibility() {
        let mut state = WorldState::new();
        assert_eq!(resolve_path(&state, "mcConnDetail.stage"), None);
        assert_eq!(resolve_path(&state, "mcConnDetail.stage.frameRate"), None);

        state.conn_detail_visible = true;
        assert_eq!(
            resolve_path(&state, "mcConnDetail.stage"),
            Some(json!(true))
        );
        assert_eq!(
            resolve_path(&state, "mcConnDetail.stage.frameRate"),
            Some(json!(state.stage_frame_rate))
        );
    }

    #[test]
    fn resolve_world_monsters_exposes_objdata_dataleaf_and_pmc() {
        let mut state = WorldState::new();
        state.monsters.push(json!({
            "MonMapID": 1,
            "MonID": 100,
            "strMonName": "Slime",
            "strFrame": "Enter",
        }));
        state.monsters.push(json!({
            "MonMapID": 2,
            "MonID": 101,
            "strMonName": "Frogzard",
            "strFrame": "r2",
            "x": 420.5,
            "y": 300,
        }));
        state.mon_tree.insert(
            1,
            json!({ "MonMapID": 1, "intHP": 500, "intHPMax": 1000, "intState": 1 }),
        );

        assert_eq!(
            select_array_objects(&state, "world.monsters", "objData.MonMapID"),
            Some(vec![json!(1), json!(2)])
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.length"),
            Some(json!(2))
        );
        assert_eq!(resolve_path(&state, "world.monsters.length.foo"), None);
        assert_eq!(
            resolve_path(&state, "world.monsters.0.pMC.x"),
            Some(json!(0))
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.0.pMC.y"),
            Some(json!(0))
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.1.pMC.x"),
            Some(json!(420.5))
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.0.dataLeaf.intHP"),
            Some(json!(500))
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.1.dataLeaf"),
            Some(Value::Null)
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.1.dataLeaf.intHP"),
            None
        );
        assert_eq!(
            resolve_path(&state, "world.monsters.0.objData.strMonName"),
            Some(json!("Slime"))
        );
        // Flat helper for Combat.as callbacks remains flat.
        assert_eq!(state.all_monsters()[0].get("MonMapID"), Some(&json!(1)));
    }

    #[test]
    fn resolve_world_players_projects_uo_tree_for_party_health() {
        let mut state = WorldState::new();
        state.uid = 10;
        state.username = "Questwalker".into();
        state
            .my_obj_data
            .insert("strUsername".into(), json!("Questwalker"));
        state.uo_tree.insert(
            "questwalker".into(),
            json!({
                "entID": 10,
                "strUsername": "Questwalker",
                "strFrame": "Boss",
                "intHP": 1200,
                "intHPMax": 2000,
            }),
        );
        state.uo_tree.insert(
            "ally".into(),
            json!({
                "entID": 20,
                "strUsername": "Ally",
                "strFrame": "Boss",
                "intHP": 400,
                "intHPMax": 2000,
            }),
        );

        let players = resolve_path(&state, "world.players")
            .and_then(|v| v.as_array().cloned())
            .expect("world.players should be an array");
        assert_eq!(players.len(), 2);
        // BTreeMap orders "ally" before "questwalker".
        assert_eq!(players[0].get("strFrame"), Some(&json!("Boss")));
        assert_eq!(players[0].pointer("/dataLeaf/intHP"), Some(&json!(400)));
        assert_eq!(players[0].pointer("/dataLeaf/intHPMax"), Some(&json!(2000)));
        assert_eq!(resolve_path(&state, "world.players.length"), Some(json!(2)));
        assert_eq!(resolve_path(&state, "world.players.length.bar"), None);
        assert_eq!(
            resolve_path(&state, "world.players.1.dataLeaf.intHP"),
            Some(json!(1200))
        );
    }

    #[test]
    fn nested_my_avatar_obj_data_eqp_set_and_delete_keys() {
        let mut state = WorldState::new();
        state.connected = true;

        set_key(
            &mut state,
            "world.myAvatar.objData.eqp",
            "he",
            json!({ "sFile": "items/helms/A.swf", "sLink": "A" }),
        );
        assert_eq!(
            resolve_key(&state, "world.myAvatar.objData.eqp", "he"),
            Some(json!({ "sFile": "items/helms/A.swf", "sLink": "A" }))
        );

        set_path(
            &mut state,
            "world.myAvatar.objData.eqp.he.sFile",
            json!("items/helms/B.swf"),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.objData.eqp.he.sFile"),
            Some(json!("items/helms/B.swf"))
        );

        delete_key(&mut state, "world.myAvatar.objData.eqp", "he");
        assert_eq!(
            resolve_key(&state, "world.myAvatar.objData.eqp", "he"),
            None
        );
        // Deleting from a non-existent nested path does not create intermediate objects.
        delete_key(&mut state, "world.myAvatar.objData.missing", "x");
        assert_eq!(resolve_path(&state, "world.myAvatar.objData.missing"), None);
    }

    #[test]
    fn resolve_my_avatar_target_handles_monster_and_player_targets() {
        let mut state = WorldState::new();
        state.connected = true;
        state.uid = 10;
        state.username = "Questwalker".into();
        state.my_obj_data.insert("strGender".into(), json!("M"));
        state.uo_tree.insert(
            "questwalker".into(),
            json!({
                "entID": 10,
                "strUsername": "Questwalker",
                "intHP": 1800,
                "intHPMax": 2000,
            }),
        );
        state.avatars.insert(
            20,
            json!({
                "entID": 20,
                "strUsername": "Rival",
                "strGender": "F",
            }),
        );
        state.uo_tree.insert(
            "rival".into(),
            json!({
                "entID": 20,
                "uoName": "rival",
                "strUsername": "Rival",
                "intHP": 750,
                "intHPMax": 1500,
            }),
        );
        state.uo_tree.insert(
            "leafonly".into(),
            json!({
                "entID": 30,
                "strUsername": "LeafOnly",
                "intHP": 900,
            }),
        );
        state.monsters.push(json!({
            "MonMapID": 7,
            "strMonName": "Slime",
        }));
        state
            .mon_tree
            .insert(7, json!({ "MonMapID": 7, "intHP": 120 }));

        // No target selected.
        assert_eq!(resolve_path(&state, "world.myAvatar.target"), None);

        // Monster target includes npcType: "monster", objData, and dataLeaf.
        state.target_mon_map_id = Some(7);
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.npcType"),
            Some(json!("monster")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.objData.strMonName"),
            Some(json!("Slime")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.intHP"),
            Some(json!(120)),
        );

        // Player target resolves avatar + uo_tree leaf with npcType: "player".
        state.target_mon_map_id = None;
        state.target_player_uid = Some(20);
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.npcType"),
            Some(json!("player")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.objData.strGender"),
            Some(json!("F")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.entID"),
            Some(json!(20)),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.uoName"),
            Some(json!("rival")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.intHP"),
            Some(json!(750)),
        );

        // Player present only in uo_tree falls back cleanly.
        state.target_player_uid = Some(30);
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.objData.strUsername"),
            Some(json!("LeafOnly")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.intHP"),
            Some(json!(900)),
        );

        // Self target resolves my_obj_data + own uo_tree leaf.
        state.target_player_uid = Some(10);
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.objData.strGender"),
            Some(json!("M")),
        );
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.intHP"),
            Some(json!(1800)),
        );

        // Missing or non-positive player/monster IDs return None.
        state.target_player_uid = Some(999);
        assert_eq!(resolve_path(&state, "world.myAvatar.target"), None);
        state.target_player_uid = Some(0);
        assert_eq!(resolve_path(&state, "world.myAvatar.target"), None);
        state.target_player_uid = None;
        state.monsters.push(json!({ "strMonName": "Malformed" }));
        state.target_mon_map_id = Some(0);
        assert_eq!(resolve_path(&state, "world.myAvatar.target"), None);

        // Self target falls back to entID lookup when username is not yet populated.
        state.target_mon_map_id = None;
        state.username.clear();
        state.target_player_uid = Some(10);
        assert_eq!(
            resolve_path(&state, "world.myAvatar.target.dataLeaf.intHP"),
            Some(json!(1800)),
        );
    }
}
