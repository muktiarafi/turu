//! Shops: what the loaded one sells, buying and selling.

use super::inv_cat::val_i64;
use super::{WorldState, inv_cat};
use serde_json::{Value, json};

impl WorldState {
    /// The loaded shop's entry for `item_id`; with several, the one with `shop_item_id`.
    pub(super) fn shop_entry(&self, item_id: i64, shop_item_id: Option<i64>) -> Option<&Value> {
        self.shop_info
            .as_ref()?
            .get("items")?
            .as_array()?
            .iter()
            .find(|it| {
                item_id > 0
                    && val_i64(it.get("ItemID")) == item_id
                    && shop_item_id.is_none_or(|id| val_i64(it.get("ShopItemID")) == id)
            })
    }

    /// `loadShop`.
    pub(super) fn on_load_shop(&mut self, data: &Value) {
        if let Some(si) = data.get("shopinfo") {
            self.shop_info = Some(si.clone());
            self.rev_shop += 1;
        }
    }

    /// `loadHairShop`.
    pub(super) fn on_load_hair_shop(&mut self, data: &Value) {
        if let Some(si) = data.get("hairshopinfo").or_else(|| data.get("shopinfo")) {
            self.hair_shop_info = Some(si.clone());
        }
    }

    /// `buyItem`: whether a purchase went through.
    pub(super) fn on_buy_item(&mut self, data: &Value, now_ms: i64) {
        self.link.answered("buyItem", now_ms);
        // Taken by a refusal too, so no later reply is charged for it.
        let asked = self.shop_buy_item.take();
        if val_i64(data.get("bitSuccess")) == 1 {
            let bought_id = val_i64(data.get("ItemID"));
            let bought_qty = val_i64(data.get("iQty")).max(1);
            let asked = asked.filter(|(id, _)| *id == bought_id).map(|(_, it)| it);
            // Bought from a shop that isn't loaded: the loaded one's entry still says what
            // the item is, but not what it cost there (the next `balance` will).
            let price_known = !matches!(asked, Some(None));
            let entry = asked
                .flatten()
                .or_else(|| self.shop_entry(bought_id, None).cloned());
            if let Some(mut entry) = entry {
                // The reply has no price: AQW charges the shop entry's. The materials of a
                // merge go with the `turnIn` the server sends before this reply.
                let cost = val_i64(entry.get("iCost")).saturating_mul(bought_qty);
                if price_known && cost > 0 {
                    let key = if inv_cat::is_ac(&entry) {
                        "intCoins"
                    } else {
                        "intGold"
                    };
                    let cur = val_i64(self.my_obj_data.get(key));
                    self.my_obj_data
                        .insert(key.into(), json!(cur.saturating_sub(cost).max(0)));
                }
                if let Some(obj) = entry.as_object_mut() {
                    if let Some(cid) = data.get("CharItemID") {
                        obj.insert("CharItemID".into(), cid.clone());
                    }
                    obj.insert("iQty".into(), json!(bought_qty));
                    obj.remove("iQtyNow");
                }
                self.apply_single_item_grant(&entry);
            }
            self.rev_items += 1;
            self.refresh_quest_statuses();
        }
    }

    /// `sellItem`.
    pub(super) fn on_sell_item(&mut self, data: &Value, now_ms: i64) {
        self.link.answered("sellItem", now_ms);
        let char_item_id = val_i64(data.get("CharItemID"));
        let qty_now = val_i64(data.get("iQtyNow"));
        let cost = val_i64(data.get("intAmount"));
        let is_ac = val_i64(data.get("bCoins")) == 1;
        if cost > 0 {
            let key = if is_ac { "intCoins" } else { "intGold" };
            let cur = val_i64(self.my_obj_data.get(key));
            self.my_obj_data
                .insert(key.into(), json!(cur.saturating_add(cost)));
        }
        if char_item_id > 0 {
            if qty_now <= 0 {
                self.items
                    .retain(|it| val_i64(it.get("CharItemID")) != char_item_id);
            } else if let Some(it) = self
                .items
                .iter_mut()
                .find(|it| val_i64(it.get("CharItemID")) == char_item_id)
                && let Some(obj) = it.as_object_mut()
            {
                obj.insert("iQty".into(), json!(qty_now));
            }
            self.rev_items += 1;
            self.refresh_quest_statuses();
        }
    }
}
