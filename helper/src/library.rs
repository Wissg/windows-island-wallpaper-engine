//! The Workshop library, and the scan that fills it.
//!
//! Reading thousands of `project.json` files is slow and hard on the disk, so
//! each run only reads a slice of the new ones and caches the result. Once all
//! are known, a run that finds nothing changed doesn't list the folder at all.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{steam, store};

const CACHE: &str = "library.json";
/// New wallpapers read per run.
pub const SLICE: usize = 300;
/// Tags are bits of a `u64`. Workshop items only use a few dozen.
const MAX_TAGS: usize = 64;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Scene,
    Video,
    Web,
    Application,
}

impl Kind {
    pub const ALL: [(Kind, &str); 4] = [
        (Kind::Scene, "scene"),
        (Kind::Video, "video"),
        (Kind::Web, "web"),
        (Kind::Application, "application"),
    ];
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Rating {
    Everyone,
    Questionable,
    Mature,
}

impl Rating {
    pub const ALL: [(Rating, &str); 3] = [
        (Rating::Everyone, "everyone"),
        (Rating::Questionable, "questionable"),
        (Rating::Mature, "mature"),
    ];
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filters {
    /// By [`Kind`].
    pub kinds: [bool; 4],
    /// By [`Rating`].
    pub ratings: [bool; 3],
    /// Only wallpapers with at least one of these. Empty: any.
    pub include: Vec<String>,
    /// Never wallpapers with one of these.
    pub exclude: Vec<String>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            // Application wallpapers are arbitrary programs: opt-in.
            kinds: [true, true, true, false],
            ratings: [true; 3],
            include: vec![],
            exclude: vec![],
        }
    }
}

pub struct Wallpaper {
    pub id: u64,
    pub title: Box<str>,
    /// Bits into `Library::tags`.
    tags: u64,
    pub kind: Kind,
    pub rating: Rating,
    /// On the disk, in bytes; 0 when Steam doesn't say.
    pub size: u64,
}

#[derive(Default)]
pub struct Library {
    /// Sorted by id.
    items: Vec<Wallpaper>,
    tags: Vec<String>,
}

impl Library {
    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn get(&self, id: u64) -> Option<&Wallpaper> {
        let i = self.items.binary_search_by_key(&id, |w| w.id).ok()?;
        Some(&self.items[i])
    }

    pub fn add(&mut self, batch: Vec<Entry>) {
        self.items.reserve_exact(batch.len());
        for e in batch {
            let mut tags = 0;
            for tag in e.tags {
                let i = match self.tags.iter().position(|t| *t == tag) {
                    Some(i) => i,
                    None if self.tags.len() < MAX_TAGS => {
                        self.tags.push(tag);
                        self.tags.len() - 1
                    }
                    None => continue,
                };
                tags |= 1 << i;
            }
            self.items.push(Wallpaper {
                id: e.id,
                title: e.title.into(),
                tags,
                kind: e.kind,
                rating: e.rating,
                size: e.size,
            });
        }
        self.items.sort_unstable_by_key(|w| w.id);
        self.items.dedup_by_key(|w| w.id);
    }

    pub fn iter(&self) -> impl Iterator<Item = &Wallpaper> {
        self.items.iter()
    }

    /// Ids that pass the filters, sorted.
    pub fn filtered(&self, f: &Filters) -> Vec<u64> {
        let mask = |names: &[String]| {
            let named = self
                .tags
                .iter()
                .enumerate()
                .filter(|(_, t)| names.iter().any(|n| n.eq_ignore_ascii_case(t)));
            named.fold(0u64, |m, (i, _)| m | 1 << i)
        };
        let (include, exclude) = (mask(&f.include), mask(&f.exclude));
        self.items
            .iter()
            .filter(|w| {
                f.kinds[w.kind as usize]
                    && f.ratings[w.rating as usize]
                    && w.tags & exclude == 0
                    && (f.include.is_empty() || w.tags & include != 0)
            })
            .map(|w| w.id)
            .collect()
    }
}

/// The parts of `project.json` that matter here.
#[derive(Deserialize, Default)]
struct Project {
    title: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    contentrating: Option<String>,
    tags: Option<Vec<String>>,
    preview: Option<String>,
    file: Option<String>,
}

