//! What each command does. Everything outside (Wallpaper Engine, Steam, the
//! screen) goes through [`Desktop`], so all of this can be tested.
//!
//! Times are Unix milliseconds.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::library::{Filters, Library};
use crate::shuffle::{self, History};
use crate::sync::SteamState;

/// Right after a switch, Wallpaper Engine's config may still name the previous
/// wallpaper.
const STALE_CONFIG: u64 = 2_000;
/// A double click must not remove two wallpapers.
const REMOVE_GAP: u64 = 1_500;
/// How long an undo is offered again after the island was closed halfway.
const REARM: u64 = 60_000;
const MAX_FAILURES: u32 = 3;

#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    All,
    Favorites,
    /// Everything, with favorites coming up more often.
    Weighted,
}

/// How an unsubscribe reaches Steam.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Opens the item's page in Steam; the user unsubscribes there.
    #[default]
    Page,
    /// Asks the running Steam client (see `steamworks`).
    Silent,
}

/// The plugin's settings, by their keys in `plugin.json`.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    /// Turns a favorite gets per cycle in [`Mode::Weighted`].
    pub weight: u8,
    /// `"all"` or a number from 1.
    pub monitor: String,
    pub scene: bool,
    pub video: bool,
    pub web: bool,
    pub application: bool,
    pub everyone: bool,
    pub questionable: bool,
    pub mature: bool,
    /// Tags, separated by commas.
    pub include: String,
    pub exclude: String,
    /// Don't switch while a fullscreen app is in front.
    pub fullscreen: bool,
    pub unsubscribe: Method,
    /// Seconds.
    pub undo: u64,
    /// Share favorites with the Steam account.
    #[serde(rename = "steam-favorites")]
    pub steam_favorites: bool,
    /// Steam's folder, when it can't be found.
    pub folder: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: Mode::All,
            weight: 3,
            monitor: "all".into(),
            scene: true,
            video: true,
            web: true,
            application: false,
            everyone: true,
            questionable: true,
            mature: true,
            include: String::new(),
            exclude: String::new(),
            fullscreen: true,
            unsubscribe: Method::Page,
            undo: 8,
            steam_favorites: true,
            folder: String::new(),
        }
    }
}

impl Options {
    fn filters(&self) -> Filters {
        let tags = |text: &str| {
            let names = text.split(',').map(str::trim);
            names.filter(|t| !t.is_empty()).map(String::from).collect()
        };
        Filters {
            kinds: [self.scene, self.video, self.web, self.application],
            ratings: [self.everyone, self.questionable, self.mature],
            include: tags(&self.include),
            exclude: tags(&self.exclude),
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "camelCase")]
pub enum RemovalStatus {
    /// Can still be undone.
    Pending,
    /// Steam is being asked. Seen later, it means that was cut short.
    Removing,
    Unsubscribed,
    /// The Steam page was opened: the user finishes there.
    PageOpened,
    Failed,
}

/// A wallpaper that never plays again.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Removed {
    pub id: u64,
    pub title: String,
    pub status: RemovalStatus,
    pub at: u64,
    /// While pending: when it can no longer be undone.
    #[serde(default)]
    pub deadline: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Favorite {
    pub id: u64,
    pub title: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Saved {
    pub paused: bool,
    pub pinned: bool,
    pub muted: bool,
    pub icons_hidden: bool,
    pub history: History,
    /// Per mode: how many turns each wallpaper has had in this cycle.
    pub played: [HashMap<u64, u8>; 3],
    pub last_open: u64,
    pub last_remove: u64,
    /// The wallpaper in `preview.txt`.
    pub preview: Option<u64>,
    /// When `thumbs.json` last changed.
    pub thumbs: u64,
    pub steam: SteamState,
    /// The last few requests carried out, newest first.
    pub requests: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Command {
    /// Only refreshes the status.
    Sync,
    /// The island just started.
    Start,
    /// The timer ran out.
    Next,
    Skip,
    Previous,
    Pause,
    Pin,
    Favorite,
    /// Exchanges favorites with Steam; `main` does it after the rest.
    Favorites,
    Mute,
    Icons,
    /// Opens the wallpaper's folder in File Explorer.
    Locate,
    Unsubscribe,
    Undo,
    /// Carries out the unsubscribes whose undo time is over.
    Commit,
    Reset,
    Show(u64),
    Unfavorite(u64),
    /// Takes a wallpaper off the removed list.
    Allow(u64),
    Retry(u64),
}

impl Command {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "sync" => Self::Sync,
            "start" => Self::Start,
            "next" => Self::Next,
            "skip" => Self::Skip,
            "previous" => Self::Previous,
            "pause" => Self::Pause,
            "pin" => Self::Pin,
            "favorite" => Self::Favorite,
            "favorites" => Self::Favorites,
            "mute" => Self::Mute,
            "icons" => Self::Icons,
            "locate" => Self::Locate,
            "unsubscribe" => Self::Unsubscribe,
            "undo" => Self::Undo,
            "commit" => Self::Commit,
            "reset" => Self::Reset,
            _ => {
                let (name, id) = text.split_once(':')?;
                let id = id.parse().ok()?;
                match name {
                    "show" => Self::Show(id),
                    "unfavorite" => Self::Unfavorite(id),
                    "allow" => Self::Allow(id),
                    "retry" => Self::Retry(id),
                    _ => return None,
                }
            }
        })
    }
}

