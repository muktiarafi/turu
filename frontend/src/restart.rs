//! Turu: which script an Android slot runs again after Android killed its process
//! (`android/src/restart.rs` watches the runs; VibeSkua has no processes Android starts again).
//! While a tab's script or playlist runs, it, its account and its server are kept in the data
//! folder's `android-restart-c<N>.txt`, whole or not at all ([`Files`]). The next start puts them
//! before what the tab was opened with ([`restore`]):
//!
//! - The run Android interrupted comes back, whatever the tab was opened with: `First.ts` from
//!   the tab's flags, say, with `Current.ts` started by hand since. A playlist comes back from
//!   the top.
//! - A script or playlist that ended (stopped, finished or failed) isn't run again: the tab's
//!   own is loaded and waits for Start.
//! - With nothing kept (the tab's first start: the files go with the tab), the tab's flags count
//!   as they are. So what a new tab is asked for is never overridden.
//!
//! The run goes back to the account it ran on, or to none: never to the tab's own login when that
//! is another account.
//!
//! The rules are here, apart from Android, so the host's tests run them.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The account a run is on.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Account {
    pub username: Option<String>,
    pub server: Option<String>,
}

/// What a slot's file says of its last activity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    /// This script was running.
    Script {
        script: PathBuf,
        /// Its options file's name (`options/<storage>.cfg`), when it has options.
        storage: Option<String>,
        account: Account,
    },
    /// A playlist was running, kept in this file.
    Playlist { file: PathBuf, account: Account },
    /// Whatever ran had ended.
    Ended,
}

impl Saved {
    /// The file's text: one `key<TAB>value` a line.
    pub fn to_text(&self) -> String {
        let (key, path, storage, account) = match self {
            Self::Ended => return "state\tended\n".into(),
            Self::Script {
                script,
                storage,
                account,
            } => ("script", script, storage.as_ref(), account),
            Self::Playlist { file, account } => ("playlist", file, None, account),
        };
        let mut text = format!("{key}\t{}\n", path.display());
        for (key, value) in [
            ("storage", storage),
            ("username", account.username.as_ref()),
            ("server", account.server.as_ref()),
        ] {
            if let Some(value) = value {
                text.push_str(&format!("{key}\t{value}\n"));
            }
        }
        text
    }

    /// `None` for a file that names no script, playlist or state.
    pub fn parse(text: &str) -> Option<Self> {
        let value = |wanted: &str| {
            text.lines()
                .filter_map(|line| line.split_once('\t'))
                .find(|(key, value)| *key == wanted && !value.trim().is_empty())
                .map(|(_, value)| value.trim().to_owned())
        };
        let account = Account {
            username: value("username"),
            server: value("server"),
        };
        if let Some(script) = value("script") {
            Some(Self::Script {
                script: script.into(),
                storage: value("storage"),
                account,
            })
        } else if let Some(file) = value("playlist") {
            Some(Self::Playlist {
                file: file.into(),
                account,
            })
        } else {
            (value("state")? == "ended").then_some(Self::Ended)
        }
    }

    /// The account whose password may be kept for the restart.
    pub fn username(&self) -> Option<&str> {
        match self {
            Self::Script { account, .. } | Self::Playlist { account, .. } => account.username.as_deref(),
            Self::Ended => None,
        }
    }
}

/// A slot's files. Its own process writes them; the shell or another slot (Quit Turu) removes
/// them when the tab goes, while that process may still be running, and a new tab can open in the
/// slot at once. So a process first says they're its own ([`Files::own`]), removing them ends
/// that, and each step holds one lock (`shared_job`): nothing is written for a tab that's gone.
#[derive(Debug, Clone)]
pub struct Files {
    root: PathBuf,
    slot: u32,
}

impl Files {
    /// Slot `slot`'s files in the data folder `root`.
    pub fn new(root: &Path, slot: u32) -> Self {
        Self {
            root: root.to_owned(),
            slot,
        }
    }

    fn state(&self) -> PathBuf {
        self.root.join(format!("android-restart-c{}.txt", self.slot))
    }

    /// The playlist that runs.
    pub fn playlist(&self) -> PathBuf {
        self.root.join(format!("android-restart-c{}-playlist.json", self.slot))
    }

