//! The real island, through the interfaces of `wit/plugin.wit`.

use std::cell::RefCell;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::app::{App, Island};
use crate::timer::{Alarm, Create};

// Generated code, so not ours to tidy up.
#[allow(clippy::too_many_arguments)]
mod bindings {
    wit_bindgen::generate!({ path: "wit", world: "backend", pub_export_macro: true });
}

use self::bindings::island::plugin::types::Error;
use self::bindings::island::plugin::{
    alarms, apps, fs, island as shell, log, settings, state, timers, view,
};
use self::bindings::{Event, Guest};

const MODULE: &str = "main";
const ACCENT: &str = "#7cc4ff";
/// Written exactly like the permissions in `plugin.json`.
const HELPER: &str = "$LOCALAPPDATA/WallpaperIsland/wallpaper-island.exe";
const STATUS: &str = "$LOCALAPPDATA/WallpaperIsland/status.json";

fn words(e: Error) -> String {
    match e {
        Error::Denied(s) | Error::Invalid(s) | Error::Failed(s) => s,
    }
}

fn check<T>(what: &str, result: Result<T, Error>) {
    if let Err(e) = result {
        Real.warn(&format!("{what}: {}", words(e)));
    }
}

struct Real;

impl Island for Real {
    fn now(&self) -> i64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        now.map_or(0, |d| d.as_millis() as i64)
    }

    fn state(&self) -> Option<Value> {
        let state = serde_json::from_str(&state::get()?).ok()?;
        Some(state).filter(|s: &Value| !s.is_null())
    }

    fn set_state(&mut self, value: &Value) {
        check("state", state::set(&value.to_string()));
    }

    fn settings(&self) -> String {
        settings::all()
    }

    fn alarms(&self) -> Vec<Alarm> {
        let ours = |a: alarms::Alarm| Alarm {
            name: a.name,
            due: a.due as i64,
            every: a.every,
        };
        alarms::all().into_iter().map(ours).collect()
    }

    fn create_alarm(&mut self, alarm: &Create) {
        check(
            alarm.name,
            alarms::create(alarm.name, alarm.delay, alarm.every),
        );
    }

    fn clear_alarm(&mut self, name: &str) {
        alarms::clear(name);
    }

    fn show(&mut self, key: Option<String>) {
        let view = view::ModuleView {
            active: false,
            priority: None,
            compact: None,
            ambient: None,
            icon: None,
            accent: Some(ACCENT.into()),
            activity_key: key,
            attention: false,
            hidden: false,
        };
        check("view", view::set(MODULE, Some(&view)));
    }

    fn text(&self, key: &str) -> String {
        shell::t(key, None)
    }

    fn launch(&mut self, args: &[String]) -> Result<bool, String> {
        apps::launch(HELPER, args, true).map_err(words)
    }

    fn read_status(&self) -> Option<String> {
        fs::read_text(STATUS).ok()
    }

    fn wait(&mut self, ms: u32) -> u32 {
        timers::set_timeout(ms).unwrap_or_default()
    }

    fn warn(&self, message: &str) {
        log::write(log::Level::Warn, message);
    }
}

thread_local! {
    static APP: RefCell<App> = RefCell::default();
}

struct Backend;

impl Guest for Backend {
    fn init() {
        APP.with_borrow_mut(|app| app.init(&mut Real));
    }

    fn on_event(event: Event) {
        APP.with_borrow_mut(|app| match event {
            Event::Shortcut(id) => app.shortcut(&mut Real, &id),
            Event::Alarm(name) => app.alarm(&mut Real, &name),
            Event::Timer(id) => app.timer(&mut Real, id),
            Event::StateChanged(_) => app.state_changed(&mut Real),
            Event::SettingsChanged(_) => app.settings_changed(&mut Real),
            _ => {}
        });
    }
}

bindings::export!(Backend with_types_in bindings);
