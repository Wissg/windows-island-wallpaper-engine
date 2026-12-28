# Wallpaper Engine for Island for Windows

A plugin for [Island for Windows](https://github.com/HeyyCzer/windows-island) that rotates your Wallpaper Engine Workshop subscriptions.

- **Timer**: a new wallpaper every 1 to 120 minutes (5 by default), with a countdown, pause, next and previous.
- **Shuffle without repeats**: everything plays once before anything comes back, also across restarts.
- **Favorites**: play everything, only favorites, or everything with favorites more often. They are the same ones as in Wallpaper Engine.
- **Go to any moment of a video**, like in a video player.
- **Settings**: change the wallpaper's own settings (colors, speed, clock…) without opening Wallpaper Engine.
- **Keep** a wallpaper on screen, **mute** wallpapers, **hide desktop icons**, **open its folder** in File Explorer.
- **Unsubscribe** with an undo. A removed wallpaper never plays again.
- **Discreet mode**: one press, and only wallpapers rated Everyone show up, on screen and in the lists.
- **Several monitors**: the same wallpaper on all, or a different one on each.
- **Disk space**: your largest wallpapers, to unsubscribe from.
- **Filters**: type, age rating, tags, monitor.
- **Shortcuts** for every action, all changeable in the island's settings.
- Waits while a fullscreen app is open.

## How it works

Plugins run in a sandbox and can't send commands to a program that is already open. So there are two parts:

| Part | What it does |
|---|---|
| The plugin (`plugins/wallpaper-engine`) | The panel, the timer, the settings, the shortcuts |
| The helper (`helper`, a small Rust program) | Picks the next wallpaper and tells Wallpaper Engine, through its [official command line](https://help.wallpaperengine.io/en/functionality/cli.html) |

The helper **doesn't stay open**. The island starts it for each command and it exits right after, so nothing sits in memory between two wallpapers. New wallpapers are read 300 at a time, to go easy on the disk.

## Install

You need Island for Windows 0.8 or newer, and Wallpaper Engine from Steam.

1. **The helper.** Download [`wallpaper-island.exe`](https://github.com/Wissg/windows-island-wallpaper-engine/releases/latest/download/wallpaper-island.exe), open it and choose Yes. It copies itself to `%LOCALAPPDATA%\WallpaperIsland`. It isn't signed, so Windows may ask for a confirmation. To update it, do the same again: the panel says when.
2. **The plugin.** In the island: Settings → Plugins → Sources, add `Wissg/windows-island-wallpaper-engine`, then install **Wallpaper Engine**.
3. Open the island, then the launcher (grid button) → **Wallpapers**.

To remove it, remove the plugin in the island and delete `%LOCALAPPDATA%\WallpaperIsland`, which also holds your favorites.

## Default shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Alt+→` / `Ctrl+Alt+←` | Next / previous |
| `Ctrl+Alt+P` | Pause or resume |
| `Ctrl+Alt+Shift+F` | Favorite |
| `Ctrl+Alt+Shift+D` | Discreet mode |
| `Ctrl+Alt+Backspace` | Unsubscribe |

Keep, folder, mute, icons and undo have none until you pick one.

## Good to know

- **Unsubscribing** happens once the undo time is over, without opening anything: the helper asks your running Steam, the way Wallpaper Engine does, through the Steamworks library that comes with it. It needs no password or API key. Meanwhile, Steam shows Wallpaper Engine as running for a second. If Steam is closed, it waits until it's open. To confirm each one on its Steam page instead, change "When I unsubscribe".
- **Favorites** are shared with your Steam account, where Wallpaper Engine keeps its own: a star here shows up there, and the other way around. This goes through the same library, right after you change one here and once an hour, while Steam is open; each time, Steam shows Wallpaper Engine as running for a moment. Wallpaper Engine's window only reads them when it opens: if it was already open, close it and open it again. The first time, both sides get everything. Depending on your Steam privacy settings, others may see your favorites on your profile. Turn it off with "Share favorites with Steam".
- **Discreet mode** goes by the age rating that authors give their own wallpapers, so a wrong one can slip through.
- **A wallpaper on each monitor.** The panel shows a round picture per monitor when there are several: pick the one that the buttons and shortcuts are about. The timer changes them all.
- **Disk space** uses the sizes that Steam keeps. After an unsubscribe, Steam frees the space itself, sometimes only later.
- **Silent changes.** Windows sometimes beeps while Wallpaper Engine loads a wallpaper, mostly when you change quickly. "Silent changes" turns off "System sounds" in the volume mixer for about a second each time; a notification at that very moment is silent too. It's off by default.
- **Undo** lasts 5 to 10 seconds with the panel open. With the island closed it can last up to 30 seconds: that's the island's shortest timer.
- **Going to a moment of a video.** Wallpaper Engine has no command for it, so the helper gives it a copy of the MP4 that starts there and then goes on from the beginning. Nothing is encoded again, and the copy is removed once another wallpaper plays. It takes about a second, longer for a large video on a hard drive. Not above 2 GB, and only for MP4. Where the video is now is worked out from the clock: when Wallpaper Engine pauses it, for a fullscreen app for example, the bar runs ahead until you pick a moment again.
- **Settings** changed here are kept by the plugin and applied each time the wallpaper comes up. Wallpaper Engine's window doesn't show them, and a later change made there wins. Wallpaper Engine can't flip or filter videos this way, so these two are missing for them.
- **Pausing or muting during games.** The plugin only holds back the next switch. Wallpaper Engine does the rest itself: Settings → Performance → "Other application fullscreen".
- **Wallpapers on another drive.** When the drive isn't there, the plugin says so, stops the countdown and looks again every 2 minutes. Favorites and progress are kept.
- **Application wallpapers** are programs made by strangers: they're off by default.
- **After a shortcut** the island opens the panel for a moment to say what it did, with "Undo" after an unsubscribe. The one-line alerts of earlier versions will come back once the island offers them to plugins in the new format.
- The countdown is in the panel, not in the closed island: ticking there would keep the plugin awake all the time.

## Permissions

| Permission | Why |
|---|---|
| Run `wallpaper-island.exe` | The helper |
| Read its `status.json`, `preview.txt` and `thumbs.json` | What it answers, and the wallpapers' pictures |
| Open links | The "Get the helper" button |

## Development

```powershell
cd helper
cargo test                  # never touches the real Steam or Wallpaper Engine
cargo build --release
```

The background part (timer, shortcuts) is a WebAssembly component in Rust, the format that the island's SDK keeps from version 2.0 on. After changing it, build it into the plugin:

```powershell
rustup target add wasm32-wasip2   # once
cd backend
cargo test
cargo build --release --target wasm32-wasip2
copy target/wasm32-wasip2/release/wallpaper_backend.wasm ../plugins/wallpaper-engine/backend.wasm
```

`backend/wit/plugin.wit` is a copy of the island's own. `node --test "test/*.test.mjs"` tests the panel's code. To try the plugin without publishing it, run `install.cmd`, then in the island: Settings → Plugins → Developer mode → Choose…, and pick `plugins/wallpaper-engine/plugin.json`.

After changing the plugin, raise `version` in `plugin.json` and rebuild the index with the CLI from the windows-island repository:

```powershell
node ../windows-island/packages/plugin-sdk/cli.mjs index .
```

## License

[GPL-3.0-or-later](LICENSE), like Island for Windows. Not affiliated with Wallpaper Engine or Valve.
