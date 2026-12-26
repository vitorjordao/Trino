//! The browser's own Web Audio graph for a stereo track, rendered into
//! memory (`OfflineAudioContext`) and read back sample by sample: what the
//! browser self-test's `stereo music` step runs (issue #197, ADR 0074). It
//! uses the nodes a playing track uses ([`Place`]), so a swapped or summed
//! side fails in every browser without a loudspeaker; then the backend itself
//! over such a context ([`backend`]), for the sample its starts fall on.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{AudioBuffer, AudioParam, BaseAudioContext, OfflineAudioContext};

use trino_core::{Audio, Bus, MusicId, SoundBlob, SoundCodec, SoundId, SoundParams};

use crate::audio::{Level, Place, WebAudio, audio_buffer};
use crate::sound::{STEREO_CENTER, balance};

const FRAMES: usize = 512;
const RATE: u32 = 48_000;
/// A browser's gains are f32: far under a 16-bit step.
const LIMIT: f32 = 1e-5;

type Verdict = Rc<RefCell<Option<Result<(), String>>>>;

/// A check started with [`StereoCheck::start`]; [`StereoCheck::poll`] has its
/// verdict some frames later (rendering is asynchronous).
pub struct StereoCheck(Verdict);

impl StereoCheck {
    pub fn start() -> Self {
        let verdict: Verdict = Rc::default();
        let out = verdict.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let r = run().await;
            *out.borrow_mut() = Some(r);
        });
        StereoCheck(verdict)
    }

    pub fn poll(&self) -> Option<Result<(), String>> {
        self.0.borrow().clone()
    }
}

/// Two sides that share nothing: a rising ramp and a falling, negative one.
fn source(i: usize) -> (f32, f32) {
    let t = i as f32 / FRAMES as f32;
    (0.1 + 0.5 * t, -0.4 + 0.2 * t)
}

async fn run() -> Result<(), String> {
    let stereo: Vec<f32> = (0..FRAMES)
        .flat_map(|i| {
            let (l, r) = source(i);
            [l, r]
        })
        .collect();
    let cases = [
        (0.0f32, 1.0f32),
        (-1.0, 1.0),
        (1.0, 1.0),
        (0.5, 1.0),
        (-0.25, 1.0),
        // The sides close in on their average, before the pan (#297).
        (0.0, 0.0),
        (0.0, 0.5),
        (0.5, 0.25),
    ];
    for (pan, width) in cases {
        let (l, r) = render(&stereo, 2, pan, width).await?;
        let (gl, gr) = balance(pan);
        for i in 0..FRAMES {
            let (sl, sr) = source(i);
            let (mid, side) = ((sl + sr) / 2.0, (sl - sr) / 2.0 * width);
            let (sl, sr) = (mid + side, mid - side);
            if (l[i] - sl * gl).abs() > LIMIT || (r[i] - sr * gr).abs() > LIMIT {
                return Err(format!(
                    "pan {pan}, width {width}, sample {i}: left {} right {}, not {} and {}",
                    l[i],
                    r[i],
                    sl * gl,
                    sr * gr
                ));
            }
        }
    }
    // A mono track beside it: both sides alike, as loud as a stereo track
    // whose sides are equal.
    let mono: Vec<f32> = (0..FRAMES).map(|i| source(i).0).collect();
    let (l, r) = render(&mono, 1, 0.0, 1.0).await?;
    for i in 0..FRAMES {
        let want = mono[i] * STEREO_CENTER;
        if (l[i] - want).abs() > LIMIT || (r[i] - want).abs() > LIMIT {
            return Err(format!(
                "mono, sample {i}: left {} right {}, not {want}",
                l[i], r[i]
            ));
        }
    }
    levels().await?;
    backend().await
}

