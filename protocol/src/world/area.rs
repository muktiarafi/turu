//! Where you and the other players are: cells and pads, `goto`, and your party.

use super::inv_cat::{val_i64, val_str};
use super::{WorldEvent, WorldState, opt_i64, parse_scalar};
use crate::wire;
use serde_json::{Value, json};

/// How long `World.restTimer` runs after a rest.
const REST_TIMER_MS: i64 = 2000;

/// Who [`WorldState::take_players_to_ask_about`] found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct PlayersToAskAbout {
    pub me: Option<i64>,
    pub others: Vec<i64>,
}

impl WorldState {
    /// `uotls` as text: one player's changed fields, `key:value,...`.
    pub(super) fn on_uotls_xt(&mut self, args: &[String], events: &mut Vec<WorldEvent>) {
        if let (Some(user), Some(csv)) = (args.first(), args.get(1)) {
            let key = user.to_lowercase();
            let is_me = key == self.me_key();
            let old_cell = self.str_frame.clone();
            let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
            if let Some(obj) = entry.as_object_mut() {
                for pair in csv.split(',') {
                    let Some((k, v)) = pair.split_once(':') else {
                        continue;
                    };
                    if k.is_empty() {
                        continue;
                    }
                    let parsed = parse_scalar(v);
                    if is_me {
                        match k {
                            "strFrame" => self.str_frame = v.to_owned(),
                            "strPad" => self.str_pad = v.to_owned(),
                            "intLevel" => {
                                self.my_obj_data.insert("intLevel".into(), parsed.clone());
                            }
                            _ => {}
                        }
                    }
                    obj.insert(k.to_owned(), parsed);
                }
            }
            if is_me && self.str_frame != old_cell {
                self.clear_target();
                events.push(WorldEvent::CellChanged {
                    cell: self.str_frame.clone(),
                });
            }
            self.drop_target_in_another_cell();
        }
    }

    /// `gtc`: the server puts you in a cell.
    pub(super) fn on_gtc(&mut self, args: &[String], events: &mut Vec<WorldEvent>) {
        if let (Some(cell), Some(pad)) = (args.first(), args.get(1)) {
            self.enter_cell(cell, pad);
            events.push(WorldEvent::CellChanged {
                cell: self.str_frame.clone(),
            });
        }
    }

    /// `resTimed`: you were revived.
    pub(super) fn on_res_timed(&mut self, args: &[String], events: &mut Vec<WorldEvent>) {
        // You were revived: AQW goes to the cell the server names, else (as in every
        // recorded one) to the spawn point. The driver sends the `moveToCell`.
        let (cell, pad) = match (args.first(), args.get(1)) {
            (Some(cell), Some(pad)) if !cell.is_empty() && !pad.is_empty() => {
                (cell.clone(), pad.clone())
            }
            _ => self.spawn_point.clone(),
        };
        let old_cell = self.str_frame.clone();
        self.enter_cell(&cell, &pad);
        if self.str_frame != old_cell {
            events.push(WorldEvent::CellChanged { cell });
        }
    }

    /// `dungeonMTC`: the server moves you to a dungeon's cell.
    pub(super) fn on_dungeon_mtc(&mut self, args: &[String], events: &mut Vec<WorldEvent>) {
        if args.first().map(String::as_str) == Some("true")
            && let Some(spec) = args.get(1)
        {
            let (cell, pad) = spec.split_once(',').unwrap_or((spec.as_str(), "Spawn"));
            if !cell.is_empty() {
                self.enter_cell(cell, if pad.is_empty() { "Spawn" } else { pad });
                events.push(WorldEvent::CellChanged {
                    cell: self.str_frame.clone(),
                });
            }
        }
    }

