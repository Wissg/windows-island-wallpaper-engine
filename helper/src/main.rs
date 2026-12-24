//! `wallpaper-island <command> --request <id> [--options <json>] [--data <dir>]`
//!
//! The island's plugin runs this for each command: it does the one thing asked
//! of it, writes `status.json` (with the request's id, so the plugin knows it's
//! done) and exits. Nothing stays in memory between commands.
#![windows_subsystem = "windows"]

mod core;
mod install;
mod library;
mod preview;
mod shuffle;
mod steam;
mod steamworks;
mod store;
mod sync;
mod thumbs;

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::json;
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CMONITORS};

use crate::core::{Command, Core, Desktop, Options, Saved};
use steam::Engine;

/// Most recent entries of the favorites and removed lists shown in the plugin.
const LIST: usize = 100;
/// Entries of the list of largest wallpapers.
const LARGEST: usize = 40;
const LOCK_TIMEOUT: Duration = Duration::from_secs(30);

struct Args {
    command: Command,
    request: String,
    options: Options,
    data: PathBuf,
    /// Pretends there are this many, for the tests.
    monitors: Option<u32>,
}

fn args() -> Option<Args> {
    let mut args = std::env::args().skip(1);
    let command = Command::parse(&args.next()?)?;
    let (mut request, mut options, mut data) = (String::new(), Options::default(), None);
    let mut monitors = None;
    while let Some(name) = args.next() {
        let value = args.next()?;
        match name.as_str() {
            "--request" => request = value,
            "--options" => options = serde_json::from_str(&value).ok()?,
            "--data" => data = Some(PathBuf::from(value)),
            "--monitors" => monitors = Some(value.parse().ok().filter(|n| *n > 0)?),
            _ => return None,
        }
    }
    let data = data.or_else(|| Some(std::env::current_exe().ok()?.parent()?.into()))?;
    Some(Args {
        command,
        request,
        options,
        data,
        monitors,
    })
}

struct Windows {
    engine: Option<Engine>,
    /// The monitors of each of the plugin's screens.
    screens: Vec<Vec<u32>>,
}

impl Windows {
    fn control(&self, command: impl Fn(&Engine) -> Result<(), steam::ControlError>) -> bool {
        self.engine.as_ref().is_some_and(|e| command(e).is_ok())
    }
}

impl Desktop for Windows {
    fn running(&self) -> bool {
        self.engine.as_ref().is_some_and(Engine::is_running)
    }
    fn open(&mut self, screen: usize, id: u64) -> bool {
        self.control(|e| e.open(id, &self.screens[screen]))
    }
    fn mute(&mut self, on: bool) -> bool {
        self.control(|e| e.mute(on))
    }
    fn hide_icons(&mut self, on: bool) -> bool {
        self.control(|e| e.hide_icons(on))
    }
    fn start_engine(&mut self) {
        if self.engine.is_some() {
            steam::start_engine();
        }
    }
    fn fullscreen(&self) -> bool {
        // SAFETY: plain query, no pointers.
        let state = unsafe { SHQueryUserNotificationState() };
        state.is_ok_and(|s| {
            [
                QUNS_BUSY,
                QUNS_RUNNING_D3D_FULL_SCREEN,
                QUNS_PRESENTATION_MODE,
            ]
            .contains(&s)
        })
    }
    fn open_page(&mut self, id: u64) {
        steam::open_item_page(id);
    }
    fn open_folder(&mut self, id: u64) -> bool {
        let engine = self.engine.as_ref();
        engine.is_some_and(|e| steam::open_folder(&e.item_dir(id)))
    }
    fn signed_in(&self) -> bool {
        steam::is_signed_in()
    }
    fn unsubscribe(&mut self, id: u64) -> Result<(), &'static str> {
        let engine = self.engine.as_ref().ok_or("steamLibrary")?;
        steamworks::Session::open(&engine.steamworks())?.unsubscribe(id)
    }
}

fn main() {
    if std::env::args().len() < 2 {
        // Someone double-clicked it.
        install::ask();
        return;
    }
    let Some(args) = args() else {
        std::process::exit(2);
    };
    let Some(_lock) = lock(&args.data) else {
        std::process::exit(3);
    };
    if run(&args).is_err() {
        std::process::exit(1);
    }
}

