//! Static map SWF metadata and map-specific ActionScript hooks.
//!
//! On `moveToArea`, AQW sends `strMapFileName` (e.g. `ChiralValley/town-Mobius-21Feb14.swf`).
//! Without Flash, this module fetches that SWF asynchronously through `turu_frontend::game_files`
//! (sharing the on-disk HTTP cache), extracts:
//! 1. Cells, pads, and doors via [`turu_frontend::map_pads::scan`] (tags 43 and 86),
//! 2. Map items and quest guards via [`turu_frontend::map_items::scan`],
//! 3. `mtcid` (`moveToCellByIDb`) pad mappings via a static AVM2 bytecode scan (Layer 1) merged
//!    with an embedded + user-overridable `map-hooks.json` table (Layer 2), and
//! 4. Uncompressed SWF bytes for [`turu_bot::host::FlashHost::loaded_swf`].
//!
//! `moveToArea` never blocks on the download. Callers that need cell/pad metadata before the fetch
//! completes call [`MapMetaLoader::wait_for`] **outside any `WorldState` lock** with a bounded
//! timeout shorter than `HostError::Timeout`.

use crate::ProtocolError;
use crate::world::WorldState;
use parking_lot::{Condvar, Mutex, RwLock};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use swf::avm2::read::Reader;
use swf::avm2::types::{AbcFile, ConstantPool, Multiname, Op};
use swf::extensions::ReadSwfExt;
use tokio::sync::watch;
use turu_frontend::map_pads::MapCells;

pub const DEFAULT_MAPS_BASE_URL: &str = "https://game.aq.com/game/gamefiles/maps/";
pub const DEFAULT_MAP_WAIT_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_CACHED_MAPS: usize = 16;
const MAX_LOGGED_UNHANDLED: usize = 512;
const MAX_MAP_FILE_NAME_LEN: usize = 512;

/// Fetch callback used by [`MapMetaLoader`]: takes a full map SWF URL and returns raw SWF bytes.
pub type SwfFetcher = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// Default fetcher backed by `turu_frontend::game_files::fetch` (shared disk HTTP cache).
pub fn default_fetcher() -> SwfFetcher {
    Arc::new(turu_frontend::game_files::fetch)
}

/// Default fetcher bound to a specific optional proxy URL (shared disk HTTP cache).
pub fn default_fetcher_with_proxy(proxy: Option<String>) -> SwfFetcher {
    Arc::new(move |url| turu_frontend::game_files::fetch_with_proxy(url, proxy.as_deref()))
}

/// When a map-specific hook fires.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(tag = "trigger", rename_all = "snake_case")]
pub enum HookTrigger {
    CellEnter {
        cell: String,
    },
    /// You died. With `mon_map_id`, only to that monster: the map's own
    /// `eventTrigger({cmd: "playerDeath", monPad, userID})`.
    PlayerDeath {
        #[serde(default)]
        mon_map_id: Option<i64>,
    },
    /// A monster died: the map's own `eventTrigger({cmd: "monDeath", args: MonMapID})`.
    MonsterDeath {
        mon_map_id: i64,
    },
    /// A monster was hit and is below this percentage of its maximum HP (a map's
    /// `responseEvent`). Runs once until the monster dies.
    MonsterHp {
        mon_map_id: i64,
        below_percent: i64,
    },
    Event {
        name: String,
    },
}

/// A data-driven map-specific action triggered by a server event or cell entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MapHook {
    #[serde(flatten)]
    pub trigger: HookTrigger,
    #[serde(default)]
    pub quest_id: Option<i64>,
    /// Runs the hook only while this quest slot has this value (`[slot, value]`, the maps'
    /// `getQuestValue(slot) == value`), whether or not a quest is accepted.
    #[serde(default)]
    pub quest_value: Option<(i64, i64)>,
    /// Skips the hook while the player has this temporary item (the maps' `checkTempItem`).
    #[serde(default)]
    pub unless_temp_item: Option<i64>,
    /// Runs the hook only once this many of these monsters (`[[MonMapID, ...], kills]`) have died
    /// since you joined the map.
    #[serde(default)]
    pub min_kills: Option<(Vec<i64>, u32)>,
    #[serde(default)]
    pub map_item_id: Option<i64>,
    /// Turns this quest in, `complete_after_ms` later (the maps' `mapInfo.delayedTurnin` waits
    /// 3000). By then `quest_id` and `quest_value` must still hold, and the quest to turn in
    /// must not be known to lack items.
    // Turu: some maps turn in without that check; the server would only refuse it.
    #[serde(default)]
    pub complete_quest: Option<i64>,
    /// The reward `tryQuestComplete` names; -1, the game's default, when it isn't given.
    #[serde(default)]
    pub complete_item_id: Option<i64>,
    #[serde(default)]
    pub complete_after_ms: u64,
    #[serde(default)]
    pub move_to: Option<(String, String)>,
}

/// A monster that lost HP, and what it has left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HpDrop {
    pub mon_map_id: i64,
    pub after: i64,
    pub max: i64,
}

impl HpDrop {
    /// Whether this drop left the monster below `percent` of its maximum.
    fn is_below(&self, percent: i64) -> bool {
        self.max > 0 && self.after.saturating_mul(100) < self.max.saturating_mul(percent)
    }
}

#[derive(Debug, Default, Clone, Deserialize)]
struct MapHookEntry {
    #[serde(default)]
    mtcid: HashMap<String, (String, String)>,
    #[serde(default)]
    hooks: Vec<MapHook>,
}