/// A music level's changes ahead of time (ADR 0076), each on a gain that is
/// still ramping, against the curve they should draw.
async fn levels() -> Result<(), String> {
    type Case = (&'static str, fn(&AudioParam), fn(usize) -> f32);
    // Every case starts with a ramp from 0 to 1 over 400 samples.
    fn ramp(g: &AudioParam) -> Level {
        Level::flat(0.0).ramp(Some(g), 0.0, 1.0, 400.0 / RATE as f64)
    }
    const T: f64 = 200.0 / RATE as f64;
    let cases: [Case; 4] = [
        (
            "cut",
            |g| {
                ramp(g).ramp(Some(g), T, 0.0, 0.0);
            },
            |i| if i < 200 { i as f32 / 400.0 } else { 0.0 },
        ),
        (
            "fade",
            |g| {
                ramp(g).ramp(Some(g), T, 0.0, T);
            },
            |i| match i {
                0..200 => i as f32 / 400.0,
                200..400 => 0.5 - (i - 200) as f32 / 400.0,
                _ => 0.0,
            },
        ),
        (
            "called off",
            |g| {
                let was = ramp(g);
                was.ramp(Some(g), T, 0.0, 0.0);
                was.restore(Some(g), T / 2.0);
            },
            |i| (i as f32 / 400.0).min(1.0),
        ),
        (
            "called off before it began",
            |g| {
                let was = Level::flat(0.5).ramp(Some(g), T, 1.0, T);
                was.ramp(Some(g), 1.5 * T, 0.0, 0.0);
                was.restore(Some(g), T / 2.0);
            },
            |i| 0.5 + (i.clamp(200, 400) - 200) as f32 / 400.0,
        ),
    ];
    for (name, set, want) in cases {
        let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
        let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
            1,
            FRAMES as u32,
            RATE as f32,
        )
        .map_err(js)?;
        let base: &BaseAudioContext = &ctx;
        let buf = audio_buffer(base, RATE, 1, &[1.0; FRAMES]).ok_or("no audio buffer")?;
        let source = base.create_buffer_source().map_err(js)?;
        source.set_buffer(Some(&buf));
        let gain = base.create_gain().map_err(js)?;
        gain.gain().set_value(want(0));
        set(&gain.gain());
        source.connect_with_audio_node(&gain).map_err(js)?;
        gain.connect_with_audio_node(&base.destination())
            .map_err(js)?;
        source.start().map_err(js)?;
        let got = rendered(&ctx).await?.get_channel_data(0).map_err(js)?;
        // The sample of a change itself may fall on either side of it.
        for (i, g) in got.iter().enumerate().filter(|(i, _)| i % 100 != 0) {
            if (g - want(i)).abs() > 1e-3 {
                return Err(format!(
                    "a level's {name}, sample {i}: {g}, not {}",
                    want(i)
                ));
            }
        }
    }
    Ok(())
}

async fn rendered(ctx: &OfflineAudioContext) -> Result<AudioBuffer, String> {
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let promise = ctx.start_rendering().map_err(js)?;
    Ok(wasm_bindgen_futures::JsFuture::from(promise)
        .await
        .map_err(js)?
        .unchecked_into())
}

/// What `samples` sound like at `pan` and `width`: (left, right).
async fn render(
    samples: &[f32],
    channels: usize,
    pan: f32,
    width: f32,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
        2,
        FRAMES as u32,
        RATE as f32,
    )
    .map_err(js)?;
    let base: &BaseAudioContext = &ctx;
    let buf = audio_buffer(base, RATE, channels, samples).ok_or("no audio buffer")?;
    let source = base.create_buffer_source().map_err(js)?;
    source.set_buffer(Some(&buf));
    let _place = Place::new(base, &source, &base.destination(), channels, pan, width)
        .ok_or("the graph was refused")?;
    source.start().map_err(js)?;
    let done = rendered(&ctx).await?;
    Ok((
        done.get_channel_data(0).map_err(js)?,
        done.get_channel_data(1).map_err(js)?,
    ))
}

const K: f32 = STEREO_CENTER;
/// Three constant tracks: what sounds says which play.
const TRACKS: [f32; 3] = [0.5, 0.25, 0.125];
const SOFT: usize = 4_800;
/// Two stereo tracks, 0.5 on the left alone and 0.25 on the right alone.
const ONE: MusicId = MusicId(10);
const OTHER: MusicId = MusicId(11);

/// `samples` (interleaved `channels`) as a streamed PCM blob, which opens a
/// decoder per playback.
fn streamed(samples: &[f32], channels: u8) -> Vec<u8> {
    let payload: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s * 32_768.0) as i16).to_le_bytes())
        .collect();
    let blob = SoundBlob {
        codec: SoundCodec::Pcm16,
        bus: Bus::Music,
        looped: true,
        stream: true,
        channels,
        sample_rate: RATE,
        frames: (samples.len() / channels as usize) as u32,
        payload: &payload,
    };
    [&blob.header()[..], &payload].concat()
}

/// [`played_sides`]' left one.
async fn played(set: impl FnOnce(&mut WebAudio) -> Result<(), String>) -> Result<Vec<f32>, String> {
    Ok(played_sides(set).await?.0)
}

