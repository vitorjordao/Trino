//! The browser's own Web Audio graph for a stereo track, rendered into
//! memory (`OfflineAudioContext`) and read back sample by sample: what the
//! browser self-test's `stereo music` step runs (issue #197, ADR 0074). It
//! uses the nodes a playing track uses ([`Place`]), so a swapped or summed
//! side fails in every browser without a loudspeaker.

use std::cell::RefCell;
use std::rc::Rc;

use wasm_bindgen::JsCast;
use web_sys::{AudioBuffer, AudioParam, BaseAudioContext, OfflineAudioContext};

use crate::audio::{Level, Place, audio_buffer};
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
    for pan in [0.0f32, -1.0, 1.0, 0.5, -0.25] {
        let (l, r) = render(&stereo, 2, pan).await?;
        let (gl, gr) = balance(pan);
        for i in 0..FRAMES {
            let (sl, sr) = source(i);
            if (l[i] - sl * gl).abs() > LIMIT || (r[i] - sr * gr).abs() > LIMIT {
                return Err(format!(
                    "pan {pan}, sample {i}: left {} right {}, not {} and {}",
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
    let (l, r) = render(&mono, 1, 0.0).await?;
    for i in 0..FRAMES {
        let want = mono[i] * STEREO_CENTER;
        if (l[i] - want).abs() > LIMIT || (r[i] - want).abs() > LIMIT {
            return Err(format!(
                "mono, sample {i}: left {} right {}, not {want}",
                l[i], r[i]
            ));
        }
    }
    levels().await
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

/// What `samples` sound like at `pan`: (left, right).
async fn render(
    samples: &[f32],
    channels: usize,
    pan: f32,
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
    let _place = Place::new(base, &source, &base.destination(), channels, pan)
        .ok_or("the graph was refused")?;
    source.start().map_err(js)?;
    let done = rendered(&ctx).await?;
    Ok((
        done.get_channel_data(0).map_err(js)?,
        done.get_channel_data(1).map_err(js)?,
    ))
}
