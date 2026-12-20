//! Search Scripts: the script repository (VibeSkua `GetScriptsService`, and the Manager's
//! Update Scripts / Reset Scripts in `ScriptUpdaterViewModel`), for Turu's TypeScript scripts
//! in [`DEFAULT_REPO`] (`TURU_SCRIPTS_REPO` names another `owner/name`).
//!
//! The repository's CI publishes `index.json` on its `index` branch: each script's path, header
//! (name, description, tags), size, sha256, git dates and the files it imports. Turu keeps, in
//! the data folder:
//! * `scripts-index.json`: the last index and its ETag, so the list shows offline and a refresh
//!   that finds nothing new is an empty 304 (VibeSkua refetches its 1 MB `scripts.json`);
//! * `scripts-manifest.json`: the sha256 of each file as Turu wrote it. It tells a script that is
//!   only outdated from one you edited, which updates keep (VibeSkua overwrites those);
//! * `pinned-scripts.json`: the pinned scripts.
//!
//! Scripts are downloaded into [`Paths::scripts_dir`] with the files they import, pinned to the
//! index's commit and checked against its sha256. Many files at once come as one zip of the
//! repository instead of a request each. Everything here blocks on the network or the disk:
//! run it off the UI thread ([`ScriptRepo::spawn`]).

use crate::paths::Paths;
use crate::settings::AppSettings;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// Where Turu's scripts are published.
pub const DEFAULT_REPO: &str = "muktiarafi/turu-scripts";

/// The index format this client reads.
pub const INDEX_VERSION: u32 = 1;

/// Files downloaded at once (VibeSkua `DownloadAllWhereAsync`: 8).
const PARALLEL_DOWNLOADS: usize = 8;

/// From this many files, one zip of the repository is fetched instead of each file.
const ARCHIVE_THRESHOLD: usize = 25;

/// The largest file read from a repository zip. Scripts are a few hundred KB at most; the zip's
/// own idea of a file's size comes from whoever made it, so it isn't trusted.
const MAX_ZIPPED_FILE: u64 = 16 * 1024 * 1024;

/// The last index and the manifest, in the data folder.
const INDEX_FILE: &str = "scripts-index.json";
const MANIFEST_FILE: &str = "scripts-manifest.json";

/// The repository's TypeScript settings, downloaded next to the scripts for code editors.
const TSCONFIG: &str = "tsconfig.json";

/// The reference of CoreBots', CoreFarms' and CoreAdvanced's public entry points the repository
/// generates (`tools/build-core-docs.mjs`, checked fresh by its CI), for an AI agent.
pub const CORE_DOCS: &str = "core-api.md";

/// The largest [`CORE_DOCS`] read.
const MAX_CORE_DOCS: usize = 1024 * 1024;

/// How long after a failed fetch of [`CORE_DOCS`] the next may be tried.
const CORE_DOCS_RETRY: Duration = Duration::from_secs(60);

/// [`CORE_DOCS`] as last fetched, in the data folder's `scripts-core-api.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct CoreDocs {
    /// The index's commit it was fetched at.
    pub commit: String,
    pub text: String,
}

/// The repository's `index.json`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Index {
    pub version: u32,
    /// The commit the index was made from; files are downloaded from it.
    pub commit: String,
    /// When the index was made (RFC 3339).
    pub generated: String,
    /// Shared with the Search Scripts rows (`Entry::info`), so the ~1000 scripts aren't kept
    /// twice.
    pub scripts: Vec<Arc<ScriptInfo>>,
}

/// VibeSkua `ScriptInfo`: one script of the index (or a local script).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptInfo {
    /// Relative to the repository and to the scripts folder, with `/`.
    pub path: String,
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub size: u64,
    /// Lowercase hex.
    pub sha256: String,
    /// When the file was added to the repository (RFC 3339, UTC; VibeSkua `CreationDate`).
    pub added: String,
    /// When it last changed.
    pub updated: String,
    /// Every repository file it imports, directly or through others.
    pub deps: Vec<String>,
    /// No `export default`, so nothing to run (CoreBots, CoreFarms, ...): Search Scripts doesn't
    /// list it, and it comes with the scripts that import it. VibeSkua lists its Core files.
    pub library: bool,
    /// The maps its source names in a call that takes one (`huntMonster("nulgath", ...)`, ...),
    /// lowercase: the scripts listed for a map before they're downloaded (`map_scripts`).
    pub maps: Vec<String>,
}

impl ScriptInfo {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    /// The top folder (`farm`, `nation`, ...), or `None` for a file at the root.
    pub fn category(&self) -> Option<&str> {
        self.path.split_once('/').map(|(category, _)| category)
    }
}

/// A script's state against the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// In the repository, not in the scripts folder.
    NotDownloaded,
    UpToDate,
    /// Untouched since Turu wrote it, and the repository has another version (VibeSkua's
    /// "Update" badge).
    Outdated,
    /// Differs from what Turu wrote and from the repository: edited here (or put there by
    /// hand). Updates keep it; Download on the script itself overwrites it.
    Modified,
    /// A script of your own, not in the repository (VibeSkua's "Local").
    Local,
    /// Turu downloaded it, and the repository no longer has it.
    Removed,
}

impl Status {
    /// Whether the scripts folder has the file.
    pub fn is_downloaded(self) -> bool {
        self != Self::NotDownloaded
    }
}

/// A row of the Search Scripts list.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub info: Arc<ScriptInfo>,
    pub status: Status,
    pub pinned: bool,
}

/// VibeSkua's search scopes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    #[default]
    All,
    Name,
    Tag,
    Description,
    File,
}

impl Scope {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Name,
        Self::Tag,
        Self::Description,
        Self::File,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Name => "Name",
            Self::Tag => "Tag",
            Self::Description => "Description",
            Self::File => "File",
        }
    }
}