/// A message for the user; the text is `notice.<key>` in the plugin's locales.
#[derive(Serialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Notice {
    pub key: &'static str,
    pub error: bool,
}

pub trait Desktop {
    /// Wallpaper Engine is running.
    fn running(&self) -> bool;
    fn open(&mut self, id: u64) -> bool;
    fn mute(&mut self, on: bool) -> bool;
    fn hide_icons(&mut self, on: bool) -> bool;
    fn start_engine(&mut self);
    fn fullscreen(&self) -> bool;
    fn open_page(&mut self, id: u64);
    fn open_folder(&mut self, id: u64) -> bool;
    fn unsubscribe(&mut self, id: u64) -> Result<(), &'static str>;
}

pub struct Core {
    pub options: Options,
    pub saved: Saved,
    pub favorites: Vec<Favorite>,
    pub removed: Vec<Removed>,
    pub library: Library,
    /// The Workshop folder can be opened.
    pub library_ok: bool,
    /// Wallpaper Engine shows something that isn't from the Workshop.
    pub external: bool,
    pub notice: Option<Notice>,
    /// The switch was due but a fullscreen app is in front: try again soon.
    pub deferred: bool,
    pub now: u64,
    pub rng: fastrand::Rng,
}

impl Core {
    pub fn current(&self) -> Option<u64> {
        self.saved.history.current()
    }

    pub fn is_favorite(&self, id: u64) -> bool {
        self.favorites.iter().any(|f| f.id == id)
    }

    fn is_removed(&self, id: u64) -> bool {
        self.removed.iter().any(|r| r.id == id)
    }

    fn can_play(&self, id: u64) -> bool {
        self.library.get(id).is_some() && !self.is_removed(id)
    }

    pub fn can_go_back(&self) -> bool {
        self.saved.history.can_go_back(|id| self.can_play(id))
    }

    pub fn pending(&self) -> impl Iterator<Item = &Removed> {
        let waiting = |r: &&Removed| r.status == RemovalStatus::Pending;
        self.removed.iter().filter(waiting)
    }

    /// Turns had and turns in all, this cycle.
    pub fn progress(&self) -> (usize, usize) {
        shuffle::progress(&self.pool(), &self.saved.played[self.options.mode as usize])
    }

    /// Eligible wallpapers and their number of turns per cycle.
    fn pool(&self) -> Vec<(u64, u8)> {
        let removed: HashSet<u64> = self.removed.iter().map(|r| r.id).collect();
        let favorites: HashSet<u64> = self.favorites.iter().map(|f| f.id).collect();
        let ids = self.library.filtered(&self.options.filters()).into_iter();
        ids.filter(|id| !removed.contains(id))
            .filter_map(|id| match (self.options.mode, favorites.contains(&id)) {
                (Mode::Favorites, false) => None,
                (Mode::Weighted, true) => Some((id, self.options.weight.clamp(2, 10))),
                _ => Some((id, 1)),
            })
            .collect()
    }

    fn title(&self, id: u64) -> String {
        let known = self.library.get(id).map(|w| w.title.to_string());
        known.unwrap_or_else(|| id.to_string())
    }

    fn say(&mut self, key: &'static str, error: bool) {
        self.notice = Some(Notice { key, error });
    }

