//! Tiny best-effort UI sounds. The clips are tiny mono PCM WAVs so playback
//! starts immediately instead of waiting for an MP3 decoder to spin up.

use crate::settings::home_dir;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

static LAST_CUE: Mutex<Option<(Sound, Instant)>> = Mutex::new(None);

/// Bumped whenever a window-level cue plays. A click that is waiting out its
/// short lead-in gives way to it, so opening a dialog sounds like one cue
/// instead of a click and a prompt playing on top of each other.
static CUE_EPOCH: AtomicU64 = AtomicU64::new(0);

/// Mirrors the Settings "UI sounds" checkbox. Every entry point checks it, so
/// muting also stops the per-press worker thread from starting.
static ENABLED: AtomicBool = AtomicBool::new(true);

pub fn set_enabled(enabled: bool) {
    ENABLED.store(enabled, Ordering::Relaxed);
}

pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// Every ordinary button and menu entry.
    Click,
    /// A button that opens an input or confirmation dialog.
    Prompt,
    /// A button that shows or hides a sidebar: the slide matches the panel
    /// animation.
    Slide,
    Success,
    Error,
    Crash,
}

impl Sound {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Click => include_bytes!("../assets/sounds/click.wav"),
            Self::Prompt => include_bytes!("../assets/sounds/prompt.wav"),
            Self::Slide => include_bytes!("../assets/sounds/slide.wav"),
            Self::Success => include_bytes!("../assets/sounds/success.wav"),
            Self::Error => include_bytes!("../assets/sounds/error.wav"),
            Self::Crash => include_bytes!("../assets/sounds/crash.wav"),
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Click => "click.wav",
            Self::Prompt => "prompt.wav",
            Self::Slide => "slide.wav",
            Self::Success => "success.wav",
            Self::Error => "error.wav",
            Self::Crash => "crash.wav",
        }
    }

    /// How important a cue is when two land almost together. A higher cue may
    /// replace a lower one; a lower cue gives way. This keeps a click from
    /// playing on top of the prompt or slide it triggered.
    fn priority(self) -> u8 {
        match self {
            Self::Prompt => 2,
            Self::Slide => 1,
            _ => 0,
        }
    }
}

/// Write the clips before the first cue so the first sound is as instant as
/// the rest.
pub fn preload() {
    for sound in [
        Sound::Click,
        Sound::Prompt,
        Sound::Slide,
        Sound::Success,
        Sound::Error,
        Sound::Crash,
    ] {
        let _ = refresh(sound);
    }
}

/// Startup-only cache check. A new clip can have the same length as the old
/// one (a volume change, for example), so this compares the content and not
/// just the byte count.
fn refresh(sound: Sound) -> Result<PathBuf, std::io::Error> {
    let dir = home_dir().join(".cache/kodemo/sounds");
    fs::create_dir_all(&dir)?;
    let path = dir.join(sound.name());
    if fs::read(&path).map(|old| old != sound.bytes()).unwrap_or(true) {
        fs::write(&path, sound.bytes())?;
    }
    Ok(path)
}

/// A plain button press. The short lead-in lets a prompt that the same press
/// opens take over the cue.
pub fn click() {
    if !enabled() {
        return;
    }
    let epoch = CUE_EPOCH.load(Ordering::Relaxed);
    let _ = thread::Builder::new()
        .name("kodemo-sound-click".to_owned())
        .spawn(move || {
            thread::sleep(Duration::from_millis(45));
            if CUE_EPOCH.load(Ordering::Relaxed) == epoch {
                play(Sound::Click);
            }
        });
}

/// A button that opens an input or confirmation dialog: play it now and
/// silence the click cue that came with the same press.
pub fn prompt() {
    CUE_EPOCH.fetch_add(1, Ordering::Relaxed);
    play(Sound::Prompt);
}

/// A button that toggles a sidebar (or the Ctrl+B shortcut). It plays at once,
/// so a click cue that came with the same press is cancelled by the epoch
/// bump instead of playing over it.
pub fn slide() {
    CUE_EPOCH.fetch_add(1, Ordering::Relaxed);
    play(Sound::Slide);
}

