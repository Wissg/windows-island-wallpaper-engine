//! The running Steam client, through the Steamworks library that comes with
//! Wallpaper Engine. No password, cookie or API key is involved.
//!
//! While a session is open Steam shows the game as running, so one is only
//! opened when needed and closed right after. Errors are notice keys.
//!
//! Signatures, structures and numbers follow Valve's steam_api_flat.h and
//! isteamugc.h. Windows packs these structures to 8 bytes, like `repr(C)` here,
//! and x64 has one calling convention.

use std::ffi::{CString, c_char, c_void};
use std::path::Path;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows::core::{HSTRING, PCSTR};

use crate::sync::{Listing, Remote};

const APP: u32 = 431960;
const TIMEOUT: Duration = Duration::from_secs(20);

type Interface = *mut c_void;
type Accessor = extern "C" fn() -> Interface;
type Failure = &'static str;

/// `k_EResultOK`
const OK: i32 = 1;
/// `k_EItemStateSubscribed`
const SUBSCRIBED: u32 = 1;
/// `k_EUserUGCList_Favorited`
const FAVORITED: i32 = 5;
/// `kNumUGCResultsPerPage`
const PAGE: u32 = 50;
/// Far more than anyone has; a stop for a query that never ends.
const MAX_PAGES: u32 = 100;

/// The answer to a call, and the number Steam knows it by.
trait Reply: Default {
    const CALLBACK: i32;
    fn result(&self) -> i32;
}

/// `RemoteStorageUnsubscribePublishedFileResult_t`
#[repr(C)]
#[derive(Default)]
struct Unsubscribed {
    result: i32,
    id: u64,
}
impl Reply for Unsubscribed {
    const CALLBACK: i32 = 1315;
    fn result(&self) -> i32 {
        self.result
    }
}

/// `SteamUGCQueryCompleted_t`
#[repr(C)]
struct QueryCompleted {
    handle: u64,
    result: i32,
    returned: u32,
    total: u32,
    cached: bool,
    cursor: [u8; 256],
}
impl Default for QueryCompleted {
    fn default() -> Self {
        Self {
            handle: 0,
            result: 0,
            returned: 0,
            total: 0,
            cached: false,
            cursor: [0; 256],
        }
    }
}
impl Reply for QueryCompleted {
    const CALLBACK: i32 = 3401;
    fn result(&self) -> i32 {
        self.result
    }
}

/// `UserFavoriteItemsListChanged_t`
#[repr(C)]
#[derive(Default)]
struct FavoriteChanged {
    id: u64,
    result: i32,
    added: bool,
}
impl Reply for FavoriteChanged {
    const CALLBACK: i32 = 3407;
    fn result(&self) -> i32 {
        self.result
    }
}

/// The start of `SteamUGCDetails_t`, and room for the rest of it (under 11 KB).
#[repr(C)]
struct Details {
    id: u64,
    result: i32,
    kind: i32,
    creator_app: u32,
    consumer_app: u32,
    title: [u8; 129],
    rest: [u8; 32 * 1024],
}

pub struct Session {
    library: HMODULE,
    ugc: Interface,
    utils: Interface,
    account: u32,
}

/// A function of the library, by name.
macro_rules! import {
    ($library:expr, $name:literal, $ty:ty) => {
        find($library, $name)
            // SAFETY: the type is the one Valve's header gives this function.
            .map(|f| unsafe { std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(f) })
            .ok_or("steamLibrary")?
    };
}

fn find(library: HMODULE, name: &str) -> windows::Win32::Foundation::FARPROC {
    let name = CString::new(name).ok()?;
    // SAFETY: the name is null-terminated and outlives the call.
    unsafe { GetProcAddress(library, PCSTR(name.as_ptr().cast())) }
}

/// The interface's version is part of the name and grows with the SDK.
fn interface(library: HMODULE, base: &str) -> Result<Accessor, Failure> {
    (1..=60)
        .rev()
        .find_map(|v| find(library, &format!("{base}_v{v:03}")))
        // SAFETY: every accessor has this signature.
        .map(|f| unsafe {
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Accessor>(f)
        })
        .ok_or("steamLibrary")
}

impl Session {
    pub fn open(dll: &Path) -> Result<Self, Failure> {
        // SAFETY: this program has a single thread.
        unsafe {
            std::env::set_var("SteamAppId", APP.to_string());
            std::env::set_var("SteamGameId", APP.to_string());
        }
        // SAFETY: the path outlives the call.
        let library =
            unsafe { LoadLibraryExW(&HSTRING::from(dll), None, LOAD_WITH_ALTERED_SEARCH_PATH) }
                .map_err(|_| "steamLibrary")?;
        let init = import!(
            library,
            "SteamAPI_InitFlat",
            extern "C" fn(*mut c_char) -> i32
        );
        let steam_id = import!(
            library,
            "SteamAPI_ISteamUser_GetSteamID",
            extern "C" fn(Interface) -> u64
        );
        let ugc = interface(library, "SteamAPI_SteamUGC")?;
        let utils = interface(library, "SteamAPI_SteamUtils")?;
        let user = interface(library, "SteamAPI_SteamUser")?;
        let mut message = [0 as c_char; 1024]; // SteamErrMsg
        if init(message.as_mut_ptr()) != 0 {
            return Err("steamOffline");
        }
        let user = user();
        let mut this = Self {
            library,
            ugc: ugc(),
            utils: utils(),
            account: 0,
        };
        // From here on, dropping it closes the session.
        if this.ugc.is_null() || this.utils.is_null() || user.is_null() {
            return Err("steamLibrary");
        }
        // The account's number is the lower half of its Steam id.
        this.account = steam_id(user) as u32;
        Ok(this)
    }

