//! JSON files next to the exe:
//!
//! * `status.json`, `preview.txt`, `thumbs.json`: what the plugin reads
//! * `state.json`, `favorites.json`, `removed.json`: what has to last
//! * `library.json`: what was read from the Workshop folder; safe to delete

use std::path::Path;

use serde::Serialize;
use serde::de::DeserializeOwned;

/// Loads a file. A damaged one is kept as `<name>.bad` instead of being
/// silently replaced by the next save.
pub fn load<T: DeserializeOwned + Default>(dir: &Path, name: &str) -> T {
    let path = dir.join(name);
    let Ok(bytes) = std::fs::read(&path) else {
        return T::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_else(|_| {
        let _ = std::fs::rename(&path, dir.join(format!("{name}.bad")));
        T::default()
    })
}

pub fn save<T: Serialize + ?Sized>(dir: &Path, name: &str, value: &T) -> std::io::Result<()> {
    write(dir, name, &serde_json::to_vec(value)?)
}

/// Writes through a temporary file, so nobody ever reads half a file.
pub fn write(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::write(&tmp, bytes)?;
    // The plugin may be reading the old one right now.
    let mut tries = 0;
    loop {
        match std::fs::rename(&tmp, dir.join(name)) {
            Err(_) if tries < 20 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            result => return result,
        }
    }
}
