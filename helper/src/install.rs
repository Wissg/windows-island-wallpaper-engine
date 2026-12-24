//! Double-clicking the program installs or updates it.

use std::path::{Path, PathBuf};

use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_YESNO, MESSAGEBOX_RESULT,
    MESSAGEBOX_STYLE, MessageBoxW,
};
use windows::core::{HSTRING, w};

const NAME: &str = "wallpaper-island.exe";

pub fn ask() {
    let folder = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("WallpaperIsland"));
    let (Some(folder), Ok(exe)) = (folder, std::env::current_exe()) else {
        return;
    };
    if is_in(&exe, &folder) {
        say(
            "The helper is installed. There is nothing to open here: the Wallpaper Engine plugin of Island for Windows runs it.",
            MB_ICONINFORMATION,
        );
        return;
    }
    let question = format!(
        "Install the helper of the Wallpaper Engine plugin for Island for Windows (version {})?\n\nIt will be copied to {}",
        env!("CARGO_PKG_VERSION"),
        folder.display()
    );
    if say(&question, MB_YESNO | MB_ICONQUESTION) != IDYES {
        return;
    }
    match copy(&exe, &folder) {
        Ok(()) => say(
            "Done. You can delete the file you downloaded.",
            MB_ICONINFORMATION,
        ),
        Err(e) => say(
            &format!("It couldn't be copied. Try again in a moment.\n\n{e}"),
            MB_ICONERROR,
        ),
    };
}

fn say(text: &str, style: MESSAGEBOX_STYLE) -> MESSAGEBOX_RESULT {
    // SAFETY: the strings outlive the call.
    unsafe { MessageBoxW(None, &HSTRING::from(text), w!("Wallpaper Island"), style) }
}

fn is_in(exe: &Path, folder: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    real(folder).is_some_and(|folder| exe.parent().and_then(real) == Some(folder))
}

/// Through a temporary file, so a failed update leaves the old one working.
fn copy(exe: &Path, folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    let new = folder.join(format!("{NAME}.new"));
    std::fs::copy(exe, &new)?;
    // The plugin may be running the old one for a moment.
    let mut tries = 0;
    loop {
        match std::fs::rename(&new, folder.join(NAME)) {
            Err(_) if tries < 30 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            result => return result,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installs_and_updates_a_copy() {
        let root = std::env::temp_dir().join(format!("wpi-install-{}", std::process::id()));
        let folder = root.join("WallpaperIsland");
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("wallpaper-island (1).exe");
        for text in ["one", "two"] {
            std::fs::write(&exe, text).unwrap();
            copy(&exe, &folder).unwrap();
            assert_eq!(std::fs::read_to_string(folder.join(NAME)).unwrap(), text);
        }
        assert!(is_in(&folder.join(NAME), &folder) && !is_in(&exe, &folder));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
