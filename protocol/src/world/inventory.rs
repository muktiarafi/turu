//! What you own: bags, drops, equipment, enhancements, gold, boosts, class points and factions.

use super::inv_cat::{is_truthy_flag, val_i64, val_str};
use super::{WorldState, inv_cat, opt_i64, reply_ok};
use serde_json::{Map, Value, json};

/// What a bag, bank, house or loadout slot costs.
const SLOT_PRICE_ACS: i64 = 200;

impl WorldState {
    /// `loadFactions`.
    pub(super) fn on_load_factions(&mut self, data: &Value) {
        if let Some(factions) = data.get("factions").and_then(Value::as_array) {
            self.factions = factions.clone();
            for f in &mut self.factions {
                inv_cat::init_faction(f);
            }
        }
    }

    /// `addFaction`.
    pub(super) fn on_add_faction(&mut self, data: &Value) {
        if let Some(mut f) = data.get("faction").cloned() {
            inv_cat::init_faction(&mut f);
            let fid = val_i64(f.get("FactionID"));
            if fid > 0
                && let Some(existing) = self
                    .factions
                    .iter_mut()
                    .find(|e| val_i64(e.get("FactionID")) == fid)
            {
                *existing = f;
            } else {
                self.factions.push(f);
            }
        }
    }

    /// `loadInventoryBig`: your bags, factions and slot counts after a login.
    pub(super) fn on_load_inventory_big(&mut self, data: &Value) {
        let mut bags_changed = false;
        if let Some(items) = data.get("items").and_then(Value::as_array) {
            self.items = items.clone();
            for it in &mut self.items {
                sync_item_ienh(it);
            }
            self.rev_items += 1;
            self.seed_initial_class_points();
            bags_changed = true;
        }
        if let Some(hitems) = data.get("hitems").and_then(Value::as_array) {
            self.house_items = hitems.clone();
            self.rev_house += 1;
            bags_changed = true;
        }
        if let Some(factions) = data.get("factions").and_then(Value::as_array) {
            self.factions = factions.clone();
            for f in &mut self.factions {
                inv_cat::init_faction(f);
            }
        }
        if let Some(ms) = data.get("iMiscSlots") {
            let v = val_i64(Some(ms));
            if v > 0 {
                self.misc_slots = v;
            }
        }
        if let Some(bc) = opt_i64(data.get("bankCount")) {
            self.bank_count = bc.max(0);
        }
        if let Some(guild) = data.get("guild").filter(|guild| !guild.is_null()) {
            self.set_my_guild(Some(guild));
        }
        self.inv_loaded = true;
        if bags_changed {
            self.refresh_quest_statuses();
        }
    }

    /// `initInventory`.
    pub(super) fn on_init_inventory(&mut self, data: &Value) {
        if let Some(items) = data.get("items").and_then(Value::as_array) {
            self.items = items.clone();
            for it in &mut self.items {
                sync_item_ienh(it);
            }
            self.rev_items += 1;
            self.inv_loaded = true;
            self.seed_initial_class_points();
            self.refresh_quest_statuses();
        }
    }

    /// `loadHouseInventory`.
    pub(super) fn on_load_house_inventory(&mut self, data: &Value) {
        if let Some(items) = data
            .get("hitems")
            .or_else(|| data.get("items"))
            .and_then(Value::as_array)
        {
            self.house_items = items.clone();
            self.rev_house += 1;
            self.refresh_quest_statuses();
        }
    }

    /// `dropItem`: items offered to you.
    pub(super) fn on_drop_item(&mut self, data: &Value) {
        if let Some(items) = data.get("items").and_then(Value::as_object) {
            for (key, item) in items {
                let id = val_i64(item.get("ItemID"));
                let id = if id > 0 {
                    id
                } else {
                    key.parse::<i64>().unwrap_or(0)
                };
                if id > 0 {
                    self.pending_drops.insert(id, item.clone());
                }
            }
        }
    }