/// VibeSkua `ScriptInfoViewModel.SearchRank`: lower ranks first, `None` when it doesn't match.
/// With a scope: 0 equal, 1 starts with, 2 contains. With All: 0 name, 1 description, 2 path,
/// 3 tag.
pub fn search_rank(info: &ScriptInfo, query: &str, scope: Scope) -> Option<u8> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let contains = |text: &str| text.to_lowercase().contains(&query);
    match scope {
        Scope::Name => text_rank(&info.name, &query),
        Scope::Tag => info.tags.iter().filter_map(|t| text_rank(t, &query)).min(),
        Scope::Description => text_rank(&info.description, &query),
        Scope::File => [
            text_rank(&info.path, &query),
            text_rank(info.file_name(), &query),
        ]
        .into_iter()
        .flatten()
        .min(),
        Scope::All => {
            if contains(&info.name) {
                Some(0)
            } else if contains(&info.description) {
                Some(1)
            } else if contains(&info.path) {
                Some(2)
            } else if info.tags.iter().any(|t| contains(t)) {
                Some(3)
            } else {
                None
            }
        }
    }
}

/// `query` is lowercase.
fn text_rank(text: &str, query: &str) -> Option<u8> {
    let text = text.to_lowercase();
    if text == query {
        Some(0)
    } else if text.starts_with(query) {
        Some(1)
    } else if text.contains(query) {
        Some(2)
    } else {
        None
    }
}

/// VibeSkua's category filter: a folder of the path starts with `category`.
pub fn in_category(info: &ScriptInfo, category: &str) -> bool {
    let category = category.to_lowercase();
    let mut folders = info.path.split('/').collect::<Vec<_>>();
    folders.pop();
    folders
        .iter()
        .any(|f| f.to_lowercase().starts_with(&category))
}

/// A script's header block.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
}

/// Whether `source` is a library: no line starts with `export default` (the engine runs the
/// default export). The index generator (`tools/build-index.mjs`, `isLibrary`) checks the same.
pub fn is_library(source: &str) -> bool {
    !source.lines().any(|line| {
        line.trim_start()
            .strip_prefix("export")
            .and_then(|rest| rest.strip_prefix(char::is_whitespace))
            .is_some_and(|rest| {
                let rest = rest.trim_start();
                rest.strip_prefix("default").is_some_and(|after| {
                    !after.starts_with(|c: char| c.is_alphanumeric() || c == '_')
                })
            })
    })
}

/// The `/* name: ... description: ... tags: ... */` block a script starts with (kept from the
/// C# scripts). An indented line continues the key above it. The scripts repository's index
/// generator (`tools/build-index.mjs`) reads it the same way.
pub fn parse_header(source: &str) -> Header {
    let mut header = Header::default();
    let text = source.trim_start_matches('\u{feff}').trim_start();
    let Some((body, _)) = text.strip_prefix("/*").and_then(|t| t.split_once("*/")) else {
        return header;
    };
    let mut tags = String::new();
    let mut current = None;
    for line in body.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let key = trimmed.split_once(':').filter(|(k, _)| {
            !line.starts_with(char::is_whitespace) && matches!(*k, "name" | "description" | "tags")
        });
        let (field, value) = match key {
            Some((key, value)) => {
                current = Some(key);
                (key, value.trim())
            }
            None => match current {
                Some(key) => (key, trimmed),
                None => continue,
            },
        };
        let target = match field {
            "name" => &mut header.name,
            "description" => &mut header.description,
            _ => &mut tags,
        };
        if !target.is_empty() && !value.is_empty() {
            target.push(' ');
        }
        target.push_str(value);
    }
    header.tags = tags
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .collect();
    header
}

/// What the index request answered.
pub enum Fetched {
    /// Same as the ETag sent.
    Unchanged,
    Index {
        body: Vec<u8>,
        etag: Option<String>,
    },
}

/// Where the index and the files come from (GitHub, or a fake one in tests).
pub trait Remote: Send + Sync {
    /// The index, or [`Fetched::Unchanged`] when it still has `etag`.
    fn index(&self, etag: Option<&str>) -> Result<Fetched, String>;
    /// A file of the repository at `commit`.
    fn file(&self, commit: &str, path: &str) -> Result<Vec<u8>, String>;
    /// The repository at `commit` as a zip with one top folder (GitHub's zipball).
    fn archive(&self, commit: &str) -> Result<Vec<u8>, String>;
}

/// The repository on GitHub: the index from raw.githubusercontent.com (no API rate limit),
/// the zip from codeload.github.com.
pub struct GitHub {
    repo: String,
    client: reqwest::blocking::Client,
}

impl GitHub {
    /// `repo` is `owner/name`.
    pub fn new(repo: &str) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(120))
            .user_agent(concat!("Turu/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::blocking::Client::new());
        Self {
            repo: repo.trim_matches('/').to_owned(),
            client,
        }
    }

    /// [`DEFAULT_REPO`], or the `owner/name` in `TURU_SCRIPTS_REPO`.
    pub fn from_env() -> Self {
        let repo = std::env::var("TURU_SCRIPTS_REPO")
            .ok()
            .filter(|r| r.trim().contains('/'))
            .unwrap_or_else(|| DEFAULT_REPO.to_owned());
        Self::new(repo.trim())
    }

    fn url(&self, host: &str, rest: &[&str]) -> reqwest::Url {
        let mut url = reqwest::Url::parse(host).expect("a valid URL");
        url.path_segments_mut()
            .expect("an http URL")
            .extend(self.repo.split('/'))
            .extend(rest.iter().flat_map(|part| part.split('/')));
        url
    }

    fn bytes(&self, url: reqwest::Url) -> Result<Vec<u8>, String> {
        self.client
            .get(url.clone())
            .send()
            .and_then(|r| r.error_for_status())
            .and_then(|r| r.bytes())
            .map(|b| b.to_vec())
            .map_err(|e| format!("{url}: {e}"))
    }
}