/// A wallpaper's `project.json`, whole or only some of it.
pub fn read_project<T: DeserializeOwned>(dir: &Path) -> Option<T> {
    let bytes = std::fs::read(dir.join("project.json")).ok()?;
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    // Some authors' files have invalid UTF-8 in the title.
    serde_json::from_str(&String::from_utf8_lossy(body)).ok()
}

/// `kind: None` remembers folders that can't be shown (presets, broken
/// projects), so they aren't read again.
#[derive(Serialize, Deserialize, Clone)]
struct Cached {
    id: u64,
    mtime: u64,
    title: String,
    kind: Option<Kind>,
    rating: Rating,
    tags: Vec<String>,
    #[serde(default)]
    size: u64,
}

#[derive(Debug)]
pub struct Entry {
    pub id: u64,
    pub title: String,
    pub kind: Kind,
    pub rating: Rating,
    pub tags: Vec<String>,
    pub size: u64,
}

/// The variant with this name; authors' tools vary in case.
fn named<T: Copy>(all: &[(T, &str)], name: Option<&str>) -> Option<T> {
    let name = name?;
    all.iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(v, _)| *v)
}

impl Cached {
    fn read(dir: &Path, id: u64, mtime: u64) -> Self {
        let p: Project = read_project(dir).unwrap_or_default();
        let title = p.title.unwrap_or_default();
        let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
        Self {
            id,
            mtime,
            title: if title.is_empty() {
                id.to_string()
            } else {
                title
            },
            kind: named(&Kind::ALL, p.kind.as_deref()),
            rating: named(&Rating::ALL, p.contentrating.as_deref()).unwrap_or(Rating::Everyone),
            tags: p.tags.unwrap_or_default(),
            size: 0,
        }
    }

    fn entry(self) -> Option<Entry> {
        Some(Entry {
            id: self.id,
            title: self.title,
            kind: self.kind?,
            rating: self.rating,
            tags: self.tags,
            size: self.size,
        })
    }
}

/// Raised when something new is cached: the folder is then listed again.
const FORMAT: u32 = 1;

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    #[serde(default)]
    format: u32,
    /// When Steam's list and the folder last changed.
    stamp: Option<(u64, u64)>,
    remaining: usize,
    items: Vec<Cached>,
}

pub struct Scan {
    pub library: Library,
    /// Wallpapers still to read, on the next runs.
    pub remaining: usize,
    /// Everything Steam lists as subscribed, when this run read that list.
    pub subscribed: Option<HashSet<u64>>,
}

fn unix_ms(meta: std::io::Result<std::fs::Metadata>) -> Option<u64> {
    let since = meta.ok()?.modified().ok()?.duration_since(UNIX_EPOCH);
    Some(since.ok()?.as_millis() as u64)
}

/// The library in `content` (`…/workshop/content/431960`), reading at most
/// `slice` new wallpapers, `current` first. `None` when the folder can't be
/// opened (its drive is gone, say): what was cached stays as it was.
pub fn scan(content: &Path, data: &Path, current: Option<u64>, slice: usize) -> Option<Scan> {
    let folder = unix_ms(std::fs::metadata(content))?;
    let list = steam::manifest_path(content).and_then(|p| unix_ms(std::fs::metadata(p)));
    let stamp = Some((folder, list.unwrap_or(0)));

    let cache: Cache = store::load(data, CACHE);
    if cache.format == FORMAT && cache.stamp == stamp && cache.remaining == 0 {
        return Some(Scan {
            library: build(cache.items),
            remaining: 0,
            subscribed: None,
        });
    }

    let entries = std::fs::read_dir(content).ok()?;
    let (subscribed, sizes) = steam::workshop_items(content);
    let mut known: HashMap<u64, Cached> = cache.items.into_iter().map(|c| (c.id, c)).collect();
    let (mut items, mut todo) = (vec![], vec![]);
    for e in entries.flatten() {
        let Some(id) = e.file_name().to_str().and_then(|s| s.parse::<u64>().ok()) else {
            continue;
        };
        // Steam often leaves the folder of an unsubscribed item behind.
        if subscribed.as_ref().is_some_and(|s| !s.contains(&id)) {
            continue;
        }
        // On Windows this comes with the folder listing, no extra reads.
        let mtime = unix_ms(e.metadata()).unwrap_or(0);
        match known.remove(&id) {
            Some(c) if c.mtime == mtime => items.push(c),
            _ => todo.push((id, mtime)),
        }
    }
    // Random order: the first minutes are already varied.
    fastrand::shuffle(&mut todo);
    if let Some(i) = todo.iter().position(|(id, _)| Some(*id) == current) {
        todo.swap(0, i);
    }
    let remaining = todo.len().saturating_sub(slice);
    todo.truncate(slice);
    for (id, mtime) in todo {
        items.push(Cached::read(&content.join(id.to_string()), id, mtime));
    }
    for item in &mut items {
        item.size = sizes.get(&item.id).copied().unwrap_or(0);
    }
    let cache = Cache {
        format: FORMAT,
        stamp,
        remaining,
        items,
    };
    let _ = store::save(data, CACHE, &cache);
    Some(Scan {
        library: build(cache.items),
        remaining,
        subscribed,
    })
}