/// What the backend plays over an offline context after `set`, whose calls
/// all come at its clock's 0: each side's first `2 * SOFT` samples.
async fn played_sides(
    set: impl FnOnce(&mut WebAudio) -> Result<(), String>,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let js = |e: wasm_bindgen::JsValue| format!("{e:?}");
    let ctx = OfflineAudioContext::new_with_number_of_channels_and_length_and_sample_rate(
        2,
        2 * SOFT as u32,
        RATE as f32,
    )
    .map_err(js)?;
    // The backend calls only what every context has.
    let mut a = WebAudio::over(Some(ctx.clone().unchecked_into()));
    for (i, v) in TRACKS.iter().enumerate() {
        a.upload_music(MusicId(i as u32), RATE, &[*v; SOFT]);
    }
    a.upload_music_blob(MusicId(9), &streamed(&[TRACKS[1]; SOFT], 1))?;
    for (id, sides) in [(ONE, [0.5, 0.0]), (OTHER, [0.0, 0.25])] {
        a.upload_music_blob(id, &streamed(&[sides; SOFT].concat(), 2))?;
    }
    let rise: Vec<f32> = (0..SOFT).map(|i| i as f32 / SOFT as f32).collect();
    a.upload_sound(SoundId(1), RATE, &rise);
    set(&mut a)?;
    let done = rendered(&ctx).await?;
    let got = (
        done.get_channel_data(0).map_err(js)?,
        done.get_channel_data(1).map_err(js)?,
    );
    // Until here: its nodes and their callbacks are the backend's.
    drop(a);
    Ok(got)
}

/// `got` against `want` a sample at a time, but for the sample on either side
/// of each of `edges`, where a time in seconds may round.
fn hold(
    what: &str,
    got: &[f32],
    edges: &[usize],
    want: impl Fn(usize) -> f32,
) -> Result<(), String> {
    for (i, g) in got.iter().enumerate() {
        if !edges.iter().any(|e| e.abs_diff(i) <= 1) && (g - want(i)).abs() > 1e-3 {
            return Err(format!("{what}, sample {i}: {g}, not {}", want(i)));
        }
    }
    Ok(())
}

/// The backend's own starts, ramps, pauses and moved voices (ADR 0075 and
/// 0076), by the sample they fall on.
async fn backend() -> Result<(), String> {
    let [a, b, c] = [MusicId(0), MusicId(1), MusicId(2)];
    let stream = MusicId(9);
    let at = |i: usize| i as f64 / RATE as f64;
    // What starts now starts 30 ms ahead.
    let soon = 1_440;

    // Layers in memory and streamed start on one sample, a time that passed
    // or comes too soon included.
    for (time, start) in [
        (-1.0, soon),
        (f64::NAN, soon),
        (0.0, soon),
        (at(480), soon),
        (at(1_400), soon),
        (at(2_400), 2_400),
    ] {
        let got = played(|w| {
            w.schedule_music_layers(&[a, stream, c], true, time);
            w.set_music_layer(1, 1.0, 0);
            w.set_music_layer(2, 1.0, 0);
            Ok(())
        })
        .await?;
        hold(&format!("layers at {time}"), &got, &[start], |i| {
            if i < start { 0.0 } else { K * 0.875 }
        })?;
    }

    // A layer brought in while its set waits ramps from the set's start.
    let got = played(|w| {
        w.schedule_music_layers(&[a, b], true, at(2_400));
        w.set_music_layer(1, 1.0, 50);
        Ok(())
    })
    .await?;
    hold("a waiting layer's ramp", &got, &[2_400], |i| match i {
        0..2_400 => 0.0,
        _ => K * (0.5 + 0.25 * ((i - 2_400) as f32 / 2_400.0).min(1.0)),
    })?;

    // A voice goes where it is sent, and no infinite place stops it.
    let got = played(|w| {
        let v = w
            .play_voice(SoundId(1), &SoundParams::DEFAULT, true)
            .ok_or("no voice")?;
        if !w.set_voice_position(v, at(SOFT / 2)) {
            return Err("a voice's position was refused".into());
        }
        for s in [f64::INFINITY, f64::NEG_INFINITY] {
            if w.set_voice_position(v, s) || !w.voice_playing(v) {
                return Err(format!("a voice was sent to {s}"));
            }
        }
        Ok(())
    })
    .await?;
    let wraps = [0, SOFT / 2, SOFT / 2 + SOFT];
    hold("a voice sent on", &got, &wraps, |i| {
        K * ((i + SOFT / 2) % SOFT) as f32 / SOFT as f32
    })?;

    // Held music comes back from a change called off, and plays to one that
    // isn't, whether the change or the pause came first.
    for (bus, first, cancel) in [
        (false, false, true),
        (false, true, true),
        (false, false, false),
        (false, true, false),
        (true, false, true),
        (true, false, false),
    ] {
        let got = played(|w| {
            w.play_music(a, true);
            if first {
                w.schedule_music_layers(&[b], true, at(4_000));
            }
            if bus {
                w.pause_bus(Bus::Music);
            } else {
                w.pause_music();
            }
            w.schedule_music_layers(&[c], true, at(3_000));
            if cancel {
                w.cancel_music_change();
            }
            if bus {
                w.resume_bus(Bus::Music);
            } else {
                w.resume_music();
            }
            Ok(())
        })
        .await?;
        let what = format!("held music (bus {bus}, first {first}, called off {cancel})");
        hold(&what, &got, &[soon, 3_000], |i| match i {
            _ if i < soon => 0.0,
            _ if cancel || i < 3_000 => K * TRACKS[0],
            _ => K * TRACKS[2],
        })?;
    }
    music_voice(soon).await?;
    width(soon).await
}