    /// `exitArea`: a player left the map.
    pub(super) fn on_exit_area(&mut self, args: &[String]) {
        let mut exited_uid = args
            .first()
            .and_then(|s| s.parse::<i64>().ok())
            .filter(|&uid| uid > 0 && uid != self.uid);
        let mut exited_key = args
            .get(1)
            .filter(|s| !s.is_empty())
            .or_else(|| args.get(2).filter(|s| !s.is_empty()))
            .map(|name| name.to_lowercase())
            .filter(|key| *key != self.me_key());

        if let Some(uid) = exited_uid
            && let Some(av) = self.avatars.remove(&uid)
            && exited_key.is_none()
        {
            let name = val_str(av.get("strUsername"));
            if !name.is_empty() {
                let key = name.to_lowercase();
                if key != self.me_key() {
                    exited_key = Some(key);
                }
            }
        }
        if exited_key.is_none()
            && let Some(uid) = exited_uid
        {
            exited_key = self
                .uo_tree
                .iter()
                .find(|(k, u)| *k != &self.me_key() && val_i64(u.get("entID")) == uid)
                .map(|(k, _)| k.clone());
        }
        if let Some(key) = exited_key {
            if let Some(leaf) = self.uo_tree.remove(&key)
                && exited_uid.is_none()
            {
                let leaf_uid = val_i64(leaf.get("entID"));
                if leaf_uid > 0 && leaf_uid != self.uid {
                    exited_uid = Some(leaf_uid);
                    self.avatars.remove(&leaf_uid);
                }
            }
            self.player_auras.remove(&key);
            self.player_hud_auras.remove(&key);
        }
        if let Some(uid) = exited_uid {
            self.asked_players.remove(&uid);
            if self.target_player_uid == Some(uid) {
                self.target_player_uid = None;
                self.auto_attacking = false;
            }
        }
    }

    /// `moveToArea`: you joined a map, with its monsters and players.
    pub(super) fn on_move_to_area(
        &mut self,
        room: Option<i64>,
        data: &Value,
        now_ms: i64,
        events: &mut Vec<WorldEvent>,
    ) {
        // AQW sends `"r": -1` in the outer JSON envelope and the real room ID in `areaId`.
        let area_id = val_i64(data.get("areaId"));
        if let Some(r) = (area_id > 0)
            .then_some(area_id)
            .or_else(|| room.filter(|&id| id > 0))
        {
            self.cur_room = r;
            self.area_id = r;
        }
        self.str_map_name = val_str(data.get("strMapName")).to_owned();
        self.str_area_name = val_str(data.get("areaName")).to_owned();
        self.str_map_file_name = val_str(data.get("strMapFileName")).to_owned();
        self.str_frame = "Enter".into();
        self.str_pad = "Spawn".into();
        self.map_load_in_progress = false;
        self.conn_detail_visible = false;
        self.conn_detail_text.clear();
        self.clear_target();
        self.reset_spawn_point();
        // AQW keeps your own leaf across maps: `uoBranch` never carries `sta`, and the
        // next `stu` may hold only the stats that changed.
        let my_sta = self
            .uo_tree
            .get_mut(&self.me_key())
            .and_then(Value::as_object_mut)
            .and_then(|leaf| leaf.remove("sta"));
        self.uo_tree.clear();
        // Your avatar stays too: the game asks for your data once, not on every map.
        let my_avatar = self.avatars.remove(&self.uid);
        self.avatars.clear();
        self.forget_asked_players();
        // Your raw auras stay with your leaf; the HUD's come from each player's `au`.
        let me = self.me_key();
        self.player_auras.retain(|name, _| *name == me);
        self.player_hud_auras.clear();
        self.monsters.clear();
        self.mon_def.clear();
        self.mon_tree.clear();
        self.mon_auras.clear();
        self.mon_hud_auras.clear();
        self.map_labels.clear();
        self.map_pads.clear();
        self.rev_map += 1;

        self.load_map_monsters(data, now_ms);
        self.load_map_players(data, now_ms);
        if let Some(sta) = my_sta
            && let Some(leaf) = self
                .uo_tree
                .get_mut(&self.me_key())
                .and_then(Value::as_object_mut)
        {
            leaf.entry("sta").or_insert(sta);
        }
        if let Some(Value::Object(mut mine)) = my_avatar {
            if let Some(Value::Object(leaf)) = self.avatars.remove(&self.uid) {
                mine.extend(leaf);
            }
            self.avatars.insert(self.uid, Value::Object(mine));
        }
        events.push(WorldEvent::MapLoaded {
            map: self.str_map_name.clone(),
        });
        events.push(WorldEvent::Loading {
            shown: self.conn_detail_visible,
        });
    }