    /// `getDrop`: a drop you took.
    pub(super) fn on_get_drop(&mut self, data: &Value) {
        if val_i64(data.get("bSuccess")) != 0 {
            let item_id = val_i64(data.get("ItemID"));
            if item_id > 0 {
                // The reply doesn't say what the item is; the `dropItem` did.
                let mut merged = match self.pending_drops.remove(&item_id) {
                    Some(Value::Object(drop)) => drop,
                    _ => Map::new(),
                };
                if let Some(obj) = data.as_object() {
                    for (k, v) in obj {
                        if !matches!(k.as_str(), "cmd" | "bSuccess" | "sMsg") {
                            merged.insert(k.clone(), v.clone());
                        }
                    }
                }
                self.apply_single_item_grant(&Value::Object(merged));
            }
        }
    }

    /// `enhanceItemShop` and `enhanceItemLocal`.
    pub(super) fn on_enhance_item(&mut self, data: &Value) {
        if reply_ok(data) {
            let mut target_ids: Vec<i64> = data
                .get("ItemIDs")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .map(|v| val_i64(Some(v)))
                        .filter(|&id| id > 0)
                        .collect()
                })
                .unwrap_or_default();
            let single_id = val_i64(data.get("ItemID"));
            if single_id > 0 && !target_ids.contains(&single_id) {
                target_ids.push(single_id);
            }
            let enh = data.get("enh").unwrap_or(data);
            let mut updated = false;
            for target_id in target_ids {
                if let Some(item) = self
                    .items
                    .iter_mut()
                    .find(|i| val_i64(i.get("ItemID")) == target_id)
                    && let Some(obj) = item.as_object_mut()
                {
                    let enh_id = val_i64(
                        enh.get("EnhID")
                            .or_else(|| enh.get("iEnh"))
                            .or_else(|| data.get("enh").and_then(|e| e.get("ItemID"))),
                    );
                    if enh_id > 0 {
                        obj.insert("EnhID".into(), json!(enh_id));
                        obj.insert("iEnh".into(), json!(enh_id));
                    }
                    if let Some(lvl) = enh.get("EnhLvl").or_else(|| enh.get("iLvl")) {
                        obj.insert("EnhLvl".into(), json!(val_i64(Some(lvl))));
                    }
                    if let Some(pat) = enh
                        .get("EnhPatternID")
                        .or_else(|| enh.get("EnhPID"))
                        .or_else(|| enh.get("PatternID"))
                    {
                        obj.insert("EnhPatternID".into(), json!(val_i64(Some(pat))));
                    }
                    if let Some(dps) = enh.get("EnhDPS").or_else(|| enh.get("iDPS")) {
                        obj.insert("EnhDPS".into(), json!(val_i64(Some(dps))));
                    }
                    if let Some(rty) = enh.get("EnhRty").or_else(|| enh.get("iRty")) {
                        obj.insert("EnhRty".into(), json!(val_i64(Some(rty))));
                    }
                    if let Some(rng) = enh.get("EnhRng") {
                        obj.insert("EnhRng".into(), json!(val_i64(Some(rng))));
                    }
                    let proc_id = val_i64(enh.get("ProcID"));
                    obj.insert("ProcID".into(), json!(proc_id));
                    if let Some(meta) = enh.get("sMeta").and_then(Value::as_str) {
                        obj.insert("sMeta".into(), Value::String(meta.to_owned()));
                    }
                    updated = true;
                }
            }
            if updated {
                self.rev_items += 1;
            }
            let cost = val_i64(data.get("iCost"));
            if cost > 0 {
                self.add_money(val_i64(data.get("bCoins")) != 0, -cost);
            }
        }
    }

    /// Adds `amount` (negative to pay) to your ACs (`coins`) or your gold, never below 0.
    pub(super) fn add_money(&mut self, coins: bool, amount: i64) {
        let key = if coins { "intCoins" } else { "intGold" };
        let cur = val_i64(self.my_obj_data.get(key));
        self.my_obj_data
            .insert(key.into(), json!(cur.saturating_add(amount).max(0)));
    }

    /// `xpboost`, `gboost`, `repboost` and `cpboost`: a boost started or ended.
    pub(super) fn on_boost(&mut self, cmd: &str, data: &Value) {
        let counter = match cmd {
            "xpboost" => "iBoostXP",
            "gboost" => "iBoostG",
            "repboost" => "iBoostRep",
            _ => "iBoostCP",
        };
        if val_str(data.get("op")) == "+" {
            self.my_obj_data
                .insert(counter.into(), json!(val_i64(data.get("iSecsLeft"))));
        } else {
            self.my_obj_data.remove(counter);
        }
    }

    /// `removeItem`.
    pub(super) fn on_remove_item(&mut self, data: &Value) {
        let item_id = val_i64(data.get("ItemID"));
        if item_id > 0 {
            self.set_quantity_left("ItemID", item_id, val_i64(data.get("iQtyNow")));
        }
    }

    /// Leaves `left` of the item whose `id_field` is `id`, none when 0: in your bags, else in your
    /// house items (`Avatar.removeItem`).
    pub(super) fn set_quantity_left(&mut self, id_field: &str, id: i64, left: i64) {
        let is_it = |it: &Value| val_i64(it.get(id_field)) == id;
        let (bag, rev) = if self.items.iter().any(is_it) {
            (&mut self.items, &mut self.rev_items)
        } else if self.house_items.iter().any(is_it) {
            (&mut self.house_items, &mut self.rev_house)
        } else {
            return;
        };
        if left <= 0 {
            bag.retain(|it| !is_it(it));
        } else if let Some(obj) = bag
            .iter_mut()
            .find(|it| is_it(it))
            .and_then(Value::as_object_mut)
        {
            obj.insert("iQty".into(), json!(left));
        }
        *rev += 1;
        self.refresh_quest_statuses();
    }

    /// `equipItem` (`equip`) and `unequipItem`, yours or another player's.
    pub(super) fn on_equip_item(&mut self, data: &Value, equip: bool) {
        let uid = val_i64(data.get("uid"));
        let is_me = uid == 0 || uid == self.uid;
        let item_id = val_i64(data.get("ItemID"));
        let mut slot = val_str(data.get("strES").or_else(|| data.get("sES"))).to_owned();
        if is_me
            && slot.is_empty()
            && let Some(found) = self
                .items
                .iter()
                .find(|it| val_i64(it.get("ItemID")) == item_id)
        {
            slot = val_str(found.get("sES")).to_owned();
        }
        let mut matched_item: Option<Value> = None;
        if is_me {
            for it in &mut self.items {
                let id = val_i64(it.get("ItemID"));
                if let Some(obj) = it.as_object_mut() {
                    if id == item_id {
                        obj.insert("bEquip".into(), json!(i64::from(equip)));
                        matched_item = Some(Value::Object(obj.clone()));
                    } else if equip && !slot.is_empty() && val_str(obj.get("sES")) == slot {
                        obj.insert("bEquip".into(), json!(0));
                    }
                }
            }
            if !slot.is_empty() {
                if equip {
                    let entry = build_eqp_entry(data, matched_item.as_ref());
                    let eqp = ensure_eqp_map(&mut self.my_obj_data);
                    eqp.insert(slot.clone(), entry);
                } else if let Some(eqp) = self
                    .my_obj_data
                    .get_mut("eqp")
                    .and_then(Value::as_object_mut)
                {
                    eqp.remove(&slot);
                }
            }
            self.rev_items += 1;
        }
        if uid > 0
            && !slot.is_empty()
            && let Some(avatar) = self.avatars.get_mut(&uid).and_then(Value::as_object_mut)
        {
            if equip {
                let entry = build_eqp_entry(data, matched_item.as_ref());
                let eqp = ensure_eqp_map(avatar);
                eqp.insert(slot, entry);
            } else if let Some(eqp) = avatar.get_mut("eqp").and_then(Value::as_object_mut) {
                eqp.remove(&slot);
            }
        }
    }

    /// `updateClass`: your class and its points.
    pub(super) fn on_update_class(&mut self, data: &Value) {
        let uid = val_i64(data.get("uid"));
        if uid == self.uid || uid == 0 {
            if let Some(name) = data.get("sClassName").and_then(Value::as_str) {
                self.my_obj_data
                    .insert("strClassName".into(), Value::String(name.to_owned()));
            }
            if let Some(cp) = data.get("iCP") {
                self.set_class_points(val_i64(Some(cp)));
            }
            self.rev_items += 1;
        }
    }

    /// `addGoldExp`: gold, experience, class points and reputation you earned.
    pub(super) fn on_add_gold_exp(&mut self, data: &Value) {
        if let Some(gold) = data.get("intGold") {
            let cur = val_i64(self.my_obj_data.get("intGold"));
            self.my_obj_data.insert(
                "intGold".into(),
                json!(cur.saturating_add(val_i64(Some(gold)))),
            );
        }
        if let Some(exp) = data.get("intExp") {
            let cur = val_i64(self.my_obj_data.get("intExp"));
            self.my_obj_data.insert(
                "intExp".into(),
                json!(cur.saturating_add(val_i64(Some(exp)))),
            );
        }
        if let Some(cp) = data.get("iCP") {
            let add = val_i64(Some(cp));
            let cur = val_i64(self.my_obj_data.get("iCP"));
            self.set_class_points(cur.saturating_add(add));
            self.rev_items += 1;
        }
        let fid = val_i64(data.get("FactionID"));
        let add_rep = val_i64(data.get("iRep"));
        if fid > 0 && add_rep != 0 {
            for f in &mut self.factions {
                if val_i64(f.get("FactionID")) == fid {
                    if let Some(obj) = f.as_object_mut() {
                        let next = val_i64(obj.get("iRep")).saturating_add(add_rep);
                        obj.insert("iRep".into(), json!(next));
                    }
                    inv_cat::init_faction(f);
                    break;
                }
            }
        }
    }

    /// `levelUp`.
    pub(super) fn on_level_up(&mut self, data: &Value) {
        if let Some(lvl) = data.get("intLevel") {
            self.my_obj_data.insert("intLevel".into(), lvl.clone());
        }
        if let Some(xp) = data.get("xp") {
            self.my_obj_data
                .insert("intExp".into(), json!(val_i64(Some(xp))));
        }
        if let Some(req) = data.get("intExpToLevel") {
            self.my_obj_data.insert("intExpToLevel".into(), req.clone());
        }
    }

    /// `balance`: your gold, experience, ACs and upgrade days.
    pub(super) fn on_balance(&mut self, data: &Value) {
        for field in ["intGold", "intExp", "intCoins", "iUpgDays"] {
            if let Some(v) = data.get(field)
                && !v.is_null()
            {
                self.my_obj_data.insert(field.into(), v.clone());
            }
        }
    }

    /// `buyBagSlots`, `buyBankSlots`, `buyHouseSlots` and `buyLoadoutSlots`: more room, for ACs.
    pub(super) fn on_buy_slots(&mut self, cmd: &str, data: &Value) {
        if val_i64(data.get("bitSuccess")) != 1 {
            return;
        }
        let counter = match cmd {
            "buyBagSlots" => "iBagSlots",
            "buyBankSlots" => "iBankSlots",
            "buyHouseSlots" => "iHouseSlots",
            _ => "iLoadoutSlots",
        };
        let bought = val_i64(data.get("iSlots"));
        let held = val_i64(self.my_obj_data.get(counter));
        self.my_obj_data
            .insert(counter.into(), json!(held.saturating_add(bought)));
        self.add_money(true, bought.saturating_mul(-SLOT_PRICE_ACS));
    }

    /// `getAdReward`: gold, and perhaps ACs, for a watched ad.
    pub(super) fn on_ad_reward(&mut self, data: &Value) {
        let watched = val_i64(self.my_obj_data.get("iDailyAds"));
        self.my_obj_data
            .insert("iDailyAds".into(), json!(watched.saturating_add(1)));
        self.add_money(false, val_i64(data.get("iGold")));
        self.add_money(true, val_i64(data.get("iCoins")));
    }

    /// `genderSwap`: your new gender and hair or another player's; yours costs ACs.
    pub(super) fn on_gender_swap(&mut self, data: &Value) {
        let uid = val_i64(data.get("uid"));
        if val_i64(data.get("bitSuccess")) != 1 || uid <= 0 {
            return;
        }
        let is_me = uid == self.uid;
        if is_me {
            self.add_money(true, val_i64(data.get("intCoins")).saturating_neg());
        }
        let avatar = self.avatars.get_mut(&uid).and_then(Value::as_object_mut);
        for looks in avatar
            .into_iter()
            .chain(is_me.then_some(&mut self.my_obj_data))
        {
            for (field, from) in [
                ("strGender", "gender"),
                ("HairID", "HairID"),
                ("strHairName", "strHairName"),
                ("strHairFilename", "strHairFilename"),
            ] {
                if let Some(value) = data.get(from) {
                    looks.insert(field.into(), value.clone());
                }
            }
        }
    }

    /// `Wheel`: a Wheel of Doom spin's two sure items and, often, its prize.
    pub(super) fn on_wheel(&mut self, data: &Value) {
        let sure = |id: &str| data.get("dropItems").and_then(|items| items.get(id));
        let qty = data
            .get("dropQty")
            .filter(|qty| !qty.is_null())
            .map_or(1, |qty| val_i64(Some(qty)));
        for (item, char_item, qty) in [
            (sure("18927"), "charItem1", qty),
            (sure("19189"), "charItem2", 1),
            (data.get("Item"), "CharItemID", 1),
        ] {
            let Some(mut item) = item.and_then(Value::as_object).cloned() else {
                continue;
            };
            let is_prize = char_item == "CharItemID";
            if is_prize || self.owned_item(val_i64(item.get("ItemID"))).is_none() {
                item.insert("bBank".into(), json!(0));
            }
            if let Some(id) = data.get(char_item) {
                item.insert("CharItemID".into(), id.clone());
            }
            item.insert("iQty".into(), json!(qty));
            self.apply_single_item_grant(&Value::Object(item));
        }
        // The game's handler runs on into `powerGem`'s.
        self.on_power_gem(data);
    }

    /// `powerGem`: items by ID. Of one you own, it only tells the quantity you got.
    pub(super) fn on_power_gem(&mut self, data: &Value) {
        for item in granted_items(data) {
            let mut grant = item.clone();
            if let Some((held, in_bank)) = self.owned_item(val_i64(item.get("ItemID"))) {
                grant = held.clone();
                if let Some(grant) = grant.as_object_mut() {
                    grant.remove("iQtyNow");
                    grant.insert("bBank".into(), json!(i64::from(in_bank)));
                    grant.insert("iQty".into(), json!(val_i64(item.get("iQty"))));
                }
            }
            self.apply_single_item_grant(&grant);
        }
    }

    /// The item in your bags, house items or bank, and whether it's in the bank.
    fn owned_item(&self, item_id: i64) -> Option<(&Value, bool)> {
        [
            (&self.items, false),
            (&self.house_items, false),
            (&self.bank_items, true),
        ]
        .into_iter()
        .find_map(|(items, in_bank)| Some((inv_cat::owned(items, item_id)?, in_bank)))
    }

    pub(super) fn apply_item_grants(&mut self, data: &Value) {
        for item in granted_items(data) {
            self.apply_single_item_grant(&item);
        }
    }

    /// Applies a client-side item grant (used by `world.myAvatar.addItem`).
    pub fn add_item(&mut self, item: &Value) {
        if item.is_object() {
            self.apply_single_item_grant(item);
        }
    }

    pub(super) fn apply_single_item_grant(&mut self, item: &Value) {
        let item_id = val_i64(item.get("ItemID"));
        if item_id <= 0 {
            return;
        }
        let is_temp = val_i64(item.get("bTemp")) == 1
            || self
                .temp_items
                .iter()
                .any(|x| val_i64(x.get("ItemID")) == item_id);
        // As `Avatar.addItem`: classes stay in your bags, and what you hold goes to the bank first.
        let is_bank = !is_temp
            && val_i64(item.get("bBank")) == 1
            && !inv_cat::is_class(item)
            && !self
                .owned_item(item_id)
                .is_some_and(|(held, _)| inv_cat::is_class(held));
        if is_bank {
            self.move_to_bank(item_id);
        }
        // A reply may name only the item's ID.
        let is_house = !is_temp
            && !is_bank
            && (inv_cat::is_house(item) || inv_cat::owned(&self.house_items, item_id).is_some());
        let target_vec = if is_temp {
            self.rev_temp += 1;
            &mut self.temp_items
        } else if is_bank {
            self.rev_bank += 1;
            &mut self.bank_items
        } else if is_house {
            self.rev_house += 1;
            &mut self.house_items
        } else {
            self.rev_items += 1;
            &mut self.items
        };
        let grant = val_i64(item.get("iQty"));
        let now_qty = item.get("iQtyNow").map(|v| val_i64(Some(v)));
        let cap = val_i64(item.get("iStk"));
        if let Some(existing) = target_vec
            .iter_mut()
            .find(|x| val_i64(x.get("ItemID")) == item_id)
            && let Some(obj) = existing.as_object_mut()
        {
            let held = val_i64(obj.get("iQty"));
            // Non-temp `addItems` carries the server's authoritative `iQtyNow`; two drops in
            // the same server tick can both report the same `iQtyNow` (e.g. 9) when only one
            // persisted, so overriding it with `held + grant` desyncs inventory and triggers
            // `Missing Turn In Item` loops. Keep the lagging-`iQtyNow` heuristic for temp items.
            let next = if is_temp {
                inv_cat::stack_after_grant(held, grant, now_qty, cap)
            } else {
                now_qty.unwrap_or_else(|| held.saturating_add(grant))
            };
            obj.insert("iQty".into(), json!(next));
        } else {
            let mut inserted = item.clone();
            if let Some(obj) = inserted.as_object_mut()
                && let Some(q) = now_qty
            {
                obj.insert("iQty".into(), json!(q));
            }
            sync_item_ienh(&mut inserted);
            let new_bank_non_ac = is_bank && !inv_cat::is_ac(&inserted);
            target_vec.push(inserted);
            if new_bank_non_ac {
                self.bank_count = self.bank_count.saturating_add(1);
            }
        }
        self.refresh_quest_statuses();
    }

    /// Seeds `iCP` / `iRank` / `iCurCP` / `iCPToRank` (and `strClassName` if empty) from the
    /// equipped Class item when `iCP == 0` on `loadInventoryBig` / `initInventory`, matching
    /// `Game*.swf` before `updateClass` arrives.
    fn seed_initial_class_points(&mut self) {
        if val_i64(self.my_obj_data.get("iCP")) != 0 {
            return;
        }
        let Some((class_name, cp)) = self.items.iter().find_map(|it| {
            (inv_cat::is_class(it) && is_truthy_flag(it.get("bEquip")))
                .then(|| (val_str(it.get("sName")).to_owned(), val_i64(it.get("iQty"))))
        }) else {
            return;
        };
        if val_str(self.my_obj_data.get("strClassName")).is_empty() && !class_name.is_empty() {
            self.my_obj_data
                .insert("strClassName".into(), Value::String(class_name));
        }
        if cp > 0 || !self.my_obj_data.contains_key("iRank") {
            self.set_class_points(cp.max(0));
        }
    }

    pub(super) fn set_class_points(&mut self, cp: i64) {
        let thresholds = inv_cat::rank_thresholds();
        let max_cp = thresholds[thresholds.len() - 1];
        let clamped = cp.clamp(0, max_cp);
        let rank = inv_cat::rank_from_points(clamped);
        let idx = (rank.clamp(1, 10) - 1) as usize;
        let cur_cp = clamped - thresholds[idx];
        let cp_to_rank = if rank < 10 {
            thresholds[idx + 1] - thresholds[idx]
        } else {
            0
        };
        self.my_obj_data.insert("iCP".into(), json!(clamped));
        self.my_obj_data.insert("iRank".into(), json!(rank));
        self.my_obj_data.insert("iCurCP".into(), json!(cur_cp));
        self.my_obj_data
            .insert("iCPToRank".into(), json!(cp_to_rank));

        // Keep the active Class inventory item's `iQty` synchronized with cumulative CP so
        // scripts checking non-equipped class ranks via inventory items see earned rank-ups.
        // Match `strClassName` first because AQW sends `updateClass` ~180 ms BEFORE `equipItem`,
        // while `bEquip == 1` still points at the previously equipped class.
        let class_name = val_str(self.my_obj_data.get("strClassName"));
        let by_name = (!class_name.is_empty()).then(|| {
            self.items.iter_mut().find(|it| {
                inv_cat::is_class(it) && val_str(it.get("sName")).eq_ignore_ascii_case(class_name)
            })
        });
        let target = match by_name.flatten() {
            Some(item) => Some(item),
            None => self
                .items
                .iter_mut()
                .find(|it| inv_cat::is_class(it) && val_i64(it.get("bEquip")) == 1),
        };
        if let Some(obj) = target.and_then(Value::as_object_mut) {
            obj.insert("iQty".into(), json!(clamped));
        }
    }

    /// Returns cumulative class points (`iQty`) for inventory item `item_id`, or `0` if absent
    /// (`world.myAvatar.getCPByID(itemId)`).
    #[must_use]
    pub fn cp_by_id(&self, item_id: i64) -> i64 {
        if item_id <= 0 {
            return 0;
        }
        self.items
            .iter()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
            .map_or(0, |it| val_i64(it.get("iQty")))
    }

    /// Returns reputation points (`iRep`) for `faction_id`, or `0` if unknown
    /// (`world.myAvatar.getRep(factionId)`).
    #[must_use]
    pub fn faction_rep(&self, faction_id: i64) -> i64 {
        if faction_id <= 0 {
            return 0;
        }
        self.factions
            .iter()
            .find(|f| val_i64(f.get("FactionID")) == faction_id)
            .map_or(0, |f| val_i64(f.get("iRep")))
    }
}