pub fn play(sound: Sound) {
    if !enabled() {
        return;
    }
    // Overlapping player processes were the source of the audible crack when
    // an error and a success cue landed together. Debounce identical cues and
    // serialize the short spawn window across all cue types.
    let now = Instant::now();
    let Ok(mut last) = LAST_CUE.lock() else {
        return;
    };
    // Drop any cue that lands almost on top of another one. Two players
    // started together can crackle even when the sounds differ, so the gate
    // is global rather than per-sound. A prompt cue is the important one and
    // is allowed to replace a click that arrived in the same frame.
    let too_soon = last.is_some_and(|(previous, at)| {
        now.duration_since(at) < Duration::from_millis(55)
            && sound.priority() <= previous.priority()
    });
    if too_soon {
        return;
    }
    *last = Some((sound, now));
    drop(last);
    // Probing the audio players can wait a short moment for one that cannot
    // reach the sound server, so it runs off the UI thread: a button press
    // never blocks on the player start-up.
    let _ = thread::Builder::new()
        .name("kodemo-sound-play".to_owned())
        .spawn(move || {
            let Ok(path) = materialize(sound) else {
                return;
            };
            play_file(&path);
        });
}

fn play_file(path: &Path) {
    // pw-play/paplay/aplay start in a few milliseconds for PCM and request a
    // small device latency. The decoder players stay as a last resort.
    let players: &[(&str, &[&str])] = &[
        ("pw-play", &["--latency", "15ms"]),
        ("paplay", &["--latency-msec=15"]),
        ("aplay", &["-q", "-B", "40000"]),
        ("mpv", &["--no-video", "--really-quiet", "--no-terminal"]),
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
    ];
    for (program, args) in players {
        let mut command = Command::new(program);
        command
            .args(*args)
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        apply_audio_env(&mut command);
        let Ok(mut child) = command.spawn() else {
            continue;
        };
        // A player that cannot find or open the sound server exits within a
        // few milliseconds. If the process is still running after this short
        // window it is really playing the clip; move it to a reaper thread so
        // no zombie stays behind. A quick failure falls through to the next
        // player, which is what makes the setup-done cue audible even when
        // `pw-play` exists but PipeWire is not the active sound server.
        let started = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if status.success() {
                        return;
                    }
                    break;
                }
                Ok(None) => {
                    if started.elapsed() >= Duration::from_millis(140) {
                        let _ = thread::Builder::new()
                            .name("kodemo-sound-reap".to_owned())
                            .spawn(move || {
                                let _ = child.wait();
                            });
                        return;
                    }
                    thread::sleep(Duration::from_millis(8));
                }
                Err(_) => break,
            }
        }
    }
}

/// Give player processes the per-user session paths when Kodemo was started
/// from a launcher that dropped them (the package post-install step switches
/// users with only DISPLAY set). Existing values always win.
fn apply_audio_env(command: &mut Command) {
    #[cfg(target_os = "linux")]
    {
        let uid = unsafe { libc::geteuid() };
        let runtime = PathBuf::from(format!("/run/user/{uid}"));
        if std::env::var_os("XDG_RUNTIME_DIR").is_none() && runtime.is_dir() {
            command.env("XDG_RUNTIME_DIR", &runtime);
        }
        let pulse = runtime.join("pulse/native");
        if std::env::var_os("PULSE_SERVER").is_none() && pulse.exists() {
            command.env("PULSE_SERVER", format!("unix:{}", pulse.display()));
        }
        let bus = runtime.join("bus");
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() && bus.exists() {
            command.env(
                "DBUS_SESSION_BUS_ADDRESS",
                format!("unix:path={}", bus.display()),
            );
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = command;
}

fn materialize(sound: Sound) -> Result<PathBuf, std::io::Error> {
    let dir = home_dir().join(".cache/kodemo/sounds");
    fs::create_dir_all(&dir)?;
    let path = dir.join(sound.name());
    if fs::metadata(&path).map(|meta| meta.len()).unwrap_or(0) != sound.bytes().len() as u64 {
        fs::write(&path, sound.bytes())?;
    }
    Ok(path)
}
