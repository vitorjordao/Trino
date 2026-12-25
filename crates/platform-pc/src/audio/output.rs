//! The output device: opened, watched and opened again when it goes away
//! (issue #269, ADR 0075).
//!
//! A thread of its own holds the open device. When the device says it is gone
//! (headphones pulled out, the sound server restarted) the thread closes it
//! and tries the default device until one opens. Nobody reads the mixer in
//! between, so every voice, loop and stream waits at the sample it had
//! reached. The mixer's rate never changes: a new device that runs at another
//! rate gets the mix resampled ([`Feed`]).

use std::any::Any;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::Shared;

/// Between two tries to open a device: the first and the longest.
const RETRY_FIRST: Duration = Duration::from_millis(250);
const RETRY_LAST: Duration = Duration::from_secs(2);
/// A device that held this long starts the waits over.
const STEADY: Duration = Duration::from_secs(5);

/// The mix, as a device pulls it.
pub struct Feed {
    shared: Arc<Mutex<Shared>>,
    /// The mixer's frames around `pos` (stereo), when the rates differ.
    buf: Vec<f32>,
    /// Where the next device frame reads, in `buf`'s frames.
    pos: f64,
}

impl Feed {
    pub(super) fn new(shared: Arc<Mutex<Shared>>) -> Feed {
        Feed {
            shared,
            buf: Vec::new(),
            pos: 0.0,
        }
    }

    /// Fill `out` (interleaved stereo) for a device running at `rate`.
    pub fn fill(&mut self, out: &mut [f32], rate: u32) {
        let Ok(mut s) = self.shared.lock() else {
            out.fill(0.0);
            return;
        };
        let mixer = s.mixer.rate;
        if mixer == rate || rate == 0 {
            s.mixer.mix(out);
            return;
        }
        let frames = out.len() / 2;
        if frames == 0 {
            return;
        }
        let step = mixer as f64 / rate as f64;
        // The last frame reads its own sample and the next one.
        let need = (self.pos + step * (frames - 1) as f64) as usize + 2;
        let have = self.buf.len() / 2;
        if need > have {
            self.buf.resize(need * 2, 0.0);
            s.mixer.mix(&mut self.buf[have * 2..]);
        }
        drop(s);
        let src = self.buf.as_chunks::<2>().0;
        for (i, frame) in out.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let at = self.pos + step * i as f64;
            let (k, f) = (at as usize, at.fract() as f32);
            for c in 0..2 {
                frame[c] = src[k][c] + (src[k + 1][c] - src[k][c]) * f;
            }
        }
        let end = self.pos + step * frames as f64;
        let used = (end as usize).min(src.len());
        self.pos = end - used as f64;
        self.buf.drain(..used * 2);
    }
}

/// How an open device says it is gone.
#[derive(Clone)]
pub struct Lost {
    tx: mpsc::Sender<Message>,
    /// Which opening it belongs to (a late word from a closed device is
    /// nobody's).
    opening: u32,
}

impl Lost {
    pub fn report(&self) {
        let _ = self.tx.send(Message::Lost(self.opening));
    }
}

enum Message {
    Lost(u32),
    Stop,
}

/// Something that plays the mix: the system's default output
/// ([`DefaultDevice`]), or a test's.
pub trait OutputDevice: Send + 'static {
    /// Open the current default device and start pulling `feed`; `None` while
    /// there is none. Dropping what it returns closes it. Called on the
    /// output thread.
    fn open(&mut self, feed: Feed, lost: Lost) -> Option<OpenDevice>;
}

/// A device that is playing.
pub struct OpenDevice {
    /// Its sample rate.
    pub rate: u32,
    /// Keeps it open.
    pub keep: Box<dyn Any>,
}

/// The output thread.
pub(super) struct Output {
    tx: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
    playing: Arc<AtomicBool>,
    reopened: Arc<AtomicU32>,
}