/// The items of a reply's `items`, a list or an object by item ID, each with its `ItemID`.
fn granted_items(data: &Value) -> Vec<Value> {
    match data.get("items") {
        Some(Value::Array(items)) => items.clone(),
        Some(Value::Object(items)) => items
            .iter()
            .filter_map(|(key, item)| {
                let mut item = item.as_object()?.clone();
                if val_i64(item.get("ItemID")) <= 0 {
                    let id = key.parse::<i64>().ok().filter(|&id| id > 0)?;
                    item.insert("ItemID".into(), json!(id));
                }
                Some(Value::Object(item))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn ensure_eqp_map(obj: &mut Map<String, Value>) -> &mut Map<String, Value> {
    let needs_init = !obj.get("eqp").is_some_and(Value::is_object);
    if needs_init {
        obj.insert("eqp".into(), Value::Object(Map::new()));
    }
    obj.get_mut("eqp")
        .and_then(Value::as_object_mut)
        .expect("eqp initialized as object above")
}

fn build_eqp_entry(data: &Value, item: Option<&Value>) -> Value {
    let mut entry = Map::new();
    for field in ["ItemID", "sFile", "sLink", "sType", "sMeta"] {
        if let Some(v) = data
            .get(field)
            .filter(|v| !v.is_null())
            .or_else(|| item.and_then(|it| it.get(field)).filter(|v| !v.is_null()))
        {
            entry.insert(field.into(), v.clone());
        }
    }
    Value::Object(entry)
}

/// Mirrors `EnhID` to `iEnh` on non-Class items when `EnhID > 0` and `iEnh` is absent.
/// Class items deliberately keep `iEnh` unset until explicitly enhanced via `enhanceItemShop` /
/// `enhanceItemLocal` (matching `enhance_equipped.tape.jsonl.gz`).
pub(super) fn sync_item_ienh(item: &mut Value) {
    if inv_cat::is_class(item) {
        return;
    }
    if let Some(obj) = item.as_object_mut()
        && !obj.contains_key("iEnh")
    {
        let enh_id = val_i64(obj.get("EnhID"));
        if enh_id > 0 {
            obj.insert("iEnh".into(), json!(enh_id));
        }
    }
}

/// Appends `item` to `bag`, or merges `iQty` into an existing stack with the same positive
/// `ItemID`. Returns `true` if a new entry was pushed, `false` if merged into an existing stack.
pub(super) fn push_or_merge_item(bag: &mut Vec<Value>, item: Value) -> bool {
    let item_id = val_i64(item.get("ItemID"));
    if item_id > 0
        && let Some(existing) = bag
            .iter_mut()
            .find(|it| val_i64(it.get("ItemID")) == item_id)
        && let Some(obj) = existing.as_object_mut()
    {
        let held = val_i64(obj.get("iQty"));
        let moved = val_i64(item.get("iQty")).max(0);
        obj.insert("iQty".into(), json!(held.saturating_add(moved)));
        return false;
    }
    bag.push(item);
    true
}