#[derive(Debug, Default, Deserialize)]
struct MapHooksFile {
    #[serde(default)]
    maps: HashMap<String, MapHookEntry>,
}

/// Embedded + optional `<data>/map-hooks.json` fallback table (Layer 2).
#[derive(Debug, Default, Clone)]
pub struct MapHookTable {
    maps: HashMap<String, MapHookEntry>,
}

impl MapHookTable {
    /// Loads the embedded default table and merges `override_path` if it exists.
    pub fn load(override_path: Option<&Path>) -> Self {
        let mut table =
            Self::from_json(include_str!("map_hooks_default.json")).unwrap_or_else(|e| {
                tracing::warn!("embedded map_hooks_default.json failed to parse: {e}");
                Self::default()
            });
        if let Some(path) = override_path
            && path.exists()
        {
            match std::fs::read_to_string(path) {
                Ok(text) => match Self::from_json(&text) {
                    Ok(extra) => table.merge(extra),
                    Err(e) => tracing::warn!("ignoring invalid {}: {e}", path.display()),
                },
                Err(e) => tracing::warn!("couldn't read {}: {e}", path.display()),
            }
        }
        table
    }

    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        let parsed: MapHooksFile = serde_json::from_str(json)?;
        let maps = parsed
            .maps
            .into_iter()
            .map(|(k, v)| (k.to_ascii_lowercase(), v))
            .collect();
        Ok(Self { maps })
    }

    pub fn merge(&mut self, other: Self) {
        for (map, entry) in other.maps {
            let slot = self.maps.entry(map).or_default();
            for (k, v) in entry.mtcid {
                slot.mtcid.insert(k, v);
            }
            if !entry.hooks.is_empty() {
                slot.hooks.extend(entry.hooks);
            }
        }
    }

    pub fn mtcid_targets(&self, map_name: &str) -> HashMap<i64, (String, String)> {
        let Some(entry) = self.maps.get(&map_name.to_ascii_lowercase()) else {
            return HashMap::new();
        };
        entry
            .mtcid
            .iter()
            .filter_map(|(k, v)| k.parse::<i64>().ok().map(|id| (id, v.clone())))
            .collect()
    }

    pub fn hooks_for(&self, map_name: &str) -> &[MapHook] {
        self.maps
            .get(&map_name.to_ascii_lowercase())
            .map(|e| e.hooks.as_slice())
            .unwrap_or(&[])
    }
}

/// Parsed static metadata for a single map SWF.
#[derive(Debug)]
pub struct MapMeta {
    pub file_name: String,
    pub map_name: String,
    pub cells: MapCells,
    pub items: Vec<(i64, i64)>,
    pub mtcid_targets: HashMap<i64, (String, String)>,
    pub hooks: Vec<MapHook>,
}

impl MapMeta {
    /// Parses a map SWF (decompressing at most once) and merges Layer 1 static bytecode scans
    /// with Layer 2 `hooks_table`. Returns both the lightweight [`MapMeta`] and the uncompressed
    /// `FWS` bytes for the current map's `FlashHost::loaded_swf`.
    pub fn from_swf(
        file_name: impl Into<String>,
        map_name: impl Into<String>,
        swf_bytes: &[u8],
        hooks_table: &MapHookTable,
    ) -> Result<(Self, Option<Vec<u8>>), ProtocolError> {
        let file_name = file_name.into();
        let map_name = map_name.into().to_ascii_lowercase();
        let uncompressed = turu_frontend::map_pads::uncompressed_swf(swf_bytes);
        let scan_bytes = uncompressed.as_deref().unwrap_or(swf_bytes);
        let cells = turu_frontend::map_pads::scan(scan_bytes).map_err(ProtocolError::Invalid)?;
        let items = turu_frontend::map_items::scan(scan_bytes).unwrap_or_default();
        let mut mtcid_targets = scan_mtcid_targets(scan_bytes);
        // Layer 2 overrides/extends Layer 1 static scan.
        for (tid, target) in hooks_table.mtcid_targets(&map_name) {
            mtcid_targets.insert(tid, target);
        }
        let hooks = hooks_table.hooks_for(&map_name).to_vec();
        Ok((
            Self {
                file_name,
                map_name,
                cells,
                items,
                mtcid_targets,
                hooks,
            },
            uncompressed,
        ))
    }

    /// Cell labels in timeline order, matching `world.map.currentScene.labels`.
    pub fn cell_labels(&self) -> Vec<String> {
        self.cells.cells.iter().map(|(c, _)| c.clone()).collect()
    }

    /// Cell -> pads map (lowercased cell name -> pad names).
    pub fn cell_pads_map(&self) -> BTreeMap<String, Vec<String>> {
        self.cells
            .cells
            .iter()
            .map(|(c, pads)| (c.to_ascii_lowercase(), pads.clone()))
            .collect()
    }
}

/// Current state of the background map SWF loader.
#[derive(Debug, Clone)]
pub enum MapLoadState {
    Idle,
    Loading {
        generation: u64,
        file_name: String,
    },
    Ready {
        generation: u64,
        meta: Arc<MapMeta>,
    },
    Failed {
        generation: u64,
        file_name: String,
        error: String,
    },
}

