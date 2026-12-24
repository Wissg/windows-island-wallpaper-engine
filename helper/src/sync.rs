//! Keeps the plugin's favorites and the ones on the Steam account the same.
//! Wallpaper Engine shows the Steam ones.
//!
//! What goes to Steam is only what the user did here, kept in `waiting`. It is
//! never worked out from `favorites.json`: a lost file must not empty the
//! account's favorites.

use serde::{Deserialize, Serialize};

use crate::core::Favorite;

/// How often to look for favorites changed on Steam's side.
const EVERY: u64 = 60 * 60_000;
const RETRY: u64 = 5 * 60_000;

type Failure = &'static str;

/// The favorites on the user's Steam account, newest first.
#[derive(Default, Debug)]
pub struct Listing {
    pub items: Vec<(u64, String)>,
    /// `false`: Steam has more than it returned.
    pub complete: bool,
}

pub trait Remote {
    fn account(&self) -> u32;
    fn favorites(&self) -> Result<Listing, Failure>;
    fn set_favorite(&self, id: u64, on: bool) -> Result<(), Failure>;
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct SteamState {
    /// The account `known` belongs to; 0 before the first time.
    account: u32,
    /// Steam's favorites as of the last time.
    known: Vec<u64>,
    /// Changes made here that Steam doesn't have yet.
    waiting: Vec<(u64, bool)>,
    pub synced: u64,
    tried: u64,
    /// A notice key, when the last try failed.
    pub error: Option<String>,
    /// Wallpaper Engine's window was open (this process) when Steam got a
    /// change, so it doesn't show it yet.
    pub window: Option<u32>,
    /// This run changed something on Steam.
    #[serde(skip)]
    pub sent: bool,
}

impl SteamState {
    pub fn queue(&mut self, id: u64, on: bool) {
        self.waiting.retain(|(other, _)| *other != id);
        self.waiting.push((id, on));
    }

    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_due(&self, now: u64) -> bool {
        let rested = self.error.is_none() || now >= self.tried + RETRY;
        rested && (!self.waiting.is_empty() || now >= self.synced + EVERY)
    }

    pub fn sync<R: Remote>(
        &mut self,
        favorites: &mut Vec<Favorite>,
        now: u64,
        open: impl FnOnce() -> Result<R, Failure>,
    ) -> Result<(), Failure> {
        self.tried = now;
        let result = open().and_then(|steam| self.exchange(favorites, &steam));
        self.error = result.err().map(String::from);
        if result.is_ok() {
            self.synced = now;
        }
        result
    }

    fn exchange(
        &mut self,
        favorites: &mut Vec<Favorite>,
        steam: &impl Remote,
    ) -> Result<(), Failure> {
        let listing = steam.favorites()?;
        if self.account == 0 {
            // The first time, both sides get everything.
            for f in favorites.iter() {
                if !self.waiting.iter().any(|(id, _)| *id == f.id) {
                    self.waiting.push((f.id, true));
                }
            }
        } else if self.account != steam.account() {
            // Someone else's favorites say nothing about what was removed.
            self.known.clear();
        }
        self.account = steam.account();
        self.receive(favorites, &listing);

        let mut refused = Ok(());
        while let Some(&(id, on)) = self.waiting.first() {
            if self.known.contains(&id) != on {
                match steam.set_favorite(id, on) {
                    Ok(()) => {
                        self.sent = true;
                        self.known.retain(|k| *k != id);
                        if on {
                            self.known.push(id);
                        }
                    }
                    // Not this one (it may be gone from the Workshop): asking
                    // again won't help, and must not hold up the others.
                    Err("steamRefused") => refused = Err("steamRefused"),
                    Err(key) => return Err(key),
                }
            }
            self.waiting.remove(0);
        }
        refused
    }