    /// Waits for the answer to a call.
    fn wait<T: Reply>(&self, call: u64) -> Result<T, Failure> {
        let run = import!(self.library, "SteamAPI_RunCallbacks", extern "C" fn());
        let answer = import!(
            self.library,
            "SteamAPI_ISteamUtils_GetAPICallResult",
            extern "C" fn(Interface, u64, *mut c_void, i32, i32, *mut bool) -> bool
        );
        let start = Instant::now();
        loop {
            run();
            let (mut reply, mut failed) = (T::default(), false);
            let out = (&raw mut reply).cast();
            let size = size_of::<T>() as i32;
            if answer(self.utils, call, out, size, T::CALLBACK, &mut failed) {
                return if !failed && reply.result() == OK {
                    Ok(reply)
                } else {
                    Err("steamRefused")
                };
            }
            if start.elapsed() > TIMEOUT {
                return Err("steamTimeout");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn unsubscribe(&self, id: u64) -> Result<(), Failure> {
        let state = import!(
            self.library,
            "SteamAPI_ISteamUGC_GetItemState",
            extern "C" fn(Interface, u64) -> u32
        );
        let unsubscribe = import!(
            self.library,
            "SteamAPI_ISteamUGC_UnsubscribeItem",
            extern "C" fn(Interface, u64) -> u64
        );
        if state(self.ugc, id) & SUBSCRIBED == 0 {
            return Ok(()); // Nothing to do.
        }
        self.wait::<Unsubscribed>(unsubscribe(self.ugc, id))
            .map(|_| ())
    }

    fn favorites_page(
        &self,
        page: u32,
        items: &mut Vec<(u64, String)>,
    ) -> Result<(u32, u32), Failure> {
        let create = import!(
            self.library,
            "SteamAPI_ISteamUGC_CreateQueryUserUGCRequest",
            extern "C" fn(Interface, u32, i32, i32, i32, u32, u32, u32) -> u64
        );
        let send = import!(
            self.library,
            "SteamAPI_ISteamUGC_SendQueryUGCRequest",
            extern "C" fn(Interface, u64) -> u64
        );
        let result = import!(
            self.library,
            "SteamAPI_ISteamUGC_GetQueryUGCResult",
            extern "C" fn(Interface, u64, u32, *mut Details) -> bool
        );
        let release = import!(
            self.library,
            "SteamAPI_ISteamUGC_ReleaseQueryUGCRequest",
            extern "C" fn(Interface, u64) -> bool
        );
        // Kind 0: items; order 0: newest first.
        let query = create(self.ugc, self.account, FAVORITED, 0, 0, APP, APP, page);
        let done = self.wait::<QueryCompleted>(send(self.ugc, query));
        if let Ok(done) = &done {
            // SAFETY: plain numbers and bytes, for which zero is a valid value.
            let mut details: Box<Details> = Box::new(unsafe { std::mem::zeroed() });
            for i in 0..done.returned {
                // One that can't be read makes the list incomplete.
                if result(self.ugc, query, i, &mut *details) && details.id != 0 {
                    let title = details.title.split(|b| *b == 0).next().unwrap_or(&[]);
                    let title = String::from_utf8_lossy(title).trim().to_string();
                    items.push((details.id, title));
                }
            }
        }
        release(self.ugc, query);
        done.map(|d| (d.total, d.returned))
    }
}

impl Remote for Session {
    fn account(&self) -> u32 {
        self.account
    }

    fn favorites(&self) -> Result<Listing, Failure> {
        let mut out = Listing::default();
        for page in 1..=MAX_PAGES {
            let (total, returned) = self.favorites_page(page, &mut out.items)?;
            if returned < PAGE || out.items.len() as u32 >= total {
                out.complete = out.items.len() as u32 >= total;
                break;
            }
        }
        Ok(out)
    }

    fn set_favorite(&self, id: u64, on: bool) -> Result<(), Failure> {
        type Change = extern "C" fn(Interface, u32, u64) -> u64;
        let change = if on {
            import!(
                self.library,
                "SteamAPI_ISteamUGC_AddItemToFavorites",
                Change
            )
        } else {
            import!(
                self.library,
                "SteamAPI_ISteamUGC_RemoveItemFromFavorites",
                Change
            )
        };
        self.wait::<FavoriteChanged>(change(self.ugc, APP, id))
            .map(|_| ())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(f) = find(self.library, "SteamAPI_Shutdown") {
            // SAFETY: it takes and returns nothing.
            let shutdown = unsafe {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, extern "C" fn()>(f)
            };
            shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structures_have_steam_s_layout() {
        assert_eq!(size_of::<Unsubscribed>(), 16);
        assert_eq!(size_of::<QueryCompleted>(), 280);
        assert_eq!(size_of::<FavoriteChanged>(), 16);
        assert_eq!(std::mem::offset_of!(Details, title), 24);
    }

    #[test]
    fn a_missing_library_is_an_error() {
        let result = Session::open(Path::new(r"C:\nowhere\steam_api64.dll"));
        assert_eq!(result.err(), Some("steamLibrary"));
    }

    /// Only reads. `cargo test reads_real -- --ignored --nocapture`, with
    /// `STEAM_API` set to Wallpaper Engine's steam_api64.dll and Steam open.
    #[test]
    #[ignore = "needs a signed-in Steam"]
    fn reads_real_favorites() {
        let dll = std::env::var_os("STEAM_API").expect("STEAM_API");
        let found = Session::open(Path::new(&dll)).unwrap().favorites().unwrap();
        println!("complete {}", found.complete);
        for (id, title) in &found.items {
            println!("{id} {}", title.chars().count());
        }
    }
}
