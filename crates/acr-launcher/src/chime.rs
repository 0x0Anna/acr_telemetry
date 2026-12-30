//! Short tones for "started", "stopped" and "failed", because the launcher
//! can't be seen while driving. The tones are computed and played by Windows
//! itself (`PlaySound`), so there are no sound files and no audio library. Like
//! the other sounds, they are Windows-only.

use std::sync::atomic::{AtomicBool, Ordering};

use crate::status_pill::Update;

static MUTED: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_muted(muted: bool) {
    MUTED.store(muted, Ordering::Relaxed);
}

/// Which tool a tone is about; each has its own pitch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tool {
    Recording,
    TrackMatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chime {
    Started(Tool),
    Stopped(Tool),
    Failed,
}

impl Chime {
    /// Two notes in Hz: rising for a start, falling for a stop.
    #[cfg(any(windows, test))]
    fn notes(self) -> [f32; 2] {
        match self {
            Chime::Started(Tool::Recording) => [660.0, 990.0],
            Chime::Stopped(Tool::Recording) => [990.0, 660.0],
            Chime::Started(Tool::TrackMatch) => [440.0, 587.0],
            Chime::Stopped(Tool::TrackMatch) => [587.0, 440.0],
            Chime::Failed => [220.0, 220.0],
        }
    }

    /// Play without waiting for the end.
    pub(crate) fn play(self) {
        if !MUTED.load(Ordering::Relaxed) {
            #[cfg(windows)]
            std::thread::spawn(move || play_wav(&wav(self.notes())));
        }
    }
}

/// Decides the tones of one run of a tool from its status updates.
pub(crate) struct RunChime {
    tool: Tool,
    started: bool,
}

impl RunChime {
    pub(crate) fn new(tool: Tool) -> Self {
        Self { tool, started: false }
    }

    /// `Started` once, when the tool is up rather than only launched.
    pub(crate) fn observe(&mut self, update: &Update) -> Option<Chime> {
        let up = update
            .pill
            .as_deref()
            .is_some_and(|pill| !matches!(pill, "Starting…" | "Stopping…" | "Stopped" | "Failed"));
        if self.started || !up {
            return None;
        }
        self.started = true;
        Some(Chime::Started(self.tool))
    }

    pub(crate) fn exited(&self, code: Option<i32>) -> Chime {
        if code == Some(0) { Chime::Stopped(self.tool) } else { Chime::Failed }
    }
}

/// The notes as a 16-bit mono WAV file.
#[cfg(any(windows, test))]
fn wav(notes: [f32; 2]) -> Vec<u8> {
    const RATE: u32 = 44_100;
    const NOTE: u32 = RATE / 10;
    const FADE: u32 = RATE / 200; // no click at the edges
    const GAIN: f32 = 0.25;

    let bytes = 2 * NOTE * notes.len() as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes()); // PCM
    out.extend(1u16.to_le_bytes()); // mono
    out.extend(RATE.to_le_bytes());
    out.extend((2 * RATE).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    for hz in notes {
        for i in 0..NOTE {
            let fade = (i.min(NOTE - 1 - i) as f32 / FADE as f32).min(1.0);
            let wave = (std::f32::consts::TAU * hz * i as f32 / RATE as f32).sin();
            out.extend(((wave * fade * GAIN * f32::from(i16::MAX)) as i16).to_le_bytes());
        }
    }
    out
}

/// Returns when the sound has ended, so `wav` outlives the playback. One at a
/// time: `PlaySound` would cut off the previous one.
#[cfg(windows)]
fn play_wav(wav: &[u8]) {
    use winapi::um::playsoundapi::{PlaySoundW, SND_MEMORY, SND_NODEFAULT};

    static PLAYING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one_at_a_time = PLAYING.lock();
    // SAFETY: with SND_MEMORY the pointer is to a WAV file in memory, which is
    // only read during this call because SND_ASYNC is not set.
    let played = unsafe {
        PlaySoundW(wav.as_ptr().cast(), std::ptr::null_mut(), SND_MEMORY | SND_NODEFAULT)
    };
    if played == 0 {
        crate::process::log_err("chime: Windows could not play the sound");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pill(text: &str) -> Update {
        Update::pill(text).unwrap()
    }

    #[test]
    fn a_run_chimes_once_when_up_and_once_at_the_end() {
        let mut run = RunChime::new(Tool::Recording);
        assert_eq!(run.observe(&Update::default()), None);
        assert_eq!(run.observe(&pill("Starting…")), None);
        assert_eq!(run.observe(&pill("Connected")), Some(Chime::Started(Tool::Recording)));
        assert_eq!(run.observe(&pill("Recording · Alsace")), None);
        assert_eq!(run.observe(&pill("Stopping…")), None);
        assert_eq!(run.exited(Some(0)), Chime::Stopped(Tool::Recording));
    }

    #[test]
    fn a_failed_start_does_not_sound_like_a_success() {
        let mut run = RunChime::new(Tool::TrackMatch);
        assert_eq!(run.observe(&pill("Starting…")), None);
        assert_eq!(run.observe(&pill("Failed")), None);
        assert_eq!(run.exited(Some(1)), Chime::Failed);
        assert_eq!(run.exited(None), Chime::Failed);
    }

    #[test]
    fn the_wav_header_matches_its_data() {
        let wav = wav(Chime::Failed.notes());
        let u32_at = |i: usize| u32::from_le_bytes(wav[i..i + 4].try_into().unwrap()) as usize;
        assert_eq!((u32_at(4), u32_at(40)), (wav.len() - 8, wav.len() - 44));
        assert!(wav[44..].iter().any(|b| *b != 0));
    }
}
