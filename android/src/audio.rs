//! Sound through AAudio, from ruffle-android's backend (MIT/Apache,
//! https://github.com/ruffle-rs/ruffle-android `src/audio.rs`): Ruffle's mixer fills an AAudio
//! stream from its callback. Failures are logged instead of panicking: a missing sound
//! device must not take the bot down.

use ndk::audio::{AudioDirection, AudioFormat, AudioStream, AudioStreamBuilder, AudioStreamState};
use ruffle_core::backend::audio::{
    AudioBackend, AudioMixer, DecodeError, RegisterError, SoundHandle, SoundInstanceHandle,
    SoundStreamInfo, SoundTransform, swf,
};
use ruffle_core::impl_audio_mixer_backend;
use std::time::{Duration, Instant};

/// Cooldown between retries in [`AAudioAudioBackend::recreate_stream_if_needed`] so a
/// persistently unavailable audio device does not spam `open_stream()` every tick.
const REOPEN_COOLDOWN: Duration = Duration::from_secs(2);

pub struct AAudioAudioBackend {
    stream: Option<AudioStream>,
    mixer: AudioMixer,
    paused: bool,
    background_muted: bool,
    last_reopen_attempt: Option<Instant>,
}

type Error = Box<dyn std::error::Error>;

impl AAudioAudioBackend {
    /// Opens the stream already started, as the desktop's cpal backend does: an autoplaying
    /// player (`PlayerBuilder::with_autoplay`) starts out playing without calling `play`, so a
    /// stream left paused here would never start.
    pub fn new() -> Result<Self, Error> {
        let mut backend = Self {
            stream: None,
            mixer: AudioMixer::new(2, 44100),
            paused: false,
            background_muted: false,
            last_reopen_attempt: None,
        };
        backend.recreate_stream()?;
        Ok(backend)
    }

    fn recreate_stream(&mut self) -> Result<(), Error> {
        // Drop any previous (e.g. disconnected) stream before opening a replacement so two
        // LowLatency AudioTrack streams don't overlap on the same device.
        self.stream = None;
        let proxy = self.mixer.proxy();
        let stream = AudioStreamBuilder::new()?
            .direction(AudioDirection::Output)
            .format(AudioFormat::PCM_Float)
            .channel_count(2)
            .sample_rate(44100)
            .performance_mode(ndk::audio::AudioPerformanceMode::LowLatency)
            .data_callback(Box::new(move |_stream, data, frames| {
                if frames <= 0 || data.is_null() {
                    return ndk::audio::AudioCallbackResult::Continue;
                }
                // SAFETY: AAudio hands a non-null buffer of `frames` (> 0) stereo f32 frames.
                let samples = unsafe {
                    std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize * 2)
                };
                proxy.mix(samples);
                ndk::audio::AudioCallbackResult::Continue
            }))
            .open_stream()?;
        if !self.paused && !self.background_muted {
            stream.request_start()?;
        }
        self.stream = Some(stream);
        self.last_reopen_attempt = None;
        Ok(())
    }

    /// Opens a new stream when the device went away (headphones unplugged, ...), or resumes one
    /// that finished pausing after a quick background/foreground transition.
    pub fn recreate_stream_if_needed(&mut self) {
        if self.background_muted {
            return;
        }
        let state = self.stream.as_ref().map(|s| s.state());
        if self.stream.is_none() || state == Some(AudioStreamState::Disconnected) {
            let now = Instant::now();
            if self
                .last_reopen_attempt
                .is_some_and(|at| now.saturating_duration_since(at) < REOPEN_COOLDOWN)
            {
                return;
            }
            self.last_reopen_attempt = Some(now);
            if let Err(e) = self.recreate_stream() {
                tracing::warn!("Couldn't reopen the sound stream: {e}");
            }
        } else if !self.paused
            && state == Some(AudioStreamState::Paused)
            && let Some(Err(e)) = self.stream.as_mut().map(|s| s.request_start())
        {
            tracing::warn!("Couldn't resume sound: {e}");
        }
    }

    /// Pauses the AAudio stream while no window shows the game so the `AudioTrack` thread and
    /// audio HAL can sleep in the background. Already-playing sounds stay paused for return;
    /// newly started sounds use silent wall-clock streams reaped in [`AudioBackend::tick`].
    pub fn mute_in_background(&mut self) {
        if self.background_muted {
            return;
        }
        self.background_muted = true;
        self.mixer.enter_silent_mode();
        if !self.paused
            && let Some(Err(e)) = self.stream.as_mut().map(|s| s.request_pause())
        {
            tracing::warn!("Couldn't pause background sound: {e}");
        }
    }

    /// Resumes the AAudio stream when a window comes back on screen.
    pub fn unmute_in_background(&mut self) {
        if !self.background_muted {
            return;
        }
        self.background_muted = false;
        self.mixer.leave_silent_mode();
        let state = self.stream.as_ref().map(|s| s.state());
        if self.stream.is_none() || state == Some(AudioStreamState::Disconnected) {
            self.last_reopen_attempt = Some(Instant::now());
            if let Err(e) = self.recreate_stream() {
                tracing::warn!("Couldn't reopen the sound stream: {e}");
            }
            return;
        }
        if !self.paused
            && !matches!(
                state,
                Some(AudioStreamState::Starting | AudioStreamState::Started)
            )
            && let Some(Err(e)) = self.stream.as_mut().map(|s| s.request_start())
        {
            tracing::warn!("Couldn't resume sound: {e}");
        }
    }
}

impl AudioBackend for AAudioAudioBackend {
    impl_audio_mixer_backend!(mixer);

    fn play(&mut self) {
        self.paused = false;
        if !self.background_muted
            && let Some(Err(e)) = self.stream.as_mut().map(|s| s.request_start())
        {
            tracing::warn!("Couldn't start sound: {e}");
        }
    }