fn build(items: Vec<Cached>) -> Library {
    let mut library = Library::default();
    library.add(items.into_iter().filter_map(Cached::entry).collect());
    library
}

/// The wallpaper's preview picture. `project.json` is downloaded content, so
/// only a plain path inside the wallpaper's own folder is accepted.
pub fn preview_path(dir: &Path) -> Option<PathBuf> {
    safe_child(dir, &read_project::<Project>(dir)?.preview?)
}

/// Whether a scene follows the mouse. When its package can't be read: maybe.
pub fn has_parallax(dir: &Path) -> bool {
    let scene = File::open(dir.join("scene.pkg")).ok().and_then(read_scene);
    let parallax = scene.map(|s| s["general"]["cameraparallax"].clone());
    parallax.is_none_or(|p| p == true || p["value"] == true)
}

/// `scene.json` out of a package: its version, then the names, places and sizes
/// of its files, then the files.
fn read_scene(file: File) -> Option<Value> {
    let mut file = BufReader::new(file);
    let number = |file: &mut BufReader<File>| {
        let mut bytes = [0; 4];
        file.read_exact(&mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    let text = |file: &mut BufReader<File>, len: u32| {
        // Longer is damage.
        let mut bytes = vec![0; Some(len).filter(|n| *n < 4096)? as usize];
        file.read_exact(&mut bytes).ok()?;
        Some(bytes)
    };
    let len = number(&mut file)?;
    text(&mut file, len)?;
    let mut found = None;
    for _ in 0..number(&mut file)? {
        let len = number(&mut file)?;
        let name = text(&mut file, len)?;
        let place = (number(&mut file)?, number(&mut file)?);
        if name == b"scene.json" {
            found = Some(place);
        }
    }
    let (at, size) = found.filter(|(_, size)| *size < 64 << 20)?;
    file.seek_relative(at.into()).ok()?;
    let mut json = vec![0; size as usize];
    file.read_exact(&mut json).ok()?;
    serde_json::from_slice(&json).ok()
}

/// The file that a wallpaper shows, like a video.
pub fn media_path(dir: &Path) -> Option<PathBuf> {
    safe_child(dir, &read_project::<Project>(dir)?.file?)
}

fn safe_child(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let plain = !name.is_empty()
        && !name.contains(':')
        && path.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then(|| dir.join(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, kind: Kind, rating: Rating, tags: &[&str]) -> Entry {
        Entry {
            id,
            title: format!("w{id}"),
            kind,
            rating,
            tags: tags.iter().map(|s| s.to_string()).collect(),
            size: 0,
        }
    }

    #[test]
    fn filters_combine() {
        let mut l = Library::default();
        l.add(vec![
            entry(3, Kind::Web, Rating::Everyone, &["Nature"]),
            entry(1, Kind::Scene, Rating::Mature, &["Anime"]),
            entry(2, Kind::Video, Rating::Questionable, &["Anime", "Game"]),
            entry(4, Kind::Application, Rating::Everyone, &[]),
        ]);
        let all = Filters::default();
        assert_eq!(l.filtered(&all), [1, 2, 3], "applications are opt-in");
        let tags = |s: &str| vec![s.to_string()];
        let mut f = all.clone();
        f.ratings[Rating::Mature as usize] = false;
        assert_eq!(l.filtered(&f), [2, 3]);
        let mut f = all.clone();
        f.include = tags("anime");
        assert_eq!(l.filtered(&f), [1, 2], "case doesn't matter");
        f.exclude = tags("Game");
        assert_eq!(l.filtered(&f), [1]);
        f.include = tags("Gone");
        assert!(l.filtered(&f).is_empty());
    }

    #[test]
    fn a_preview_can_t_leave_its_folder() {
        let dir = Path::new(r"C:\w\1");
        assert!(safe_child(dir, "preview.jpg").is_some());
        for bad in [
            "",
            r"..\x.jpg",
            r"\\evil\share\x.jpg",
            r"C:\x.jpg",
            "C:x.jpg",
            "/x.jpg",
            "a.jpg:s",
        ] {
            assert!(safe_child(dir, bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn reads_in_slices_and_keeps_the_cache_when_the_drive_is_gone() {
        let root = std::env::temp_dir().join(format!("wpi-scan-{}", std::process::id()));
        let content = root.join(r"workshop\content\431960");
        let mut acf = String::from(
            "\"WorkshopItemsInstalled\"\n{\n\"3\"\n{\n\"size\"\t\"77\"\n}\n}\n\"WorkshopItemDetails\"\n{\n",
        );
        for id in 1..=5 {
            let dir = content.join(id.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join("project.json"),
                r#"{"title":" A \n b ","type":"Scene"}"#,
            )
            .unwrap();
            // 5 is a leftover: installed, no longer subscribed.
            let by = if id == 5 { 0 } else { 9 };
            acf += &format!("\"{id}\"\n{{\n\"subscribedby\"\t\"{by}\"\n}}\n");
        }
        std::fs::write(root.join(r"workshop\appworkshop_431960.acf"), acf + "}\n").unwrap();

        let first = scan(&content, &root, Some(3), 3).unwrap();
        assert_eq!((first.library.len(), first.remaining), (3, 1));
        assert_eq!(&*first.library.get(3).unwrap().title, "A b");
        assert_eq!(first.library.get(3).unwrap().size, 77);
        let second = scan(&content, &root, None, 3).unwrap();
        assert_eq!((second.library.len(), second.remaining), (4, 0));
        assert!(second.subscribed.is_some());
        assert!(
            scan(&content, &root, None, 3).unwrap().subscribed.is_none(),
            "cached"
        );

        let away = root.join("away");
        std::fs::rename(root.join("workshop"), &away).unwrap();
        assert!(scan(&content, &root, None, 3).is_none());
        std::fs::rename(&away, root.join("workshop")).unwrap();
        assert_eq!(scan(&content, &root, None, 0).unwrap().library.len(), 4);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn reads_whether_a_scene_follows_the_mouse() {
        let dir = std::env::temp_dir().join(format!("wpi-scene-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let package = |json: &str| {
            let part = |text: &str| [&(text.len() as u32).to_le_bytes(), text.as_bytes()].concat();
            let n = |n: usize| (n as u32).to_le_bytes().to_vec();
            let first = [part("a.tex"), n(0), n(3)].concat();
            let scene = [part("scene.json"), n(3), n(json.len())].concat();
            let all = [
                part("PKGV0001"),
                n(2),
                first,
                scene,
                b"tex".into(),
                json.into(),
            ];
            std::fs::write(dir.join("scene.pkg"), all.concat()).unwrap();
            has_parallax(&dir)
        };
        assert!(package(r#"{"general":{"cameraparallax":true}}"#));
        assert!(package(r#"{"general":{"cameraparallax":{"value":true}}}"#));
        assert!(!package(r#"{"general":{"cameraparallax":false}}"#));
        assert!(!package(r#"{"general":{}}"#));
        assert!(package("damaged"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
