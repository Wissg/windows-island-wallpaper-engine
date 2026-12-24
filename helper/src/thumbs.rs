//! `thumbs.json`: small pictures for the plugin's lists, by wallpaper id. `""`
//! stands for a wallpaper without a usable picture.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::{library, preview, store};

const FILE: &str = "thumbs.json";
/// Reading previews takes time and disk: only so long per run.
const BUDGET: Duration = Duration::from_millis(700);

pub struct Update {
    pub changed: bool,
    /// Pictures left for the next runs.
    pub missing: usize,
}

/// With `make`, makes the missing pictures of `ids` and drops those of other
/// wallpapers. Without it, only counts them.
pub fn update(
    data: &Path,
    ids: &[u64],
    make: bool,
    folder: impl Fn(u64) -> Option<PathBuf>,
) -> std::io::Result<Update> {
    let mut thumbs: BTreeMap<u64, String> = store::load(data, FILE);
    let before = thumbs.len();
    if make {
        thumbs.retain(|id, _| ids.contains(id));
    }
    let mut changed = thumbs.len() != before;
    let (start, mut missing) = (Instant::now(), 0);
    let ids: BTreeSet<&u64> = ids.iter().collect();
    for id in ids {
        if thumbs.contains_key(id) {
            continue;
        }
        // Not installed (yet): nothing to read, and nothing to remember.
        let Some(dir) = folder(*id).filter(|dir| dir.is_dir()) else {
            continue;
        };
        if !make || start.elapsed() > BUDGET {
            missing += 1;
            continue;
        }
        let picture = library::preview_path(&dir).and_then(|path| preview::thumbnail(&path));
        thumbs.insert(*id, picture.unwrap_or_default());
        changed = true;
    }
    if changed {
        store::save(data, FILE, &thumbs)?;
    }
    Ok(Update { changed, missing })
}
