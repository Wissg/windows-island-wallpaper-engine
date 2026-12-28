//! Finding Steam and Wallpaper Engine, driving Wallpaper Engine through its
//! official command line.

use std::collections::{HashMap, HashSet};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, UNIX_EPOCH};

use serde::Deserialize;
use serde_json::Value;
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PWSTR, w};

use crate::settings::{self, Values};

/// Wallpaper Engine on Steam.
const APP_ID: &str = "431960";
/// The program of Wallpaper Engine's own window.
pub const WINDOW: &str = "wallpaperui.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long its window may take to pick a wallpaper.
const REVEAL_TIMEOUT: Duration = Duration::from_secs(3);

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
        .map(Engine::exact)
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

fn registry_number(root: HKEY, key: &str, value: &str) -> Option<u32> {
    let (mut out, mut size) = (0u32, size_of::<u32>() as u32);
    // SAFETY: `size` is the size of `out`; the call writes at most that.
    let result = unsafe {
        RegGetValueW(
            root,
            &HSTRING::from(key),
            &HSTRING::from(value),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut out).cast()),
            Some(&mut size),
        )
    };
    result.is_ok().then_some(out)
}

/// Steam is open and signed in. What it notes down stays there when it is cut
/// short, so its process is looked up too.
pub fn is_signed_in() -> bool {
    let read = |value| {
        let key = r"Software\Valve\Steam\ActiveProcess";
        registry_number(HKEY_CURRENT_USER, key, value).filter(|n| *n != 0)
    };
    read("ActiveUser").is_some() && read("pid").is_some_and(|pid| is_process(pid, "steam.exe"))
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

/// The items the user is subscribed to, and the size of the installed ones.
/// `None` when Steam's list can't be read: every folder counts then.
pub fn workshop_items(content: &Path) -> (Option<HashSet<u64>>, HashMap<u64, u64>) {
    let acf = manifest_path(content).and_then(|path| std::fs::read_to_string(path).ok());
    let acf = acf.unwrap_or_default();
    (parse_subscribed(&acf), parse_sizes(&acf))
}

fn parse_sizes(acf: &str) -> HashMap<u64, u64> {
    let start = acf.find("\"WorkshopItemsInstalled\"").unwrap_or(acf.len());
    let installed = &acf[start..];
    let end = installed.find("\"WorkshopItemDetails\"");
    let (mut id, mut out) = (0, HashMap::new());
    for (key, value) in installed[..end.unwrap_or(installed.len())]
        .lines()
        .filter_map(vdf_pair)
    {
        if value.is_empty() {
            id = key.parse().unwrap_or(0);
        } else if let ("size", Ok(size)) = (key, value.parse()) {
            out.insert(id, size);
        }
    }
    out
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

/// The first process with one of these names whose path passes `check`.
fn find_process(names: &[&str], check: impl Fn(&Path) -> bool) -> Option<(u32, PathBuf)> {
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
            if names.contains(&name.as_str()) {
                let id = entry.th32ProcessID;
                found = process_path(id).filter(|p| check(p)).map(|p| (id, p));
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// Whether this process still runs, and is that program.
pub fn is_process(pid: u32, name: &str) -> bool {
    // SAFETY: it has no requirements of its own.
    let path = unsafe { process_path(pid) };
    let file = path.as_deref().and_then(Path::file_name);
    file.is_some_and(|f| f.eq_ignore_ascii_case(name))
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
    /// The Steamworks library that comes with Wallpaper Engine.
    pub fn steamworks(&self) -> PathBuf {
        self.dir.join(r"bin\steam_api64.dll")
    }

    /// The same folders, written the way Wallpaper Engine does: its window only
    /// recognizes a wallpaper when every letter of its path is the same, and
    /// Steam's own notes have them all in lower case.
    fn exact(self) -> Self {
        let config = std::fs::read_to_string(self.dir.join("config.json")).unwrap_or_default();
        let installed = serde_json::from_str::<Installed>(&config).ok();
        let dir = installed.map(|i| PathBuf::from(i.dir.replace('/', r"\")));
        dir.filter(|d| d.canonicalize().ok() == self.dir.canonicalize().ok())
            .and_then(|d| engine_in(&d))
            .unwrap_or(self)
    }

    /// The number of its process, when it is running.
    pub fn process(&self) -> Option<u32> {
        self.running().map(|(id, _)| id)
    }

    /// The process of this copy and its exe, when it is running.
    fn running(&self) -> Option<(u32, PathBuf)> {
        let dir = self.dir.canonicalize().ok()?;
        let here =
            |exe: &Path| exe.parent().and_then(|p| p.canonicalize().ok()) == Some(dir.clone());
        find_process(&["wallpaper64.exe", "wallpaper32.exe"], here)
    }

    /// The process of its window, when that is open. It asks Steam for the
    /// favorites when it opens, and not again.
    pub fn window(&self) -> Option<u32> {
        let dir = self.dir.join("bin").canonicalize().ok()?;
        let here =
            |exe: &Path| exe.parent().and_then(|p| p.canonicalize().ok()) == Some(dir.clone());
        find_process(&[WINDOW], here).map(|(id, _)| id)
    }

    pub fn is_running(&self) -> bool {
        self.running().is_some()
    }

    pub fn item_dir(&self, id: u64) -> PathBuf {
        self.content.join(id.to_string())
    }

    /// Sends one `-control` command to the running copy. Nothing is sent when
    /// it isn't running: the command would be lost, or start a second copy.
    fn control(&self, args: &[&str]) -> Result<(), ControlError> {
        self.send(args, "")
    }

    /// The same, with a last part that is passed on as it is, quotes included.
    fn send(&self, args: &[&str], raw: &str) -> Result<(), ControlError> {
        let (_, exe) = self.running().ok_or(ControlError::NotRunning)?;
        let mut child = Command::new(exe)
            .arg("-control")
            .args(args)
            .raw_arg(raw)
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

    /// `all`: these are all the monitors there are.
    pub fn open(&self, id: u64, monitors: &[u32], all: bool) -> Result<(), ControlError> {
        let project = self.item_dir(id).join("project.json");
        if !project.is_file() {
            return Err(ControlError::Failed);
        }
        // Its open window doesn't notice a new wallpaper, unless the window is
        // the one to pick it. It does so for the monitor selected there.
        let by_window = all && self.window().is_some();
        if !by_window || monitors.len() > 1 {
            self.open_file(&project, monitors)?;
        }
        if by_window {
            self.control(&["revealWallpaper", "-id", &id.to_string()])?;
            if monitors.len() == 1 && !self.wait_for(id, monitors[0]) {
                self.open_file(&project, monitors)?;
            }
        }
        Ok(())
    }

    pub fn open_file(&self, file: &Path, monitors: &[u32]) -> Result<(), ControlError> {
        let file = file.to_string_lossy();
        for monitor in monitors {
            let monitor = monitor.to_string();
            self.control(&["openWallpaper", "-file", &file, "-monitor", &monitor])?;
        }
        Ok(())
    }

    /// Whether the monitor gets this wallpaper within a moment.
    fn wait_for(&self, id: u64, monitor: u32) -> bool {
        let start = Instant::now();
        while start.elapsed() < REVEAL_TIMEOUT {
            let config = self.config().unwrap_or_default();
            if config.file(monitor).and_then(workshop_id) == Some(id) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    /// Changes settings of what is on these monitors, until it is opened again.
    pub fn apply(&self, values: &Values, monitors: &[u32]) -> Result<(), ControlError> {
        if values.is_empty() {
            return Ok(());
        }
        let json = settings::to_argument(values);
        for monitor in monitors {
            let raw = format!("-properties RAW~({json})~END -monitor {monitor}");
            self.send(&["applyProperties"], &raw)?;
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

    /// What it has saved. (`-control getWallpaper` prints nothing when its
    /// output is captured.)
    pub fn config(&self) -> Option<Config> {
        let json = std::fs::read_to_string(self.dir.join("config.json")).ok()?;
        Config::parse(&json, &std::env::var("USERNAME").ok()?)
    }
}

#[derive(Deserialize)]
struct Installed {
    #[serde(rename = "?installdirectory")]
    dir: String,
}

/// The parts of Wallpaper Engine's settings that matter here.
#[derive(Default)]
pub struct Config {
    files: HashMap<String, Option<String>>,
    /// By file, then by monitor.
    properties: Value,
    /// `fr-fr`, or Steam's name for it: `french`.
    pub language: String,
}

impl Config {
    /// The file it has saved for a monitor. `None`: can't tell.
    pub fn file(&self, monitor: u32) -> Option<&str> {
        self.files.get(&format!("Monitor{monitor}"))?.as_deref()
    }

    /// The settings of a wallpaper that were changed in Wallpaper Engine.
    pub fn values(&self, id: u64, monitor: u32) -> Values {
        let mut files = self.properties.as_object().into_iter().flatten();
        let file = files.find(|(file, _)| workshop_id(file) == Some(id));
        let values = file.and_then(|(_, all)| all[format!("Monitor{monitor}")].as_object());
        values.cloned().unwrap_or_default()
    }

    fn parse(json: &str, user: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct User {
            general: General,
            #[serde(default)]
            wproperties: Value,
        }
        #[derive(Deserialize)]
        struct General {
            wallpaperconfig: Wallpapers,
            #[serde(default)]
            user: Value,
        }
        #[derive(Deserialize)]
        struct Wallpapers {
            selectedwallpapers: HashMap<String, Selected>,
        }
        #[derive(Deserialize)]
        struct Selected {
            file: Option<String>,
        }
        let users: HashMap<String, &serde_json::value::RawValue> =
            serde_json::from_str(json).ok()?;
        let mut users = users.iter();
        let raw = users.find(|(name, _)| name.eq_ignore_ascii_case(user))?.1;
        let user: User = serde_json::from_str(raw.get()).ok()?;
        let general = user.general;
        let selected = general.wallpaperconfig.selectedwallpapers;
        let language = ["language", "steamlanguage"]
            .iter()
            .filter_map(|key| general.user[*key].as_str())
            .find(|name| *name != "default");
        Some(Self {
            files: selected.into_iter().map(|(k, s)| (k, s.file)).collect(),
            properties: user.wproperties,
            language: language.unwrap_or_default().into(),
        })
    }
}

/// `…/content/431960/<id>/…` → id
pub fn workshop_id(file: &str) -> Option<u64> {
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
        let acf = "\"WorkshopItemsInstalled\"\n{\n\"5\"\n{\n\"size\"\t\t\"12\"\n}\n}\n\"WorkshopItemDetails\"\n{\n\"6\"\n{\n\"size\" \"9\"\n}\n}";
        assert_eq!(parse_sizes(acf), HashMap::from([(5, 12)]));
        assert!(parse_sizes("garbage").is_empty());
    }

    #[test]
    fn tells_a_running_program_from_a_reused_number() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_str().unwrap();
        assert!(is_process(std::process::id(), name));
        assert!(!is_process(std::process::id(), "steam.exe"));
        assert!(!is_process(0, name));
    }

    #[test]
    fn reads_the_wallpaper_on_screen() {
        let json = r#"{"?installdirectory":"C:/x","Ana":{"general":{"browser":{"a":[1]},"user":{"language":"default","steamlanguage":"french"},"wallpaperconfig":{"layout":0,"selectedwallpapers":{"Monitor0":{"file":"C:/s/workshop/content/431960/144/index.html"}}}},"wproperties":{"C:/s/workshop/content/431960/144/index.html":{"Monitor0":{"rate":50}}},"z":1}}"#;
        let config = Config::parse(json, "ana").unwrap();
        assert_eq!(config.file(0).and_then(workshop_id), Some(144));
        assert_eq!(config.file(1), None);
        assert_eq!(config.values(144, 0)["rate"], 50);
        assert!(config.values(144, 1).is_empty() && config.values(1, 0).is_empty());
        assert_eq!(config.language, "french");
        let json = json.replace(r#""wproperties":{"#, r#""wproperties":null,"x":{"#);
        assert!(Config::parse(&json, "Ana").is_some());
        assert_eq!(
            workshop_id("C:/me/projects/myprojects/x/project.json"),
            None
        );
    }
}
