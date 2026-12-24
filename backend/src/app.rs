//! What the plugin does when something happens: run the helper, share what it
//! answers with the panel, set the alarms, and say what a shortcut did.
//!
//! The helper is a short-lived process per command. It answers by writing
//! `status.json`, which names the requests it has carried out. A call into the
//! backend may not wait, so looking for the answer goes by short timers.

use std::collections::VecDeque;

use serde_json::{Value, json};

use crate::timer::{Alarm, CHECK, Create, Memo, Status, plan};

/// How long the helper may take, in milliseconds.
const TIMEOUT: i64 = 40_000;
/// Before looking again whether the helper is free, and for its first answer.
const BUSY_WAIT: u32 = 80;
const FIRST_WAIT: u32 = 50;
const LONGEST_WAIT: u32 = 300;
/// Commands that came after the first helper: the plugin updates by itself,
/// the helper doesn't.
const SINCE: [(&str, [u32; 3]); 3] = [
    ("locate", [0, 2, 0]),
    ("favorites", [0, 3, 0]),
    ("discreet", [0, 3, 0]),
];

/// What the backend needs from the island.
pub trait Island {
    /// Milliseconds since 1970.
    fn now(&self) -> i64;
    /// Shared with the panel: `{ status, error, memo, alert }`.
    fn state(&self) -> Option<Value>;
    fn set_state(&mut self, state: &Value);
    /// Every setting, as a JSON object.
    fn settings(&self) -> String;
    fn alarms(&self) -> Vec<Alarm>;
    fn create_alarm(&mut self, alarm: &Create);
    fn clear_alarm(&mut self, name: &str);
    /// The closed island opens the panel for a moment when `key` changes.
    fn show(&mut self, key: Option<String>);
    fn text(&self, key: &str) -> String;
    /// `false`: it's still busy with another command.
    fn launch(&mut self, args: &[String]) -> Result<bool, String>;
    fn read_status(&self) -> Option<String>;
    /// Calls `App::timer` after so many milliseconds.
    fn wait(&mut self, ms: u32) -> u32;
    fn warn(&self, message: &str);
}

/// What to do with the helper's answer.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    /// Offer to undo an unsubscribe the island was closed on.
    Resume,
    /// Say what it did: the panel isn't there to show it.
    Report,
    /// Only say what went wrong.
    Problems,
    Nothing,
}

struct Job {
    command: String,
    then: Then,
}

struct Run {
    job: Job,
    request: String,
    end: i64,
    launched: bool,
    wait: u32,
    timer: u32,
}

#[derive(Default)]
pub struct App {
    queue: VecDeque<Job>,
    run: Option<Run>,
    arranged: String,
    count: u32,
}

impl App {
    /// Once per instance. The state outlives it, until the island closes.
    pub fn init(&mut self, island: &mut dyn Island) {
        self.show(island);
        if island.state().is_none() {
            island.set_state(&json!({}));
            self.arrange(island);
            self.push(island, "start", Then::Resume);
        }
    }

    pub fn shortcut(&mut self, island: &mut dyn Island, id: &str) {
        self.push(island, id, Then::Report);
    }

    pub fn alarm(&mut self, island: &mut dyn Island, name: &str) {
        match name {
            "next" => self.push(island, "next", Then::Nothing),
            "commit" => self.push(island, "commit", Then::Problems),
            _ => self.push(island, "sync", Then::Nothing),
        }
    }

    pub fn settings_changed(&mut self, island: &mut dyn Island) {
        self.push(island, "sync", Then::Nothing);
    }

    /// The panel shared something.
    pub fn state_changed(&mut self, island: &mut dyn Island) {
        self.arrange(island);
        self.show(island);
    }

    pub fn timer(&mut self, island: &mut dyn Island, id: u32) {
        if self.run.as_ref().is_some_and(|run| run.timer == id) {
            self.step(island);
        }
    }

    // ── The helper ─────────────────────────────────────────────────────────

    /// Runs `command` after the ones before it.
    fn push(&mut self, island: &mut dyn Island, command: &str, then: Then) {
        self.queue.push_back(Job {
            command: command.into(),
            then,
        });
        self.advance(island);
    }

