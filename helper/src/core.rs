//! What each command does. Everything outside (Wallpaper Engine, Steam, the
//! screen) goes through [`Desktop`], so all of this can be tested.
//!
//! Times are Unix milliseconds.

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::library::{Filters, Library, Rating, Wallpaper};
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
/// Before asking Steam again for an unsubscribe it didn't answer.
const RETRY: u64 = 5 * 60_000;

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
    Page,
    /// Asks the running Steam client, like Wallpaper Engine does.
    #[default]
    Silent,
}

/// The plugin's settings, by their keys in `plugin.json`.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Options {
    pub mode: Mode,
    /// Turns a favorite gets per cycle in [`Mode::Weighted`].
    pub weight: u8,
    /// `"all"`, `"each"` (a different wallpaper on each) or a number from 1.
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
    /// Turn off Windows' own sounds for a moment at each change.
    pub quiet: bool,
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
            unsubscribe: Method::Silent,
            undo: 8,
            quiet: false,
            steam_favorites: true,
            folder: String::new(),
        }
    }
}

impl Options {
    fn filters(&self, discreet: bool) -> Filters {
        let tags = |text: &str| {
            let names = text.split(',').map(str::trim);
            names.filter(|t| !t.is_empty()).map(String::from).collect()
        };
        Filters {
            kinds: [self.scene, self.video, self.web, self.application],
            ratings: if discreet {
                [true, false, false]
            } else {
                [self.everyone, self.questionable, self.mature]
            },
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
    /// Goes on by itself once Steam is open.
    Waiting,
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
    /// The screen it was on: undo puts it back there.
    #[serde(default)]
    pub screen: Option<usize>,
}

/// What one screen shows. All screens share the first when they show the same.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Screen {
    pub history: History,
    pub pinned: bool,
    /// It shows something that isn't from the Workshop.
    #[serde(skip)]
    pub external: bool,
    pub play: Play,
}

/// Where a video is. Wallpaper Engine doesn't tell, so this goes by the clock.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Play {
    /// It was at `offset` (in ms) at this time.
    pub started: u64,
    pub offset: u64,
    /// The copy that starts elsewhere, when that is what is playing.
    pub copy: Option<Copy>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Copy {
    /// Of which wallpaper.
    pub id: u64,
    /// There are two files: one can be written while the other one plays.
    pub slot: u8,
}

impl Play {
    fn from_start(started: u64) -> Self {
        Self {
            started,
            ..Self::default()
        }
    }

    /// `rate`: 100 is the normal speed.
    pub fn position(&self, now: u64, rate: u64, duration: u64) -> u64 {
        let played = now.saturating_sub(self.started).saturating_mul(rate) / 100;
        (self.offset + played) % duration.max(1)
    }
}

/// What is known of a video's file, so it isn't read each time.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Video {
    pub id: u64,
    /// In ms.
    pub duration: u64,
    /// It can start elsewhere.
    pub seekable: bool,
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
    /// Only everyone's wallpapers, until it's turned off.
    pub discreet: bool,
    pub muted: bool,
    pub icons_hidden: bool,
    /// Also those that aren't connected right now.
    pub screens: Vec<Screen>,
    /// The screen that the panel and the shortcuts are about.
    pub screen: usize,
    /// From before there was one per screen.
    #[serde(skip_serializing)]
    history: History,
    /// Per mode: how many turns each wallpaper has had in this cycle.
    pub played: [HashMap<u64, u8>; 3],
    pub last_open: u64,
    pub last_remove: u64,
    /// The wallpaper in `preview.txt`.
    pub preview: Option<u64>,
    /// When `thumbs.json` last changed.
    pub thumbs: u64,
    /// The last video that was on screen.
    pub video: Option<Video>,
    /// The process of Wallpaper Engine that has got the changed settings.
    pub engine: Option<u32>,
    pub steam: SteamState,
    /// When an unsubscribe last failed although Steam was open.
    pub unsubscribe_failed: u64,
    /// The last few requests carried out, newest first.
    pub requests: Vec<String>,
}