/// Asynchronous, cached map SWF metadata loader with lock-free `watch::Receiver` + `Condvar` waits.
pub struct MapMetaLoader {
    maps_base_url: String,
    fetcher: SwfFetcher,
    hooks: MapHookTable,
    next_gen: AtomicU64,
    watch_tx: watch::Sender<MapLoadState>,
    watch_rx: watch::Receiver<MapLoadState>,
    wait_lock: Mutex<MapLoadState>,
    wait_cv: Condvar,
    cache: Mutex<VecDeque<Arc<MapMeta>>>,
    /// Only the most recently loaded map's uncompressed `FWS` bytes are retained in RAM; older
    /// maps fall back to `turu_frontend::game_files::served_swf`.
    current_swf: Mutex<Option<(String, Vec<u8>)>>,
    logged_unhandled: Mutex<HashSet<(String, String)>>,
}

impl std::fmt::Debug for MapMetaLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MapMetaLoader")
            .field("maps_base_url", &self.maps_base_url)
            .field("next_gen", &self.next_gen.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

impl MapMetaLoader {
    /// Creates a loader using `turu_frontend::game_files::fetch` and `<data>/map-hooks.json`.
    pub fn new() -> Self {
        let override_path = turu_bot::paths::Paths::new().root.join("map-hooks.json");
        Self::with_config(
            DEFAULT_MAPS_BASE_URL,
            default_fetcher(),
            MapHookTable::load(Some(&override_path)),
        )
    }

    /// Creates a loader with custom base URL, fetcher, and hook table (for tests).
    pub fn with_config(
        maps_base_url: impl Into<String>,
        fetcher: SwfFetcher,
        hooks: MapHookTable,
    ) -> Self {
        let (watch_tx, watch_rx) = watch::channel(MapLoadState::Idle);
        Self {
            maps_base_url: maps_base_url.into(),
            fetcher,
            hooks,
            next_gen: AtomicU64::new(1),
            watch_tx,
            watch_rx,
            wait_lock: Mutex::new(MapLoadState::Idle),
            wait_cv: Condvar::new(),
            cache: Mutex::new(VecDeque::with_capacity(MAX_CACHED_MAPS)),
            current_swf: Mutex::new(None),
            logged_unhandled: Mutex::new(HashSet::new()),
        }
    }

    /// Clones a `watch::Receiver` for async waiters.
    pub fn subscribe(&self) -> watch::Receiver<MapLoadState> {
        self.watch_rx.clone()
    }

    /// Current loaded metadata, if ready.
    pub fn current(&self) -> Option<Arc<MapMeta>> {
        match &*self.watch_rx.borrow() {
            MapLoadState::Ready { meta, .. } => Some(meta.clone()),
            _ => None,
        }
    }

    /// Starts loading `file_name` (from `moveToArea.strMapFileName`) asynchronously without
    /// blocking the caller. Updates `world.map_labels` and `world.map_pads` once parsed.
    pub fn load_map(
        self: &Arc<Self>,
        rt: &tokio::runtime::Handle,
        world: Arc<RwLock<WorldState>>,
        map_name: &str,
        file_name: &str,
    ) {
        let Some(clean_file) = sanitize_map_file_name(file_name) else {
            if !file_name.trim().is_empty() {
                tracing::warn!("ignoring invalid strMapFileName: {file_name:?}");
            }
            return;
        };
        let generation = self.next_gen.fetch_add(1, Ordering::SeqCst);
        let map_name_owned = map_name.to_ascii_lowercase();

        // Check in-memory cache first. Update WorldState BEFORE publishing Ready so waiters
        // never observe empty `map_labels`.
        if let Some(cached) = self.find_cached(&clean_file) {
            apply_meta_to_world(&world, &cached);
            self.publish(
                generation,
                MapLoadState::Ready {
                    generation,
                    meta: cached,
                },
            );
            return;
        }

        self.publish(
            generation,
            MapLoadState::Loading {
                generation,
                file_name: clean_file.clone(),
            },
        );

        let url = format!("{}/{clean_file}", self.maps_base_url.trim_end_matches('/'));
        let loader = Arc::clone(self);
        rt.spawn_blocking(move || {
            let fetched = (loader.fetcher)(&url).map_err(ProtocolError::Invalid);
            let result = fetched.and_then(|bytes| {
                MapMeta::from_swf(
                    clean_file.clone(),
                    map_name_owned.clone(),
                    &bytes,
                    &loader.hooks,
                )
            });

            // Drop stale result if a newer map load started while this download was in flight.
            if loader.next_gen.load(Ordering::SeqCst) != generation + 1 {
                if let Ok((meta, _)) = result {
                    loader.insert_cache(Arc::new(meta));
                }
                return;
            }

            match result {
                Ok((meta, uncompressed)) => {
                    let meta = Arc::new(meta);
                    // Update WorldState BEFORE inserting into cache or publishing Ready so any
                    // concurrent `wait_for` caller sees populated `map_labels` and `map_pads`.
                    apply_meta_to_world(&world, &meta);
                    if let Some(bytes) = uncompressed {
                        *loader.current_swf.lock() = Some((meta.file_name.clone(), bytes));
                    }
                    loader.insert_cache(meta.clone());
                    loader.publish(generation, MapLoadState::Ready { generation, meta });
                }
                Err(error) => {
                    tracing::warn!("map SWF metadata load failed for {clean_file}: {error}");
                    loader.publish(
                        generation,
                        MapLoadState::Failed {
                            generation,
                            file_name: clean_file,
                            error: error.to_string(),
                        },
                    );
                }
            }
        });
    }

    /// Waits up to `timeout` for `file_name`'s metadata to finish loading.
    ///
    /// **MUST be called outside any `WorldState` lock.**
    pub fn wait_for(&self, file_name: &str, timeout: Duration) -> Option<Arc<MapMeta>> {
        let clean = sanitize_map_file_name(file_name)?;
        if let Some(cached) = self.find_cached(&clean) {
            return Some(cached);
        }
        let deadline = Instant::now() + timeout;
        let mut guard = self.wait_lock.lock();
        loop {
            match &*guard {
                MapLoadState::Ready { meta, .. } if meta.file_name.eq_ignore_ascii_case(&clean) => {
                    return Some(meta.clone());
                }
                MapLoadState::Loading {
                    file_name: loading, ..
                } if loading.eq_ignore_ascii_case(&clean) => {
                    let remaining = deadline.checked_duration_since(Instant::now())?;
                    if remaining.is_zero() {
                        return None;
                    }
                    let res = self.wait_cv.wait_for(&mut guard, remaining);
                    if res.timed_out() {
                        return match &*guard {
                            MapLoadState::Ready { meta, .. }
                                if meta.file_name.eq_ignore_ascii_case(&clean) =>
                            {
                                Some(meta.clone())
                            }
                            _ => None,
                        };
                    }
                }
                _ => return None,
            }
        }
    }

    /// Returns uncompressed SWF bytes for `path` (suffix match, matching `FlashHost::loaded_swf`).
    pub fn loaded_swf(&self, path: &str) -> Option<Vec<u8>> {
        let needle = path.trim_start_matches('/').to_ascii_lowercase();
        if needle.is_empty() {
            return None;
        }
        let suffix = format!("/{needle}");
        {
            let current = self.current_swf.lock();
            if let Some((file_name, bytes)) = current.as_ref() {
                let f = file_name.to_ascii_lowercase();
                if f == needle || f.ends_with(&suffix) {
                    return Some(bytes.clone());
                }
            }
        }
        turu_frontend::game_files::served_swf(path)
    }

    /// Resolves a server `mtcid` (`moveToCellByIDb`) pad ID to `(cell, pad)` without logging.
    pub fn try_resolve_mtcid(&self, map_name: &str, tid: i64) -> Option<(String, String)> {
        if let Some(meta) = self.current()
            && meta.map_name.eq_ignore_ascii_case(map_name)
            && let Some(target) = meta.mtcid_targets.get(&tid)
        {
            return Some(target.clone());
        }
        self.hooks.mtcid_targets(map_name).remove(&tid)
    }

    /// Resolves a server `mtcid` (`moveToCellByIDb`) pad ID to `(cell, pad)`.
    /// Logs once per `(map, tid)` if unknown.
    pub fn resolve_mtcid(&self, map_name: &str, tid: i64) -> Option<(String, String)> {
        if let Some(target) = self.try_resolve_mtcid(map_name, tid) {
            return Some(target);
        }
        self.log_unhandled_once(
            map_name,
            &format!("mtcid:{tid}"),
            &format!(
                "unhandled mtcid tID={tid} on map '{map_name}' (add to map-hooks.json if needed)"
            ),
        );
        None
    }

    /// Returns hooks matching `trigger` for `map_name`.
    pub fn hooks_for_trigger(&self, map_name: &str, trigger: &HookTrigger) -> Vec<MapHook> {
        self.hooks_where(map_name, |t| triggers_match(t, trigger))
    }

    /// Returns the `monster_hp` hooks of `map_name` that `drop` sets off.
    pub fn hooks_for_hp_drop(&self, map_name: &str, drop: HpDrop) -> Vec<MapHook> {
        self.hooks_where(map_name, |t| {
            matches!(t, HookTrigger::MonsterHp { mon_map_id, below_percent }
                if *mon_map_id == drop.mon_map_id && drop.is_below(*below_percent))
        })
    }

    fn hooks_where(&self, map_name: &str, matches: impl Fn(&HookTrigger) -> bool) -> Vec<MapHook> {
        let current = self
            .current()
            .filter(|meta| meta.map_name.eq_ignore_ascii_case(map_name));
        let source = current
            .as_ref()
            .map_or_else(|| self.hooks.hooks_for(map_name), |meta| &meta.hooks);
        source
            .iter()
            .filter(|h| matches(&h.trigger))
            .cloned()
            .collect()
    }

    /// Logs an unhandled map-script event once per `(map_name, event_key)` (bounded to
    /// `MAX_LOGGED_UNHANDLED` distinct entries).
    pub fn log_unhandled_once(&self, map_name: &str, event_key: &str, message: &str) {
        let key = (map_name.to_ascii_lowercase(), event_key.to_owned());
        let mut set = self.logged_unhandled.lock();
        if set.len() < MAX_LOGGED_UNHANDLED && set.insert(key) {
            tracing::warn!("{message}");
        }
    }

    fn publish(&self, generation: u64, state: MapLoadState) {
        let mut guard = self.wait_lock.lock();
        if self.next_gen.load(Ordering::SeqCst) != generation + 1 {
            return;
        }
        *guard = state.clone();
        let _ = self.watch_tx.send(state);
        self.wait_cv.notify_all();
    }

    fn find_cached(&self, file_name: &str) -> Option<Arc<MapMeta>> {
        let cache = self.cache.lock();
        cache
            .iter()
            .rev()
            .find(|m| m.file_name.eq_ignore_ascii_case(file_name))
            .cloned()
    }

    fn insert_cache(&self, meta: Arc<MapMeta>) {
        let mut cache = self.cache.lock();
        cache.retain(|m| !m.file_name.eq_ignore_ascii_case(&meta.file_name));
        if cache.len() >= MAX_CACHED_MAPS {
            cache.pop_front();
        }
        cache.push_back(meta);
    }
}

impl Default for MapMetaLoader {
    fn default() -> Self {
        Self::new()
    }
}

fn triggers_match(a: &HookTrigger, b: &HookTrigger) -> bool {
    match (a, b) {
        (HookTrigger::CellEnter { cell: x }, HookTrigger::CellEnter { cell: y }) => {
            x.eq_ignore_ascii_case(y)
        }
        (
            HookTrigger::PlayerDeath { mon_map_id: x },
            HookTrigger::PlayerDeath { mon_map_id: y },
        ) => x == y,
        (
            HookTrigger::MonsterDeath { mon_map_id: x },
            HookTrigger::MonsterDeath { mon_map_id: y },
        ) => x == y,
        (HookTrigger::Event { name: x }, HookTrigger::Event { name: y }) => {
            x.eq_ignore_ascii_case(y)
        }
        _ => false,
    }
}

fn apply_meta_to_world(world: &Arc<RwLock<WorldState>>, meta: &MapMeta) {
    let mut w = world.write();
    if w.str_map_file_name.eq_ignore_ascii_case(&meta.file_name) {
        w.map_labels = meta.cell_labels();
        w.map_pads = meta.cell_pads_map();
        w.rev_map = w.rev_map.wrapping_add(1);
    }
}

/// Validates and normalizes `strMapFileName` before joining onto the maps CDN base URL.
pub fn sanitize_map_file_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let clean = trimmed.trim_start_matches('/');
    if clean.is_empty()
        || clean.len() > MAX_MAP_FILE_NAME_LEN
        || clean.contains("://")
        || clean.contains("..")
        || clean.contains('?')
        || clean.contains('#')
        || clean.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return None;
    }
    Some(clean.to_owned())
}