    fn pause(&mut self) {
        if !self.background_muted
            && let Some(Err(e)) = self.stream.as_mut().map(|s| s.request_pause())
        {
            tracing::warn!("Couldn't pause sound: {e}");
        }
        self.paused = true;
    }

    fn tick(&mut self) {
        // While the stream is paused in the background, the AAudio callback isn't pulling samples
        // from the mixer: reap expired silent sounds each tick so `AudioManager` sees them finish
        // on schedule without filling its 32-sound cap or leaking `SoundChannel`s.
        if self.background_muted {
            self.mixer.reap_exhausted_sounds();
        }
    }
}

/// Notify Drop's beep (`Host::beep`): an AAudio stream of its own, apart from the game's, so
/// it sounds while the game is muted. Returns once it has played (or failed, logged).
pub fn beep() {
    if let Err(e) = play_beep() {
        tracing::warn!("Couldn't play the beep: {e}");
    }
}

fn play_beep() -> Result<(), Error> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};
    use turu_frontend::host::{BEEP_MS, beep_sample};

    const RATE: u32 = 44100;
    let played = Arc::new(AtomicU64::new(0));
    let counter = played.clone();
    let stream = AudioStreamBuilder::new()?
        .direction(AudioDirection::Output)
        .format(AudioFormat::PCM_Float)
        .channel_count(1)
        .sample_rate(RATE as i32)
        .data_callback(Box::new(move |_stream, data, frames| {
            if frames <= 0 || data.is_null() {
                return ndk::audio::AudioCallbackResult::Continue;
            }
            // SAFETY: AAudio hands a non-null buffer of `frames` (> 0) mono f32 frames.
            let samples =
                unsafe { std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize) };
            let mut frame = counter.load(Ordering::Relaxed);
            for sample in samples {
                *sample = beep_sample(frame, RATE);
                frame += 1;
            }
            counter.store(frame, Ordering::Relaxed);
            ndk::audio::AudioCallbackResult::Continue
        }))
        .open_stream()?;
    stream.request_start()?;
    let length = u64::from(RATE) * BEEP_MS / 1000;
    let deadline = Instant::now() + Duration::from_millis(BEEP_MS + 500);
    while played.load(Ordering::Relaxed) < length && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::sleep(Duration::from_millis(30));
    let _ = stream.request_stop();
    Ok(())
}

/// Cooldown between retries in [`SilentKeepAlive::sync`] so a missing or broken audio HAL does
/// not spam logcat every poll.
const SILENT_REOPEN_COOLDOWN: Duration = Duration::from_secs(10);

/// Near-zero-CPU silent AAudio output stream (`PowerSaving`, 8 kHz mono zero-fill) kept strictly
/// on `"Turu Slot Status"`'s thread (`AudioStream` is `!Send`). While active off screen, it
/// registers an active playback session with `AudioFlinger` so aggressive OEM background managers
/// (Transsion HiOS/XOS/itel OS, ColorOS, MIUI) do not freeze or kill active slot processes.
pub struct SilentKeepAlive {
    stream: Option<AudioStream>,
    last_open_attempt: Option<Instant>,
}

impl Default for SilentKeepAlive {
    fn default() -> Self {
        Self::new()
    }
}

impl SilentKeepAlive {
    pub fn new() -> Self {
        Self {
            stream: None,
            last_open_attempt: None,
        }
    }

    /// Starts, resumes, or stops the silent keep-alive stream to match `active`.
    pub fn sync(&mut self, active: bool) {
        if !active {
            self.last_open_attempt = None;
            if let Some(stream) = self.stream.take() {
                let _ = stream.request_stop();
                tracing::info!("Background silent audio keep-alive stopped");
            }
            return;
        }

        let state = self.stream.as_ref().map(AudioStream::state);
        match state {
            Some(AudioStreamState::Starting | AudioStreamState::Started) => return,
            Some(
                AudioStreamState::Paused
                | AudioStreamState::Pausing
                | AudioStreamState::Stopped
                | AudioStreamState::Stopping,
            ) => {
                if let Some(stream) = self.stream.as_mut()
                    && stream.request_start().is_ok()
                {
                    return;
                }
            }
            Some(AudioStreamState::Disconnected) | Some(_) | None => {}
        }

        let now = Instant::now();
        if self
            .last_open_attempt
            .is_some_and(|at| now.saturating_duration_since(at) < SILENT_REOPEN_COOLDOWN)
        {
            return;
        }
        self.last_open_attempt = Some(now);
        if let Err(e) = self.open_and_start() {
            tracing::warn!("Couldn't start background silent audio keep-alive: {e}");
        }
    }

    fn open_and_start(&mut self) -> Result<(), Error> {
        // Drop any previous (e.g. disconnected) stream before opening a replacement.
        self.stream = None;
        let stream = AudioStreamBuilder::new()?
            .direction(AudioDirection::Output)
            .format(AudioFormat::PCM_Float)
            .channel_count(1)
            .sample_rate(8000)
            .performance_mode(ndk::audio::AudioPerformanceMode::PowerSaving)
            .data_callback(Box::new(|_stream, data, frames| {
                if frames <= 0 || data.is_null() {
                    return ndk::audio::AudioCallbackResult::Continue;
                }
                // SAFETY: AAudio hands a non-null buffer of `frames` (> 0) mono f32 frames.
                let samples =
                    unsafe { std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize) };
                samples.fill(0.0);
                ndk::audio::AudioCallbackResult::Continue
            }))
            .open_stream()?;
        stream.request_start()?;
        self.stream = Some(stream);
        self.last_open_attempt = None;
        tracing::info!("Background silent audio keep-alive started");
        Ok(())
    }
}
