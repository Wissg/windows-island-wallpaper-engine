//! When things happen. `plan` only says which alarms to change; `app` does it.

use serde::{Deserialize, Serialize};

/// The island's shortest alarm, in seconds.
const MIN_DELAY: i64 = 30;
/// How soon to try again when a fullscreen app held a switch back.
const DEFERRED: i64 = 60;
/// How often to look whether Wallpaper Engine (or the drive) is back.
pub const CHECK: u32 = 120;

/// What the timer needs of the helper's `status.json`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    engine: String,
    library: Library,
    current: Option<Wallpaper>,
    screens: Option<Vec<Wallpaper>>,
    #[serde(default)]
    pending: Vec<Pending>,
    #[serde(default)]
    pinned: bool,
    all_pinned: Option<bool>,
    #[serde(default)]
    paused: bool,
    #[serde(default)]
    deferred: bool,
}

#[derive(Deserialize)]
struct Library {
    ok: bool,
    #[serde(default)]
    remaining: u64,
}

#[derive(Deserialize)]
struct Wallpaper {
    id: Option<String>,
}

#[derive(Deserialize)]
struct Pending {
    deadline: i64,
}

/// What to remember for the next time.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Memo {
    /// The wallpapers the running countdown belongs to.
    pub shown: Option<String>,
    /// Seconds left when it stopped.
    pub held: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    pub name: String,
    /// Milliseconds since 1970.
    pub due: i64,
    pub every: Option<u32>,
}

/// An alarm to create, in seconds. It replaces one with the same name.
#[derive(Clone, Debug, PartialEq)]
pub struct Create {
    pub name: &'static str,
    pub delay: Option<u32>,
    pub every: Option<u32>,
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub create: Vec<Create>,
    pub clear: Vec<&'static str>,
    pub memo: Memo,
}

impl Status {
    /// The countdown stands still. The panel's `holdOf` says why.
    fn holds(&self) -> bool {
        // With a wallpaper per screen, the others go on.
        let pinned = self.all_pinned.unwrap_or(self.pinned);
        self.engine != "running" || !self.library.ok || pinned || self.paused
    }

    /// All of them, so that looking at another screen isn't a switch.
    fn shown(&self) -> String {
        let id = |w: &Wallpaper| w.id.clone().unwrap_or_default();
        match &self.screens {
            Some(screens) => screens.iter().map(id).collect::<Vec<_>>().join(","),
            None => self.current.as_ref().map(id).unwrap_or_default(),
        }
    }
}