/// Layer 1 static AVM2 bytecode scan for `mtcid` pads: the map's doors ([`scan_door_pads`]), which
/// is where the game's `moveToCellByIDb` looks them up, else a `moveToCell` / `moveToCellByIDb`
/// guarded by an integer pad ID comparison.
pub fn scan_mtcid_targets(swf_data: &[u8]) -> HashMap<i64, (String, String)> {
    let Ok(buf) = swf::decompress_swf(swf_data) else {
        return HashMap::new();
    };
    let mut targets = HashMap::new();
    let mut doors = HashMap::new();
    let Ok(tags) = turu_frontend::map_swf::read_tags(&buf) else {
        return HashMap::new();
    };
    for tag in &tags {
        let abc = match tag {
            swf::Tag::DoAbc(data) => *data,
            swf::Tag::DoAbc2(do_abc) => do_abc.data,
            _ => continue,
        };
        let Ok(file) = Reader::new(abc).read() else {
            continue;
        };
        scan_abc_mtcid(&file, &mut targets, &mut doors);
    }
    targets.extend(doors);
    targets
}

fn scan_abc_mtcid(
    file: &AbcFile,
    targets: &mut HashMap<i64, (String, String)>,
    doors: &mut HashMap<i64, (String, String)>,
) {
    let pool = &file.constant_pool;
    for body in &file.method_bodies {
        let mut reader = Reader::new(&body.code);
        let mut ops = Vec::new();
        while !reader.as_slice().is_empty() {
            match reader.read_op() {
                Ok(op) => ops.push(op),
                Err(_) => break,
            }
        }
        scan_ops_mtcid(pool, &ops, targets);
        scan_door_pads(pool, &ops, doors);
    }
}

