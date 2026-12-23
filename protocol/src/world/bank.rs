//! The bank: loading it and moving items between it and your bags.

use super::inv_cat::val_i64;
use super::inventory::{push_or_merge_item, sync_item_ienh};
use super::{WorldState, inv_cat};
use serde_json::Value;

impl WorldState {
    /// `loadBank`.
    pub(super) fn on_load_bank(&mut self, data: &Value) {
        if let Some(items) = data
            .get("items")
            .or_else(|| data.get("bank"))
            .and_then(Value::as_array)
        {
            tracing::debug!("protocol: loadBank loaded {} items", items.len());
            self.bank_items = items.clone();
            for it in &mut self.bank_items {
                sync_item_ienh(it);
            }
            self.bank_count = self
                .bank_items
                .iter()
                .filter(|it| !inv_cat::is_ac(it))
                .count() as i64;
            self.bank_loaded = true;
            self.popup_label = "Bank".into();
            self.rev_bank += 1;
        } else {
            tracing::debug!(
                "protocol: loadBank unexpected shape: keys={:?}",
                data.as_object().map(|o| o.keys().collect::<Vec<_>>())
            );
        }
    }

    /// `bankFromInv`: an item went from your bags to the bank.
    pub(super) fn on_bank_from_inv(&mut self, data: &Value) {
        let ok = data
            .get("bSuccess")
            .or_else(|| data.get("bitSuccess"))
            .is_none_or(|v| val_i64(Some(v)) != 0);
        if ok {
            let item_id = val_i64(data.get("ItemID"));
            if item_id > 0 {
                let moved = if let Some(pos) = self
                    .items
                    .iter()
                    .position(|it| val_i64(it.get("ItemID")) == item_id)
                {
                    self.rev_items += 1;
                    Some(self.items.remove(pos))
                } else if let Some(pos) = self
                    .house_items
                    .iter()
                    .position(|it| val_i64(it.get("ItemID")) == item_id)
                {
                    self.rev_house += 1;
                    Some(self.house_items.remove(pos))
                } else {
                    None
                };
                if let Some(item) = moved {
                    let non_ac = !inv_cat::is_ac(&item);
                    if push_or_merge_item(&mut self.bank_items, item) && non_ac {
                        self.bank_count = self.bank_count.saturating_add(1);
                    }
                    self.rev_bank += 1;
                    self.refresh_quest_statuses();
                }
            }
        }
    }

    /// `bankToInv`: an item went from the bank to your bags.
    pub(super) fn on_bank_to_inv(&mut self, data: &Value) {
        let ok = data
            .get("bSuccess")
            .or_else(|| data.get("bitSuccess"))
            .is_none_or(|v| val_i64(Some(v)) != 0);
        if ok {
            let item_id = val_i64(data.get("ItemID"));
            if item_id > 0
                && let Some(pos) = self
                    .bank_items
                    .iter()
                    .position(|it| val_i64(it.get("ItemID")) == item_id)
            {
                let mut item = self.bank_items.remove(pos);
                if !inv_cat::is_ac(&item) {
                    self.bank_count = self.bank_count.saturating_sub(1).max(0);
                }
                if inv_cat::is_house(&item) {
                    push_or_merge_item(&mut self.house_items, item);
                    self.rev_house += 1;
                } else {
                    sync_item_ienh(&mut item);
                    push_or_merge_item(&mut self.items, item);
                    self.rev_items += 1;
                }
                self.rev_bank += 1;
                self.refresh_quest_statuses();
            }
        }
    }

    /// `bankSwapInv`: a bag item and a bank item changed places.
    pub(super) fn on_bank_swap_inv(&mut self, data: &Value) {
        let ok = data
            .get("bSuccess")
            .or_else(|| data.get("bitSuccess"))
            .is_none_or(|v| val_i64(Some(v)) != 0);
        if ok {
            let inv_id = val_i64(data.get("invItemID"));
            let bank_id = val_i64(data.get("bankItemID"));
            let inv_item = (inv_id > 0)
                .then(|| {
                    self.items
                        .iter()
                        .position(|it| val_i64(it.get("ItemID")) == inv_id)
                        .map(|p| {
                            self.rev_items += 1;
                            self.items.remove(p)
                        })
                        .or_else(|| {
                            self.house_items
                                .iter()
                                .position(|it| val_i64(it.get("ItemID")) == inv_id)
                                .map(|p| {
                                    self.rev_house += 1;
                                    self.house_items.remove(p)
                                })
                        })
                })
                .flatten();
            let bank_item = (bank_id > 0)
                .then(|| {
                    self.bank_items
                        .iter()
                        .position(|it| val_i64(it.get("ItemID")) == bank_id)
                        .map(|p| self.bank_items.remove(p))
                })
                .flatten();
            let mut bank_delta: i64 = 0;
            if let Some(mut it) = bank_item {
                if !inv_cat::is_ac(&it) {
                    bank_delta -= 1;
                }
                if inv_cat::is_house(&it) {
                    push_or_merge_item(&mut self.house_items, it);
                    self.rev_house += 1;
                } else {
                    sync_item_ienh(&mut it);
                    push_or_merge_item(&mut self.items, it);
                    self.rev_items += 1;
                }
            }
            if let Some(it) = inv_item {
                let non_ac = !inv_cat::is_ac(&it);
                if push_or_merge_item(&mut self.bank_items, it) && non_ac {
                    bank_delta += 1;
                }
            }
            if bank_delta != 0 {
                self.bank_count = self.bank_count.saturating_add(bank_delta).max(0);
            }
            self.rev_bank += 1;
            self.refresh_quest_statuses();
        }
    }
}