    /// Who may write them.
    fn owner(&self) -> PathBuf {
        self.root.join(format!("android-restart-c{}.owner", self.slot))
    }

    fn lock(&self) -> std::io::Result<turu_bot::shared_job::Held> {
        turu_bot::shared_job::hold(
            &turu_bot::shared_job::dir(&self.root),
            &format!("restart-c{}", self.slot),
        )
    }

    pub fn read(&self) -> Option<Saved> {
        Saved::parse(&std::fs::read_to_string(self.state()).ok()?)
    }

    /// From now on they're the process's that calls itself `owner`. First thing as it starts:
    /// a tab closed from then on is forgotten for good.
    pub fn own(&self, owner: &str) -> std::io::Result<()> {
        let _lock = self.lock()?;
        std::fs::write(self.owner(), owner)
    }

    fn is_owner(&self, owner: &str) -> bool {
        std::fs::read_to_string(self.owner()).ok().as_deref() == Some(owner)
    }

    /// Gives `with` what was kept, under the lock, so nothing kept with it (a password) goes
    /// meanwhile. `None` with nothing there, or once the files aren't `owner`'s any more.
    pub fn take_up<T>(&self, owner: &str, with: impl FnOnce(Saved) -> T) -> std::io::Result<Option<T>> {
        let _lock = self.lock()?;
        Ok(self.is_owner(owner).then(|| self.read()).flatten().map(with))
    }

    /// Writes `saved`, unless the files aren't `owner`'s any more (false). `with` runs under the
    /// same lock, given what was there before: a playlist's file, the passwords.
    pub fn keep(
        &self,
        owner: &str,
        saved: &Saved,
        with: impl FnOnce(Option<&Saved>) -> std::io::Result<()>,
    ) -> std::io::Result<bool> {
        let _lock = self.lock()?;
        if !self.is_owner(owner) {
            return Ok(false);
        }
        with(self.read().as_ref())?;
        replace(&self.state(), |file| std::fs::write(file, saved.to_text()))?;
        Ok(true)
    }

    /// Removes them: the tab is gone, or a new one opens in the slot. `with` runs under the same
    /// lock, given what was there.
    pub fn forget(&self, with: impl FnOnce(&Saved)) -> std::io::Result<()> {
        let _lock = self.lock()?;
        if let Some(saved) = self.read() {
            with(&saved);
        }
        // The owner first: whatever fails after it, nothing new is written.
        for file in [self.owner(), self.state(), self.playlist()] {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
}

/// Replaces `file` with what `write` writes, in one step: a kill in the middle leaves the old one.
pub fn replace(file: &Path, write: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    let mut temporary = file.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    write(&temporary)?;
    std::fs::rename(&temporary, file)
}

/// What the tab does now, for [`Watch`]. Anything in it that changes is kept again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Activity {
    Idle,
    /// A script runs, or an auto-relogin holds it to start it again.
    Script {
        /// Its number (`turu_bot::runs::Run`), the same across an auto-relogin.
        id: u64,
        script: PathBuf,
        /// Its options storage; `None` without options.
        storage: Option<String>,
        account: Account,
    },
    Playlist {
        /// Its number (`Scheduler::run_id`). Its scripts don't change while it runs.
        id: u64,
        account: Account,
    },
}

/// Decides when the file changes, from what the tab does at each look.
#[derive(Debug, Default)]
pub struct Watch {
    /// What the file was last written for; `None` until something ran in this process: the file
    /// from before stays until then (the script it names waits for the login).
    kept: Option<Activity>,
}

impl Watch {
    /// What to keep now, if it isn't kept yet. `ran`: a script or playlist has begun in this
    /// process, so one that came and went between two looks counts too.
    pub fn change(&self, now: &Activity, ran: bool) -> Option<Activity> {
        if self.kept.is_none() && *now == Activity::Idle && !ran {
            return None;
        }
        (self.kept.as_ref() != Some(now)).then(|| now.clone())
    }

    /// `activity` is in the file.
    pub fn kept(&mut self, activity: Activity) {
        self.kept = Some(activity);
    }