/// Reads the numbered doors a function sets up, the PvP maps' (`/bludrutbrawl`): Flash writes a
/// door's component parameters as `__id11_.tCell = "Morale0C"; __id11_.tPad = "Left";
/// __id11_.tID = 5;`. As in `moveToCellByIDb`, a door without a `tID` (or with 0) has its
/// number in its instance name (`ia5`). The parameters are matched up within one function only: another frame's
/// function can use the same instance name for another door.
fn scan_door_pads(pool: &ConstantPool, ops: &[Op], doors: &mut HashMap<i64, (String, String)>) {
    #[derive(Default)]
    struct DoorParams {
        cell: Option<String>,
        pad: Option<String>,
        id: Option<i64>,
    }
    let mut found: BTreeMap<String, DoorParams> = BTreeMap::new();
    for window in ops.windows(3) {
        let [
            Op::GetLex { index: door } | Op::GetProperty { index: door },
            value,
            Op::SetProperty { index: property },
        ] = window
        else {
            continue;
        };
        let property = multiname_lower(pool, property.0);
        if !matches!(property.as_str(), "tcell" | "tpad" | "tid") {
            continue;
        }
        let door = multiname_lower(pool, door.0);
        // A name known only at runtime.
        if door.is_empty() {
            continue;
        }
        let params = found.entry(door).or_default();
        // A value that isn't a constant makes the parameter unknown, not the one set before.
        match property.as_str() {
            "tcell" => params.cell = const_str(pool, value),
            "tpad" => params.pad = const_str(pool, value),
            _ => params.id = const_i64(pool, value),
        }
    }
    for (name, params) in found {
        let id = params
            .id
            .filter(|&id| id > 0)
            .or_else(|| name.strip_prefix("ia").and_then(|n| n.parse().ok()));
        if let (Some(cell), Some(pad), Some(id)) = (params.cell, params.pad, id)
            && id > 0
            && !cell.is_empty()
        {
            doors.entry(id).or_insert((cell, pad));
        }
    }
}