    /// What Wallpaper Engine says is showing (`None`: not a Workshop item),
    /// from a config file written at `modified`.
    pub fn observe(&mut self, id: Option<u64>, modified: u64) {
        if modified <= self.saved.last_open + STALE_CONFIG {
            return;
        }
        self.external = id.is_none();
        // Changed in Wallpaper Engine's own window: follow it.
        if let Some(id) = id.filter(|id| Some(*id) != self.current()) {
            self.saved.history.push(id);
            if self.can_play(id) {
                shuffle::mark(&mut self.saved.played[self.options.mode as usize], id);
            }
        }
    }

    /// Steam's own list was read: an unsubscribe on the item's page worked.
    pub fn reconcile(&mut self, subscribed: &HashSet<u64>) {
        for r in &mut self.removed {
            let asked = matches!(r.status, RemovalStatus::PageOpened | RemovalStatus::Failed);
            if asked && !subscribed.contains(&r.id) {
                r.status = RemovalStatus::Unsubscribed;
            }
        }
    }

    /// Whether switching can work; says why when it can't.
    fn ready(&mut self, desktop: &impl Desktop) -> bool {
        if !desktop.running() {
            self.say("engineStopped", true);
        } else if !self.library_ok {
            self.say("libraryMissing", true);
        } else {
            return true;
        }
        false
    }

    pub fn run(&mut self, command: Command, desktop: &mut impl Desktop) {
        match command {
            Command::Sync | Command::Favorites => {}
            Command::Start => {
                for r in &mut self.removed {
                    match r.status {
                        // Offer it again rather than unsubscribing from
                        // something the user may never have seen a message about.
                        RemovalStatus::Pending => r.deadline = self.now + REARM,
                        RemovalStatus::Removing => r.status = RemovalStatus::Failed,
                        _ => {}
                    }
                }
            }
            Command::Next => {
                if self.saved.paused || self.saved.pinned || !desktop.running() || !self.library_ok
                {
                    return;
                }
                if self.options.fullscreen && desktop.fullscreen() {
                    self.deferred = true;
                    return;
                }
                self.advance(desktop);
            }
            Command::Skip if !desktop.running() => {
                desktop.start_engine();
                self.say("starting", false);
            }
            Command::Skip => {
                if self.ready(desktop) {
                    self.saved.pinned = false;
                    self.advance(desktop);
                }
            }
            Command::Previous => {
                if !self.ready(desktop) {
                    return;
                }
                let mut history = std::mem::take(&mut self.saved.history);
                let id = history.back(|id| self.can_play(id));
                self.saved.history = history;
                if let Some(id) = id {
                    self.saved.pinned = false;
                    if !self.open(id, desktop) {
                        self.say("openFailed", true);
                    }
                }
            }
            Command::Show(id) => {
                if !self.ready(desktop) {
                    return;
                }
                if self.library.get(id).is_some() && self.open(id, desktop) {
                    self.saved.pinned = false;
                    self.saved.history.push(id);
                } else {
                    self.say("openFailed", true);
                }
            }
            Command::Pause => self.saved.paused = !self.saved.paused,
            Command::Pin => self.saved.pinned = !self.saved.pinned,
            Command::Favorite => {
                let Some(id) = self.on_screen() else { return };
                let on = !self.is_favorite(id);
                self.saved.steam.queue(id, on);
                if !on {
                    self.favorites.retain(|f| f.id != id);
                } else {
                    let title = self.title(id);
                    self.favorites.push(Favorite { id, title });
                }
            }
            Command::Unfavorite(id) => {
                self.saved.steam.queue(id, false);
                self.favorites.retain(|f| f.id != id);
            }
            Command::Mute => {
                if desktop.mute(!self.saved.muted) {
                    self.saved.muted = !self.saved.muted;
                } else {
                    self.say("engineStopped", true);
                }
            }
            Command::Icons => {
                if desktop.hide_icons(!self.saved.icons_hidden) {
                    self.saved.icons_hidden = !self.saved.icons_hidden;
                } else {
                    self.say("engineStopped", true);
                }
            }
            Command::Locate => {
                let Some(id) = self.on_screen() else { return };
                if !desktop.open_folder(id) {
                    self.say("folderMissing", true);
                }
            }
            Command::Unsubscribe => self.remove_current(desktop),
            Command::Undo => {
                let last = self.pending().max_by_key(|r| r.at).map(|r| r.id);
                let Some(id) = last else { return };
                self.removed.retain(|r| r.id != id);
                if desktop.running() && self.library_ok && self.open(id, desktop) {
                    self.saved.history.push(id);
                }
            }
            Command::Commit => {
                let now = self.now;
                let due = self.pending().filter(|r| r.deadline <= now).map(|r| r.id);
                for id in due.collect::<Vec<_>>() {
                    self.finalize(id, desktop);
                }
            }
            Command::Retry(id) => {
                let failed = |r: &Removed| r.id == id && r.status != RemovalStatus::Pending;
                if self.removed.iter().any(failed) {
                    self.finalize(id, desktop);
                }
            }
            Command::Allow(id) => self.removed.retain(|r| r.id != id),
            Command::Reset => self.saved.played = Default::default(),
        }
    }