    /// The options storage kept for run `id`: another script may be loaded while it runs, and the
    /// engine then has that one's options.
    pub fn storage_of(&self, id: u64) -> Option<String> {
        match &self.kept {
            Some(Activity::Script { id: kept, storage, .. }) if *kept == id => storage.clone(),
            _ => None,
        }
    }
}

/// What [`restore`] did, for the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restored {
    /// The interrupted run starts again, logged in.
    Runs,
    /// It's loaded, but its account's password isn't kept anywhere: it waits for the login and
    /// Start.
    NoLogin,
    /// Nothing runs by itself.
    Ended,
}

const RUN_FLAGS: [&str; 5] = [
    "--run-script",
    "--load-script",
    "--run-playlist",
    "--load-playlist",
    "--script-options-storage",
];

/// Puts what was `saved` before what the tab was opened with, in its startup flags `args`.
/// `password`: the one kept for an account, if any.
pub fn restore(args: &mut Vec<OsString>, saved: Saved, password: impl FnOnce(&str) -> Option<String>) -> Restored {
    let (run, account): (Vec<OsString>, Account) = match saved {
        Saved::Script {
            script,
            storage,
            account,
        } => {
            // The storage's flag also starts the script silently: nobody may be there to answer
            // its Script Options window or a message box. Empty is the script's own storage.
            let storage = storage.unwrap_or_default();
            let run = vec![
                "--run-script".into(),
                script.into(),
                "--script-options-storage".into(),
                storage.into(),
            ];
            (run, account)
        }
        Saved::Playlist { file, account } => (vec!["--run-playlist".into(), file.into()], account),
        Saved::Ended => {
            load_only(args);
            return Restored::Ended;
        }
    };
    remove(args, &RUN_FLAGS);
    log_in(args, &account, password);
    args.extend(run);
    if logs_in(args) {
        Restored::Runs
    } else {
        Restored::NoLogin
    }
}

/// Whether a slot started with `args` logs in by itself.
pub fn logs_in(args: &[OsString]) -> bool {
    value(args, "--password").is_some_and(|password| !password.is_empty())
}

/// Whether a slot started with `args` logs in and runs a script or playlist by itself.
pub fn logs_in_and_runs(args: &[OsString]) -> bool {
    logs_in(args) && (value(args, "--run-script").is_some() || value(args, "--run-playlist").is_some())
}

/// Makes the login in `args` the run's: its account, the password kept for it and its server,
/// with the tab's own only where they're the same account's.
fn log_in(args: &mut Vec<OsString>, account: &Account, password: impl FnOnce(&str) -> Option<String>) {
    // Which account it ran on isn't known: the tab's.
    let Some(username) = &account.username else {
        return;
    };
    let same = value(args, "--user").is_some_and(|tab| tab.trim().eq_ignore_ascii_case(username.trim()));
    let of_the_tab = |flag: &str| value(args, flag).filter(|value| same && !value.is_empty());
    let password = password(username).or_else(|| of_the_tab("--password"));
    let server = account.server.clone().or_else(|| of_the_tab("--server"));
    remove(args, &["--user", "--password", "--server"]);
    if password.is_none() && !same {
        return;
    }
    let login = [
        ("--user", Some(username.clone())),
        ("--password", password),
        ("--server", server),
    ];
    for (flag, value) in login {
        if let Some(value) = value {
            args.extend([OsString::from(flag), value.into()]);
        }
    }
}

/// [`restore`] for a slot held after kills for memory (`memory_kills`): what would have run is
/// loaded, without a login, and waits for Start. The file stays, so Start again runs it.
pub fn restore_held(args: &mut Vec<OsString>, saved: Saved) {
    restore(args, saved, |_| None);
    remove(args, &["--password"]);
    load_only(args);
}

/// Whether `arg` is `flag` or `flag=value`, and that value.
fn matches<'a>(arg: &'a str, flag: &str) -> Option<Option<&'a str>> {
    let rest = arg.strip_prefix(flag)?;
    if rest.is_empty() {
        Some(None)
    } else {
        rest.strip_prefix('=').map(Some)
    }
}

/// `flag`'s value in `args`: the last one, as `turu::take_startup_args` reads them.
fn value(args: &[OsString], flag: &str) -> Option<String> {
    let mut found = None;
    let mut iter = args.iter().filter_map(|arg| arg.to_str());
    while let Some(arg) = iter.next() {
        match matches(arg, flag) {
            Some(Some(value)) => found = Some(value.to_owned()),
            Some(None) => found = iter.next().map(str::to_owned),
            None => {}
        }
    }
    found
}