fn scan_ops_mtcid(pool: &ConstantPool, ops: &[Op], targets: &mut HashMap<i64, (String, String)>) {
    // Track the most recent integer constant compared against a variable in a short window
    // (e.g. `if (tID == 3) { world.moveToCell("r3", "Left"); }`).
    let mut last_case_id: Option<(usize, i64)> = None;
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::IfStrictNe { .. }
            | Op::IfNe { .. }
            | Op::IfStrictEq { .. }
            | Op::IfEq { .. }
            | Op::StrictEquals
            | Op::Equals => {
                if let Some(prev) = i.checked_sub(1)
                    && let Some(id) = const_i64(pool, &ops[prev])
                    && id > 0
                {
                    last_case_id = Some((i, id));
                } else if let Some(prev2) = i.checked_sub(2)
                    && let Some(id) = const_i64(pool, &ops[prev2])
                    && id > 0
                {
                    last_case_id = Some((i, id));
                }
            }
            Op::CallProperty { index, num_args: 2 }
            | Op::CallPropVoid { index, num_args: 2 }
            | Op::CallPropLex { index, num_args: 2 } => {
                let method = multiname_lower(pool, index.0);
                if (method == "movetocell" || method == "movetocellbyidb")
                    && let Some((case_at, tid)) = last_case_id
                    && i.saturating_sub(case_at) <= 12
                    && i >= 2
                    && let Some(cell) = const_str(pool, &ops[i - 2])
                    && let Some(pad) = const_str(pool, &ops[i - 1])
                {
                    targets.entry(tid).or_insert((cell, pad));
                }
            }
            _ => {}
        }
    }
}

fn multiname_lower(pool: &ConstantPool, index: u32) -> String {
    let string_idx = match pool.multinames.get((index as usize).wrapping_sub(1)) {
        Some(
            Multiname::QName { name, .. }
            | Multiname::QNameA { name, .. }
            | Multiname::RTQName { name }
            | Multiname::RTQNameA { name }
            | Multiname::Multiname { name, .. }
            | Multiname::MultinameA { name, .. },
        ) => name.0,
        _ => return String::new(),
    };
    pool.strings
        .get((string_idx as usize).wrapping_sub(1))
        .map(|s| String::from_utf8_lossy(s).to_ascii_lowercase())
        .unwrap_or_default()
}

fn const_i64(pool: &ConstantPool, op: &Op) -> Option<i64> {
    match op {
        Op::PushByte { value } => Some(*value as i8 as i64),
        Op::PushShort { value } => Some(*value as i64),
        Op::PushInt { value } => pool
            .ints
            .get((value.0 as usize).wrapping_sub(1))
            .map(|&v| v as i64),
        Op::PushUint { value } => pool
            .uints
            .get((value.0 as usize).wrapping_sub(1))
            .map(|&v| v as i64),
        Op::PushDouble { value } => pool
            .doubles
            .get((value.0 as usize).wrapping_sub(1))
            .filter(|v| v.is_finite() && v.fract() == 0.0)
            .map(|&v| v as i64),
        _ => None,
    }
}

