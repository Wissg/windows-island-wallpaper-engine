//! The real exe against a made-up Steam folder and a stand-in for Wallpaper
//! Engine. The real Wallpaper Engine and Steam are never touched.

use std::path::{Path, PathBuf};
use std::process::{Child, Command};

use serde_json::Value;

struct World {
    root: PathBuf,
    engine: Child,
    requests: u32,
    monitor: &'static str,
}

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("wpi-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let engine = root.join(r"steamapps\common\wallpaper_engine");
        std::fs::create_dir_all(&engine).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        for id in 101..=106 {
            let dir = root.join(format!(r"steamapps\workshop\content\431960\{id}"));
            std::fs::create_dir_all(&dir).unwrap();
            let json = format!(r#"{{"title":"Paper {id}","type":"scene"}}"#);
            std::fs::write(dir.join("project.json"), json).unwrap();
        }
        let exe = Path::new(env!("CARGO_BIN_EXE_wallpaper-island"));
        let fake = exe.with_file_name("examples").join("fake_engine.exe");
        std::fs::copy(fake, engine.join("wallpaper64.exe")).unwrap();
        let engine = Command::new(engine.join("wallpaper64.exe"))
            .spawn()
            .unwrap();
        Self {
            root,
            engine,
            requests: 0,
            monitor: "1",
        }
    }

    fn run(&mut self, command: &str) -> Value {
        self.requests += 1;
        let request = format!("r{}", self.requests);
        let options = serde_json::json!({
            "folder": self.root, "monitor": self.monitor, "fullscreen": false,
            "unsubscribe": "silent", "undo": 5, "interval": 5,
        });
        let data = self.root.join("data");
        let status = Command::new(env!("CARGO_BIN_EXE_wallpaper-island"))
            .args([command, "--request", &request])
            .args(["--options", &options.to_string()])
            .args(["--monitors", "2"])
            .arg("--data")
            .arg(&data)
            .status()
            .unwrap();
        assert!(status.success());
        let text = std::fs::read_to_string(data.join("status.json")).unwrap();
        let status: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(status["requests"][0], request.as_str());
        status
    }

    fn calls(&self) -> Vec<String> {
        let path = r"steamapps\common\wallpaper_engine\calls.txt";
        let text = std::fs::read_to_string(self.root.join(path)).unwrap_or_default();
        text.lines().map(String::from).collect()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.engine.kill();
        let _ = self.engine.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

#[test]
fn drives_wallpaper_engine_and_keeps_its_state() {
    let mut w = World::new("drive");
    let s = w.run("start");
    assert_eq!(
        (&s["engine"], &s["library"]["count"]),
        (&"running".into(), &6.into())
    );

    let s = w.run("skip");
    let id = s["current"]["id"].as_str().unwrap().to_string();
    assert_eq!(s["current"]["title"], format!("Paper {id}"));
    let calls = w.calls();
    assert!(
        calls[0].starts_with("-control openWallpaper -file "),
        "{calls:?}"
    );
    assert!(calls[0].ends_with(&format!(r"{id}\project.json -monitor 0")));

    assert_eq!(w.run("favorite")["current"]["favorite"], true);
    assert_eq!(w.run("mute")["muted"], true);
    assert_eq!(w.run("icons")["iconsHidden"], true);
    assert_eq!(w.run("pause")["paused"], true);
    let before = w.calls().len();
    assert_eq!(w.run("next")["current"]["id"], id.as_str(), "paused");
    assert_eq!(w.calls().len(), before);
    assert_eq!(w.calls()[1..], ["-control mute", "-control hideIcons"]);
}

#[test]
fn unsubscribes_only_after_the_undo_time() {
    let mut w = World::new("undo");
    let id = w.run("skip")["current"]["id"].clone();
    let s = w.run("unsubscribe");
    assert_eq!(s["pending"][0]["id"], id);
    assert_ne!(s["current"]["id"], id);
    assert_eq!(w.run("commit")["pending"][0]["id"], id, "too soon");
    let s = w.run("undo");
    assert_eq!(s["current"]["id"], id);
    assert_eq!(s["removed"].as_array().unwrap().len(), 0);

    std::thread::sleep(std::time::Duration::from_millis(1600));
    w.run("unsubscribe");
    std::thread::sleep(std::time::Duration::from_millis(5100));
    let s = w.run("commit");
    // The made-up folder has no Steam library: it fails, and says so.
    assert_eq!(s["notice"]["key"], "steamLibrary");
    assert_eq!(s["removed"][0]["status"], "failed");
}

#[test]
fn a_workshop_folder_on_a_missing_drive_is_reported_and_nothing_is_lost() {
    let mut w = World::new("drive-gone");
    w.run("skip");
    let fav = w.run("favorite")["favorites"][0]["id"].clone();
    let workshop = w.root.join(r"steamapps\workshop");
    std::fs::rename(&workshop, w.root.join("unplugged")).unwrap();
    let s = w.run("skip");
    assert_eq!(s["library"]["ok"], false);
    assert_eq!(s["notice"]["key"], "libraryMissing");
    assert_eq!(s["favorites"][0]["id"], fav);
    std::fs::rename(w.root.join("unplugged"), &workshop).unwrap();
    let s = w.run("skip");
    assert_eq!(
        (&s["library"]["ok"], &s["library"]["count"]),
        (&true.into(), &6.into())
    );
}

#[test]
fn favorites_that_can_t_reach_steam_wait_and_lists_get_pictures() {
    let mut w = World::new("steam");
    let id = w.run("skip")["current"]["id"].as_str().unwrap().to_string();
    let dir = w.root.join(r"steamapps\workshop\content\431960").join(&id);
    let icon = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/preview.png");
    std::fs::copy(icon, dir.join("preview.png")).unwrap();
    let json = r#"{"title":"P","type":"scene","preview":"preview.png"}"#;
    std::fs::write(dir.join("project.json"), json).unwrap();
    let s = w.run("favorite");
    assert_eq!(s["steam"]["waiting"], 1);
    assert_ne!(s["thumbs"]["missing"], 0);
    assert_eq!(w.run("thumbs")["thumbs"]["missing"], 0);
    let thumbs = std::fs::read_to_string(w.root.join(r"data\thumbs.json")).unwrap();
    let thumbs: Value = serde_json::from_str(&thumbs).unwrap();
    let url = thumbs[id.as_str()].as_str().unwrap();
    assert!(url.starts_with("data:image/jpeg;base64,"), "{url}");

    // The made-up folder has no Steam library.
    let s = w.run("favorites");
    assert_eq!(s["steam"]["error"], "steamLibrary");
    assert_eq!(
        (&s["steam"]["waiting"], &s["steam"]["due"]),
        (&1.into(), &false.into())
    );
    assert_eq!(s["favorites"][0]["id"], id.as_str());
}

#[test]
fn two_monitors_get_a_wallpaper_each() {
    let mut w = World::new("two");
    w.monitor = "each";
    let s = w.run("next");
    assert_eq!(s["monitors"], 2);
    let shown = [0, 1].map(|i| s["screens"][i]["id"].as_str().unwrap().to_string());
    assert_ne!(shown[0], shown[1]);
    let calls = w.calls();
    for (i, id) in shown.iter().enumerate() {
        let end = format!(r"{id}\project.json -monitor {i}");
        assert!(calls[i].ends_with(&end), "{calls:?}");
    }
    let s = w.run("screen:1");
    assert_eq!(s["current"]["id"], shown[1].as_str());
    let s = w.run("skip");
    assert_eq!(s["screens"][0]["id"], shown[0].as_str());
    assert_ne!(s["screens"][1]["id"], shown[1].as_str());
}

#[test]
fn a_stopped_engine_gets_no_commands() {
    let mut w = World::new("stopped");
    w.engine.kill().unwrap();
    w.engine.wait().unwrap();
    let s = w.run("next");
    assert_eq!(s["engine"], "stopped");
    assert_eq!(w.run("mute")["notice"]["key"], "engineStopped");
    assert!(w.calls().is_empty());
}