    /// `uotls` as JSON: one player's changed fields.
    pub(super) fn on_uotls_json(&mut self, data: &Value, events: &mut Vec<WorldEvent>) {
        let unm = val_str(data.get("unm"));
        if !unm.is_empty()
            && let Some(patch) = data.get("o").and_then(Value::as_object)
        {
            let key = unm.to_lowercase();
            let is_me = key == self.me_key();
            let old_cell = self.str_frame.clone();
            let entry = self.uo_tree.entry(key).or_insert_with(|| json!({}));
            if let Some(obj) = entry.as_object_mut() {
                for (k, v) in patch {
                    if !v.is_null() {
                        obj.insert(k.clone(), v.clone());
                    }
                }
            }
            if is_me {
                if let Some(lvl) = patch.get("intLevel") {
                    self.my_obj_data.insert("intLevel".into(), lvl.clone());
                }
                if let Some(f) = patch.get("strFrame").and_then(Value::as_str) {
                    self.str_frame = f.to_owned();
                }
                if let Some(p) = patch.get("strPad").and_then(Value::as_str) {
                    self.str_pad = p.to_owned();
                }
                if self.str_frame != old_cell {
                    self.clear_target();
                    events.push(WorldEvent::CellChanged {
                        cell: self.str_frame.clone(),
                    });
                }
            }
            self.drop_target_in_another_cell();
        }
    }

    /// `initUserData`: a player's data; yours too.
    pub(super) fn on_init_user_data(&mut self, data: &Value) {
        let uid = val_i64(data.get("uid"));
        if let Some(obj) = data.get("data").and_then(Value::as_object) {
            if uid > 0 {
                self.avatars.insert(uid, Value::Object(obj.clone()));
            }
            let uname = val_str(obj.get("strUsername"));
            let is_me = (self.uid > 0 && uid == self.uid)
                || (!self.username.is_empty() && uname.eq_ignore_ascii_case(&self.username))
                || self.username.is_empty();
            if is_me {
                if self.uid == 0 && uid > 0 {
                    self.uid = uid;
                }
                if !uname.is_empty() {
                    self.username = uname.to_owned();
                }
                for (k, v) in obj {
                    self.my_obj_data.insert(k.clone(), v.clone());
                }
                if let Some(bc) = opt_i64(obj.get("iBankCount")) {
                    self.bank_count = bc.max(0);
                }
                if obj.contains_key("iCP") || !self.my_obj_data.contains_key("iRank") {
                    let cp = val_i64(self.my_obj_data.get("iCP"));
                    self.set_class_points(cp);
                }
                self.art_loaded = true;
                self.connected = true;
            }
        }
    }

    /// `initUserDatas`: several players' data.
    pub(super) fn on_init_user_datas(&mut self, data: &Value) {
        if let Some(list) = data.get("a").and_then(Value::as_array) {
            for entry in list {
                let uid = val_i64(entry.get("uid"));
                if uid > 0
                    && let Some(d) = entry.get("data")
                {
                    self.avatars.insert(uid, d.clone());
                }
            }
        }
    }

    /// `updateGuild`: your guild, `null` when you're in none.
    pub(super) fn on_update_guild(&mut self, data: &Value) {
        match data.get("guild") {
            Some(guild) if !guild.is_null() => {
                self.my_obj_data.insert("guild".into(), guild.clone());
            }
            _ => {
                self.my_obj_data.remove("guild");
            }
        }
    }