impl Remote for GitHub {
    fn index(&self, etag: Option<&str>) -> Result<Fetched, String> {
        let url = self.url(
            "https://raw.githubusercontent.com",
            &["index", "index.json"],
        );
        let mut request = self.client.get(url.clone());
        if let Some(etag) = etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        let response = request.send().map_err(|e| format!("{url}: {e}"))?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(Fetched::Unchanged);
        }
        let response = response
            .error_for_status()
            .map_err(|e| format!("{url}: {e}"))?;
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let body = response
            .bytes()
            .map_err(|e| format!("{url}: {e}"))?
            .to_vec();
        Ok(Fetched::Index { body, etag })
    }

    fn file(&self, commit: &str, path: &str) -> Result<Vec<u8>, String> {
        self.bytes(self.url("https://raw.githubusercontent.com", &[commit, path]))
    }

    fn archive(&self, commit: &str) -> Result<Vec<u8>, String> {
        self.bytes(self.url("https://codeload.github.com", &["zip", commit]))
    }
}

/// What a running task is doing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub task: String,
    pub message: String,
    pub done: usize,
    pub total: usize,
}

/// What the Search Scripts window shows.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub entries: Arc<Vec<Entry>>,
    /// Changes whenever `entries` does.
    pub generation: u64,
    /// The index's commit and when it was fetched (empty before the first fetch).
    pub commit: String,
    pub fetched: String,
    pub busy: Option<Progress>,
    /// The last task's result.
    pub message: String,
    /// The last task failed (`message` says why).
    pub failed: bool,
}

