//! The `audio codecs` step against outputs that stop (issue #302): a page's
//! frames go on while its audio clock stands still, and a sound nobody plays
//! can't end.

use castle64::selftest::AudioCodecs;
use trino_core::{Audio, AudioStats, Bus, BusMixer, MusicId, SoundId, SoundParams, VoiceId};

const FRAME: f64 = 1.0 / 60.0;
const BEEP: f64 = 0.15;

/// One voice on a clock the test moves. `lost`: the voice's end never comes.
#[derive(Default)]
struct Output {
    clock: f64,
    ends: f64,
    lost: bool,
    buses: BusMixer,
    /// The step asked for its first track: both sounds ended.
    sounds_done: bool,
}

impl Audio for Output {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {
        self.sounds_done = true;
    }
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, v: f32) {
        self.buses.set_volume(Bus::Master, v);
    }
    fn set_music_volume(&mut self, v: f32) {
        self.buses.set_volume(Bus::Music, v);
    }
    fn set_bus_volume(&mut self, b: Bus, v: f32) {
        self.buses.set_volume(b, v);
    }
    fn bus_volume(&self, b: Bus) -> f32 {
        self.buses.volume(b)
    }
    fn set_bus_muted(&mut self, b: Bus, m: bool) {
        self.buses.set_muted(b, m);
    }
    fn bus_muted(&self, b: Bus) -> bool {
        self.buses.muted(b)
    }
    fn play_voice(&mut self, _: SoundId, _: &SoundParams, _: bool) -> Option<VoiceId> {
        self.ends = self.clock + BEEP;
        Some(VoiceId(1))
    }
    fn voice_playing(&self, _: VoiceId) -> bool {
        self.lost || self.clock < self.ends
    }
    fn audio_clock(&self) -> Option<f64> {
        Some(self.clock)
    }
    fn audio_stats(&self) -> AudioStats {
        AudioStats {
            resident_bytes: 1,
            ..AudioStats::default()
        }
    }
}

/// Frames of the step until its sounds are through or it fails. The clock
/// stands still for the first `still` frames.
fn run(mut out: Output, still: u32) -> (u32, Result<(), &'static str>) {
    let mut step = AudioCodecs::new();
    for f in 0..20_000 {
        if let Err(e) = step.step(&mut out) {
            return (f, Err(e));
        }
        if out.sounds_done {
            return (f, Ok(()));
        }
        if f >= still {
            out.clock += FRAME;
        }
    }
    panic!("the step never ends");
}

#[test]
fn a_sound_waits_for_an_output_that_takes_seconds_to_wake() {
    for still in [0, 119, 121, 300, 1_500] {
        let (frames, r) = run(Output::default(), still);
        assert_eq!(r, Ok(()), "{still} still frames");
        assert!((still..still + 30).contains(&frames), "{still}: {frames}");
    }
}

#[test]
fn a_sound_that_is_played_and_never_ends_fails_in_two_seconds_of_sound() {
    for still in [0, 300] {
        let out = Output {
            lost: true,
            ..Output::default()
        };
        let (frames, r) = run(out, still);
        assert!(r.unwrap_err().contains("never finished"), "{r:?}");
        assert!((120..=125).contains(&(frames - still)), "{frames}");
    }
}

#[test]
fn an_output_that_never_wakes_is_told_from_a_sound_that_never_ends() {
    let (frames, r) = run(Output::default(), u32::MAX);
    assert!(r.unwrap_err().contains("stands still"), "{r:?}");
    assert!((1_800..1_810).contains(&frames), "{frames}");
}