    /// The wallpaper that buttons like "favorite" are about.
    fn on_screen(&mut self) -> Option<u64> {
        if !self.library_ok {
            // Its title can't be read either.
            self.say("libraryMissing", true);
            return None;
        }
        let id = self.current().filter(|_| !self.external);
        if id.is_none() {
            self.say("notWorkshop", true);
        }
        id
    }

    fn open(&mut self, id: u64, desktop: &mut impl Desktop) -> bool {
        let ok = desktop.open(id);
        if ok {
            self.saved.last_open = self.now;
            self.external = false;
        }
        ok
    }

    /// Forward again after Previous, else a new draw.
    fn advance(&mut self, desktop: &mut impl Desktop) {
        let mut history = std::mem::take(&mut self.saved.history);
        let again = history.forward(|id| self.can_play(id));
        self.saved.history = history;
        if let Some(id) = again
            && self.open(id, desktop)
        {
            return;
        }
        let pool = self.pool();
        if pool.is_empty() {
            return self.say("nothingToPlay", true);
        }
        for _ in 0..MAX_FAILURES {
            let recent = self.saved.history.recent(5);
            let played = &mut self.saved.played[self.options.mode as usize];
            let Some(id) = shuffle::draw(&pool, played, &recent, &mut self.rng) else {
                break;
            };
            if self.open(id, desktop) {
                self.saved.history.push(id);
                return;
            }
        }
        self.say("openFailed", true);
    }

    fn remove_current(&mut self, desktop: &mut impl Desktop) {
        if self.now < self.saved.last_remove + REMOVE_GAP || !self.ready(desktop) {
            return;
        }
        let Some(id) = self.on_screen().filter(|id| !self.is_removed(*id)) else {
            return;
        };
        self.saved.last_remove = self.now;
        self.saved.pinned = false;
        self.removed.push(Removed {
            id,
            title: self.title(id),
            status: RemovalStatus::Pending,
            at: self.now,
            deadline: self.now + self.options.undo.clamp(5, 10) * 1000,
        });
        self.advance(desktop);
    }

    fn finalize(&mut self, id: u64, desktop: &mut impl Desktop) {
        let status = match self.options.unsubscribe {
            Method::Page => {
                desktop.open_page(id);
                RemovalStatus::PageOpened
            }
            Method::Silent => match desktop.unsubscribe(id) {
                Ok(()) => {
                    self.say("unsubscribed", false);
                    RemovalStatus::Unsubscribed
                }
                Err(key) => {
                    self.say(key, true);
                    RemovalStatus::Failed
                }
            },
        };
        if status == RemovalStatus::Unsubscribed {
            self.favorites.retain(|f| f.id != id);
        }
        if let Some(r) = self.removed.iter_mut().find(|r| r.id == id) {
            r.status = status;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Entry, Kind, Rating};

    #[derive(Default)]
    struct Fake {
        stopped: bool,
        fullscreen: bool,
        broken: Vec<u64>,
        steam_error: Option<&'static str>,
        calls: Vec<String>,
    }

    impl Desktop for Fake {
        fn running(&self) -> bool {
            !self.stopped
        }
        fn open(&mut self, id: u64) -> bool {
            self.calls.push(format!("open {id}"));
            !self.broken.contains(&id)
        }
        fn mute(&mut self, on: bool) -> bool {
            self.calls.push(format!("mute {on}"));
            !self.stopped
        }
        fn hide_icons(&mut self, on: bool) -> bool {
            self.calls.push(format!("icons {on}"));
            !self.stopped
        }
        fn start_engine(&mut self) {
            self.calls.push("start".into());
        }
        fn fullscreen(&self) -> bool {
            self.fullscreen
        }
        fn open_page(&mut self, id: u64) {
            self.calls.push(format!("page {id}"));
        }
        fn open_folder(&mut self, id: u64) -> bool {
            self.calls.push(format!("folder {id}"));
            !self.broken.contains(&id)
        }
        fn unsubscribe(&mut self, id: u64) -> Result<(), &'static str> {
            self.calls.push(format!("unsubscribe {id}"));
            self.steam_error.map_or(Ok(()), Err)
        }
    }

