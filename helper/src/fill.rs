//! Copies the rest of a video while it already plays.
//!
//! The island starts no command while `wallpaper-island.exe` runs, and this can
//! take a minute. So it is a process with another name: a copy of the same
//! program in the data folder. A mark next to the copy holds its process
//! id: it stops when the mark is gone or names another one.

use std::fs::File;
use std::os::windows::io::AsHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_MODE_BACKGROUND_BEGIN,
    PROCESS_MODE_BACKGROUND_END, SetPriorityClass,
};

use crate::mp4::{Copier, Movie, STEP};
use crate::steam;

const NAME: &str = "wallpaper-fill.exe";
/// With this many seconds in hand, the disk is for everyone else first.
const EASY: f64 = 15.0;

pub fn mark(copy: &Path) -> PathBuf {
    copy.with_extension("part")
}

/// Whether a copy will never be finished: its process was killed.
pub fn is_broken(copy: &Path) -> bool {
    let mark = mark(copy);
    let Ok(pid) = std::fs::read_to_string(&mark) else {
        return false;
    };
    let runs = pid.parse().is_ok_and(|pid| steam::is_process(pid, NAME));
    // It may have finished in the meantime.
    !runs && mark.exists()
}

/// Goes on with the copy that starts at `ms`, of which `done` pieces are there.
/// The caller has to have the data folder's lock.
///
/// `open` is the copy, and becomes the standard input: nobody can open it for
/// writing anymore once Wallpaper Engine plays it.
pub fn start(
    data: &Path,
    (from, to): (&Path, &Path),
    open: File,
    ms: u64,
    done: usize,
) -> std::io::Result<()> {
    let (exe, own) = (data.join(NAME), std::env::current_exe()?);
    // Not a link: that would keep the program from being updated meanwhile.
    let program = std::fs::read(own)?;
    if std::fs::read(&exe).ok().as_ref() != Some(&program) {
        std::fs::write(&exe, program)?;
    }
    let mut child = Command::new(&exe)
        .arg("fill")
        .args([from, to])
        .args([ms.to_string(), done.to_string()])
        .stdin(open)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(BELOW_NORMAL_PRIORITY_CLASS.0)
        .spawn()?;
    let marked = std::fs::write(mark(to), child.id().to_string());
    if marked.is_err() {
        let _ = child.kill();
    }
    marked
}

/// The process itself; its arguments after `fill`.
pub fn run(args: &[String]) -> Option<()> {
    let [from, to, ms, done] = args else {
        return None;
    };
    let (from, to) = (Path::new(from), Path::new(to));
    let (mark, own) = (mark(to), std::process::id().to_string());
    let wanted = || std::fs::read_to_string(&mark).is_ok_and(|pid| pid == own);
    let start = Movie::read(from)?.start_at(ms.parse().ok()?);
    let copy = std::io::stdin().as_handle().try_clone_to_owned().ok()?;
    let copy = File::from(copy);
    let mut copier = Copier::new(&start, from, copy, done.parse().ok()?).ok()?;
    // The mark is written once this runs.
    for _ in 0..100 {
        if wanted() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let pace = start.pace as f64;
    let (begin, mut done, mut easy) = (Instant::now(), 0.0, false);
    while !copier.is_done() {
        if !wanted() {
            return Some(());
        }
        done += copier.copy(STEP).ok()? as f64;
        // It can play twice as fast at most.
        let ahead = done - begin.elapsed().as_secs_f64() * pace * 2.0;
        if easy != (ahead > EASY * pace) {
            easy = !easy;
            let mode = match easy {
                true => PROCESS_MODE_BACKGROUND_BEGIN,
                false => PROCESS_MODE_BACKGROUND_END,
            };
            // SAFETY: about this process only.
            let _ = unsafe { SetPriorityClass(GetCurrentProcess(), mode) };
        }
    }
    drop(copier);
    if wanted() {
        let _ = std::fs::remove_file(mark);
    }
    Some(())
}