fn const_str(pool: &ConstantPool, op: &Op) -> Option<String> {
    match op {
        Op::PushString { value } => pool
            .strings
            .get((value.0 as usize).wrapping_sub(1))
            .map(|s| String::from_utf8_lossy(s).into_owned()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use swf::avm2::types::{
        AbcFile, ConstantPool, Index, Method, MethodBody, MethodFlags, Multiname, Namespace, Script,
    };
    use swf::{
        DoAbc2, DoAbc2Flag, FrameLabel, Header, PlaceObject, PlaceObjectAction, SymbolClassLink,
        Tag, Twips,
    };

    fn make_synthetic_map_swf() -> Vec<u8> {
        let mut abc = AbcFile {
            major_version: 46,
            minor_version: 16,
            constant_pool: ConstantPool {
                ints: vec![],
                uints: vec![],
                doubles: vec![],
                strings: vec![
                    b"".to_vec(),
                    b"moveToCell".to_vec(),
                    b"r3".to_vec(),
                    b"Left".to_vec(),
                ],
                namespaces: vec![Namespace::Package(Index::new(1))],
                namespace_sets: vec![],
                multinames: vec![Multiname::QName {
                    namespace: Index::new(1),
                    name: Index::new(2),
                }],
            },
            methods: vec![Method {
                params: vec![],
                return_type: Index::new(0),
                name: Index::new(0),
                flags: MethodFlags::empty(),
                body: Some(Index::new(0)),
            }],
            metadata: vec![],
            instances: vec![],
            classes: vec![],
            scripts: vec![Script {
                init_method: Index::new(0),
                traits: vec![],
            }],
            method_bodies: vec![],
        };

        let mut code = Vec::new();
        let mut writer = swf::avm2::write::Writer::new(&mut code);
        for op in [
            Op::GetLocal { index: 1 },
            Op::PushByte { value: 3 },
            Op::IfStrictNe { offset: 0 },
            Op::GetLocal { index: 0 },
            Op::PushString {
                value: Index::new(3),
            },
            Op::PushString {
                value: Index::new(4),
            },
            Op::CallPropVoid {
                index: Index::new(1),
                num_args: 2,
            },
            Op::ReturnVoid,
        ] {
            writer.write_op(&op).unwrap();
        }
        abc.method_bodies.push(MethodBody {
            method: Index::new(0),
            max_stack: 4,
            num_locals: 2,
            init_scope_depth: 0,
            max_scope_depth: 1,
            code,
            exceptions: vec![],
            traits: vec![],
        });

        let mut abc_bytes = Vec::new();
        swf::avm2::write::Writer::new(&mut abc_bytes)
            .write(abc)
            .unwrap();

        let header = Header {
            compression: swf::Compression::Zlib,
            num_frames: 2,
            ..Header::default_with_swf_version(15)
        };
        let tags = vec![
            Tag::SymbolClass(vec![SymbolClassLink {
                id: 1,
                class_name: swf::SwfStr::from_utf8_str("Pad_1"),
            }]),
            Tag::DoAbc2(DoAbc2 {
                flags: DoAbc2Flag::LAZY_INITIALIZE,
                name: swf::SwfStr::from_utf8_str("map"),
                data: &abc_bytes,
            }),
            Tag::FrameLabel(FrameLabel {
                label: swf::SwfStr::from_utf8_str("Enter"),
                is_anchor: false,
            }),
            Tag::PlaceObject(Box::new(PlaceObject {
                version: 2,
                action: PlaceObjectAction::Place(1),
                depth: 1,
                matrix: Some(swf::Matrix::translate(
                    Twips::from_pixels(100.0),
                    Twips::from_pixels(200.0),
                )),
                color_transform: None,
                ratio: None,
                name: Some(swf::SwfStr::from_utf8_str("Spawn")),
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
                blend_mode: None,
            })),
            Tag::ShowFrame,
            Tag::FrameLabel(FrameLabel {
                label: swf::SwfStr::from_utf8_str("r3"),
                is_anchor: false,
            }),
            Tag::PlaceObject(Box::new(PlaceObject {
                version: 2,
                action: PlaceObjectAction::Replace(1),
                depth: 1,
                matrix: Some(swf::Matrix::translate(
                    Twips::from_pixels(50.0),
                    Twips::from_pixels(200.0),
                )),
                color_transform: None,
                ratio: None,
                name: Some(swf::SwfStr::from_utf8_str("Left")),
                clip_depth: None,
                class_name: None,
                filters: None,
                background_color: None,
                clip_actions: None,
                has_image: false,
                is_bitmap_cached: None,
                is_visible: None,
                amf_data: None,
                blend_mode: None,
            })),
            Tag::ShowFrame,
            Tag::End,
        ];
        let mut out = Vec::new();
        swf::write_swf(&header, &tags, &mut out).unwrap();
        out
    }

    #[test]
    fn sanitizes_map_file_names() {
        assert_eq!(
            sanitize_map_file_name("/ChiralValley/town-Mobius.swf").as_deref(),
            Some("ChiralValley/town-Mobius.swf")
        );
        assert!(sanitize_map_file_name("").is_none());
        assert!(sanitize_map_file_name("../secret.swf").is_none());
        assert!(sanitize_map_file_name("https://evil.test/a.swf").is_none());
    }

    #[test]
    fn scans_the_numbered_doors_of_pvp_maps() {
        // Multinames 1..=3 are the parameters, 4 and 5 two doors.
        let names = ["tCell", "tPad", "tID", "__id11_", "ia7"];
        let texts = ["Morale0C", "Left", "Morale0A", "Right"];
        let pool = ConstantPool {
            ints: vec![300],
            strings: names
                .iter()
                .chain(&texts)
                .map(|s| s.as_bytes().to_vec())
                .collect(),
            multinames: (1..=names.len() as u32)
                .map(|i| Multiname::QName {
                    namespace: Index::new(0),
                    name: Index::new(i),
                })
                .collect(),
            uints: vec![],
            doubles: vec![12.0],
            namespaces: vec![],
            namespace_sets: vec![],
        };
        let text = |i: u32| Op::PushString {
            value: Index::new(names.len() as u32 + i),
        };
        // `<door>.<property> = <value>`, as Flash's `__setProp_...` functions do it.
        let set = |door: u32, property: u32, value: Op| {
            [
                Op::GetLex {
                    index: Index::new(door),
                },
                value,
                Op::SetProperty {
                    index: Index::new(property),
                },
            ]
        };
        let scan = |ops: Vec<[Op; 3]>, doors: &mut HashMap<i64, (String, String)>| {
            scan_door_pads(&pool, &ops.concat(), doors);
        };
        let mut doors = HashMap::new();
        scan(
            vec![
                set(4, 1, text(1)),
                set(4, 2, text(2)),
                set(4, 3, Op::PushByte { value: 5 }),
                // `tID` left at 0: the number is in the instance's name.
                set(5, 1, text(3)),
                set(5, 2, text(2)),
                set(5, 3, Op::PushByte { value: 0 }),
            ],
            &mut doors,
        );
        // Another frame's door with the same instance name.
        scan(
            vec![
                set(4, 1, text(3)),
                set(4, 2, text(4)),
                set(
                    4,
                    3,
                    Op::PushInt {
                        value: Index::new(1),
                    },
                ),
            ],
            &mut doors,
        );
        // `this.<door>.tCell = ...`, as `/dagepvp` has it, and a `tID` stored as a `Number`.
        let door = || Op::GetProperty {
            index: Index::new(4),
        };
        let set_on_this = |property: u32, value: Op| {
            [
                door(),
                value,
                Op::SetProperty {
                    index: Index::new(property),
                },
            ]
        };
        scan(
            vec![
                set_on_this(1, text(1)),
                set_on_this(2, text(4)),
                set_on_this(
                    3,
                    Op::PushDouble {
                        value: Index::new(1),
                    },
                ),
            ],
            &mut doors,
        );
        // An ordinary door, without a number.
        scan(vec![set(4, 1, text(1)), set(4, 2, text(4))], &mut doors);
        let to = |cell: &str, pad: &str| (cell.to_owned(), pad.to_owned());
        assert_eq!(
            doors,
            HashMap::from([
                (5, to("Morale0C", "Left")),
                (7, to("Morale0A", "Left")),
                (12, to("Morale0C", "Right")),
                (300, to("Morale0A", "Right")),
            ])
        );
    }

    #[test]
    fn scans_mtcid_cells_pads_and_loads_async() {
        let swf_bytes = make_synthetic_map_swf();
        let targets = scan_mtcid_targets(&swf_bytes);
        assert_eq!(targets.get(&3), Some(&("r3".to_owned(), "Left".to_owned())));

        let hooks = MapHookTable::from_json(
            r#"{"maps":{"testmap":{"mtcid":{"9":["Boss","Center"]},"hooks":[{"trigger":"cell_enter","cell":"r3","quest_id":42,"map_item_id":999}]}}}"#,
        )
        .unwrap();
        let fetcher: SwfFetcher = Arc::new(move |_url| Ok(swf_bytes.clone()));
        let loader = Arc::new(MapMetaLoader::with_config(
            "http://localhost/maps/",
            fetcher,
            hooks,
        ));
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let world = Arc::new(RwLock::new(WorldState::default()));
        world.write().str_map_file_name = "Test/town-TestMap.swf".to_owned();

        loader.load_map(
            rt.handle(),
            world.clone(),
            "testmap",
            "Test/town-TestMap.swf",
        );
        let meta = loader
            .wait_for("Test/town-TestMap.swf", Duration::from_secs(2))
            .expect("map meta loaded");
        assert_eq!(meta.cell_labels(), vec!["Enter", "r3"]);
        assert_eq!(
            loader.resolve_mtcid("testmap", 3),
            Some(("r3".into(), "Left".into()))
        );
        assert_eq!(
            loader.resolve_mtcid("testmap", 9),
            Some(("Boss".into(), "Center".into()))
        );
        assert!(loader.resolve_mtcid("testmap", 999).is_none());

        let matched = loader.hooks_for_trigger(
            "testmap",
            &HookTrigger::CellEnter {
                cell: "R3".to_owned(),
            },
        );
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].map_item_id, Some(999));

        // WorldState labels/pads updated by background task.
        {
            let w = world.read();
            assert_eq!(w.map_labels, vec!["Enter", "r3"]);
            assert_eq!(w.map_pads.get("enter"), Some(&vec!["Spawn".to_owned()]));
        }

        // loaded_swf returns uncompressed FWS bytes.
        let loaded = loader
            .loaded_swf("town-TestMap.swf")
            .expect("loaded_swf hit");
        assert_eq!(&loaded[..3], b"FWS");
    }

    #[test]
    fn embedded_hooks_ask_for_what_a_maps_monsters_give() {
        let table = MapHookTable::load(None);
        for (map, mon_map_id, quest, temp_item, map_item) in [
            ("dragonkoi", 6, 382, 2008, 66),
            ("yokaigrave", 11, 479, 2702, 93),
        ] {
            assert_eq!(
                table.hooks_for(map),
                [MapHook {
                    trigger: HookTrigger::MonsterDeath { mon_map_id },
                    quest_id: Some(quest),
                    quest_value: None,
                    unless_temp_item: Some(temp_item),
                    min_kills: None,
                    map_item_id: Some(map_item),
                    complete_quest: None,
                    complete_item_id: None,
                    complete_after_ms: 0,
                    move_to: None,
                }],
                "{map}"
            );
        }
        // "Speak to Dage The Good" (2918): the map gives its item before the quest is accepted.
        assert_eq!(
            table.hooks_for("overworld"),
            [MapHook {
                trigger: HookTrigger::CellEnter {
                    cell: "Enter".into(),
                },
                quest_id: None,
                quest_value: Some((122, 9)),
                unless_temp_item: Some(17480),
                min_kills: None,
                map_item_id: Some(1804),
                complete_quest: None,
                complete_item_id: None,
                complete_after_ms: 0,
                move_to: None,
            }]
        );
    }

    /// Every hook does something, only at its quest's step, and turns in the quest it checks.
    #[test]
    fn embedded_hooks_are_complete() {
        // `load` only logs a table that doesn't parse.
        let table = MapHookTable::from_json(include_str!("map_hooks_default.json")).unwrap();
        for (map, entry) in &table.maps {
            for hook in &entry.hooks {
                assert!(
                    hook.map_item_id.is_some()
                        || hook.complete_quest.is_some()
                        || hook.move_to.is_some(),
                    "{map}: {hook:?}"
                );
                assert!(
                    hook.quest_id.is_some() || hook.quest_value.is_some(),
                    "{map}: {hook:?}"
                );
                if let (Some(checked), Some(turned_in)) = (hook.quest_id, hook.complete_quest) {
                    assert_eq!(checked, turned_in, "{map}");
                }
            }
        }
    }
}