/// A stereo track as a voice (#297): its sides at the game's volume, the
/// music under it at its own level, where a stinger takes it down.
async fn music_voice(soon: usize) -> Result<(), String> {
    let (l, r) = played_sides(|w| {
        w.play_music(MusicId(0), true);
        let half = SoundParams {
            volume: 0.5,
            ..SoundParams::DEFAULT
        };
        let v = w.play_music_voice(ONE, &half, false).ok_or("no voice")?;
        // The music's own width and stop are not the voice's.
        w.set_music_width(0.0);
        if !w.voice_playing(v) || w.stinger_playing() {
            return Err("a track isn't a voice".into());
        }
        Ok(())
    })
    .await?;
    let edges = [0, soon, soon + SOFT];
    let on = |i: usize| (soon..soon + SOFT).contains(&i);
    hold("a voice's left side", &l, &edges, |i| {
        K * (TRACKS[0] + if on(i) { 0.25 } else { 0.0 })
    })?;
    hold("a voice's right side", &r, &edges, |_| K * TRACKS[0])
}

/// The music's width (#297) on layers and through a crossfade, asked for
/// before the tracks start and after.
async fn width(soon: usize) -> Result<(), String> {
    for (width, before) in [(0.0f32, true), (0.0, false), (0.5, true), (0.5, false)] {
        // Once a glide of 10 ms has long settled.
        let from = if before { soon } else { 5_000 };
        // `l` and `r` as the width leaves them.
        let sides = |l: f32, r: f32| {
            let (mid, side) = ((l + r) / 2.0, (l - r) / 2.0 * width);
            (K * (mid + side), K * (mid - side))
        };
        let check = |what: &str, got: (Vec<f32>, Vec<f32>), want: &dyn Fn(usize) -> (f32, f32)| {
            let what = format!("width {width} ({before}) {what}");
            let late = |i: usize| i + from;
            hold(&what, &got.0[from..], &[0], |i| want(late(i)).0)?;
            hold(&what, &got.1[from..], &[0], |i| want(late(i)).1)
        };
        let set = |w: &mut WebAudio, play: &dyn Fn(&mut WebAudio)| {
            if before {
                w.set_music_width(width);
            }
            play(w);
            w.set_music_width(width);
            Ok(())
        };
        let got = played_sides(|w| {
            set(w, &|w| {
                w.play_music_layers(&[ONE, OTHER], true);
                w.set_music_layer(1, 1.0, 0);
            })
        })
        .await?;
        check("on layers", got, &|_| sides(0.5, 0.25))?;
        // 100 ms from the new track's start: the old one fades as wide.
        let got = played_sides(|w| {
            set(w, &|w| {
                w.play_music(ONE, true);
                w.crossfade_music(OTHER, true, 100, false);
            })
        })
        .await?;
        check("in a crossfade", got, &|i| {
            let t = ((i - soon) as f32 / SOFT as f32).min(1.0);
            sides(0.5 * (1.0 - t), 0.25 * t)
        })?;
    }
    Ok(())
}