impl Saved {
    /// Makes room for `count` screens.
    pub fn fit(&mut self, count: usize) {
        if self.screens.is_empty() {
            self.screens.push(Screen {
                history: std::mem::take(&mut self.history),
                ..Screen::default()
            });
        }
        if self.screens.len() < count {
            self.screens.resize_with(count, Screen::default);
        }
        if self.screen >= count {
            self.screen = 0;
        }
    }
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
    /// Makes the lists' missing pictures; `main` does it.
    Thumbs,
    Discreet,
    Mute,
    Icons,
    /// Opens the wallpaper's folder in File Explorer.
    Locate,
    Unsubscribe,
    Undo,
    /// Carries out the unsubscribes whose undo time is over.
    Commit,
    Reset,
    /// Lists the wallpaper's settings; `main` does this and the next two.
    Settings,
    /// Changes some of them.
    Set,
    /// Puts all of them back to how the author made it.
    Restore,
    /// Goes to a moment of the video, in ms.
    Seek(u64),
    /// Which screen the next commands are about, from 0.
    Screen(u64),
    /// Unsubscribes from any wallpaper, on screen or not.
    Remove(u64),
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
            "thumbs" => Self::Thumbs,
            "discreet" => Self::Discreet,
            "mute" => Self::Mute,
            "icons" => Self::Icons,
            "locate" => Self::Locate,
            "unsubscribe" => Self::Unsubscribe,
            "undo" => Self::Undo,
            "commit" => Self::Commit,
            "reset" => Self::Reset,
            "settings" => Self::Settings,
            "set" => Self::Set,
            "restore" => Self::Restore,
            _ => {
                let (name, id) = text.split_once(':')?;
                let id = id.parse().ok()?;
                match name {
                    "seek" => Self::Seek(id),
                    "screen" => Self::Screen(id),
                    "remove" => Self::Remove(id),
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
    fn open(&mut self, screen: usize, id: u64) -> bool;
    /// Opens a copy of a video that starts at `ms`. `playing`: the copy to
    /// leave alone.
    fn seek(
        &mut self,
        screen: usize,
        id: u64,
        ms: u64,
        playing: Option<Copy>,
    ) -> Result<Copy, &'static str>;
    fn now(&self) -> u64;
    fn mute(&mut self, on: bool) -> bool;
    fn hide_icons(&mut self, on: bool) -> bool;
    fn start_engine(&mut self);
    fn fullscreen(&self) -> bool;
    fn open_page(&mut self, id: u64);
    fn open_folder(&mut self, id: u64) -> bool;
    /// Steam is open.
    fn signed_in(&self) -> bool;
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
    /// Screens with a wallpaper of their own; 1 when all show the same.
    pub count: usize,
    pub notice: Option<Notice>,
    /// The switch was due but a fullscreen app is in front: try again soon.
    pub deferred: bool,
    pub now: u64,
    pub rng: fastrand::Rng,
}

impl Core {
    /// The screen that commands are about.
    pub fn here(&self) -> &Screen {
        &self.saved.screens[self.saved.screen]
    }

    fn here_mut(&mut self) -> &mut Screen {
        &mut self.saved.screens[self.saved.screen]
    }

    pub fn screens(&self) -> &[Screen] {
        &self.saved.screens[..self.count]
    }

    pub fn current(&self) -> Option<u64> {
        self.here().history.current()
    }

    /// Every screen keeps its wallpaper.
    pub fn all_pinned(&self) -> bool {
        self.screens().iter().all(|s| s.pinned)
    }

    /// May be seen by anyone, while discreet; always true otherwise.
    pub fn is_presentable(&self, id: u64) -> bool {
        let everyone = |id| {
            self.library
                .get(id)
                .is_some_and(|w| w.rating == Rating::Everyone)
        };
        !self.saved.discreet || everyone(id)
    }

    pub fn is_favorite(&self, id: u64) -> bool {
        self.favorites.iter().any(|f| f.id == id)
    }

    fn is_removed(&self, id: u64) -> bool {
        self.removed.iter().any(|r| r.id == id)
    }

    fn can_play(&self, id: u64) -> bool {
        self.library.get(id).is_some() && !self.is_removed(id) && self.is_presentable(id)
    }

    pub fn can_go_back(&self) -> bool {
        self.here().history.can_go_back(|id| self.can_play(id))
    }

    pub fn pending(&self) -> impl Iterator<Item = &Removed> {
        let waiting = |r: &&Removed| r.status == RemovalStatus::Pending;
        self.removed.iter().filter(waiting)
    }

    /// Unsubscribes that waited for Steam can go on now.
    pub fn can_retry(&self, signed_in: bool) -> bool {
        signed_in
            && self.now >= self.saved.unsubscribe_failed + RETRY
            && self.waiting().next().is_some()
    }

    fn waiting(&self) -> impl Iterator<Item = &Removed> {
        let waiting = |r: &&Removed| r.status == RemovalStatus::Waiting;
        self.removed.iter().filter(waiting)
    }

    /// The wallpapers that take the most room, largest first.
    pub fn largest(&self, count: usize) -> Vec<&Wallpaper> {
        let listed =
            |w: &&Wallpaper| w.size > 0 && !self.is_removed(w.id) && self.is_presentable(w.id);
        let mut all: Vec<_> = self.library.iter().filter(listed).collect();
        all.sort_unstable_by_key(|w| std::cmp::Reverse(w.size));
        all.truncate(count);
        all
    }

    /// Turns had and turns in all, this cycle.
    pub fn progress(&self) -> (usize, usize) {
        shuffle::progress(&self.pool(), &self.saved.played[self.options.mode as usize])
    }

    /// Eligible wallpapers and their number of turns per cycle.
    fn pool(&self) -> Vec<(u64, u8)> {
        let removed: HashSet<u64> = self.removed.iter().map(|r| r.id).collect();
        let favorites: HashSet<u64> = self.favorites.iter().map(|f| f.id).collect();
        let ids = self
            .library
            .filtered(&self.options.filters(self.saved.discreet))
            .into_iter();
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
    /// from a config file written at `modified`. Returns whether that is new.
    /// `copy`: it is a copy that starts elsewhere.
    pub fn observe(&mut self, screen: usize, id: Option<u64>, copy: bool, modified: u64) -> bool {
        if modified <= self.saved.last_open + STALE_CONFIG {
            return false;
        }
        let shown = &mut self.saved.screens[screen];
        shown.external = id.is_none();
        // Changed in Wallpaper Engine's own window: follow it.
        if let Some(id) = id.filter(|id| Some(*id) != shown.history.current()) {
            shown.history.push(id);
            shown.play = Play::from_start(modified);
            if self.can_play(id) {
                shuffle::mark(&mut self.saved.played[self.options.mode as usize], id);
            }
            return true;
        }
        // Opened again over there.
        if shown.play.copy.is_some() && !copy {
            shown.play = Play::from_start(modified);
            return true;
        }
        false
    }

    /// Steam's own list was read: an unsubscribe on the item's page worked.
    pub fn reconcile(&mut self, subscribed: &HashSet<u64>) {
        for r in &mut self.removed {
            let asked = matches!(
                r.status,
                RemovalStatus::PageOpened | RemovalStatus::Failed | RemovalStatus::Waiting
            );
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
            Command::Sync
            | Command::Favorites
            | Command::Thumbs
            | Command::Settings
            | Command::Set
            | Command::Restore => {}
            Command::Start => {
                for r in &mut self.removed {
                    match r.status {
                        // Offer it again rather than unsubscribing from
                        // something the user may never have seen a message about.
                        RemovalStatus::Pending => r.deadline = self.now + REARM,
                        RemovalStatus::Removing => r.status = RemovalStatus::Waiting,
                        _ => {}
                    }
                }
            }
            Command::Next => {
                if self.saved.paused || self.all_pinned() || !desktop.running() || !self.library_ok
                {
                    return;
                }
                if self.options.fullscreen && desktop.fullscreen() {
                    self.deferred = true;
                    return;
                }
                for screen in 0..self.count {
                    if !self.saved.screens[screen].pinned {
                        self.advance(screen, desktop);
                    }
                }
            }
            Command::Skip if !desktop.running() => {
                desktop.start_engine();
                self.say("starting", false);
            }
            Command::Skip => {
                if self.ready(desktop) {
                    self.here_mut().pinned = false;
                    self.advance(self.saved.screen, desktop);
                }
            }
            Command::Previous => {
                if !self.ready(desktop) {
                    return;
                }
                let mut history = std::mem::take(&mut self.here_mut().history);
                let id = history.back(|id| self.can_play(id));
                self.here_mut().history = history;
                if let Some(id) = id {
                    self.here_mut().pinned = false;
                    if !self.open(self.saved.screen, id, desktop) {
                        self.say("openFailed", true);
                    }
                }
            }
            Command::Show(id) => {
                if !self.ready(desktop) {
                    return;
                }
                if self.library.get(id).is_some() && self.open(self.saved.screen, id, desktop) {
                    self.here_mut().pinned = false;
                    self.here_mut().history.push(id);
                } else {
                    self.say("openFailed", true);
                }
            }
            Command::Seek(ms) => {
                if !self.ready(desktop) {
                    return;
                }
                let Some(id) = self.on_screen() else { return };
                let screen = self.saved.screen;
                match desktop.seek(screen, id, ms, self.here().play.copy) {
                    Ok(copy) => {
                        self.saved.last_open = desktop.now();
                        self.here_mut().play = Play {
                            started: self.saved.last_open,
                            offset: ms,
                            copy: Some(copy),
                        };
                    }
                    Err(key) => self.say(key, true),
                }
            }
            Command::Pause => self.saved.paused = !self.saved.paused,
            Command::Pin => self.here_mut().pinned = !self.here().pinned,
            Command::Screen(screen) => {
                if (screen as usize) < self.count {
                    self.saved.screen = screen as usize;
                }
            }
            Command::Discreet => {
                self.saved.discreet = !self.saved.discreet;
                if self.saved.discreet {
                    self.cover(desktop);
                }
            }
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
            Command::Unsubscribe => {
                if self.ready(desktop)
                    && let Some(id) = self.on_screen()
                {
                    self.remove(id, desktop);
                }
            }
            Command::Remove(id) => {
                if self.library.get(id).is_some() {
                    self.remove(id, desktop);
                }
            }
            Command::Undo => {
                let last = self
                    .pending()
                    .max_by_key(|r| r.at)
                    .map(|r| (r.id, r.screen));
                let Some((id, screen)) = last else { return };
                self.removed.retain(|r| r.id != id);
                if let Some(screen) = screen.filter(|s| *s < self.count)
                    && desktop.running()
                    && self.can_play(id)
                    && self.open(screen, id, desktop)
                {
                    self.saved.screens[screen].history.push(id);
                }
            }
            Command::Commit => {
                let now = self.now;
                let due = self.pending().filter(|r| r.deadline <= now);
                let mut due: Vec<u64> = due.map(|r| r.id).collect();
                if self.can_retry(desktop.signed_in()) {
                    due.extend(self.waiting().map(|r| r.id));
                }
                for id in due {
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
        let id = self.current().filter(|_| !self.here().external);
        if id.is_none() {
            self.say("notWorkshop", true);
        }
        id
    }

    /// Replaces everything on screen that isn't for everyone.
    fn cover(&mut self, desktop: &mut impl Desktop) {
        for screen in 0..self.count {
            let shown = &self.saved.screens[screen];
            let id = shown.history.current().filter(|_| !shown.external);
            if id.is_some_and(|id| self.is_presentable(id)) {
                continue;
            }
            if !self.ready(desktop) {
                return;
            }
            self.saved.screens[screen].pinned = false;
            self.advance(screen, desktop);
        }
    }

    fn open(&mut self, screen: usize, id: u64, desktop: &mut impl Desktop) -> bool {
        let ok = desktop.open(screen, id);
        if ok {
            self.saved.last_open = desktop.now();
            self.saved.screens[screen].external = false;
            self.saved.screens[screen].play = Play::from_start(self.saved.last_open);
        }
        ok
    }

    /// Forward again after Previous, else a new draw.
    fn advance(&mut self, screen: usize, desktop: &mut impl Desktop) {
        let mut history = std::mem::take(&mut self.saved.screens[screen].history);
        let again = history.forward(|id| self.can_play(id));
        self.saved.screens[screen].history = history;
        if let Some(id) = again
            && self.open(screen, id, desktop)
        {
            return;
        }
        let mut pool = self.pool();
        // Not what another screen shows, as long as there's enough to choose.
        if pool.len() > self.count {
            let shown = self.screens().iter().enumerate();
            let others = shown.filter(|(i, _)| *i != screen);
            let others: Vec<_> = others.filter_map(|(_, s)| s.history.current()).collect();
            pool.retain(|(id, _)| !others.contains(id));
        }
        if pool.is_empty() {
            return self.say("nothingToPlay", true);
        }
        for _ in 0..MAX_FAILURES {
            let recent = self.saved.screens[screen].history.recent(5);
            let played = &mut self.saved.played[self.options.mode as usize];
            let Some(id) = shuffle::draw(&pool, played, &recent, &mut self.rng) else {
                break;
            };
            if self.open(screen, id, desktop) {
                self.saved.screens[screen].history.push(id);
                return;
            }
        }
        self.say("openFailed", true);
    }

    fn remove(&mut self, id: u64, desktop: &mut impl Desktop) {
        if self.now < self.saved.last_remove + REMOVE_GAP || self.is_removed(id) {
            return;
        }
        self.saved.last_remove = self.now;
        let shows = |s: &Screen| !s.external && s.history.current() == Some(id);
        let on: Vec<usize> = (0..self.count)
            .filter(|i| shows(&self.saved.screens[*i]))
            .collect();
        self.removed.push(Removed {
            id,
            title: self.title(id),
            status: RemovalStatus::Pending,
            at: self.now,
            deadline: self.now + self.options.undo.clamp(5, 10) * 1000,
            screen: on.first().copied(),
        });
        if on.is_empty() || !self.ready(desktop) {
            return;
        }
        for screen in on {
            self.saved.screens[screen].pinned = false;
            self.advance(screen, desktop);
        }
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
                Err("steamOffline") => {
                    self.say("steamWaiting", true);
                    RemovalStatus::Waiting
                }
                Err("steamTimeout") => {
                    self.saved.unsubscribe_failed = self.now;
                    self.say("steamTimeout", true);
                    RemovalStatus::Waiting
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

    const NOW: u64 = 1_000_000;

    #[derive(Default)]
    struct Fake {
        stopped: bool,
        fullscreen: bool,
        broken: Vec<u64>,
        steam_error: Option<&'static str>,
        calls: Vec<String>,
        /// The screens of the `open` calls.
        opened: Vec<usize>,
    }

    impl Desktop for Fake {
        fn running(&self) -> bool {
            !self.stopped
        }
        fn open(&mut self, screen: usize, id: u64) -> bool {
            self.calls.push(format!("open {id}"));
            self.opened.push(screen);
            !self.broken.contains(&id)
        }
        fn seek(
            &mut self,
            _screen: usize,
            id: u64,
            ms: u64,
            playing: Option<Copy>,
        ) -> Result<Copy, &'static str> {
            self.calls.push(format!("seek {id} {ms}"));
            let slot = playing.map_or(0, |copy| 1 - copy.slot);
            Ok(Copy { id, slot })
        }
        fn now(&self) -> u64 {
            NOW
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
        fn signed_in(&self) -> bool {
            self.steam_error != Some("steamOffline")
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
                    size: id,
                })
                .collect(),
        );
        let mut saved = Saved::default();
        saved.fit(1);
        Core {
            options: Options::default(),
            saved,
            favorites: vec![],
            removed: vec![],
            library,
            library_ok: true,
            count: 1,
            notice: None,
            deferred: false,
            now: NOW,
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
    fn a_video_goes_on_from_where_it_was_put() {
        let (mut c, mut d) = (core(3), Fake::default());
        c.run(Command::Skip, &mut d);
        assert_eq!(c.here().play, Play::from_start(NOW));
        c.run(Command::Seek(50_000), &mut d);
        c.run(Command::Seek(60_000), &mut d);
        let play = c.here().play;
        let id = c.current().unwrap();
        assert_eq!(play.copy, Some(Copy { id, slot: 1 }), "never the same file");
        assert_eq!(play.position(NOW + 5_000, 100, 90_000), 65_000);
        assert_eq!(play.position(NOW + 5_000, 200, 90_000), 70_000);
        assert_eq!(play.position(NOW + 40_000, 100, 90_000), 10_000, "a loop");
        c.run(Command::Skip, &mut d);
        assert_eq!(c.here().play.copy, None);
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
        assert!(!c.here().pinned && d.calls.len() == 1);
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
        assert_eq!(c.removed[0].status, RemovalStatus::Waiting);
        let asked = d.calls.len();
        c.run(Command::Commit, &mut d);
        assert_eq!(d.calls.len(), asked, "not while Steam is closed");
        d.steam_error = Some("steamTimeout");
        c.run(Command::Commit, &mut d);
        assert!(!c.can_retry(true), "not again right away");
        c.now += RETRY;
        d.steam_error = Some("steamRefused");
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
        c.options.unsubscribe = Method::Page;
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
        c.observe(0, Some(99), false, c.now + 1_000);
        assert_eq!(c.current(), shown, "the config may lag behind");
        c.observe(0, Some(3), false, c.now + 5_000);
        assert_eq!(c.current(), Some(3));
        c.run(Command::Favorite, &mut d);
        assert!(c.is_favorite(3));
        c.observe(0, None, false, c.now + 9_000);
        c.run(Command::Unsubscribe, &mut d);
        assert_eq!(c.notice.unwrap().key, "notWorkshop");
        assert!(c.removed.is_empty());
    }

    #[test]
    fn each_screen_has_its_own_wallpaper_history_and_pin() {
        let (mut c, mut d) = (core(20), Fake::default());
        c.count = 2;
        c.saved.fit(2);
        let shown = |c: &Core| {
            c.screens()
                .iter()
                .map(|s| s.history.current().unwrap())
                .collect::<Vec<_>>()
        };
        for _ in 0..8 {
            c.run(Command::Next, &mut d);
            let now = shown(&c);
            assert_ne!(now[0], now[1]);
        }
        assert_eq!((c.progress().0, &d.opened[..4]), (16, &[0, 1, 0, 1][..]));

        c.run(Command::Screen(1), &mut d);
        c.run(Command::Pin, &mut d);
        let before = shown(&c);
        c.run(Command::Next, &mut d);
        assert!(!c.all_pinned());
        assert_ne!(shown(&c)[0], before[0]);
        assert_eq!(shown(&c)[1], before[1], "kept");
        let first = shown(&c)[0];
        c.run(Command::Skip, &mut d);
        assert_eq!(shown(&c)[0], first, "only the chosen screen");
        c.run(Command::Previous, &mut d);
        assert_eq!(shown(&c)[1], before[1]);
        c.run(Command::Unsubscribe, &mut d);
        assert_eq!(shown(&c)[0], first);
        c.run(Command::Screen(0), &mut d);
        c.run(Command::Undo, &mut d);
        assert_eq!(shown(&c), [first, before[1]], "back where it was");
        c.run(Command::Screen(7), &mut d);
        assert_eq!(c.saved.screen, 0);
    }

    #[test]
    fn the_history_from_before_screens_is_kept() {
        let old = r#"{"paused":true,"pinned":false,"history":{"items":[4,5],"pos":1}}"#;
        let mut saved: Saved = serde_json::from_str(old).unwrap();
        saved.fit(1);
        assert_eq!(saved.screens[0].history.current(), Some(5));
        let text = serde_json::to_string(&saved).unwrap();
        let mut again: Saved = serde_json::from_str(&text).unwrap();
        again.fit(3);
        assert_eq!(again.screens[0].history.recent(5), [5, 4]);
        again.screen = 2;
        again.fit(1);
        assert_eq!((again.screens.len(), again.screen), (3, 0));
    }

    #[test]
    fn discreet_covers_what_is_on_screen_and_plays_only_everyone_s() {
        let (mut c, mut d) = (core(4), Fake::default());
        let entry = |id, rating| Entry {
            id,
            title: String::new(),
            kind: Kind::Scene,
            rating,
            tags: vec![],
            size: 0,
        };
        c.library
            .add((11..=30).map(|id| entry(id, Rating::Mature)).collect());
        c.library.add(vec![entry(31, Rating::Questionable)]);
        c.run(Command::Show(12), &mut d);
        c.run(Command::Show(31), &mut d);
        c.run(Command::Pin, &mut d);
        c.run(Command::Discreet, &mut d);
        assert!(c.current().unwrap() <= 4 && !c.here().pinned);
        assert!(!c.can_go_back(), "not to those either");
        for _ in 0..12 {
            c.run(Command::Next, &mut d);
            assert!(c.current().unwrap() <= 4);
        }
        let shown = c.current();
        c.run(Command::Discreet, &mut d);
        assert_eq!(
            c.current(),
            shown,
            "turning it off changes nothing on screen"
        );
        c.run(Command::Discreet, &mut d);
        assert_eq!(c.current(), shown, "already fine");

        // Something of the user's own: nobody knows what it is.
        c.observe(0, None, false, c.now + 9_000);
        c.run(Command::Discreet, &mut d);
        c.run(Command::Discreet, &mut d);
        assert!(!c.here().external);
        d.stopped = true;
        c.run(Command::Discreet, &mut d);
        c.run(Command::Show(12), &mut d);
        c.here_mut().external = true;
        c.run(Command::Discreet, &mut d);
        assert_eq!(c.notice.unwrap().key, "engineStopped", "says it couldn't");
    }

    #[test]
    fn removes_a_wallpaper_that_isn_t_on_screen() {
        let (mut c, mut d) = (core(5), Fake::default());
        c.run(Command::Show(1), &mut d);
        c.now += 10_000;
        c.run(Command::Remove(3), &mut d);
        c.run(Command::Remove(4), &mut d);
        assert_eq!(
            c.pending().map(|r| r.id).collect::<Vec<_>>(),
            [3],
            "a double click"
        );
        assert_eq!((c.current(), d.calls.len()), (Some(1), 1));
        c.run(Command::Undo, &mut d);
        assert_eq!((c.current(), d.calls.len()), (Some(1), 1));
        assert!(c.removed.is_empty());
        let ids: Vec<u64> = c.largest(2).iter().map(|w| w.id).collect();
        assert_eq!(ids, [5, 4]);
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
        assert_eq!(o.filters(false).include, ["Anime", "Nature"]);
        assert_eq!(o.filters(false).kinds, [true, true, false, false]);
    }
}