    fn advance(&mut self, island: &mut dyn Island) {
        while self.run.is_none()
            && let Some(job) = self.queue.pop_front()
        {
            let state = island.state().unwrap_or_default();
            let version = state["status"]["version"].as_str();
            if version.is_some_and(|v| is_too_old(v, &job.command)) {
                let mut status = state["status"].clone();
                status["notice"] = json!({ "key": "outdated", "error": true });
                self.answer(island, &job, Some(&status));
                continue;
            }
            self.count += 1;
            let now = island.now();
            self.run = Some(Run {
                request: format!("b{now:x}-{}", self.count),
                job,
                end: now + TIMEOUT,
                launched: false,
                wait: FIRST_WAIT,
                timer: 0,
            });
            self.step(island);
        }
    }

    /// Starts the helper, or looks for its answer; again later if need be.
    fn step(&mut self, island: &mut dyn Island) {
        let Some(mut run) = self.run.take() else {
            return;
        };
        if !run.launched {
            let args = [
                &run.job.command,
                "--request",
                &run.request,
                "--options",
                &island.settings(),
            ];
            match island.launch(&args.map(String::from)) {
                Ok(launched) => run.launched = launched,
                Err(e) => return self.failed(island, run.job, &e),
            }
        } else if let Some(status) = answered(island.read_status(), &run.request) {
            return self.done(island, run.job, status);
        }
        if island.now() > run.end {
            return self.failed(island, run.job, "the helper didn't answer");
        }
        if run.launched {
            run.timer = island.wait(run.wait);
            run.wait = (run.wait * 13 / 10).min(LONGEST_WAIT);
        } else {
            run.timer = island.wait(BUSY_WAIT);
        }
        self.run = Some(run);
    }

    fn done(&mut self, island: &mut dyn Island, job: Job, status: Value) {
        self.share(island, json!({ "status": status, "error": null }));
        let steam = &status["steam"];
        // Favorites changed here, or it's time to look for changes on Steam.
        if steam["due"] == true && job.command != "favorites" {
            self.queue.push_back(Job {
                command: "favorites".into(),
                then: Then::Nothing,
            });
        }
        // Unsubscribes that waited for Steam to open.
        if steam["retry"] == true && job.command != "commit" {
            self.queue.push_back(Job {
                command: "commit".into(),
                then: Then::Nothing,
            });
        }
        self.answer(island, &job, Some(&status));
        self.advance(island);
    }

    fn failed(&mut self, island: &mut dyn Island, job: Job, reason: &str) {
        island.warn(reason);
        let missing = reason.contains("isn't installed");
        let error = if missing { "missing" } else { "failed" };
        self.share(island, json!({ "error": error }));
        self.answer(island, &job, None);
        self.advance(island);
    }

    // ── What the user sees ─────────────────────────────────────────────────

    fn answer(&mut self, island: &mut dyn Island, job: &Job, status: Option<&Value>) {
        match (job.then, status) {
            (Then::Report, Some(status)) => self.report(island, &job.command, status),
            (Then::Report, None) => {
                let state = island.state().unwrap_or_default();
                let error = state["error"].as_str().unwrap_or("failed");
                self.announce(island, &format!("helper.{error}"), "");
            }
            (Then::Problems, Some(status)) if status["notice"]["error"] == true => {
                self.report(island, &job.command, status);
            }
            (Then::Resume, Some(status)) => {
                if let Some(title) = last_pending(status) {
                    self.announce(island, "alert.unsubscribe", title);
                }
            }
            _ => {}
        }
    }

