//! Finding Steam and Wallpaper Engine, driving Wallpaper Engine through its
//! official command line, and unsubscribing through the running Steam client.

use std::collections::{HashMap, HashSet};
use std::ffi::{CString, c_char, c_void};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Deserialize;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCSTR, PWSTR, w};

/// Wallpaper Engine on Steam.
const APP_ID: &str = "431960";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
const STEAM_TIMEOUT: Duration = Duration::from_secs(20);

// Finding things

#[derive(Clone, Debug, PartialEq)]
pub struct Engine {
    /// `…/steamapps/common/wallpaper_engine`
    pub dir: PathBuf,
    /// `…/steamapps/workshop/content/431960`, in the same library.
    pub content: PathBuf,
}

/// Looks in `custom` (Steam's folder, or Wallpaper Engine's), then where Steam
/// says it is installed, in every library folder.
pub fn find_engine(custom: Option<&Path>) -> Option<Engine> {
    custom
        .and_then(|dir| engine_in(dir).or_else(|| engine_of_steam(dir)))
        .or_else(|| engine_of_steam(&steam_path()?))
}

fn engine_in(dir: &Path) -> Option<Engine> {
    let installed = ["wallpaper64.exe", "wallpaper32.exe"]
        .iter()
        .any(|exe| dir.join(exe).is_file());
    let steamapps = dir.parent()?.parent()?;
    installed.then(|| Engine {
        dir: dir.into(),
        content: steamapps.join("workshop").join("content").join(APP_ID),
    })
}

fn engine_of_steam(steam: &Path) -> Option<Engine> {
    let vdf = std::fs::read_to_string(steam.join(r"steamapps\libraryfolders.vdf"));
    std::iter::once(steam.to_path_buf())
        .chain(library_paths(&vdf.unwrap_or_default()))
        .find_map(|library| engine_in(&library.join(r"steamapps\common\wallpaper_engine")))
}