    fn core(count: u64) -> Core {
        let mut library = Library::default();
        library.add(
            (1..=count)
                .map(|id| Entry {
                    id,
                    title: format!("w{id}"),
                    kind: Kind::Scene,
                    rating: Rating::Everyone,
                    tags: vec![],
                })
                .collect(),
        );
        Core {
            options: Options::default(),
            saved: Saved::default(),
            favorites: vec![],
            removed: vec![],
            library,
            library_ok: true,
            external: false,
            notice: None,
            deferred: false,
            now: 1_000_000,
            rng: fastrand::Rng::with_seed(7),
        }
    }

    #[test]
    fn plays_everything_once_then_previous_and_skip_walk_the_history() {
        let (mut c, mut d) = (core(20), Fake::default());
        let mut seen = HashSet::new();
        for _ in 0..20 {
            c.run(Command::Next, &mut d);
            assert!(seen.insert(c.current().unwrap()));
        }
        assert_eq!(c.progress(), (20, 20));
        let last = c.current();
        c.run(Command::Previous, &mut d);
        assert_ne!(c.current(), last);
        c.run(Command::Skip, &mut d);
        assert_eq!(c.current(), last);
    }

    #[test]
    fn the_timer_respects_pause_pin_fullscreen_and_a_missing_drive() {
        let (mut c, mut d) = (core(5), Fake::default());
        c.run(Command::Pause, &mut d);
        c.run(Command::Next, &mut d);
        c.run(Command::Pause, &mut d);
        c.run(Command::Pin, &mut d);
        c.run(Command::Next, &mut d);
        c.run(Command::Pin, &mut d);
        d.fullscreen = true;
        c.run(Command::Next, &mut d);
        assert!(c.deferred);
        d.fullscreen = false;
        c.library_ok = false;
        c.run(Command::Next, &mut d);
        assert!(d.calls.is_empty() && c.notice.is_none(), "{:?}", d.calls);
        c.run(Command::Favorite, &mut d);
        assert!(c.favorites.is_empty());
        c.run(Command::Unsubscribe, &mut d);
        assert_eq!(c.notice.unwrap().key, "libraryMissing");
        assert!(c.removed.is_empty());
        c.library_ok = true;
        c.run(Command::Pin, &mut d);
        c.run(Command::Skip, &mut d);
        assert!(!c.saved.pinned && d.calls.len() == 1);
    }

    #[test]
    fn an_unsubscribe_waits_and_undo_takes_it_back() {
        let (mut c, mut d) = (core(5), Fake::default());
        c.options.unsubscribe = Method::Silent;
        c.run(Command::Skip, &mut d);
        let first = c.current().unwrap();
        c.now += 10_000;
        c.run(Command::Unsubscribe, &mut d);
        c.run(Command::Unsubscribe, &mut d);
        assert_eq!(c.pending().count(), 1, "a double click counts once");
        assert_ne!(c.current(), Some(first));
        c.run(Command::Commit, &mut d);
        assert_eq!(c.pending().count(), 1, "too soon");
        c.run(Command::Undo, &mut d);
        assert!(c.removed.is_empty());
        assert_eq!(c.current(), Some(first));

        c.now += 10_000;
        c.run(Command::Unsubscribe, &mut d);
        c.now += 8_000;
        c.run(Command::Start, &mut d);
        c.run(Command::Commit, &mut d);
        assert_eq!(c.pending().count(), 1, "a restart offers the undo again");
        assert!(!d.calls.iter().any(|c| c.starts_with("unsub")));
        c.now += 60_000;
        d.steam_error = Some("steamOffline");
        c.run(Command::Commit, &mut d);
        assert_eq!(c.removed[0].status, RemovalStatus::Failed);
        d.steam_error = None;
        c.run(Command::Retry(first), &mut d);
        assert_eq!(c.removed[0].status, RemovalStatus::Unsubscribed);
        for _ in 0..20 {
            c.run(Command::Next, &mut d);
            assert_ne!(c.current(), Some(first), "never again");
        }
    }