    /// Takes over what changed on Steam since the last time.
    fn receive(&mut self, favorites: &mut Vec<Favorite>, listing: &Listing) {
        let waiting = |id: u64| self.waiting.iter().any(|(other, _)| *other == id);
        // Oldest first, like the plugin's list.
        for (id, title) in listing.items.iter().rev() {
            let here = favorites.iter().any(|f| f.id == *id);
            if !here && !self.known.contains(id) && !waiting(*id) {
                let (id, title) = (*id, title.clone());
                favorites.push(Favorite { id, title });
            }
        }
        let on_steam = |id: u64| listing.items.iter().any(|(other, _)| *other == id);
        if listing.complete {
            favorites.retain(|f| !self.known.contains(&f.id) || on_steam(f.id) || waiting(f.id));
            self.known.clear();
        }
        for (id, _) in &listing.items {
            if !self.known.contains(id) {
                self.known.push(*id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Fake {
        account: u32,
        items: RefCell<Vec<u64>>,
        complete: bool,
        /// Fails for this item, with this error.
        fails: Option<(u64, Failure)>,
    }

    impl Fake {
        fn new(items: &[u64]) -> Self {
            Self {
                account: 1,
                items: RefCell::new(items.to_vec()),
                complete: true,
                fails: None,
            }
        }
    }

    impl Remote for &Fake {
        fn account(&self) -> u32 {
            self.account
        }
        fn favorites(&self) -> Result<Listing, Failure> {
            let items = self.items.borrow();
            Ok(Listing {
                items: items.iter().map(|id| (*id, format!("w{id}"))).collect(),
                complete: self.complete,
            })
        }
        fn set_favorite(&self, id: u64, on: bool) -> Result<(), Failure> {
            if let Some((_, key)) = self.fails.filter(|(bad, _)| *bad == id) {
                return Err(key);
            }
            let mut items = self.items.borrow_mut();
            items.retain(|i| *i != id);
            if on {
                items.push(id);
            }
            Ok(())
        }
    }

    fn list(ids: &[u64]) -> Vec<Favorite> {
        let new = |id: &u64| Favorite {
            id: *id,
            title: String::new(),
        };
        ids.iter().map(new).collect()
    }

    fn ids(favorites: &[Favorite]) -> Vec<u64> {
        let mut ids: Vec<u64> = favorites.iter().map(|f| f.id).collect();
        ids.sort();
        ids
    }

    fn sorted(steam: &Fake) -> Vec<u64> {
        let mut ids = steam.items.borrow().clone();
        ids.sort();
        ids
    }

    #[test]
    fn the_first_time_both_sides_get_everything_then_changes_go_both_ways() {
        let (steam, mut state, mut here) =
            (Fake::new(&[1, 2]), SteamState::default(), list(&[2, 3]));
        state.sync(&mut here, 1, || Ok(&steam)).unwrap();
        assert_eq!((ids(&here), sorted(&steam)), (vec![1, 2, 3], vec![1, 2, 3]));

        // Removed there, added there, removed here, added here.
        steam.items.borrow_mut().retain(|i| *i != 1);
        steam.items.borrow_mut().push(4);
        here.retain(|f| f.id != 2);
        state.queue(2, false);
        here.extend(list(&[5]));
        state.queue(5, true);
        state.sync(&mut here, 2, || Ok(&steam)).unwrap();
        assert_eq!((ids(&here), sorted(&steam)), (vec![3, 4, 5], vec![3, 4, 5]));
        assert_eq!(state.waiting(), 0);
        assert!(state.sent);
        state.sent = false;
        state.sync(&mut here, 3, || Ok(&steam)).unwrap();
        assert!(!state.sent, "nothing new");
    }

    #[test]
    fn a_lost_file_or_a_short_answer_removes_nothing() {
        let (mut steam, mut state, mut here) =
            (Fake::new(&[1, 2]), SteamState::default(), list(&[]));
        state.sync(&mut here, 1, || Ok(&steam)).unwrap();
        here.clear();
        state.sync(&mut here, 2, || Ok(&steam)).unwrap();
        assert_eq!(sorted(&steam), [1, 2]);

        here = list(&[1, 2]);
        steam.complete = false;
        steam.items.borrow_mut().clear();
        state.sync(&mut here, 3, || Ok(&steam)).unwrap();
        assert_eq!(ids(&here), [1, 2]);
    }

    #[test]
    fn another_account_adds_its_favorites_and_gets_none() {
        let (mut steam, mut state, mut here) = (Fake::new(&[1]), SteamState::default(), list(&[2]));
        state.sync(&mut here, 1, || Ok(&steam)).unwrap();
        steam = Fake::new(&[7]);
        steam.account = 2;
        state.sync(&mut here, 2, || Ok(&steam)).unwrap();
        assert_eq!((ids(&here), sorted(&steam)), (vec![1, 2, 7], vec![7]));
    }

    #[test]
    fn what_steam_couldn_t_take_waits_unless_it_was_refused() {
        let (mut steam, mut state, mut here) =
            (Fake::new(&[]), SteamState::default(), list(&[1, 2]));
        steam.fails = Some((1, "steamTimeout"));
        assert!(state.sync(&mut here, 1, || Ok(&steam)).is_err());
        assert_eq!((state.waiting(), ids(&here)), (2, vec![1, 2]));
        assert!(!state.is_due(2), "not again right away");
        assert!(state.is_due(1 + RETRY));

        steam.fails = Some((1, "steamRefused"));
        assert!(state.sync(&mut here, 3, || Ok(&steam)).is_err());
        assert_eq!((state.waiting(), sorted(&steam)), (0, vec![2]));
        assert_eq!(ids(&here), [1, 2]);

        assert!(
            state
                .sync(&mut here, 4, || Err::<&Fake, _>("steamOffline"))
                .is_err()
        );
        assert_eq!(state.error.as_deref(), Some("steamOffline"));
    }

    #[test]
    fn a_star_is_sent_right_away_and_the_rest_hourly() {
        let (steam, mut state) = (Fake::new(&[]), SteamState::default());
        let now = 10 * EVERY;
        assert!(state.is_due(now));
        state.sync(&mut vec![], now, || Ok(&steam)).unwrap();
        assert!(!state.is_due(now + 1));
        assert!(state.is_due(now + EVERY));
        state.queue(1, true);
        state.queue(1, false);
        assert_eq!(state.waiting(), 1);
        assert!(state.is_due(now + 1));
    }
}