fn steam_path() -> Option<PathBuf> {
    registry_string(HKEY_CURRENT_USER, r"Software\Valve\Steam", "SteamPath")
        .or_else(|| {
            registry_string(
                HKEY_LOCAL_MACHINE,
                r"SOFTWARE\WOW6432Node\Valve\Steam",
                "InstallPath",
            )
        })
        .map(|s| PathBuf::from(s.replace('/', r"\")))
}

fn registry_string(root: HKEY, key: &str, value: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: `size` is the buffer's size in bytes; the call writes at most that.
    let result = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    let len = (size as usize / 2).saturating_sub(1);
    (result.is_ok() && len > 0).then(|| String::from_utf16_lossy(&buf[..len]))
}

/// Splits a `"key"  "value"` line of Valve's VDF format. A line with only a
/// key (it opens a block) has an empty value.
fn vdf_pair(line: &str) -> Option<(&str, &str)> {
    let (key, rest) = line.trim().strip_prefix('"')?.split_once('"')?;
    let value = rest.trim().strip_prefix('"');
    Some((
        key,
        value.and_then(|v| v.strip_suffix('"')).unwrap_or_default(),
    ))
}

fn library_paths(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(vdf_pair)
        .filter(|(key, value)| *key == "path" && !value.is_empty())
        .map(|(_, path)| PathBuf::from(path.replace(r"\\", r"\")))
        .collect()
}

/// Steam's list of installed Workshop items: `…/workshop/appworkshop_431960.acf`.
pub fn manifest_path(content: &Path) -> Option<PathBuf> {
    let workshop = content.parent()?.parent()?;
    Some(workshop.join(format!("appworkshop_{APP_ID}.acf")))
}

/// The items the user is subscribed to. `None` when Steam's list can't be
/// read: every folder counts then.
pub fn subscribed_items(content: &Path) -> Option<HashSet<u64>> {
    parse_subscribed(&std::fs::read_to_string(manifest_path(content)?).ok()?)
}

fn parse_subscribed(acf: &str) -> Option<HashSet<u64>> {
    let details = &acf[acf.find("\"WorkshopItemDetails\"")?..];
    let (mut id, mut out) = (0, HashSet::new());
    for (key, value) in details.lines().filter_map(vdf_pair) {
        if value.is_empty() {
            id = key.parse().unwrap_or(0);
        } else if key == "subscribedby" && value != "0" && id != 0 {
            out.insert(id);
        }
    }
    Some(out)
}

// Wallpaper Engine

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlError {
    NotRunning,
    Failed,
}

/// Runs `check` on the path of every process named like Wallpaper Engine.
fn find_process(check: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    // SAFETY: `entry.dwSize` is set as the API asks, the buffers outlive the
    // calls, and both kinds of handle are closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more && found.is_none() {
            let len = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]).to_lowercase();
            if name == "wallpaper64.exe" || name == "wallpaper32.exe" {
                found = process_path(entry.th32ProcessID).filter(|p| check(p));
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

unsafe fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process: HANDLE = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let (mut buf, mut len) = ([0u16; 1024], 1024);
        let out = PWSTR(buf.as_mut_ptr());
        let result = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, out, &mut len);
        let _ = CloseHandle(process);
        result.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(
            &buf[..len as usize],
        )))
    }
}

impl Engine {
    /// The exe of this copy, when it is running.
    fn running_exe(&self) -> Option<PathBuf> {
        let dir = self.dir.canonicalize().ok()?;
        find_process(|exe| exe.parent().and_then(|p| p.canonicalize().ok()).as_ref() == Some(&dir))
    }

    pub fn is_running(&self) -> bool {
        self.running_exe().is_some()
    }

    pub fn item_dir(&self, id: u64) -> PathBuf {
        self.content.join(id.to_string())
    }

    /// Sends one `-control` command to the running copy. Nothing is sent when
    /// it isn't running: the command would be lost, or start a second copy.
    fn control(&self, args: &[&str]) -> Result<(), ControlError> {
        let exe = self.running_exe().ok_or(ControlError::NotRunning)?;
        let mut child = Command::new(exe)
            .arg("-control")
            .args(args)
            .current_dir(&self.dir)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|_| ControlError::Failed)?;
        // It passes the command on and exits.
        let start = Instant::now();
        while start.elapsed() < CONTROL_TIMEOUT {
            match child.try_wait() {
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Ok(Some(_)) => return Ok(()),
                Err(_) => break,
            }
        }
        Err(ControlError::Failed)
    }

    pub fn open(&self, id: u64, monitors: &[u32]) -> Result<(), ControlError> {
        let project = self.item_dir(id).join("project.json");
        if !project.is_file() {
            return Err(ControlError::Failed);
        }
        let project = project.to_string_lossy();
        for monitor in monitors {
            let monitor = monitor.to_string();
            self.control(&["openWallpaper", "-file", &project, "-monitor", &monitor])?;
        }
        Ok(())
    }

    pub fn mute(&self, on: bool) -> Result<(), ControlError> {
        self.control(&[if on { "mute" } else { "unmute" }])
    }

    pub fn hide_icons(&self, on: bool) -> Result<(), ControlError> {
        self.control(&[if on { "hideIcons" } else { "showIcons" }])
    }

    /// When Wallpaper Engine last saved its settings (Unix ms).
    pub fn config_time(&self) -> Option<u64> {
        let modified = std::fs::metadata(self.dir.join("config.json"))
            .ok()?
            .modified()
            .ok()?;
        Some(modified.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64)
    }

    /// The wallpaper it has saved for a monitor. `None`: can't tell;
    /// `Some(None)`: not a Workshop item. (`-control getWallpaper` prints
    /// nothing when its output is captured.)
    pub fn saved_wallpaper(&self, monitor: u32) -> Option<Option<u64>> {
        let json = std::fs::read_to_string(self.dir.join("config.json")).ok()?;
        let user = std::env::var("USERNAME").ok()?;
        Some(workshop_id(&saved_file(&json, &user, monitor)?))
    }
}

