//! Where you and the other players are: cells and pads, `goto`, and your party.

use super::WorldState;
use super::inv_cat::{val_i64, val_str};
use crate::wire;
use serde_json::{Value, json};

impl WorldState {
    pub(super) fn username_for_uid(&self, uid: i64) -> Option<String> {
        if uid <= 0 {
            return None;
        }
        if uid == self.uid && !self.username.is_empty() {
            return Some(self.me_key());
        }
        if let Some(av) = self.avatars.get(&uid) {
            let name = val_str(av.get("strUsername"));
            if !name.is_empty() {
                return Some(name.to_lowercase());
            }
        }
        for (key, leaf) in &self.uo_tree {
            if val_i64(leaf.get("entID")) == uid {
                return Some(key.clone());
            }
        }
        None
    }

    /// Puts you in `cell` as `World.moveToCell` does: it lets go of your target every time, also
    /// for the cell you are in.
    pub(super) fn enter_cell(&mut self, cell: &str, pad: &str) {
        self.str_frame = cell.to_owned();
        self.str_pad = pad.to_owned();
        self.update_my_leaf_cell();
        self.clear_target();
    }

    /// Lets go of a targeted player who went to another cell.
    pub(super) fn drop_target_in_another_cell(&mut self) {
        let Some(uid) = self.target_player_uid.filter(|&uid| uid != self.uid) else {
            return;
        };
        let elsewhere = self
            .username_for_uid(uid)
            .and_then(|name| self.uo_tree.get(&name))
            .and_then(|leaf| leaf.get("strFrame"))
            .and_then(Value::as_str)
            .is_some_and(|cell| !cell.eq_ignore_ascii_case(&self.str_frame));
        if elsewhere {
            self.clear_target();
        }
    }

    pub(super) fn reset_spawn_point(&mut self) {
        self.spawn_point = ("Enter".into(), "Spawn".into());
    }

    pub(super) fn leave_party(&mut self) {
        self.party_members.clear();
        self.party_owner.clear();
        self.party_id = -1;
    }

    pub(super) fn set_party_owner(&mut self, data: &Value) {
        if let Some(owner) = data.get("owner").and_then(Value::as_str) {
            self.party_owner = owner.to_owned();
        }
    }

    fn update_my_leaf_cell(&mut self) {
        let key = self.me_key();
        if key.is_empty() {
            return;
        }
        let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("strFrame".into(), Value::String(self.str_frame.clone()));
            obj.insert("strPad".into(), Value::String(self.str_pad.clone()));
        }
    }

    /// Whether the player's own avatar is currently in combat (`intState == 2`).
    #[must_use]
    pub fn is_in_combat(&self) -> bool {
        self.uo_tree
            .get(&self.me_key())
            .is_some_and(|leaf| val_i64(leaf.get("intState")) == 2)
    }

    /// Validates and builds a `%xt%zm%cmd%<room>%goto%<target>%` packet, enforcing AQW's
    /// client-side `World.goto` guards: connected, non-empty non-self target, not loading a map,
    /// not in combat (`intState != 2`), and off the `World.lock["tfer"]` (3000 ms) cooldown.
    pub fn prepare_goto(&mut self, target: &str, now_ms: i64) -> Option<String> {
        let target = target.trim();
        if !self.connected
            || target.is_empty()
            || target.eq_ignore_ascii_case(&self.username)
            || self.map_load_in_progress
            || self.is_in_combat()
            || self.is_action_locked("tfer", now_ms)
        {
            return None;
        }
        let pkt = wire::xt("cmd", &["goto", target], self.cur_room);
        self.on_outgoing(&pkt, now_ms);
        Some(pkt)
    }
}