    /// `pa`: the party you joined, or who joined it.
    pub(super) fn on_party_add(&mut self, data: &Value) {
        if self.party_owner.is_empty() {
            self.party_owner = val_str(data.get("owner")).to_owned();
        }
        if self.party_id == -1
            && let Some(pid) = opt_i64(data.get("pid"))
        {
            self.party_id = pid;
        }
        let me = self.me_key();
        for name in data
            .get("ul")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = val_str(Some(name)).to_lowercase();
            if !name.is_empty() && name != me && !self.party_members.contains(&name) {
                self.party_members.push(name);
            }
        }
    }

    /// `pr`: someone left the party.
    pub(super) fn on_party_remove(&mut self, data: &Value) {
        self.set_party_owner(data);
        let name = val_str(data.get("unm")).to_lowercase();
        if !name.is_empty() && name == self.me_key() {
            self.leave_party();
        } else {
            self.party_members.retain(|m| *m != name);
        }
    }

    /// The players of the map you joined, you among them: `uoBranch`.
    fn load_map_players(&mut self, data: &Value, now_ms: i64) {
        if let Some(users) = data.get("uoBranch").and_then(Value::as_array) {
            for u in users {
                let uname = val_str(u.get("strUsername")).to_owned();
                if uname.is_empty() {
                    continue;
                }
                let key = uname.to_lowercase();
                if key == self.me_key() || self.username.is_empty() {
                    if let Some(f) = u.get("strFrame").and_then(Value::as_str) {
                        self.str_frame = f.to_owned();
                    }
                    if let Some(p) = u.get("strPad").and_then(Value::as_str) {
                        self.str_pad = p.to_owned();
                    }
                }
                let mut leaf = u.clone();
                if let Some(au) = leaf.as_object_mut().and_then(|leaf| leaf.remove("au")) {
                    let hud = self.seed_hud_auras(&au, now_ms);
                    self.player_hud_auras.insert(key.clone(), hud);
                }
                let uid = val_i64(u.get("entID"));
                if uid > 0 {
                    self.avatars.insert(uid, leaf.clone());
                }
                self.uo_tree.insert(key, leaf);
            }
        }
    }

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

    pub(super) fn forget_asked_players(&mut self) {
        self.cell_ready = false;
        self.asked_players.clear();
    }

    /// The map's cell is set up (`World.playerInit`): from now on
    /// [`Self::take_players_to_ask_about`] has an answer.
    pub(crate) fn set_cell_ready(&mut self) {
        self.cell_ready = true;
    }

    /// The players in your cell whose data (`retrieveUserData`) hasn't been asked for, now counted
    /// as asked. You are one until your inventory is loaded.
    // Turu: the game asks again each time it draws a cell's players. A bot goes through cells much
    // faster and draws nobody, so once per map is enough.
    pub(crate) fn take_players_to_ask_about(&mut self) -> PlayersToAskAbout {
        let mut ask = PlayersToAskAbout::default();
        if !self.cell_ready {
            return ask;
        }
        let me = self.me_key();
        let my_uid = if self.uid > 0 {
            self.uid
        } else {
            val_i64(self.uo_tree.get(&me).and_then(|leaf| leaf.get("entID")))
        };
        if my_uid > 0 && !self.inv_loaded && self.asked_players.insert(my_uid) {
            ask.me = Some(my_uid);
        }
        for (name, leaf) in &self.uo_tree {
            let uid = val_i64(leaf.get("entID"));
            if uid > 0
                && uid != my_uid
                && *name != me
                && val_str(leaf.get("strFrame")).eq_ignore_ascii_case(&self.str_frame)
                && self.asked_players.insert(uid)
            {
                ask.others.push(uid);
            }
        }
        ask.others.sort_unstable();
        ask
    }

    /// Puts you in `cell` as `World.moveToCell` does: it lets go of your target every time, also
    /// for the cell you are in.
    pub(crate) fn enter_cell(&mut self, cell: &str, pad: &str) {
        self.str_frame = cell.to_owned();
        self.str_pad = pad.to_owned();
        self.update_my_leaf_cell();
        self.clear_target();
    }

    /// Lets go of a targeted player who went to another cell.
    fn drop_target_in_another_cell(&mut self) {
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

    /// The packets of `World.rest`, none in combat, dead or while its timer still runs.
    pub fn prepare_rest(&mut self, now_ms: i64) -> Option<[String; 2]> {
        let idle = self
            .uo_tree
            .get(&self.me_key())
            .is_some_and(|leaf| val_i64(leaf.get("intState")) == 1);
        let resting = self
            .rested_at
            .is_some_and(|at| (at..at + REST_TIMER_MS).contains(&now_ms));
        if !idle || resting {
            return None;
        }
        self.rested_at = Some(now_ms);
        // Both go to room 1, whatever the map.
        let ask = wire::xt("restRequest", &[""], 1);
        self.on_outgoing(&ask, now_ms);
        Some([ask, wire::xt("emotea", &["rest"], 1)])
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