impl Output {
    /// Open `device` on its own thread and wait for the answer: the output
    /// and its rate, or `None` with no device (nothing is left running).
    pub fn start(
        mut device: impl OutputDevice,
        shared: Arc<Mutex<Shared>>,
    ) -> Option<(Output, u32)> {
        let (tx, rx) = mpsc::channel();
        let (first_tx, first_rx) = mpsc::channel();
        let playing = Arc::new(AtomicBool::new(false));
        let reopened = Arc::new(AtomicU32::new(0));
        let (sender, on, count) = (tx.clone(), playing.clone(), reopened.clone());
        let thread = std::thread::Builder::new()
            .name("trino-audio-output".into())
            .spawn(move || {
                let mut opening = 0u32;
                let mut open = |opening: u32| {
                    let lost = Lost {
                        tx: sender.clone(),
                        opening,
                    };
                    device.open(Feed::new(shared.clone()), lost)
                };
                let Some(first) = open(opening) else {
                    let _ = first_tx.send(None);
                    return;
                };
                on.store(true, Ordering::Release);
                let _ = first_tx.send(Some(first.rate));
                let mut current = Some(first);
                let mut since = Instant::now();
                let mut wait = RETRY_FIRST;
                loop {
                    let word = if current.is_some() {
                        rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
                    } else {
                        rx.recv_timeout(wait)
                    };
                    match word {
                        Ok(Message::Lost(n)) if n == opening && current.is_some() => {
                            eprintln!("trino-audio: the output device is gone, reopening");
                            on.store(false, Ordering::Release);
                            // Closed before the next one opens.
                            current = None;
                            if since.elapsed() >= STEADY {
                                wait = RETRY_FIRST;
                            } else {
                                // One that dies as it opens must not spin.
                                continue;
                            }
                        }
                        Ok(Message::Lost(_)) => continue,
                        Err(RecvTimeoutError::Timeout) => {
                            wait = (wait * 2).min(RETRY_LAST);
                        }
                        Ok(Message::Stop) | Err(RecvTimeoutError::Disconnected) => return,
                    }
                    opening = opening.wrapping_add(1);
                    current = open(opening);
                    if let Some(d) = &current {
                        since = Instant::now();
                        count.fetch_add(1, Ordering::AcqRel);
                        on.store(true, Ordering::Release);
                        eprintln!("trino-audio: playing again ({} Hz)", d.rate);
                    }
                }
            })
            .ok()?;
        let rate = first_rx.recv().ok().flatten();
        let output = Output {
            tx,
            thread: Some(thread),
            playing,
            reopened,
        };
        rate.map(|r| (output, r))
    }

    /// A device is open.
    pub fn playing(&self) -> bool {
        self.playing.load(Ordering::Acquire)
    }

    /// Times a device was opened again.
    pub fn reopened(&self) -> u32 {
        self.reopened.load(Ordering::Acquire)
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.tx.send(Message::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// The system's default output, through cpal.
pub struct DefaultDevice;

/// An error that ends a stream: everything but a glitch, a refused priority
/// and a reroute the system did by itself.
fn ends_the_stream(kind: cpal::ErrorKind) -> bool {
    use cpal::ErrorKind::*;
    !matches!(kind, Xrun | RealtimeDenied | DeviceChanged)
}

impl OutputDevice for DefaultDevice {
    fn open(&mut self, mut feed: Feed, lost: Lost) -> Option<OpenDevice> {
        use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

        let device = cpal::default_host().default_output_device()?;
        let config = device.default_output_config().ok()?;
        let rate = config.sample_rate();
        let channels = config.channels() as usize;

        let mut stereo = Vec::new();
        let mut told = false;
        let stream = device
            .build_output_stream(
                config.into(),
                move |data: &mut [f32], _| {
                    let frames = data.len() / channels;
                    stereo.resize(frames * 2, 0.0);
                    feed.fill(&mut stereo, rate);
                    for frame in 0..frames {
                        let (l, r) = (stereo[frame * 2], stereo[frame * 2 + 1]);
                        let out = &mut data[frame * channels..(frame + 1) * channels];
                        match channels {
                            1 => out[0] = (l + r) * 0.5,
                            _ => {
                                out[0] = l;
                                out[1] = r;
                                for extra in &mut out[2..] {
                                    *extra = 0.0;
                                }
                            }
                        }
                    }
                },
                move |e| {
                    if !ends_the_stream(e.kind()) {
                        eprintln!("trino-audio: stream error: {e}");
                    } else if !told {
                        told = true;
                        eprintln!("trino-audio: stream error: {e}");
                        lost.report();
                    }
                },
                None,
            )
            .ok()?;
        stream.play().ok()?;
        Some(OpenDevice {
            rate,
            keep: Box::new(stream),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glitches_and_reroutes_keep_the_stream() {
        use cpal::ErrorKind::*;
        for k in [Xrun, RealtimeDenied, DeviceChanged] {
            assert!(!ends_the_stream(k), "{k:?}");
        }
        for k in [
            DeviceNotAvailable,
            StreamInvalidated,
            HostUnavailable,
            BackendError,
        ] {
            assert!(ends_the_stream(k), "{k:?}");
        }
    }
}
