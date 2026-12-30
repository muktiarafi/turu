//! Install a phone host in a separate process so the global host used by unit tests stays untouched.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use turu_bot::Bot;
use turu_frontend::host::{self, Answer, FileDialog, GraphicsCompatibility, Host};
use turu_frontend::models::application_options::{AppOptionsAct, act, view};
use turu_frontend::models::form::{KindView, OptionValue};

struct Phone(PathBuf);

impl Host for Phone {
    fn pick_file(&self, _: FileDialog, _: Answer) -> bool {
        false
    }
    fn save_file(&self, _: FileDialog, _: Answer) -> bool {
        false
    }
    fn open_url(&self, _: &str) {}
    fn open_folder(&self, _: &Path) {}
    fn open_file(&self, _: &Path) {}
    fn graphics_compatibility(&self) -> Option<GraphicsCompatibility> {
        Some(GraphicsCompatibility::load(&self.0))
    }
    fn set_graphics_compatibility(&self, mode: GraphicsCompatibility) {
        mode.save(&self.0).unwrap();
    }
}

#[test]
fn graphics_compatibility_is_a_restart_choice_only_on_supported_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let bot = Bot::with_paths(turu_bot::paths::Paths { root: root.clone() });
    let label = "Graphics Compatibility";
    let row = || view(&bot).options.into_iter().find(|o| o.label == label);
    assert!(row().is_none());
    assert!(host::set(Arc::new(Phone(root))));
    let option = row().unwrap();
    assert!(option.restart);
    assert_eq!(option.value, OptionValue::Text("normal".into()));
    assert_eq!(
        option.kind,
        KindView::Choice {
            choices: vec![
                ("normal".into(), "Normal".into()),
                ("compatibility".into(), "Compatibility".into()),
                ("safe".into(), "Safe".into()),
            ],
            again: false,
        }
    );
    let select = |value| {
        act(
            &bot,
            AppOptionsAct::Set {
                section: "General".into(),
                label: label.into(),
                value,
            },
        )
    };
    for key in ["compatibility", "safe", "normal"] {
        let value = OptionValue::Text(key.into());
        select(value.clone()).unwrap();
        assert!(select(OptionValue::Switch(true)).is_err());
        assert!(select(OptionValue::Text("invalid".into())).is_err());
        assert_eq!(row().unwrap().value, value);
    }
}
