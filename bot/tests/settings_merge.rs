//! `settings.json` written by several processes (docs/TAB_PROCESSES_PROPOSAL.md, M5): each saves
//! what it changed without undoing the others'.

use turu_bot::Bot;
use turu_bot::paths::Paths;
use turu_bot::settings::AppSettings;

#[test]
fn two_writers_keep_each_others_changes() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        root: dir.path().to_owned(),
    };
    let start = AppSettings::default();
    paths.save_settings(&start).unwrap();
    let loaded = paths.load_settings().unwrap();
    let base = serde_json::to_value(&loaded).unwrap();

    // Two processes read the same file, then each changes a different setting.
    let mut first = loaded.clone();
    first.grandpa_mode = !start.grandpa_mode;
    let mut second = loaded.clone();
    second.starting_frame_rate = start.starting_frame_rate + 7;

    let (after_first, first_base) = paths.merge_settings(&base, &first).unwrap();
    assert_eq!(after_first.grandpa_mode, first.grandpa_mode);
    let (after_second, _) = paths.merge_settings(&base, &second).unwrap();
    // The second kept the first's change, and took it up.
    assert_eq!(after_second.grandpa_mode, first.grandpa_mode);
    assert_eq!(after_second.starting_frame_rate, second.starting_frame_rate);
    let on_disk = paths.load_settings().unwrap();
    assert_eq!(on_disk.grandpa_mode, first.grandpa_mode);
    assert_eq!(on_disk.starting_frame_rate, second.starting_frame_rate);

    // The first saving again with nothing new doesn't undo the second's change.
    let (again, _) = paths.merge_settings(&first_base, &after_first).unwrap();
    assert_eq!(again.starting_frame_rate, second.starting_frame_rate);
}

#[test]
fn a_tab_limit_saved_elsewhere_is_taken_up_and_not_written_back() {
    let dir = tempfile::tempdir().unwrap();
    let paths = || Paths {
        root: dir.path().to_owned(),
    };
    let (one, other) = (Bot::with_paths(paths()), Bot::with_paths(paths()));
    let save = |bot: &Bot, limit| {
        bot.settings.write().tab_limit = limit;
        bot.save_settings();
    };
    save(&one, 6);
    assert_eq!(other.settings.read().tab_limit, 4);
    other.reload_tab_limit();
    assert_eq!(other.settings.read().tab_limit, 6);

    // One the other wasn't told of stays when it saves something else.
    save(&one, 8);
    other.settings.write().grandpa_mode = true;
    other.save_settings();
    assert_eq!(paths().load_settings().unwrap().tab_limit, 8);

    // A change of its own, not saved yet, isn't undone.
    save(&one, 5);
    other.settings.write().tab_limit = 9;
    other.reload_tab_limit();
    assert_eq!(other.settings.read().tab_limit, 9);
    other.save_settings();
    assert_eq!(paths().load_settings().unwrap().tab_limit, 9);
}

#[test]
fn a_tab_limit_is_taken_up_where_the_file_had_none() {
    let dir = tempfile::tempdir().unwrap();
    let paths = || Paths {
        root: dir.path().to_owned(),
    };
    std::fs::write(paths().settings_file(), r#"{"grandpaMode": false}"#).unwrap();
    let (one, other) = (Bot::with_paths(paths()), Bot::with_paths(paths()));
    // What the other last read has no Tab Limit once it saved something else.
    other.settings.write().grandpa_mode = true;
    other.save_settings();
    one.settings.write().tab_limit = 6;
    one.save_settings();
    other.reload_tab_limit();
    assert_eq!(other.settings.read().tab_limit, 6);
    other.settings.write().grandpa_mode = false;
    other.save_settings();
    assert_eq!(paths().load_settings().unwrap().tab_limit, 6);
}

#[test]
fn settings_a_newer_turu_wrote_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        root: dir.path().to_owned(),
    };
    let mut value = serde_json::to_value(AppSettings::default()).unwrap();
    value["fromANewerTuru"] = serde_json::json!(42);
    std::fs::write(paths.settings_file(), value.to_string()).unwrap();
    let loaded = paths.load_settings().unwrap();
    let base = serde_json::to_value(&loaded).unwrap();
    let mut mine = loaded;
    mine.grandpa_mode = !mine.grandpa_mode;
    paths.merge_settings(&base, &mine).unwrap();
    let text = std::fs::read_to_string(paths.settings_file()).unwrap();
    let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(saved["fromANewerTuru"], 42);
}

#[test]
fn unreadable_options_are_kept_aside_and_saved_whole() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        root: dir.path().to_owned(),
    };
    assert!(paths.load_options().is_none());
    std::fs::write(paths.options_file(), "{ \"half a fi").unwrap();
    assert!(paths.load_options().is_none());
    let mut bad = paths.options_file().into_os_string();
    bad.push(".bad");
    assert_eq!(std::fs::read_to_string(&bad).unwrap(), "{ \"half a fi");

    let options = turu_bot::options::BotOptions::default();
    paths.save_options(&options).unwrap();
    assert!(paths.load_options().is_some());
    // Written beside it and renamed: nothing left over.
    let leftovers = std::fs::read_dir(dir.path())
        .unwrap()
        .filter(|e| {
            e.as_ref()
                .unwrap()
                .path()
                .extension()
                .is_some_and(|x| x == "tmp")
        })
        .count();
    assert_eq!(leftovers, 0);
}

#[test]
fn an_old_files_frame_rate_becomes_30_and_a_chosen_24_stays_24() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        root: dir.path().to_owned(),
    };
    // Saved before `startingFrameRate`: 24 stood for turu.swf's 30.
    std::fs::write(paths.settings_file(), r#"{"animationFrameRate": 24}"#).unwrap();
    let loaded = paths.load_settings().unwrap();
    assert_eq!(loaded.starting_frame_rate, 30);
    let base = serde_json::to_value(&loaded).unwrap();

    let mut mine = loaded.clone();
    mine.starting_frame_rate = 24;
    let (after, _) = paths.merge_settings(&base, &mine).unwrap();
    assert_eq!(after.starting_frame_rate, 24);
    assert_eq!(paths.load_settings().unwrap().starting_frame_rate, 24);
}

#[test]
fn stale_private_room_options_are_reset_on_load_save_and_script_stop() {
    let dir = tempfile::tempdir().unwrap();
    let paths = Paths {
        root: dir.path().to_owned(),
    };
    std::fs::write(
        paths.options_file(),
        r#"{"privateRooms": true, "privateNumber": 4242, "hidePlayers": true}"#,
    )
    .unwrap();
    let loaded = paths.load_options().unwrap();
    let defaults = turu_bot::options::BotOptions::default();
    assert!(!loaded.private_rooms);
    assert_eq!(loaded.private_number, defaults.private_number);
    assert!(loaded.hide_players);

    let mut live = loaded;
    live.private_rooms = true;
    live.private_number = 7777;
    paths.save_options(&live).unwrap();
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(paths.options_file()).unwrap()).unwrap();
    assert_eq!(raw["privateRooms"], false);
    assert_eq!(raw["privateNumber"], defaults.private_number);
    assert_eq!(raw["hidePlayers"], true);

    live.reset_after_script();
    assert!(!live.private_rooms);
    assert_eq!(live.private_number, defaults.private_number);
}