    fn report(&mut self, island: &mut dyn Island, command: &str, status: &Value) {
        if command == "unsubscribe"
            && let Some(title) = last_pending(status)
        {
            return self.announce(island, "alert.unsubscribe", title);
        }
        if let Some(key) = status["notice"]["key"].as_str() {
            return self.announce(island, &format!("notice.{key}"), "");
        }
        let current = &status["current"];
        let title = current["title"].as_str().unwrap_or_default();
        let either = |on: &Value, yes, no| if on == true { yes } else { no };
        let (key, text) = match command {
            "favorite" => (
                either(&current["favorite"], "favorite", "unfavorite"),
                title,
            ),
            "pause" => (either(&status["paused"], "paused", "resumed"), ""),
            "pin" => (either(&status["pinned"], "pinned", "unpinned"), title),
            "mute" => (either(&status["muted"], "muted", "unmuted"), ""),
            "icons" => (
                either(&status["iconsHidden"], "iconsHidden", "iconsShown"),
                "",
            ),
            "discreet" => (either(&status["discreet"], "discreet", "undiscreet"), ""),
            "undo" => ("undone", title),
            _ => return,
        };
        self.announce(island, &format!("alert.{key}"), text);
    }

    /// Backends can't set one-line alerts yet (SDK 1.3): the island opens the
    /// panel for a moment, which shows this.
    fn announce(&mut self, island: &mut dyn Island, title: &str, text: &str) {
        let alert = json!({ "at": island.now(), "title": island.text(title), "text": text });
        self.share(island, json!({ "alert": alert }));
    }

    fn show(&self, island: &mut dyn Island) {
        let state = island.state().unwrap_or_default();
        let key = state["alert"]["at"]
            .as_i64()
            .map(|at| format!("alert:{at}"));
        island.show(key);
    }

    /// Changes part of the state. The island doesn't tell us about our own
    /// changes, only the panel.
    fn share(&mut self, island: &mut dyn Island, change: Value) {
        let mut state = island.state().filter(Value::is_object).unwrap_or(json!({}));
        if let Value::Object(change) = change {
            for (key, value) in change {
                state[key] = value;
            }
        }
        island.set_state(&state);
        self.state_changed(island);
    }

    // ── The timer ──────────────────────────────────────────────────────────

    /// Brings the alarms in line with the latest status and settings.
    fn arrange(&mut self, island: &mut dyn Island) {
        let mut state = island.state().unwrap_or_default();
        let alarms = island.alarms();
        let Some(status) = state.get("status").filter(|s| s.is_object()) else {
            if alarms.iter().all(|a| a.name != "check") {
                island.create_alarm(&Create {
                    name: "check",
                    delay: None,
                    every: Some(CHECK),
                });
            }
            return;
        };
        let settings: Value = serde_json::from_str(&island.settings()).unwrap_or_default();
        let minutes = settings["interval"]
            .as_f64()
            .unwrap_or(5.0)
            .clamp(1.0, 120.0) as u32;
        let key = format!("{}:{minutes}", status["at"]);
        if key == self.arranged {
            return;
        }
        let known: Status = match serde_json::from_value(status.clone()) {
            Ok(status) => status,
            Err(e) => return island.warn(&format!("status.json: {e}")),
        };
        self.arranged = key;
        let memo: Memo = serde_json::from_value(state["memo"].clone()).unwrap_or_default();
        let todo = plan(&known, minutes, &alarms, &memo, island.now());
        for name in todo.clear {
            island.clear_alarm(name);
        }
        for alarm in &todo.create {
            island.create_alarm(alarm);
        }
        if todo.memo != memo {
            state["memo"] = json!(todo.memo);
            island.set_state(&state);
        }
    }
}

fn last_pending(status: &Value) -> Option<&str> {
    status["pending"].as_array()?.last()?["title"].as_str()
}

/// The status, once it has the answer to `request`.
fn answered(text: Option<String>, request: &str) -> Option<Value> {
    let status: Value = serde_json::from_str(&text?).ok()?;
    let mut requests = status["requests"].as_array()?.iter();
    requests.any(|r| r == request).then_some(status)
}