    #[test]
    fn the_page_method_never_talks_to_steam_itself() {
        let (mut c, mut d) = (core(3), Fake::default());
        c.run(Command::Skip, &mut d);
        let id = c.current().unwrap();
        c.run(Command::Unsubscribe, &mut d);
        c.now += 10_000;
        c.run(Command::Commit, &mut d);
        assert_eq!(d.calls.last(), Some(&format!("page {id}")));
        c.reconcile(&HashSet::from([id]));
        assert_eq!(c.removed[0].status, RemovalStatus::PageOpened);
        c.reconcile(&HashSet::new());
        assert_eq!(c.removed[0].status, RemovalStatus::Unsubscribed);
    }

    #[test]
    fn follows_what_was_picked_in_wallpaper_engine() {
        let (mut c, mut d) = (core(5), Fake::default());
        c.run(Command::Skip, &mut d);
        let shown = c.current();
        c.observe(Some(99), c.now + 1_000);
        assert_eq!(c.current(), shown, "the config may lag behind");
        c.observe(Some(3), c.now + 5_000);
        assert_eq!(c.current(), Some(3));
        c.run(Command::Favorite, &mut d);
        assert!(c.is_favorite(3));
        c.observe(None, c.now + 9_000);
        c.run(Command::Unsubscribe, &mut d);
        assert_eq!(c.notice.unwrap().key, "notWorkshop");
        assert!(c.removed.is_empty());
    }

    #[test]
    fn locates_the_wallpaper_on_screen() {
        let (mut c, mut d) = (core(3), Fake::default());
        c.run(Command::Locate, &mut d);
        assert_eq!(c.notice.unwrap().key, "notWorkshop");
        c.run(Command::Skip, &mut d);
        let id = c.current().unwrap();
        c.notice = None;
        c.run(Command::Locate, &mut d);
        assert_eq!(d.calls.last(), Some(&format!("folder {id}")));
        assert!(c.notice.is_none());
        d.broken.push(id);
        c.run(Command::Locate, &mut d);
        assert_eq!(c.notice.unwrap().key, "folderMissing");
        c.library_ok = false;
        c.run(Command::Locate, &mut d);
        assert_eq!(c.notice.unwrap().key, "libraryMissing");
    }

    #[test]
    fn modes_and_broken_wallpapers() {
        let (mut c, mut d) = (core(6), Fake::default());
        c.options.mode = Mode::Favorites;
        c.run(Command::Skip, &mut d);
        assert_eq!(c.notice.unwrap().key, "nothingToPlay");
        c.favorites.push(Favorite {
            id: 2,
            title: "w2".into(),
        });
        c.run(Command::Skip, &mut d);
        assert_eq!(c.current(), Some(2));
        c.options.mode = Mode::Weighted;
        assert_eq!(c.progress().1, 8);
        c.options.mode = Mode::All;
        d.broken = (1..=6).collect();
        d.calls.clear();
        c.run(Command::Skip, &mut d);
        assert_eq!((d.calls.len(), c.current()), (3, Some(2)));
        assert_eq!(c.notice.unwrap().key, "openFailed");
    }

    #[test]
    fn a_stopped_engine_is_started_by_skip_only() {
        let mut c = core(3);
        let mut d = Fake {
            stopped: true,
            ..Default::default()
        };
        c.run(Command::Next, &mut d);
        c.run(Command::Mute, &mut d);
        assert!(!c.saved.muted);
        c.run(Command::Skip, &mut d);
        assert_eq!(d.calls, ["mute true", "start"]);
    }

    #[test]
    fn parses_commands_and_settings() {
        assert_eq!(Command::parse("show:12"), Some(Command::Show(12)));
        for bad in ["", "show", "show:", "show:x", "delete:1"] {
            assert_eq!(Command::parse(bad), None, "{bad}");
        }
        let json = r#"{"mode":"weighted","interval":5,"include":" Anime, ,Nature","web":false}"#;
        let o: Options = serde_json::from_str(json).unwrap();
        assert_eq!(o.mode, Mode::Weighted);
        assert_eq!(o.filters().include, ["Anime", "Nature"]);
        assert_eq!(o.filters().kinds, [true, true, false, false]);
    }
}