pub fn plan(status: &Status, minutes: u32, alarms: &[Alarm], memo: &Memo, now: i64) -> Plan {
    let find = |name: &str| alarms.iter().find(|a| a.name == name);
    let every = i64::from(minutes) * 60;
    let countdown = |delay: Option<i64>| Create {
        name: "next",
        delay: delay.map(|d| d as u32),
        every: Some(every as u32),
    };
    let next = find("next").map(|a| (a, (a.due - now) / 1000));
    let shown = status.shown();
    let switched = memo.shown.as_ref().is_some_and(|s| *s != shown);
    let mut held = memo.held.filter(|_| !switched);
    let mut plan = Plan::default();

    match next {
        Some((_, left)) if status.holds() => {
            if !switched {
                held = Some(left.clamp(1, every));
            }
            plan.clear.push("next");
        }
        None if status.holds() => {}
        None => {
            let left = held.take().unwrap_or(every);
            plan.create
                .push(countdown(Some(left.clamp(MIN_DELAY, every))));
        }
        Some(_) if status.deferred => plan.create.push(countdown(Some(DEFERRED.min(every)))),
        Some(_) if switched => plan.create.push(countdown(None)),
        Some((alarm, left)) => {
            let before = alarm.every.map_or(0, i64::from);
            if before != every {
                // The time already waited still counts.
                let left = every - (before - left).max(0);
                plan.create
                    .push(countdown(Some(left.clamp(MIN_DELAY, every))));
            }
        }
    }

    let mut once = |name, wanted: bool, delay: Option<i64>, every| match (wanted, find(name)) {
        (true, None) => plan.create.push(Create {
            name,
            delay: delay.map(|d| d as u32),
            every,
        }),
        (false, Some(_)) => plan.clear.push(name),
        _ => {}
    };
    let deadline = status.pending.iter().map(|p| p.deadline).min();
    let wait = deadline.map(|d| ((d - now + 999).div_euclid(1000) + 1).clamp(MIN_DELAY, 3600));
    once("commit", wait.is_some(), wait, None);
    let unread = status.library.ok && status.library.remaining > 0;
    once("scan", unread, Some(MIN_DELAY), None);
    let away = status.engine != "running" || !status.library.ok;
    once("check", away, None, Some(CHECK));
    plan.memo = Memo {
        shown: Some(shown),
        held,
    };
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const NOW: i64 = 1_000_000_000;

    fn status(change: Value) -> Status {
        let mut status = json!({
            "engine": "running",
            "library": { "ok": true, "remaining": 0 },
            "current": { "id": "1" },
            "pending": [],
        });
        for (key, value) in change.as_object().unwrap() {
            status[key] = value.clone();
        }
        serde_json::from_value(status).unwrap()
    }

    fn alarm(name: &str, left: i64, every: Option<u32>) -> Alarm {
        Alarm {
            name: name.into(),
            due: NOW + left * 1000,
            every,
        }
    }

    fn memo(shown: &str, held: Option<i64>) -> Memo {
        Memo {
            shown: Some(shown.into()),
            held,
        }
    }

    fn create(name: &'static str, delay: Option<u32>, every: Option<u32>) -> Create {
        Create { name, delay, every }
    }

    fn go(change: Value, alarms: &[Alarm], memo: &Memo, minutes: u32) -> Plan {
        plan(&status(change), minutes, alarms, memo, NOW)
    }

    #[test]
    fn starts_a_countdown_and_leaves_a_running_one_alone() {
        let first = go(json!({}), &[], &Memo::default(), 5);
        assert_eq!(first.create, [create("next", Some(300), Some(300))]);
        let again = go(json!({}), &[alarm("next", 100, Some(300))], &first.memo, 5);
        assert!(again.create.is_empty() && again.clear.is_empty());
        assert_eq!(again.memo, first.memo);
    }

    #[test]
    fn pausing_keeps_the_time_left_and_resuming_goes_on_from_it() {
        let running = [alarm("next", 100, Some(300))];
        let paused = go(json!({ "paused": true }), &running, &memo("1", None), 5);
        assert_eq!(paused.clear, ["next"]);
        assert_eq!(paused.memo.held, Some(100));
        let still = go(json!({ "paused": true }), &[], &paused.memo, 5);
        assert_eq!(still.memo.held, Some(100));
        let resumed = go(json!({}), &[], &paused.memo, 5);
        assert_eq!(resumed.create, [create("next", Some(100), Some(300))]);
        assert_eq!(resumed.memo.held, None);
        let short = go(json!({}), &[], &memo("1", Some(4)), 5);
        assert_eq!(short.create[0].delay, Some(30), "the island's minimum");
    }

    #[test]
    fn another_wallpaper_starts_a_full_countdown() {
        let two = json!({ "current": { "id": "2" } });
        let switched = go(
            two.clone(),
            &[alarm("next", 100, Some(300))],
            &memo("1", None),
            5,
        );
        assert_eq!(switched.create, [create("next", None, Some(300))]);
        let held = go(two, &[], &memo("1", Some(40)), 5);
        assert_eq!(held.create[0].delay, Some(300));
    }

    #[test]
    fn a_new_interval_counts_the_time_already_waited() {
        let running = [alarm("next", 100, Some(300))];
        let longer = go(json!({}), &running, &memo("1", None), 10);
        assert_eq!(longer.create, [create("next", Some(400), Some(600))]);
        let shorter = go(json!({}), &running, &memo("1", None), 1);
        assert_eq!(shorter.create, [create("next", Some(30), Some(60))]);
    }

    #[test]
    fn a_fullscreen_app_only_holds_it_back_for_a_minute() {
        let running = [alarm("next", 300, Some(300))];
        let plan = go(json!({ "deferred": true }), &running, &memo("1", None), 5);
        assert_eq!(plan.create, [create("next", Some(60), Some(300))]);
    }

    #[test]
    fn a_missing_drive_or_engine_stops_it_and_is_checked_again() {
        let gone = json!({ "library": { "ok": false, "remaining": 0 } });
        let plan = go(gone, &[alarm("next", 50, Some(300))], &memo("1", None), 5);
        assert_eq!(plan.clear, ["next"]);
        assert_eq!(plan.create, [create("check", None, Some(120))]);
        let alarms = [alarm("check", 9, Some(120)), alarm("next", 9, Some(300))];
        assert_eq!(go(json!({}), &alarms, &memo("1", None), 5).clear, ["check"]);
        let stopped = go(json!({ "engine": "stopped" }), &[], &memo("1", None), 5);
        assert_eq!(stopped.create, [create("check", None, Some(120))]);
    }

    #[test]
    fn pending_unsubscribes_and_unread_wallpapers_get_one_alarm_each() {
        let change = json!({
            "pending": [{ "deadline": NOW + 60_000 }],
            "library": { "ok": true, "remaining": 9 },
        });
        let next = alarm("next", 100, Some(300));
        let memo = memo("1", None);
        let plan = go(change.clone(), std::slice::from_ref(&next), &memo, 5);
        let wanted = [
            create("commit", Some(61), None),
            create("scan", Some(30), None),
        ];
        assert_eq!(plan.create, wanted);
        let all = [
            next.clone(),
            alarm("commit", 5, None),
            alarm("scan", 5, None),
        ];
        assert!(go(change, &all, &memo, 5).create.is_empty());
        assert_eq!(go(json!({}), &all[..2], &memo, 5).clear, ["commit"]);
    }

    #[test]
    fn looking_at_another_screen_isnt_a_switch() {
        let running = [alarm("next", 100, Some(300))];
        let screens = json!([{ "id": "1" }, { "id": "2" }]);
        let memo = go(json!({ "screens": screens }), &[], &Memo::default(), 5).memo;
        let other = json!({
            "screens": screens, "current": { "id": "2" }, "pinned": true, "allPinned": false,
        });
        let plan = go(other, &running, &memo, 5);
        assert!(
            plan.create.is_empty() && plan.clear.is_empty(),
            "one kept doesn't stop the rest"
        );
        let kept = go(
            json!({ "screens": screens, "allPinned": true }),
            &running,
            &memo,
            5,
        );
        assert_eq!(kept.clear, ["next"]);
        let changed = json!({ "screens": [{ "id": "1" }, { "id": "3" }] });
        let switched = go(changed, &running, &memo, 5);
        assert_eq!(switched.create, [create("next", None, Some(300))]);
    }
}
