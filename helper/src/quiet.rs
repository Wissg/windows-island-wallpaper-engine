//! Windows sometimes beeps while Wallpaper Engine loads a wallpaper. This turns
//! "System sounds" off in the volume mixer for that moment.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::S_OK;
use windows::Win32::Media::Audio::{
    DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2, IMMDeviceEnumerator,
    ISimpleAudioVolume, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::core::{Interface, Result};

/// There while the sounds are off: Windows remembers that they are, so the next
/// run has to turn them on again if this one gets killed.
const MARK: &str = "sounds-muted";
/// The beep comes up to 0.8 s after the change.
const HOLD: Duration = Duration::from_secs(1);

/// Keeps the sounds off until a moment after the last change.
pub struct Quiet {
    sounds: Vec<ISimpleAudioVolume>,
    mark: PathBuf,
    changed: Instant,
}

impl Quiet {
    /// `None` when there is nothing to turn off, also when the user did it.
    pub fn start(data: &Path) -> Option<Self> {
        let mut sounds = system_sounds().unwrap_or_default();
        sounds.retain(|s| !is_muted(s));
        let mark = data.join(MARK);
        if sounds.is_empty() || std::fs::write(&mark, "").is_err() {
            return None;
        }
        mute(&sounds, true);
        Some(Self {
            sounds,
            mark,
            changed: Instant::now(),
        })
    }

    pub fn changed(&mut self) {
        self.changed = Instant::now();
    }
}

impl Drop for Quiet {
    fn drop(&mut self) {
        std::thread::sleep(HOLD.saturating_sub(self.changed.elapsed()));
        if mute(&self.sounds, false) {
            let _ = std::fs::remove_file(&self.mark);
        }
    }
}

/// Turns on what a run that got killed left off.
pub fn restore(data: &Path) {
    let mark = data.join(MARK);
    if mark.exists() && system_sounds().is_ok_and(|sounds| mute(&sounds, false)) {
        let _ = std::fs::remove_file(mark);
    }
}

/// "System sounds" of each device that plays sound.
fn system_sounds() -> Result<Vec<ISimpleAudioVolume>> {
    let mut found = vec![];
    // SAFETY: plain COM calls; the interfaces are released when dropped.
    unsafe {
        // Fails when something else already did it, which is just as good.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = devices.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for i in 0..devices.GetCount()? {
            let manager = devices.Item(i)?.Activate(CLSCTX_ALL, None);
            // One broken device doesn't stand in the way of the others.
            let Ok(list) = manager.and_then(|m: IAudioSessionManager2| m.GetSessionEnumerator())
            else {
                continue;
            };
            for j in 0..list.GetCount()? {
                let session: IAudioSessionControl2 = list.GetSession(j)?.cast()?;
                // It says no with `S_FALSE`, which isn't an error.
                if session.IsSystemSoundsSession() == S_OK {
                    found.push(session.cast()?);
                }
            }
        }
    }
    Ok(found)
}

fn is_muted(sound: &ISimpleAudioVolume) -> bool {
    // SAFETY: plain query.
    unsafe { sound.GetMute() }.is_ok_and(|on| on.as_bool())
}

/// Whether it worked for all.
fn mute(sounds: &[ISimpleAudioVolume], on: bool) -> bool {
    let mut done = true;
    for sound in sounds {
        // SAFETY: no event context.
        done &= unsafe { sound.SetMute(on, std::ptr::null()) }.is_ok();
    }
    done
}