impl Snapshot {
    /// How long ago the index was fetched (`None` before the first fetch).
    pub fn fetched_ago(&self) -> Option<std::time::Duration> {
        let fetched = chrono::DateTime::parse_from_rfc3339(&self.fetched).ok()?;
        (chrono::Utc::now() - fetched.with_timezone(&chrono::Utc))
            .to_std()
            .ok()
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CachedIndex {
    etag: Option<String>,
    /// When it was fetched (RFC 3339).
    fetched: String,
    index: Index,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Manifest {
    /// The index commit of the last download.
    commit: String,
    /// Path -> sha256 of the file as Turu wrote it.
    files: BTreeMap<String, String>,
    /// The commit of the `tsconfig.json` Turu last wrote, and its sha256 (a different file is
    /// yours and stays).
    tsconfig_commit: String,
    tsconfig: String,
}

#[derive(Default)]
struct Data {
    cache: CachedIndex,
    manifest: Manifest,
    pinned: BTreeSet<String>,
    /// Path -> (size, modified, sha256), so a rescan only hashes changed files.
    hashes: HashMap<PathBuf, (u64, SystemTime, String)>,
    entries: Arc<Vec<Entry>>,
    generation: u64,
    /// The size and time of the index's and the manifest's files as this process last read or
    /// wrote them ([`ScriptRepo::catch_up`]).
    seen: [Option<(SystemTime, u64)>; 2],
}

/// The script repository and the scripts folder. One per app (the tabs share the data
/// folder).
pub struct ScriptRepo {
    paths: Paths,
    remote: Box<dyn Remote>,
    data: Mutex<Data>,
    busy: Mutex<Option<Progress>>,
    /// The last task's result, and whether it failed.
    message: Mutex<(String, bool)>,
    cancel: AtomicBool,
    /// When [`Self::may_try`] last said yes.
    last_try: Mutex<Option<std::time::Instant>>,
    /// When a fetch of [`CORE_DOCS`] last failed.
    core_docs_failed: Mutex<Option<std::time::Instant>>,
}

impl ScriptRepo {
    /// Reads the cached index, the manifest and the pins, and scans the scripts folder. No
    /// network.
    pub fn new(paths: Paths, remote: Box<dyn Remote>) -> Arc<Self> {
        if let Err(e) = paths.write_script_types() {
            tracing::warn!("Couldn't write the script types for editors: {e}");
        }
        let seen = saved_stamps(&paths);
        let mut cache: CachedIndex = read_json(&paths.root.join(INDEX_FILE)).unwrap_or_default();
        sanitize(&mut cache.index);
        let data = Data {
            cache,
            manifest: read_json(&paths.root.join(MANIFEST_FILE)).unwrap_or_default(),
            seen,
            pinned: read_json(&paths.root.join("pinned-scripts.json")).unwrap_or_default(),
            ..Default::default()
        };
        let repo = Arc::new(Self {
            paths,
            remote,
            data: Mutex::new(data),
            busy: Mutex::new(None),
            message: Mutex::new((String::new(), false)),
            cancel: AtomicBool::new(false),
            last_try: Mutex::new(None),
            core_docs_failed: Mutex::new(None),
        });
        repo.rescan();
        repo
    }

    pub fn snapshot(&self) -> Snapshot {
        let data = self.data.lock();
        let (message, failed) = self.message.lock().clone();
        Snapshot {
            entries: data.entries.clone(),
            generation: data.generation,
            commit: data.cache.index.commit.clone(),
            fetched: data.cache.fetched.clone(),
            busy: self.busy.lock().clone(),
            message,
            failed,
        }
    }

    /// [`Snapshot::generation`], without copying the rest.
    pub fn generation(&self) -> u64 {
        self.data.lock().generation
    }

    pub fn is_busy(&self) -> bool {
        self.busy.lock().is_some()
    }

    /// Asks the running task to stop after the current file.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Where `path` (an index path) is in the scripts folder.
    pub fn local_path(&self, path: &str) -> Option<PathBuf> {
        safe_relative(path).map(|p| self.paths.scripts_dir().join(p))
    }

    /// The script at `path` when it and what it imports are downloaded and current (or it isn't
    /// in the index: your own script), so Load and Start need no download and can run while a
    /// task does (`None` when a download is needed).
    pub fn ready(&self, path: &str) -> Option<PathBuf> {
        let local = self.local_path(path).filter(|p| p.is_file())?;
        let data = self.data.lock();
        let stale = |p: &str| {
            data.entries.iter().any(|e| {
                e.info.path == p && matches!(e.status, Status::NotDownloaded | Status::Outdated)
            })
        };
        if let Some(info) = data.cache.index.scripts.iter().find(|s| s.path == path)
            && (stale(path) || info.deps.iter().any(|dep| stale(dep)))
        {
            return None;
        }
        Some(local)
    }

    /// Sets the snapshot's `message`, for work done without a task (a Load of a ready script).
    pub fn set_message(&self, message: String, failed: bool) {
        *self.message.lock() = (message, failed);
    }

    /// Runs `task` on a thread of its own, unless a task is running (then `false`). Its result
    /// becomes the snapshot's `message`.
    pub fn spawn(
        self: &Arc<Self>,
        task: &str,
        work: impl FnOnce(&ScriptRepo) -> Result<String, String> + Send + 'static,
    ) -> bool {
        if !self.claim(task) {
            return false;
        }
        let repo = self.clone();
        let task = task.to_owned();
        let spawned = std::thread::Builder::new()
            .name(format!("turu-scripts: {task}"))
            .spawn(move || {
                let result = work(&repo);
                let message = match result {
                    Ok(message) => (message, false),
                    Err(e) => {
                        tracing::warn!("{task}: {e}");
                        (format!("{task} failed: {e}"), true)
                    }
                };
                *repo.message.lock() = message;
                *repo.busy.lock() = None;
            });
        if spawned.is_err() {
            *self.busy.lock() = None;
            return false;
        }
        true
    }

    /// Runs `work` on this thread, holding the busy slot as [`Self::spawn`]'s tasks do, so it
    /// never overlaps one; `None` (nothing run) while another task runs. Take the slot before
    /// any lock shared with other processes (`script-update`), as `spawn`'s tasks do.
    pub fn run_here<T>(&self, task: &str, work: impl FnOnce(&ScriptRepo) -> T) -> Option<T> {
        self.claim(task).then(|| self.run_claimed(work))
    }

    /// [`Self::run_here`], waiting up to `wait` for the task that has the slot: several bots
    /// asked to load a script at once take turns.
    pub fn run_waiting<T>(
        &self,
        task: &str,
        wait: Duration,
        work: impl FnOnce(&ScriptRepo) -> T,
    ) -> Option<T> {
        let since = std::time::Instant::now();
        while !self.claim(task) {
            if since.elapsed() >= wait {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Some(self.run_claimed(work))
    }

    /// Takes the busy slot for `task`; false while another task has it.
    fn claim(&self, task: &str) -> bool {
        let mut busy = self.busy.lock();
        if busy.is_some() {
            return false;
        }
        *busy = Some(Progress {
            task: task.to_owned(),
            message: format!("{task}..."),
            ..Default::default()
        });
        drop(busy);
        self.cancel.store(false, Ordering::Relaxed);
        true
    }

    /// Runs `work` with the slot [`Self::claim`] took, and frees it.
    fn run_claimed<T>(&self, work: impl FnOnce(&ScriptRepo) -> T) -> T {
        /// Frees the slot, also when `work` panics.
        struct Free<'a>(&'a Mutex<Option<Progress>>);
        impl Drop for Free<'_> {
            fn drop(&mut self) {
                *self.0.lock() = None;
            }
        }
        let _free = Free(&self.busy);
        work(self)
    }

    /// Whether another process on this data folder (a window's tabs may each be one) saved an
    /// index or a manifest this one hasn't read.
    pub fn is_behind(&self) -> bool {
        self.data.lock().seen != saved_stamps(&self.paths)
    }

    /// Reads the index and the manifest again if another process saved them, so this one neither
    /// misses the scripts it found nor writes over what it noted. With the busy slot held: a
    /// running task's own notes aren't saved yet.
    pub fn catch_up(&self) {
        if !self.is_behind() {
            return;
        }
        let seen = saved_stamps(&self.paths);
        let cache: Option<CachedIndex> = read_json(&self.paths.root.join(INDEX_FILE));
        let manifest: Option<Manifest> = read_json(&self.paths.root.join(MANIFEST_FILE));
        {
            let mut data = self.data.lock();
            // A refresh that found nothing new is only noted here, and so is a reset's missing
            // ETag: they stand while the file has the same index.
            if let Some(mut cache) = cache
                && (cache.index.commit != data.cache.index.commit
                    || cache.fetched > data.cache.fetched)
            {
                sanitize(&mut cache.index);
                data.cache = cache;
            }
            if let Some(manifest) = manifest {
                data.manifest = manifest;
            }
            data.seen = seen;
        }
        self.rescan();
    }

    /// Whether a fetch the caller chooses to make now is at least `every` after the last one it
    /// asked about (and notes this one): retries after a failure stay spaced.
    pub fn may_try(&self, every: std::time::Duration) -> bool {
        let mut last = self.last_try.lock();
        if last.is_some_and(|t| t.elapsed() < every) {
            return false;
        }
        *last = Some(std::time::Instant::now());
        true
    }

    fn progress(&self, message: String, done: usize, total: usize) {
        if let Some(progress) = self.busy.lock().as_mut() {
            progress.message = message;
            progress.done = done;
            progress.total = total;
        }
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// [`CORE_DOCS`] at the index's commit: the copy kept in the data folder when it's from that
    /// commit, else fetched (one try a minute) and kept. When the fetch fails, an older copy
    /// answers if there is one. Blocks on the network.
    pub fn core_docs(&self) -> Result<CoreDocs, String> {
        let commit = self.data.lock().cache.index.commit.clone();
        let file = self.paths.root.join("scripts-core-api.json");
        let kept: Option<CoreDocs> = read_json(&file).filter(|d: &CoreDocs| !d.text.is_empty());
        if commit.is_empty() {
            return kept.ok_or_else(|| "the script list hasn't been fetched yet".into());
        }
        if let Some(kept) = kept.as_ref().filter(|d| d.commit == commit) {
            return Ok(kept.clone());
        }
        let failed_lately = self
            .core_docs_failed
            .lock()
            .is_some_and(|t| t.elapsed() < CORE_DOCS_RETRY);
        let fetched = if failed_lately {
            Err("its last fetch failed a moment ago".to_owned())
        } else {
            self.remote.file(&commit, CORE_DOCS).and_then(|bytes| {
                if bytes.len() > MAX_CORE_DOCS {
                    return Err(format!("{CORE_DOCS} is over {} KB", MAX_CORE_DOCS / 1024));
                }
                let text = String::from_utf8(bytes)
                    .map_err(|e| format!("{CORE_DOCS} isn't UTF-8: {e}"))?;
                if text.trim().is_empty() {
                    return Err(format!("{CORE_DOCS} is empty"));
                }
                Ok(text)
            })
        };
        match fetched {
            Ok(text) => {
                *self.core_docs_failed.lock() = None;
                let docs = CoreDocs { commit, text };
                if let Err(e) = write_json(&file, &docs) {
                    tracing::warn!("Scripts: couldn't keep {CORE_DOCS}: {e}");
                }
                Ok(docs)
            }
            Err(e) => {
                if !failed_lately {
                    *self.core_docs_failed.lock() = Some(std::time::Instant::now());
                }
                kept.ok_or_else(|| format!("couldn't fetch {CORE_DOCS}: {e}"))
            }
        }
    }

    /// Fetches the index (VibeSkua `RefreshScriptsAsync`). When the network fails the cached
    /// one stays, and the error is returned.
    pub fn refresh(&self) -> Result<String, String> {
        self.progress("Getting the script list...".into(), 0, 0);
        self.catch_up();
        let etag = {
            let data = self.data.lock();
            // Without a cached index (or after a reset) ask for the whole file.
            (!data.cache.index.commit.is_empty())
                .then(|| data.cache.etag.clone())
                .flatten()
        };
        let fetched = self.remote.index(etag.as_deref());
        let now = chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
        let changed = match fetched {
            Ok(Fetched::Unchanged) => {
                self.data.lock().cache.fetched = now;
                false
            }
            Ok(Fetched::Index { body, etag }) => {
                let mut index: Index = serde_json::from_slice(&body)
                    .map_err(|e| format!("the script list isn't valid: {e}"))?;
                if index.version > INDEX_VERSION {
                    return Err(format!(
                        "the script list is format {}, this Turu reads {INDEX_VERSION}: update Turu",
                        index.version
                    ));
                }
                sanitize(&mut index);
                let cache = CachedIndex {
                    etag,
                    fetched: now,
                    index,
                };
                write_json(&self.paths.root.join(INDEX_FILE), &cache)
                    .map_err(|e| format!("couldn't save the script list: {e}"))?;
                let mut data = self.data.lock();
                data.cache = cache;
                data.seen[0] = saved_stamp(&self.paths, INDEX_FILE);
                true
            }
            Err(e) => {
                self.rescan();
                return Err(e);
            }
        };
        self.rescan();
        let entries = self.data.lock().entries.clone();
        let outdated = entries
            .iter()
            .filter(|e| e.status == Status::Outdated)
            .count();
        let total = entries.iter().filter(|e| e.status != Status::Local).count();
        let mut message = format!("{total} scripts");
        if outdated > 0 {
            message.push_str(&format!(", {outdated} to update"));
        }
        if !changed {
            message.push_str(" (no changes)");
        }
        Ok(message)
    }

    /// Downloads `paths` and every file they import (VibeSkua `DownloadScriptAsync`). The
    /// files they import are only fetched when missing or outdated; `paths` themselves also
    /// when modified if `overwrite` is set. Returns how many files were written.
    pub fn download(&self, paths: &[String], overwrite: bool) -> Result<usize, String> {
        self.catch_up();
        let (index, entries) = {
            let data = self.data.lock();
            (data.cache.index.clone(), data.entries.clone())
        };
        let infos: HashMap<&str, &ScriptInfo> = index
            .scripts
            .iter()
            .map(|s| (s.path.as_str(), &**s))
            .collect();
        let status: HashMap<&str, Status> = entries
            .iter()
            .map(|e| (e.info.path.as_str(), e.status))
            .collect();
        let needs = |path: &str, explicit: bool| match status.get(path) {
            Some(Status::NotDownloaded | Status::Outdated) => true,
            Some(Status::Modified) => explicit && overwrite,
            _ => false,
        };
        let mut wanted = BTreeSet::new();
        for path in paths {
            let info = infos
                .get(path.as_str())
                .ok_or_else(|| format!("{path} isn't in the script list"))?;
            if needs(path, true) {
                wanted.insert(path.as_str());
            }
            for dep in &info.deps {
                if infos.contains_key(dep.as_str()) && needs(dep, false) {
                    wanted.insert(dep.as_str());
                }
            }
        }
        let wanted: Vec<&ScriptInfo> = wanted.into_iter().map(|p| infos[p]).collect();
        self.fetch(&index.commit, &wanted)
    }

    /// Fetches `wanted` at `commit`, checks and writes them, and records them in the manifest.
    fn fetch(&self, commit: &str, wanted: &[&ScriptInfo]) -> Result<usize, String> {
        if wanted.is_empty() {
            // Scripts downloaded before Turu fetched tsconfig.json still get it.
            if self.update_tsconfig(commit, None) {
                self.save_manifest(|_| ())?;
            }
            return Ok(0);
        }
        let total = wanted.len();
        let mut written = 0;
        let mut errors = Vec::new();
        let mut save = |info: &ScriptInfo, bytes: Result<Vec<u8>, String>| {
            match bytes.and_then(|b| self.write(info, &b)) {
                Ok(()) => written += 1,
                Err(e) => errors.push(format!("{}: {e}", info.path)),
            }
            self.progress(
                format!("Downloading ({written}/{total}): {}", info.name),
                written,
                total,
            );
        };
        let mut tsconfig = None;
        if total >= ARCHIVE_THRESHOLD {
            self.progress(format!("Downloading {total} scripts..."), 0, total);
            let archive = self.remote.archive(commit)?;
            let mut paths: HashSet<&str> = wanted.iter().map(|s| s.path.as_str()).collect();
            paths.insert(TSCONFIG);
            let mut files = unzip(&archive, &paths)?;
            tsconfig = files.remove(TSCONFIG);
            for info in wanted {
                if self.cancelled() {
                    break;
                }
                let bytes = files
                    .remove(&info.path)
                    .ok_or_else(|| "not in the downloaded zip".to_owned());
                save(info, bytes);
            }
        } else {
            let queue = Mutex::new(wanted.iter().copied());
            let (sender, receiver) = crossbeam_channel::unbounded();
            std::thread::scope(|scope| {
                for _ in 0..PARALLEL_DOWNLOADS.min(total) {
                    let sender = sender.clone();
                    let queue = &queue;
                    scope.spawn(move || {
                        loop {
                            if self.cancelled() {
                                break;
                            }
                            let Some(info) = queue.lock().next() else {
                                break;
                            };
                            let bytes = self.remote.file(commit, &info.path);
                            if sender.send((info, bytes)).is_err() {
                                break;
                            }
                        }
                    });
                }
                drop(sender);
                for (info, bytes) in receiver {
                    save(info, bytes);
                }
            });
        }
        self.update_tsconfig(commit, tsconfig);
        self.save_manifest(|manifest| manifest.commit = commit.to_owned())?;
        self.rescan();
        if self.cancelled() {
            return Err(format!("cancelled after {written} of {total} files"));
        }
        if !errors.is_empty() {
            for e in &errors {
                tracing::warn!("Script download: {e}");
            }
            return Err(format!(
                "{} of {total} files failed ({}{})",
                errors.len(),
                errors[0],
                if errors.len() > 1 { ", ..." } else { "" }
            ));
        }
        Ok(written)
    }

    /// Checks `bytes` against the index and writes them (a temporary file, then a rename, so
    /// a script is never half written).
    fn write(&self, info: &ScriptInfo, bytes: &[u8]) -> Result<(), String> {
        let hash = sha256(bytes);
        if !hash.eq_ignore_ascii_case(&info.sha256) {
            return Err("the download doesn't match the script list (sha256)".into());
        }
        let path = self.local_path(&info.path).ok_or("not a script path")?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let temp = temp_beside(&path, "turu-download");
        fs::write(&temp, bytes)
            .and_then(|()| fs::rename(&temp, &path))
            .map_err(|e| {
                let _ = fs::remove_file(&temp);
                e.to_string()
            })?;
        self.data
            .lock()
            .manifest
            .files
            .insert(info.path.clone(), hash);
        Ok(())
    }

    /// Changes the manifest with `change` and saves it.
    fn save_manifest(&self, change: impl FnOnce(&mut Manifest)) -> Result<(), String> {
        let mut data = self.data.lock();
        change(&mut data.manifest);
        write_json(&self.paths.root.join(MANIFEST_FILE), &data.manifest)
            .map_err(|e| format!("couldn't save scripts-manifest.json: {e}"))?;
        data.seen[1] = saved_stamp(&self.paths, MANIFEST_FILE);
        Ok(())
    }

    /// Writes the repository's `tsconfig.json` at `commit` (`bytes` when the zip had it), so
    /// editors check the scripts as the repository does; `"turu"` falls back to the
    /// `types/turu.ts` [`Paths::write_script_types`] writes. Once per commit, and never over a
    /// `tsconfig.json` you wrote or changed. A failure only logs: the scripts still run. True
    /// when the manifest changed.
    fn update_tsconfig(&self, commit: &str, bytes: Option<Vec<u8>>) -> bool {
        let path = self.paths.scripts_dir().join(TSCONFIG);
        let written = {
            let data = self.data.lock();
            if data.manifest.tsconfig_commit == commit {
                return false;
            }
            data.manifest.tsconfig.clone()
        };
        if let Ok(local) = fs::read(&path)
            && !sha256(&local).eq_ignore_ascii_case(&written)
        {
            return false;
        }
        let bytes = match bytes.map_or_else(|| self.remote.file(commit, TSCONFIG), Ok) {
            Ok(bytes) => bytes,
            Err(e) => {
                tracing::warn!("Script download: couldn't fetch {TSCONFIG}: {e}");
                return false;
            }
        };
        let temp = temp_beside(&path, "turu-download");
        if let Err(e) = fs::write(&temp, &bytes).and_then(|()| fs::rename(&temp, &path)) {
            let _ = fs::remove_file(&temp);
            tracing::warn!("Script download: couldn't write {TSCONFIG}: {e}");
            return false;
        }
        let mut data = self.data.lock();
        data.manifest.tsconfig_commit = commit.to_owned();
        data.manifest.tsconfig = sha256(&bytes);
        true
    }

    /// VibeSkua's "Update all": the outdated scripts, and what the downloaded ones now import
    /// that's missing. Modified scripts are kept.
    pub fn update_all(&self) -> Result<String, String> {
        self.refresh()?;
        let paths =
            self.paths_where(|e| e.status == Status::Outdated || e.status == Status::UpToDate);
        let count = self.download(&paths, false)?;
        Ok(self.summary(format!("Updated {count} files.")))
    }

    /// VibeSkua's Update Scripts and "Download all": every script that's missing or outdated.
    /// Modified scripts are kept.
    pub fn download_all(&self) -> Result<String, String> {
        self.refresh()?;
        let paths =
            self.paths_where(|e| matches!(e.status, Status::NotDownloaded | Status::Outdated));
        let count = self.download(&paths, false)?;
        Ok(self.summary(format!("Downloaded {count} files.")))
    }

    fn paths_where(&self, keep: impl Fn(&Entry) -> bool) -> Vec<String> {
        let entries = self.data.lock().entries.clone();
        entries
            .iter()
            .filter(|e| keep(e))
            .map(|e| e.info.path.clone())
            .collect()
    }

    /// `message`, plus the modified scripts updates kept.
    fn summary(&self, mut message: String) -> String {
        let entries = self.data.lock().entries.clone();
        let modified = entries
            .iter()
            .filter(|e| e.status == Status::Modified)
            .count();
        if modified > 0 {
            message.push_str(&format!(
                " Kept {modified} modified script{} (Download on one replaces it).",
                if modified == 1 { "" } else { "s" }
            ));
        }
        message
    }

    /// VibeSkua's Reset Scripts, without deleting anything: the files Turu downloaded and the
    /// ones at a repository path move to `scripts-backup/<time>/` in the data folder, your own
    /// scripts stay, and everything is downloaded again.
    pub fn reset(&self) -> Result<String, String> {
        self.progress("Moving the scripts aside...".into(), 0, 0);
        let backup = self
            .paths
            .root
            .join("scripts-backup")
            .join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string());
        let paths: BTreeSet<String> = {
            let data = self.data.lock();
            data.manifest
                .files
                .keys()
                .chain(data.cache.index.scripts.iter().map(|s| &s.path))
                .cloned()
                .collect()
        };
        let mut moved = 0;
        for path in &paths {
            let (Some(from), Some(relative)) = (self.local_path(path), safe_relative(path)) else {
                continue;
            };
            if !from.is_file() {
                continue;
            }
            let to = backup.join(relative);
            move_file(&from, &to).map_err(|e| format!("couldn't move {path} aside: {e}"))?;
            moved += 1;
        }
        {
            let mut data = self.data.lock();
            data.manifest = Manifest::default();
            data.cache.etag = None;
            data.hashes.clear();
            write_json(&self.paths.root.join(MANIFEST_FILE), &data.manifest)
                .map_err(|e| format!("couldn't save scripts-manifest.json: {e}"))?;
            data.seen[1] = saved_stamp(&self.paths, MANIFEST_FILE);
        }
        self.rescan();
        let downloaded = self.download_all()?;
        Ok(if moved > 0 {
            format!("Moved {moved} files to {}. {downloaded}", backup.display())
        } else {
            downloaded
        })
    }

    /// Deletes a script from the scripts folder (VibeSkua `DeleteScriptAsync`).
    /// Deletes the script's file by moving it to `scripts-backup/<time>/` in the data folder
    /// (as [`Self::reset`] does), so a delete can be undone by hand. Returns where it went
    /// (`None` when there was no file).
    pub fn delete(&self, path: &str) -> Result<Option<PathBuf>, String> {
        let (Some(local), Some(relative)) = (self.local_path(path), safe_relative(path)) else {
            return Err("not a script path".into());
        };
        let moved = if local.is_file() {
            let to = self
                .paths
                .root
                .join("scripts-backup")
                .join(chrono::Local::now().format("%Y%m%d-%H%M%S").to_string())
                .join(relative);
            move_file(&local, &to).map_err(|e| e.to_string())?;
            Some(to)
        } else {
            None
        };
        {
            let mut data = self.data.lock();
            if data.manifest.files.remove(path).is_some() {
                write_json(&self.paths.root.join(MANIFEST_FILE), &data.manifest)
                    .map_err(|e| e.to_string())?;
                data.seen[1] = saved_stamp(&self.paths, MANIFEST_FILE);
            }
        }
        self.rescan();
        Ok(moved)
    }

    pub fn set_pinned(&self, path: &str, pinned: bool) {
        {
            let mut data = self.data.lock();
            if pinned {
                data.pinned.insert(path.to_owned());
            } else {
                data.pinned.remove(path);
            }
            if let Err(e) = write_json(&self.paths.root.join("pinned-scripts.json"), &data.pinned) {
                tracing::warn!("Couldn't save pinned-scripts.json: {e}");
            }
        }
        self.rescan();
    }

    /// The script at `path`, downloaded with what it imports if needed (Load and Start in the
    /// list). A modified script is used as it is.
    pub fn ensure(&self, path: &str) -> Result<PathBuf, String> {
        let local = self.local_path(path).ok_or("not a script path")?;
        self.catch_up();
        let in_index = self
            .data
            .lock()
            .cache
            .index
            .scripts
            .iter()
            .any(|s| s.path == path);
        if in_index {
            self.download(&[path.to_owned()], false)?;
        }
        if !local.is_file() {
            return Err(format!("{path} isn't in the scripts folder"));
        }
        Ok(local)
    }

    /// At launch (VibeSkua Manager): with Check for Script Updates, fetch the index; with Auto
    /// Update Scripts too, download what's missing or outdated.
    pub fn startup(&self, settings: &AppSettings) -> Result<String, String> {
        if !settings.check_bot_scripts_updates {
            return Ok(String::new());
        }
        if settings.auto_update_bot_scripts {
            self.download_all()
        } else {
            self.refresh()
        }
    }

    /// Works out every script's status from the index, the manifest and the scripts folder.
    pub fn rescan(&self) {
        // Downloads and deletes end here: the scripts' maps are read again.
        crate::map_scripts::refresh();
        let (index, manifest, pinned, mut hashes) = {
            let mut data = self.data.lock();
            let hashes = std::mem::take(&mut data.hashes);
            (
                data.cache.index.clone(),
                data.manifest.clone(),
                data.pinned.clone(),
                hashes,
            )
        };
        let dir = self.paths.scripts_dir();
        let mut entries = Vec::with_capacity(index.scripts.len());
        let mut known = HashSet::new();
        for info in index.scripts {
            known.insert(info.path.clone());
            let local = dir.join(safe_relative(&info.path).unwrap_or_default());
            let status = match cached_hash(&mut hashes, &local) {
                None => Status::NotDownloaded,
                Some(hash) if hash.eq_ignore_ascii_case(&info.sha256) => Status::UpToDate,
                Some(hash) if manifest.files.get(&info.path) == Some(&hash) => Status::Outdated,
                Some(_) => Status::Modified,
            };
            entries.push(Entry {
                pinned: pinned.contains(&info.path),
                info,
                status,
            });
        }
        let mut local_files = Vec::new();
        list_scripts(&dir, &dir, &mut local_files);
        for (relative, path) in local_files {
            if known.contains(&relative) {
                continue;
            }
            let source = fs::read_to_string(&path).unwrap_or_default();
            let header = parse_header(&source);
            let stem = Path::new(&relative)
                .file_stem()
                .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
            let status = if manifest.files.contains_key(&relative) {
                Status::Removed
            } else {
                Status::Local
            };
            entries.push(Entry {
                pinned: pinned.contains(&relative),
                info: Arc::new(ScriptInfo {
                    name: if header.name.is_empty() {
                        stem
                    } else {
                        header.name
                    },
                    description: header.description,
                    tags: header.tags,
                    size: source.len() as u64,
                    library: is_library(&source),
                    path: relative,
                    ..Default::default()
                }),
                status,
            });
        }
        let mut data = self.data.lock();
        data.hashes = hashes;
        data.entries = Arc::new(entries);
        data.generation += 1;
    }
}

/// The size and time of the saved index and manifest, `None` for one that isn't there.
fn saved_stamps(paths: &Paths) -> [Option<(SystemTime, u64)>; 2] {
    [INDEX_FILE, MANIFEST_FILE].map(|name| saved_stamp(paths, name))
}

fn saved_stamp(paths: &Paths, name: &str) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(paths.root.join(name)).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Drops entries whose path could leave the scripts folder or isn't a script.
fn sanitize(index: &mut Index) {
    index.scripts.retain(|s| {
        let ok = safe_relative(&s.path).is_some();
        if !ok {
            tracing::warn!("Script list: skipped {:?} (not a script path)", s.path);
        }
        ok
    });
    for script in &mut index.scripts {
        if script.name.trim().is_empty() {
            let script = Arc::make_mut(script);
            script.name = script
                .file_name()
                .trim_end_matches(".ts")
                .trim_end_matches(".js")
                .to_owned();
        }
    }
}

/// `path` as a relative path inside the scripts folder: `/`-separated folders and a `.ts` or
/// `.js` file, nothing absolute, no `..`.
pub(crate) fn safe_relative(path: &str) -> Option<PathBuf> {
    if path.is_empty() || path.contains('\\') || path.contains(':') {
        return None;
    }
    let relative = Path::new(path);
    if relative.is_absolute()
        || !relative
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
    {
        return None;
    }
    matches!(relative.extension()?.to_str()?, "ts" | "js").then(|| relative.to_path_buf())
}

/// The `.ts`/`.js` files under `dir`, as (`/`-separated path relative to `root`, path).
/// Hidden folders are skipped, and so is `types` at the top (the API types for editors).
fn list_scripts(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name == "node_modules" || (dir == root && name == "types") {
            continue;
        }
        if path.is_dir() {
            list_scripts(root, &path, out);
        } else if matches!(path.extension().and_then(|e| e.to_str()), Some("ts" | "js"))
            && let Ok(relative) = path.strip_prefix(root)
        {
            let relative = relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy())
                .collect::<Vec<_>>()
                .join("/");
            out.push((relative, path));
        }
    }
}

fn cached_hash(
    hashes: &mut HashMap<PathBuf, (u64, SystemTime, String)>,
    path: &Path,
) -> Option<String> {
    let meta = fs::metadata(path).ok().filter(|m| m.is_file())?;
    let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    if let Some((size, time, hash)) = hashes.get(path)
        && *size == meta.len()
        && *time == modified
    {
        return Some(hash.clone());
    }
    let hash = sha256(&fs::read(path).ok()?);
    hashes.insert(path.to_path_buf(), (meta.len(), modified, hash.clone()));
    Some(hash)
}

pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The `wanted` files of a GitHub zipball (paths below its top folder).
fn unzip(archive: &[u8], wanted: &HashSet<&str>) -> Result<HashMap<String, Vec<u8>>, String> {
    let mut zip =
        zip::ZipArchive::new(io::Cursor::new(archive)).map_err(|e| format!("bad zip: {e}"))?;
    let mut files = HashMap::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| format!("bad zip: {e}"))?;
        let name = file.name().map_err(|e| format!("bad zip: {e}"))?;
        let Some((_, path)) = name.split_once('/') else {
            continue;
        };
        if !wanted.contains(path) {
            continue;
        }
        let path = path.to_owned();
        drop(name);
        let mut bytes = Vec::new();
        file.by_ref()
            .take(MAX_ZIPPED_FILE + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| format!("bad zip: {e}"))?;
        if bytes.len() as u64 > MAX_ZIPPED_FILE {
            return Err(format!(
                "bad zip: {path} is over {} MB",
                MAX_ZIPPED_FILE >> 20
            ));
        }
        files.insert(path, bytes);
    }
    Ok(files)
}

fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent() {
        fs::create_dir_all(parent)?;
    }
    if fs::rename(from, to).is_err() {
        fs::copy(from, to)?;
        fs::remove_file(from)?;
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text)
        .inspect_err(|e| tracing::warn!("Couldn't read {}: {e}", path.display()))
        .ok()
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
    let temp = temp_beside(path, "json.tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path).inspect_err(|_| {
        let _ = fs::remove_file(&temp);
    })
}

/// A temporary file next to `path`, of this process and this write only: two tabs (or a tab and
/// the control API) writing the same file at once don't write into each other's.
fn temp_beside(path: &Path, extension: &str) -> PathBuf {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    path.with_extension(format!(
        "{}-{}.{extension}",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ))
}