fn is_too_old(version: &str, command: &str) -> bool {
    let Some((_, since)) = SINCE.iter().find(|(name, _)| *name == command) else {
        return false;
    };
    let parts: Vec<u32> = version.split('.').map(|n| n.parse().unwrap_or(0)).collect();
    parts.as_slice() < since.as_slice()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An island whose helper answers what `helper` says, one look later.
    #[derive(Default)]
    struct Fake {
        now: i64,
        state: Option<Value>,
        alarms: Vec<Alarm>,
        key: Option<String>,
        launched: Vec<String>,
        status: Value,
        problem: Option<String>,
        busy: u32,
        silent: bool,
        file: Option<String>,
        waits: u32,
    }

    impl Island for Fake {
        fn now(&self) -> i64 {
            self.now
        }
        fn state(&self) -> Option<Value> {
            self.state.clone()
        }
        fn set_state(&mut self, state: &Value) {
            self.state = Some(state.clone());
        }
        fn settings(&self) -> String {
            r#"{"interval":5}"#.into()
        }
        fn alarms(&self) -> Vec<Alarm> {
            self.alarms.clone()
        }
        fn create_alarm(&mut self, a: &Create) {
            self.clear_alarm(a.name);
            let delay = a.delay.or(a.every).unwrap();
            let due = self.now + i64::from(delay) * 1000;
            self.alarms.push(Alarm {
                name: a.name.into(),
                due,
                every: a.every,
            });
        }
        fn clear_alarm(&mut self, name: &str) {
            self.alarms.retain(|a| a.name != name);
        }
        fn show(&mut self, key: Option<String>) {
            self.key = key;
        }
        fn text(&self, key: &str) -> String {
            key.into()
        }
        fn launch(&mut self, args: &[String]) -> Result<bool, String> {
            if let Some(problem) = &self.problem {
                return Err(problem.clone());
            }
            if self.busy > 0 {
                self.busy -= 1;
                return Ok(false);
            }
            assert_eq!([args[1].as_str(), &args[3]], ["--request", "--options"]);
            self.launched.push(args[0].clone());
            if !self.silent {
                self.status["at"] = json!(self.now);
                self.status["requests"] = json!([args[2]]);
                self.file = Some(self.status.to_string());
            }
            Ok(true)
        }
        fn read_status(&self) -> Option<String> {
            self.file.clone()
        }
        fn wait(&mut self, ms: u32) -> u32 {
            self.now += i64::from(ms);
            self.waits += 1;
            self.waits
        }
        fn warn(&self, _message: &str) {}
    }

    fn fake() -> Fake {
        let status = json!({
            "version": "0.4.0",
            "engine": "running",
            "library": { "ok": true, "remaining": 0 },
            "current": { "id": "1", "title": "Koi", "favorite": true },
            "pending": [],
        });
        Fake {
            now: 1_000_000,
            status,
            ..Fake::default()
        }
    }

    /// Lets the timers run until nothing is left to do.
    fn settle(app: &mut App, island: &mut Fake) {
        for _ in 0..2000 {
            let Some(run) = &app.run else { return };
            app.timer(island, run.timer);
        }
        panic!("never done");
    }

    fn started() -> (App, Fake) {
        let (mut app, mut island) = (App::default(), fake());
        app.init(&mut island);
        settle(&mut app, &mut island);
        (app, island)
    }

    fn names(island: &Fake) -> Vec<&str> {
        island.alarms.iter().map(|a| a.name.as_str()).collect()
    }

    #[test]
    fn starts_once_and_sets_the_countdown() {
        let (_, mut island) = started();
        assert_eq!(island.launched, ["start"]);
        assert_eq!(
            names(&island),
            ["next"],
            "and no longer looks for the helper"
        );
        assert_eq!(island.key, None, "nothing to say");
        // The next instance: the state is still there.
        let mut app = App::default();
        app.init(&mut island);
        assert!(app.run.is_none());
        app.alarm(&mut island, "next");
        settle(&mut app, &mut island);
        assert_eq!(island.launched, ["start", "next"]);
    }

    #[test]
    fn a_shortcut_says_what_it_did() {
        let (mut app, mut island) = started();
        app.shortcut(&mut island, "favorite");
        settle(&mut app, &mut island);
        let alert = island.state.as_ref().unwrap()["alert"].clone();
        assert_eq!([&alert["title"], &alert["text"]], ["alert.favorite", "Koi"]);
        assert_eq!(island.key, Some(format!("alert:{}", alert["at"])));
        app.shortcut(&mut island, "skip");
        settle(&mut app, &mut island);
        assert_eq!(
            island.state.unwrap()["alert"],
            alert,
            "the wallpaper speaks for itself"
        );
    }

    #[test]
    fn offers_to_undo_an_unsubscribe_after_a_restart() {
        let (mut app, mut island) = (App::default(), fake());
        island.status["pending"] = json!([{ "title": "Koi", "deadline": 1_005_000 }]);
        app.init(&mut island);
        settle(&mut app, &mut island);
        assert_eq!(
            island.state.as_ref().unwrap()["alert"]["title"],
            "alert.unsubscribe"
        );
        assert_eq!(names(&island), ["next", "commit"]);
    }

    #[test]
    fn commands_wait_for_their_turn_and_for_the_panels() {
        let (mut app, mut island) = started();
        island.busy = 3;
        app.shortcut(&mut island, "skip");
        app.shortcut(&mut island, "pause");
        app.settings_changed(&mut island);
        settle(&mut app, &mut island);
        assert_eq!(island.launched, ["start", "skip", "pause", "sync"]);
    }

    #[test]
    fn goes_on_with_steam_once_when_it_is_due() {
        let (mut app, mut island) = started();
        island.status["steam"] = json!({ "due": true, "retry": false });
        app.alarm(&mut island, "favorites-are-due");
        app.timer(&mut island, app.run.as_ref().unwrap().timer);
        island.status["steam"] = json!({ "due": false, "retry": true });
        app.timer(&mut island, app.run.as_ref().unwrap().timer);
        island.status["steam"] = json!({ "due": false, "retry": false });
        settle(&mut app, &mut island);
        assert_eq!(island.launched[..3], ["start", "sync", "favorites"]);
    }

    #[test]
    fn without_the_helper_it_says_so_and_looks_again() {
        let (mut app, mut island) = (App::default(), fake());
        island.problem = Some(r"C:\x\wallpaper-island.exe isn't installed".into());
        app.init(&mut island);
        assert_eq!(island.state.as_ref().unwrap()["error"], "missing");
        assert_eq!(names(&island), ["check"]);
        app.shortcut(&mut island, "skip");
        assert_eq!(
            island.state.as_ref().unwrap()["alert"]["title"],
            "helper.missing"
        );
        island.problem = None;
        app.alarm(&mut island, "check");
        settle(&mut app, &mut island);
        assert_eq!(island.state.as_ref().unwrap()["error"], Value::Null);
        assert_eq!(names(&island), ["next"]);
    }

    #[test]
    fn a_silent_helper_is_given_up_on() {
        let (mut app, mut island) = started();
        island.silent = true;
        let before = island.now;
        app.shortcut(&mut island, "pause");
        settle(&mut app, &mut island);
        assert_eq!(island.state.unwrap()["error"], "failed");
        assert!((TIMEOUT..TIMEOUT + 1000).contains(&(island.now - before)));
    }

    #[test]
    fn an_older_helper_isnt_asked_what_it_doesnt_know() {
        let (mut app, mut island) = started();
        island.state.as_mut().unwrap()["status"]["version"] = json!("0.2.0");
        app.shortcut(&mut island, "discreet");
        assert_eq!(island.launched, ["start"]);
        assert_eq!(
            island.state.as_ref().unwrap()["alert"]["title"],
            "notice.outdated"
        );
        app.shortcut(&mut island, "pause");
        settle(&mut app, &mut island);
        assert_eq!(island.launched, ["start", "pause"]);
        assert!(is_too_old("0.1.9", "locate") && !is_too_old("0.10.0", "discreet"));
    }

    #[test]
    fn only_problems_of_a_commit_are_said() {
        let (mut app, mut island) = started();
        app.alarm(&mut island, "commit");
        settle(&mut app, &mut island);
        assert_eq!(island.key, None);
        island.status["notice"] = json!({ "key": "steamWaiting", "error": true });
        app.alarm(&mut island, "commit");
        settle(&mut app, &mut island);
        assert_eq!(
            island.state.unwrap()["alert"]["title"],
            "notice.steamWaiting"
        );
    }
}