/// Picks one value out of the big config without building all of it in memory.
fn saved_file(json: &str, user: &str, monitor: u32) -> Option<String> {
    #[derive(Deserialize)]
    struct User {
        general: General,
    }
    #[derive(Deserialize)]
    struct General {
        wallpaperconfig: Wallpapers,
    }
    #[derive(Deserialize)]
    struct Wallpapers {
        selectedwallpapers: HashMap<String, Selected>,
    }
    #[derive(Deserialize)]
    struct Selected {
        file: Option<String>,
    }
    let users: HashMap<String, &serde_json::value::RawValue> = serde_json::from_str(json).ok()?;
    let raw = users
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(user))?
        .1;
    let user: User = serde_json::from_str(raw.get()).ok()?;
    let mut selected = user.general.wallpaperconfig.selectedwallpapers;
    selected.remove(&format!("Monitor{monitor}"))?.file
}

/// `…/content/431960/<id>/…` → id
fn workshop_id(file: &str) -> Option<u64> {
    let mut parts = file.split(['/', '\\']).skip_while(|p| *p != APP_ID);
    parts.next()?;
    parts.next()?.parse().ok()
}

// Steam

/// Only ever called with the `steam://` addresses below.
fn open_url(url: &str) {
    // SAFETY: the strings outlive the call.
    unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            &HSTRING::from(url),
            None,
            None,
            SW_SHOWNORMAL,
        );
    }
}

/// Shows a folder in File Explorer. The `explore` verb only takes folders, so
/// nothing in there can be run by it.
pub fn open_folder(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    // SAFETY: the strings outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("explore"),
            &HSTRING::from(dir),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    result.0 as usize > 32
}

pub fn open_item_page(id: u64) {
    open_url(&format!("steam://url/CommunityFilePage/{id}"));
}

pub fn start_engine() {
    open_url(&format!("steam://rungameid/{APP_ID}"));
}

const OK: i32 = 0;
const NO_STEAM: i32 = 2;
const NO_LIBRARY: i32 = 3;
const TIMEOUT: i32 = 4;
const REFUSED: i32 = 5;

/// Asks the signed-in Steam client to unsubscribe, through the Steamworks
/// library that comes with Wallpaper Engine. No password, cookie or API key is
/// involved. The error is a notice key.
///
/// While a process holds a Steamworks session Steam shows the game as running.
/// Ours exits right after.
pub fn unsubscribe(engine: &Engine, id: u64) -> Result<(), &'static str> {
    // SAFETY: this program has a single thread; the signatures follow Valve's
    // steam_api_flat.h (Windows x64 has one calling convention).
    let code = unsafe {
        std::env::set_var("SteamAppId", APP_ID);
        std::env::set_var("SteamGameId", APP_ID);
        call_steam(id, &engine.dir.join(r"bin\steam_api64.dll"))
    };
    match code.unwrap_or(NO_LIBRARY) {
        OK => Ok(()),
        NO_STEAM => Err("steamOffline"),
        NO_LIBRARY => Err("steamLibrary"),
        TIMEOUT => Err("steamTimeout"),
        _ => Err("steamRefused"),
    }
}