/// Takes `flags`, which all have a value, out of `args`.
fn remove(args: &mut Vec<OsString>, flags: &[&str]) {
    let mut iter = std::mem::take(args).into_iter();
    while let Some(arg) = iter.next() {
        let found = arg
            .to_str()
            .and_then(|arg| flags.iter().find_map(|flag| matches(arg, flag)));
        match found {
            Some(None) => drop(iter.next()),
            Some(Some(_)) => {}
            None => args.push(arg),
        }
    }
}

/// The scripts and playlists in `args` loaded, not run.
fn load_only(args: &mut [OsString]) {
    for arg in args {
        let Some(text) = arg.to_str() else { continue };
        let [loaded] = &crate::memory_kills::held_args(&[text.to_owned()])[..] else {
            continue;
        };
        if loaded != text {
            *arg = loaded.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    fn account(username: &str) -> Account {
        Account {
            username: Some(username.into()),
            server: Some("Yorumi".into()),
        }
    }

    fn script() -> Saved {
        Saved::Script {
            script: "Current.ts".into(),
            storage: Some("CurrentSettings".into()),
            account: account("Questwalker"),
        }
    }

    fn playlist(username: &str) -> Saved {
        Saved::Playlist {
            file: "kept.json".into(),
            account: account(username),
        }
    }

    /// Restored, with a password kept for Questwalker.
    fn restored(tab: &[&str], saved: Saved) -> (Vec<OsString>, Restored) {
        let mut flags = args(tab);
        let how = restore(&mut flags, saved, |user| {
            (user == "Questwalker").then(|| "kept".to_owned())
        });
        (flags, how)
    }

    const LOGIN: [&str; 6] = ["--user", "Questwalker", "--password", "kept", "--server", "Yorumi"];
    const CURRENT: [&str; 4] = [
        "--run-script",
        "Current.ts",
        "--script-options-storage",
        "CurrentSettings",
    ];

    #[test]
    fn the_interrupted_run_comes_back_whatever_the_tab_was_opened_with() {
        for tab in [
            &[][..],
            &["--load-script", "First.ts"],
            &["--run-script", "First.ts", "--script-options-storage", "FirstSettings"],
            &["--run-script=First.ts"],
            &["--run-playlist", "daily.json"],
            // As Quit Turu leaves it.
            &["--load-playlist=daily.json"],
        ] {
            let tab = [&["--api=127.0.0.1:1"], tab].concat();
            for (saved, run) in [
                (script(), &CURRENT[..]),
                (playlist("Questwalker"), &["--run-playlist", "kept.json"]),
            ] {
                let (flags, how) = restored(&tab, saved);
                let expected = [&["--api=127.0.0.1:1"], &LOGIN[..], run].concat();
                assert_eq!(flags, args(&expected), "opened with {tab:?}");
                assert_eq!(how, Restored::Runs);
            }
        }
    }

    #[test]
    fn a_script_without_options_still_starts_silently_and_not_with_the_tabs_options() {
        let saved = Saved::Script {
            script: "Current.ts".into(),
            storage: None,
            account: account("Questwalker"),
        };
        let tab = ["--run-script", "First.ts", "--script-options-storage", "FirstSettings"];
        let (mut flags, _) = restored(&tab, saved);
        assert_eq!(value(&flags, "--script-options-storage").as_deref(), Some(""));
        // What the engine makes of them.
        let startup = crate::turu::startup_of(&mut flags);
        assert!(flags.is_empty());
        assert_eq!(startup.options_storage.as_deref(), Some(""), "silent");
        assert_eq!(startup.script.as_deref(), Some(Path::new("Current.ts")));
        assert!(startup.run_script && startup.logs_in());
    }

    #[test]
    fn a_run_goes_back_to_the_account_it_ran_on() {
        // A tab without a login, and ones opened with another account's.
        for tab in [
            &[][..],
            &["--user", "Shadowmender", "--password", "theirs", "--server", "Sir Ver"],
            &["--user=Shadowmender", "--password=theirs"],
        ] {
            for saved in [script(), playlist("Questwalker")] {
                let (flags, how) = restored(tab, saved);
                assert_eq!(flags[..6], args(&LOGIN));
                assert_eq!(how, Restored::Runs);
            }
        }
        // Its password isn't kept: no login at all rather than the tab's other account.
        let (flags, how) = restored(
            &["--user", "Shadowmender", "--password", "theirs"],
            playlist("Moonpetal"),
        );
        assert_eq!(flags, args(&["--run-playlist", "kept.json"]));
        assert_eq!(how, Restored::NoLogin);
    }

    #[test]
    fn the_same_account_takes_the_password_and_server_it_last_used() {
        // The tab's own are older, or not there.
        for tab in [
            &["--user", "questwalker "][..],
            &["--user", "Questwalker", "--password", "old", "--server", "Sir Ver"],
        ] {
            let (flags, how) = restored(tab, script());
            assert_eq!(flags, args(&[&LOGIN[..], &CURRENT].concat()));
            assert_eq!(how, Restored::Runs);
        }
        // None kept: the tab's.
        let saved = Saved::Playlist {
            file: "kept.json".into(),
            account: Account {
                username: Some("Moonpetal".into()),
                server: None,
            },
        };
        let tab = ["--user", "Moonpetal", "--password", "pw", "--server", "Sir Ver"];
        let (flags, how) = restored(&tab, saved);
        assert_eq!(flags[..6], args(&tab));
        assert_eq!(how, Restored::Runs);
        let (_, how) = restored(&["--user", "Moonpetal"], playlist("Moonpetal"));
        assert_eq!(how, Restored::NoLogin);
    }

    #[test]
    fn a_run_on_an_unknown_account_keeps_the_tabs_login() {
        let saved = Saved::Playlist {
            file: "kept.json".into(),
            account: Account::default(),
        };
        let tab = ["--user", "Questwalker", "--password", "pw"];
        let (flags, how) = restored(&tab, saved);
        assert_eq!(flags, args(&[&tab[..], &["--run-playlist", "kept.json"]].concat()));
        assert_eq!(how, Restored::Runs);
    }

    #[test]
    fn what_ended_stays_ended() {
        let tab = [
            "--user",
            "Questwalker",
            "--run-script",
            "First.ts",
            "--run-playlist=daily.json",
        ];
        let (flags, how) = restored(&tab, Saved::Ended);
        assert_eq!(
            flags,
            args(&[
                "--user",
                "Questwalker",
                "--load-script",
                "First.ts",
                "--load-playlist=daily.json"
            ])
        );
        assert_eq!(how, Restored::Ended);
    }

    #[test]
    fn knows_a_start_that_logs_in_and_runs_something() {
        let login = ["--user", "Questwalker", "--password", "secret"];
        let runs = |more: &[&str]| logs_in_and_runs(&args(&[&login[..], more].concat()));
        assert!(runs(&["--run-script", "First.ts"]));
        assert!(runs(&["--run-playlist=daily.json"]));
        assert!(!runs(&[]));
        assert!(!runs(&["--load-script", "First.ts"]));
        assert!(!logs_in_and_runs(&args(&["--run-script", "First.ts"])), "no login");
    }

    #[test]
    fn a_held_slot_loads_what_would_have_run() {
        let mut flags = args(&["--user", "Questwalker", "--password", "pw", "--load-script", "First.ts"]);
        restore_held(&mut flags, script());
        assert_eq!(value(&flags, "--password"), None);
        assert_eq!(value(&flags, "--run-script"), None);
        assert_eq!(value(&flags, "--load-script").as_deref(), Some("Current.ts"));
        restore_held(&mut flags, playlist("Questwalker"));
        assert_eq!(value(&flags, "--load-playlist").as_deref(), Some("kept.json"));
        assert_eq!(value(&flags, "--load-script"), None);
    }

    #[test]
    fn the_file_round_trips_and_older_ones_still_read() {
        for saved in [script(), playlist("Questwalker"), Saved::Ended] {
            assert_eq!(Saved::parse(&saved.to_text()), Some(saved));
        }
        assert_eq!(
            Saved::parse("script\tfarm/Example.ts\nusername\tQuestwalker\n"),
            Some(Saved::Script {
                script: "farm/Example.ts".into(),
                storage: None,
                account: Account {
                    username: Some("Questwalker".into()),
                    server: None
                },
            })
        );
        assert_eq!(Saved::parse("username\tQuestwalker\n"), None);
    }

    #[test]
    fn a_process_whose_tab_is_gone_writes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path(), 1);
        let none = |_: Option<&Saved>| Ok(());
        assert!(!files.keep("first", &script(), none).unwrap(), "not its own yet");
        files.own("first").unwrap();
        assert_eq!(files.take_up("first", |saved| saved).unwrap(), None);
        assert!(files.keep("first", &script(), none).unwrap());
        assert_eq!(files.take_up("first", |saved| saved).unwrap(), Some(script()));
        assert_eq!(files.take_up("second", |saved| saved).unwrap(), None);
        std::fs::write(files.playlist(), "[]").unwrap();
        files
            .keep("first", &playlist("Questwalker"), |before| {
                assert_eq!(before, Some(&script()));
                Ok(())
            })
            .unwrap();
        assert_eq!(files.read(), Some(playlist("Questwalker")));
        // Its tab closes, or Quit Turu in another slot, while it still runs.
        let mut forgotten = None;
        files.forget(|saved| forgotten = Some(saved.clone())).unwrap();
        assert_eq!(forgotten, Some(playlist("Questwalker")));
        assert!(!files.playlist().exists());
        let unreachable = |_: Option<&Saved>| unreachable!("a password kept for a closed tab");
        assert!(!files.keep("first", &script(), unreachable).unwrap());
        // A new tab in the same slot.
        files.own("second").unwrap();
        assert!(!files.keep("first", &script(), unreachable).unwrap());
        assert_eq!(files.read(), None);
        assert!(files.keep("second", &Saved::Ended, none).unwrap());
        assert_eq!(files.read(), Some(Saved::Ended));
        files.forget(|_| {}).unwrap();
        files.forget(|_| unreachable!("nothing was kept")).unwrap();
    }

    #[test]
    fn a_failed_write_leaves_the_old_file() {
        let dir = tempfile::tempdir().unwrap();
        let files = Files::new(dir.path(), 1);
        files.own("me").unwrap();
        files.keep("me", &script(), |_| Ok(())).unwrap();
        let full = |_: Option<&Saved>| Err(std::io::Error::other("the disk is full"));
        assert!(files.keep("me", &Saved::Ended, full).is_err());
        assert_eq!(files.read(), Some(script()));
        assert!(replace(&files.state(), |_| Err(std::io::Error::other("the disk is full"))).is_err());
        assert_eq!(files.read(), Some(script()));
    }

    fn running(id: u64, script: &str, storage: Option<&str>) -> Activity {
        Activity::Script {
            id,
            script: script.into(),
            storage: storage.map(str::to_owned),
            account: account("Questwalker"),
        }
    }

    #[test]
    fn a_new_run_or_new_options_are_kept_at_the_next_look() {
        let mut watch = Watch::default();
        let first = running(1, "First.ts", None);
        assert_eq!(watch.change(&first, true), Some(first.clone()));
        // Not kept (a full disk, say): tried again.
        assert_eq!(watch.change(&first, true), Some(first.clone()));
        watch.kept(first.clone());
        assert_eq!(watch.change(&first, true), None);
        // Another script, and the same one again, between two looks: never seen idle.
        for next in [
            running(2, "Current.ts", Some("A")),
            running(2, "Current.ts", Some("B")),
            running(3, "Current.ts", Some("B")),
        ] {
            assert_eq!(watch.change(&next, true), Some(next.clone()));
            watch.kept(next);
        }
        assert_eq!(watch.storage_of(3).as_deref(), Some("B"));
        assert_eq!(watch.storage_of(2), None);
        for id in [1, 2] {
            let next = Activity::Playlist {
                id,
                account: account("Questwalker"),
            };
            assert_eq!(watch.change(&next, true), Some(next.clone()));
            watch.kept(next);
        }
    }

    #[test]
    fn the_file_from_before_stays_until_something_ran_here() {
        let mut watch = Watch::default();
        // The restored script waits for the login, or an agent's own runs meanwhile.
        assert_eq!(watch.change(&Activity::Idle, false), None);
        // It ran and ended between two looks.
        assert_eq!(watch.change(&Activity::Idle, true), Some(Activity::Idle));
        watch.kept(Activity::Idle);
        assert_eq!(watch.change(&Activity::Idle, true), None);
    }
}