/// One command at a time.
fn lock(data: &Path) -> Option<File> {
    let file = File::create(data.join("lock")).ok()?;
    let start = std::time::Instant::now();
    while file.try_lock().is_err() {
        if start.elapsed() > LOCK_TIMEOUT {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Some(file)
}

fn run(args: &Args) -> std::io::Result<()> {
    let (data, options) = (&args.data, args.options.clone());
    let folder = options.folder.trim();
    let engine = steam::find_engine((!folder.is_empty()).then(|| Path::new(folder)));
    let count = args.monitors.unwrap_or_else(monitor_count);
    let screens: Vec<Vec<u32>> = match options.monitor.parse::<u32>() {
        Ok(n) if (1..=count).contains(&n) => vec![vec![n - 1]],
        _ if options.monitor == "each" => (0..count).map(|n| vec![n]).collect(),
        _ => vec![(0..count).collect()],
    };
    let mut desktop = Windows { engine, screens };

    let mut saved: Saved = store::load(data, "state.json");
    saved.fit(desktop.screens.len());
    let content = desktop.engine.as_ref().map(|e| e.content.clone());
    let current = saved.screens[saved.screen].history.current();
    let scan = content
        .as_ref()
        .and_then(|c| library::scan(c, data, current, library::SLICE));
    let library_ok = scan.is_some();
    let (library, remaining, subscribed) = match scan {
        Some(s) => (s.library, s.remaining, s.subscribed),
        None => Default::default(),
    };
    let mut core = Core {
        options,
        saved,
        favorites: store::load(data, "favorites.json"),
        removed: store::load(data, "removed.json"),
        library,
        library_ok,
        count: desktop.screens.len(),
        notice: None,
        deferred: false,
        now: now_ms(),
        rng: fastrand::Rng::new(),
    };
    if let Some(subscribed) = &subscribed {
        core.reconcile(subscribed);
    }
    if let Some(engine) = &desktop.engine {
        let time = engine.config_time().unwrap_or(0);
        for (screen, monitors) in desktop.screens.iter().enumerate() {
            if let Some(id) = engine.saved_wallpaper(monitors[0]) {
                core.observe(screen, id, time);
            }
        }
    }

    if args.command == Command::Commit {
        // If Steam hangs or this gets killed, the next start knows.
        let mut before = core.removed.clone();
        for r in &mut before {
            if r.status == core::RemovalStatus::Pending && r.deadline <= core.now {
                r.status = core::RemovalStatus::Removing;
            }
        }
        store::save(data, "removed.json", &before)?;
    }
    core.run(args.command, &mut desktop);
    if !core.options.steam_favorites {
        core.saved.steam = Default::default();
    } else if args.command == Command::Favorites {
        let dll = desktop.engine.as_ref().map(Engine::steamworks);
        let open = || steamworks::Session::open(&dll.ok_or("steamLibrary")?);
        let (now, steam) = (core.now, &mut core.saved.steam);
        // What went wrong is in the state.
        let _ = steam.sync(&mut core.favorites, now, open);
        if steam.sent {
            steam.window = desktop.engine.as_ref().and_then(Engine::window);
        }
    }

    let current = core.current().filter(|_| !core.here().external);
    if current != core.saved.preview {
        let dir = desktop.engine.as_ref().zip(current);
        let picture = dir
            .and_then(|(e, id)| library::preview_path(&e.item_dir(id)))
            .and_then(|path| preview::data_url(&path));
        store::write(data, "preview.txt", picture.unwrap_or_default().as_bytes())?;
        core.saved.preview = current.filter(|_| core.library_ok);
    }
    // While discreet, nothing else shows up in the lists either.
    let favorites = core.favorites.iter().rev();
    let favorites = favorites.filter(|f| core.is_presentable(f.id)).take(LIST);
    let favorites: Vec<_> = favorites.collect();
    let removed = core.removed.iter().rev();
    let removed = removed.filter(|r| core.is_presentable(r.id)).take(LIST);
    let removed: Vec<_> = removed.collect();
    let largest = core.largest(LARGEST);
    let shown = core.screens().iter().filter_map(|s| s.history.current());
    let listed = shown
        .chain(favorites.iter().map(|f| f.id))
        .chain(removed.iter().map(|r| r.id))
        .chain(largest.iter().map(|w| w.id))
        .collect::<Vec<_>>();
    let mut thumbs_at = core.saved.thumbs;
    let missing = if core.library_ok {
        let engine = desktop.engine.as_ref();
        let folder = |id| engine.map(|e| e.item_dir(id));
        let update = thumbs::update(data, &listed, args.command == Command::Thumbs, folder)?;
        if update.changed {
            thumbs_at = now_ms();
        }
        update.missing
    } else {
        0
    };
    let lists = json!({
        "favorites": favorites.iter().map(|f| json!({
            "id": f.id.to_string(), "title": f.title,
        })).collect::<Vec<_>>(),
        "removed": removed.iter().map(|r| json!({
            "id": r.id.to_string(), "title": r.title, "status": r.status,
        })).collect::<Vec<_>>(),
        "largest": largest.iter().map(|w| json!({
            "id": w.id.to_string(), "title": w.title, "size": w.size,
        })).collect::<Vec<_>>(),
    });
    core.saved.thumbs = thumbs_at;
    // Another command may finish before the plugin looks: name the last few.
    core.saved.requests.insert(0, args.request.clone());
    core.saved.requests.truncate(10);
    store::save(data, "state.json", &core.saved)?;
    store::save(data, "favorites.json", &core.favorites)?;
    store::save(data, "removed.json", &core.removed)?;

    let (played, total) = core.progress();
    let steam = &core.saved.steam;
    let stale_window = steam
        .window
        .is_some_and(|pid| steam::is_process(pid, steam::WINDOW));
    let signed_in = steam::is_signed_in();
    let known = current.and_then(|id| core.library.get(id));
    let status = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "requests": core.saved.requests,
        "at": now_ms(),
        "engine": match &desktop.engine {
            None => "missing",
            Some(e) if e.is_running() => "running",
            Some(_) => "stopped",
        },
        "library": {
            "ok": core.library_ok,
            "path": content.map(|c| real_path(&c)),
            "count": core.library.len(),
            "remaining": remaining,
            "size": core.library.iter().map(|w| w.size).sum::<u64>(),
        },
        "current": current.map(|id| json!({
            "id": id.to_string(),
            "title": known.map_or("", |w| &w.title),
            "kind": known.map(|w| w.kind),
            "rating": known.map(|w| w.rating),
            "size": known.map_or(0, |w| w.size),
            "favorite": core.is_favorite(id),
        })),
        "external": core.here().external,
        "paused": core.saved.paused,
        "discreet": core.saved.discreet,
        "pinned": core.here().pinned,
        "allPinned": core.all_pinned(),
        // What each screen shows; one entry when all show the same.
        "screens": core.screens().iter().map(|s| {
            let id = s.history.current().filter(|_| !s.external);
            json!({ "id": id.map(|id| id.to_string()) })
        }).collect::<Vec<_>>(),
        "screen": core.saved.screen,
        "muted": core.saved.muted,
        "iconsHidden": core.saved.icons_hidden,
        "canGoBack": core.can_go_back(),
        "played": played,
        "total": total,
        "monitors": count,
        "deferred": core.deferred,
        "notice": core.notice,
        "pending": core.pending().map(|r| json!({
            "id": r.id.to_string(), "deadline": r.deadline,
            "title": if core.is_presentable(r.id) { &r.title } else { "…" },
        })).collect::<Vec<_>>(),
        "thumbs": { "at": core.saved.thumbs, "missing": missing },
        "steam": {
            "enabled": core.options.steam_favorites,
            "open": signed_in,
            // The plugin then sends the `favorites` command.
            "due": core.options.steam_favorites && signed_in && steam.is_due(now_ms()),
            "synced": steam.synced,
            "waiting": steam.waiting(),
            "error": steam.error,
            // Wallpaper Engine's window has to be opened again to show it.
            "reopen": stale_window,
            // The plugin then sends the `commit` command.
            "retry": core.can_retry(signed_in),
        },
        "favorites": lists["favorites"],
        "removed": lists["removed"],
        "largest": lists["largest"],
    });
    store::save(data, "status.json", &status)
}

/// Where the folder really is: many people move it to another drive with a
/// link, and that drive's letter is what they need to see when it's missing.
fn real_path(path: &Path) -> String {
    for parent in path.ancestors() {
        if let Ok(target) = std::fs::read_link(parent) {
            let rest = path.strip_prefix(parent).unwrap_or(Path::new(""));
            let real = target.join(rest).to_string_lossy().into_owned();
            return real.trim_start_matches(r"\\?\").to_string();
        }
    }
    path.to_string_lossy().into_owned()
}

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_millis() as u64
}

fn monitor_count() -> u32 {
    // SAFETY: plain query, no pointers.
    unsafe { GetSystemMetrics(SM_CMONITORS) }.max(1) as u32
}