unsafe fn call_steam(id: u64, dll: &Path) -> Option<i32> {
    type Interface = *mut c_void;
    type Accessor = extern "C" fn() -> Interface;
    /// `k_EItemStateSubscribed`
    const SUBSCRIBED: u32 = 1;
    /// `RemoteStorageUnsubscribePublishedFileResult_t::k_iCallback`
    const CALLBACK: i32 = 1315;
    /// `k_EResultOK`
    const RESULT_OK: i32 = 1;
    #[repr(C)]
    #[derive(Default)]
    struct Reply {
        result: i32,
        id: u64,
    }

    unsafe {
        let library =
            LoadLibraryExW(&HSTRING::from(dll), None, LOAD_WITH_ALTERED_SEARCH_PATH).ok()?;
        let find = |name: &str| {
            let name = CString::new(name).ok()?;
            GetProcAddress(library, PCSTR(name.as_ptr().cast()))
        };
        macro_rules! import {
            ($name:expr, $ty:ty) => {
                std::mem::transmute::<unsafe extern "system" fn() -> isize, $ty>(find($name)?)
            };
        }
        // The interface's version is part of the name and grows with the SDK.
        let newest = |base: &str| {
            (1..=60)
                .rev()
                .find_map(|v| find(&format!("{base}_v{v:03}")))
                .map(|f| std::mem::transmute::<unsafe extern "system" fn() -> isize, Accessor>(f))
        };
        let init = import!("SteamAPI_InitFlat", extern "C" fn(*mut c_char) -> i32);
        let shutdown = import!("SteamAPI_Shutdown", extern "C" fn());
        let run_callbacks = import!("SteamAPI_RunCallbacks", extern "C" fn());
        let item_state = import!(
            "SteamAPI_ISteamUGC_GetItemState",
            extern "C" fn(Interface, u64) -> u32
        );
        let unsubscribe = import!(
            "SteamAPI_ISteamUGC_UnsubscribeItem",
            extern "C" fn(Interface, u64) -> u64
        );
        let call_result = import!(
            "SteamAPI_ISteamUtils_GetAPICallResult",
            extern "C" fn(Interface, u64, *mut c_void, i32, i32, *mut bool) -> bool
        );
        let ugc = newest("SteamAPI_SteamUGC")?;
        let utils = newest("SteamAPI_SteamUtils")?;

        let mut message = [0 as c_char; 1024]; // SteamErrMsg
        if init(message.as_mut_ptr()) != 0 {
            return Some(NO_STEAM);
        }
        let (ugc, utils) = (ugc(), utils());
        let code = if ugc.is_null() || utils.is_null() {
            NO_LIBRARY
        } else if item_state(ugc, id) & SUBSCRIBED == 0 {
            OK // Nothing to do.
        } else {
            let call = unsubscribe(ugc, id);
            let start = Instant::now();
            loop {
                run_callbacks();
                let (mut reply, mut failed) = (Reply::default(), false);
                let out = (&raw mut reply).cast();
                let size = size_of::<Reply>() as i32;
                if call_result(utils, call, out, size, CALLBACK, &mut failed) {
                    let ok = !failed && reply.result == RESULT_OK;
                    break if ok { OK } else { REFUSED };
                }
                if start.elapsed() > STEAM_TIMEOUT {
                    break TIMEOUT;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        };
        shutdown();
        Some(code)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_steam_s_library_folders() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t\t\"label\"\t\t\"\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\Lib\"\n\t}\n}";
        assert_eq!(
            library_paths(vdf),
            [
                Path::new(r"C:\Program Files (x86)\Steam"),
                Path::new(r"D:\Lib")
            ]
        );
    }

    #[test]
    fn an_installed_item_without_a_subscriber_isn_t_subscribed() {
        let acf = "\"WorkshopItemsInstalled\"\n{\n\"5\"\n{\n}\n}\n\"WorkshopItemDetails\"\n{\n\t\"6\"\n\t{\n\t\t\"manifest\"\t\"1\"\n\t\t\"subscribedby\"\t\"486\"\n\t}\n\t\"7\"\n\t{\n\t\t\"subscribedby\"\t\"0\"\n\t}\n}";
        assert_eq!(parse_subscribed(acf), Some(HashSet::from([6])));
        assert_eq!(parse_subscribed("garbage"), None);
    }

    #[test]
    fn reads_the_wallpaper_on_screen() {
        let json = r#"{"?installdirectory":"C:/x","Ana":{"general":{"browser":{"a":[1]},"wallpaperconfig":{"layout":0,"selectedwallpapers":{"Monitor0":{"file":"C:/s/workshop/content/431960/144/index.html"}}}},"z":1}}"#;
        let file = saved_file(json, "ana", 0).unwrap();
        assert_eq!(workshop_id(&file), Some(144));
        assert_eq!(saved_file(json, "ana", 1), None);
        assert_eq!(
            workshop_id("C:/me/projects/myprojects/x/project.json"),
            None
        );
    }
}
