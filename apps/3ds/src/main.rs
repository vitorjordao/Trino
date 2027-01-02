//! 3DS glue binary. The C shim's `main()` (3dsx crt0 entry) calls
//! `trino_rust_main`; everything else is Rust. Unlike the N64's forever
//! loop, the 3DS loop exits when the applet manager asks (HOME/power) so
//! the shim can tear the OS services down.
//!
//! Only meaningful for the armv6k-nintendo-3ds target (`cargo xtask build
//! 3ds`); on host targets it compiles to a stub so `--workspace` stays green.
//!
//! Test protocol: when the RomFS contains `test_mode` (written by
//! `cargo xtask test 3ds`), the app runs a self-check and prints
//! `TRINO_TEST_PASS` / `TRINO_TEST_FAIL:<reason>` over svcOutputDebugString,
//! then keeps rendering until the harness kills the emulator.

#![cfg_attr(target_os = "horizon", no_std)]
// `--features old-street` boots the walk instead: castle64's self-test is
// not in that app.
#![cfg_attr(feature = "old-street", allow(dead_code))]
#![cfg_attr(target_os = "horizon", no_main)]

#[cfg(not(target_os = "horizon"))]
fn main() {
    eprintln!("trino-app-3ds targets the 3DS — build it with `cargo xtask build 3ds`");
    std::process::exit(1);
}

#[cfg(target_os = "horizon")]
mod n3ds {
    extern crate alloc;

    use alloc::format;
    use trino_core::{Button, Game, Input, InputState, Vec2};
    use trino_platform_3ds::{
        N3dsAssets, N3dsAudio, N3dsInput, N3dsPlatform, N3dsRenderer, runtime,
    };

    /// MEASUREMENT ONLY (not committed): the replay, each frame timed.
    #[cfg(feature = "old-street")]
    fn walk_times(host: &mut trino_platform_3ds::N3dsHost, walk: &mut old_street::OldStreetGame) {
        unsafe extern "C" {
            fn C3D_GetDrawingTime() -> f32;
        }
        let Some(mut s) = host.channel_session(walk) else {
            return;
        };
        let mut i = 0u32;
        while host.running() {
            let live = host.poll_players();
            let Some((players, dt)) = s.input(&live, 1.0 / 60.0) else {
                break;
            };
            host.platform.players.publish_players(&players);
            let input = players.players[0];
            let r = host.measure(walk, 1, dt, |_| input);
            let gpu = (unsafe { C3D_GetDrawingTime() } * 1000.0) as u32;
            let mut off = alloc::string::String::new();
            for (reason, n) in trino_core::render3d::GpuReject::ALL.iter().zip(r.off_gpu) {
                if n > 0 {
                    off.push_str(&format!("[{}]:{n},", reason.label()));
                }
            }
            runtime::log(&format!(
                "TRINO_FT:{i} us={} cpu={} gpu={gpu} gpu_draws={} cpu_draws={} gpu_tris={} cpu_tris={} off={off}\n",
                r.avg_us, r.cpu_us, r.gpu_draws, r.cpu_draws, r.gpu_tris, r.cpu_tris
            ));
            s.after(walk, &players, dt);
            i += 1;
        }
        s.finish();
        runtime::log("TRINO_REPLAY_DONE\n");
        while host.running() {
            walk.render(&mut host.renderer);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn trino_rust_main() {
        runtime::init();
        runtime::log("TRINO_BOOT\n");

        let mut renderer = N3dsRenderer::new();
        let mut audio = N3dsAudio::new();
        let input = N3dsInput::new();
        let mut platform = N3dsPlatform::new();
        N3dsAssets::load_all(&mut renderer, &mut audio, &mut platform);

        // `TRINO_3DS_GAME=old-street`: the walk into house A
        // (`examples/old-street`, issue #361), replaying `/replay.trec` when
        // the app has one.
        #[cfg(feature = "old-street")]
        {
            let mut walk = old_street::OldStreetGame::new(Vec2::new(400.0, 240.0));
            let mut host = trino_platform_3ds::N3dsHost {
                renderer,
                audio,
                input,
                platform,
            };
            walk_times(&mut host, &mut walk);
            host.run_named(&mut walk, "3ds-old-street");
        }

        // (By reference: moved, the backends stood twice on the stack.)
        #[cfg(not(feature = "old-street"))]
        if !castle64_app(&mut renderer, &mut audio, &mut platform) {
            play(renderer, audio, input, platform);
        }
    }

    /// The save soak or the self-test, whichever the app was built for.
    /// `false`: neither, play the game.
    #[cfg(not(feature = "old-street"))]
    fn castle64_app(
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
        platform: &mut N3dsPlatform,
    ) -> bool {
        // `cargo xtask save soak 3ds` (issue #121): save a counter every
        // frame until the power (or the emulator) goes.
        if N3dsAssets::exists("/save_soak") {
            let mut soak = castle64::soak::SaveSoak::boot(platform);
            while runtime::running() {
                soak.step(platform);
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::rgb(60, 0, 0));
                trino_core::Renderer::end_frame(renderer);
            }
            return true;
        }
        if N3dsAssets::exists("/test_mode") {
            let mut game = castle64::Castle64Game::new(Vec2::new(400.0, 240.0));
            run_self_test(&mut game, renderer, audio, platform);
            return true;
        }
        false
    }

    /// castle64 through the engine's host loop, until the console says stop.
    #[cfg(not(feature = "old-street"))]
    fn play(renderer: N3dsRenderer, audio: N3dsAudio, input: N3dsInput, platform: N3dsPlatform) {
        // Top screen: 400x240.
        let mut game = castle64::Castle64Game::new(Vec2::new(400.0, 240.0));
        // The player's progress in its SD folder (issues #119, #121).
        game.set_saves(true);

        // Play (or replay / record, issue #67) through the engine's host
        // loop; `run 3ds --trace` names the session after castle64.
        let mut host = trino_platform_3ds::N3dsHost {
            renderer,
            audio,
            input,
            platform,
        };
        host.run_named(&mut game, "3ds-castle64");
    }

    /// The `asset groups` step's backends and the loader's frame.
    struct GroupHost<'a> {
        renderer: &'a mut N3dsRenderer,
        audio: &'a mut N3dsAudio,
        platform: &'a mut N3dsPlatform,
    }

    impl castle64::selftest::GroupHost for GroupHost<'_> {
        fn parts(&mut self) -> (&mut dyn trino_core::Renderer, &mut dyn trino_core::Platform) {
            (self.renderer, self.platform)
        }

        fn pump(&mut self) {
            N3dsAssets::pump(self.renderer, self.audio, self.platform);
            self.audio.poll();
            self.platform.sample_heap();
        }

        /// The `entity layout` step's cells: a heap block per cell, freed
        /// before the next; refused when the heap has no such block.
        #[cfg(feature = "entity-layout")]
        fn with_scratch(
            &mut self,
            bytes: usize,
            f: &mut castle64::entity_layout::ScratchFn<'_>,
        ) -> bool {
            let mut v: alloc::vec::Vec<core::mem::MaybeUninit<u8>> = alloc::vec::Vec::new();
            if v.try_reserve_exact(bytes).is_err() {
                return false;
            }
            // SAFETY: `MaybeUninit` needs no initialization.
            unsafe { v.set_len(bytes) };
            f(&mut v, self.platform);
            true
        }
    }

    /// Asset groups (issue #56): load behind a loading bar (LZ4 decoded on
    /// the worker core), draw, unload, the heap back to its baseline, then
    /// 600 frames of load/unload.
    fn asset_groups(
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
        platform: &mut N3dsPlatform,
    ) -> Result<(), alloc::string::String> {
        let t0 = runtime::now_us();
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        let r = castle64::selftest::asset_groups(&mut host, 600)?;
        castle64::selftest::log_groups(host.platform, &r);
        runtime::log(&format!(
            "TRINO_STEP:asset groups took {}ms worker={}\n",
            runtime::now_us().wrapping_sub(t0) / 1000,
            trino_platform_3ds::worker::core().map_or(-1, i32::from)
        ));
        Ok(())
    }

    /// The cross-platform replay (issue #67): the PC's recording of
    /// castle64's bot, every state hash compared; the VFP's FPSCR beside it.
    fn replay_step(
        game: &mut castle64::Castle64Game,
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
        platform: &mut N3dsPlatform,
    ) -> Result<(), alloc::string::String> {
        let t0 = runtime::now_us();
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        // What the 3DS fed and hashed goes back over the debug channel as
        // `TRINO_REC:` lines: `test 3ds` holds it to the PC's file.
        let mut rec = trino_core::replay::LineSink::new(runtime::log);
        let r = castle64::selftest::replay(&mut host, game, false, Some(&mut rec))?;
        rec.end();
        castle64::selftest::log_replay(host.platform, &r);
        runtime::log(&format!(
            "TRINO_STEP:replay took {}ms fpscr={:#010x}\n",
            runtime::now_us().wrapping_sub(t0) / 1000,
            runtime::fpu_control()
        ));
        Ok(())
    }

    /// The GPU T&L path against the CPU's software T&L on one frame (fixed
    /// state, drawn by `draw`): the same frame drawn both ways must match
    /// within the GPU's float rounding, and the GPU must have drawn some of
    /// it. A wrong cull winding, projection or fog shows here as whole faces
    /// of the wrong color.
    fn gpu_tnl_frame(
        renderer: &mut N3dsRenderer,
        scene: &str,
        draw: &mut dyn FnMut(&mut N3dsRenderer),
    ) -> Result<(), alloc::string::String> {
        let mut grab = |renderer: &mut N3dsRenderer, gpu: bool| {
            renderer.set_gpu_tnl(gpu);
            // The LCD is double-buffered: draw the probed frame a few times.
            for _ in 0..3 {
                draw(renderer);
            }
            let stats = trino_core::Renderer::stats(renderer);
            let off = renderer.gpu_rejects().map(u32::from);
            let mut px = alloc::vec::Vec::with_capacity(40 * 24);
            for y in 0..24 {
                for x in 0..40 {
                    let c = trino_core::Renderer::read_pixel(renderer, x * 10 + 5, y * 10 + 5)
                        .unwrap_or(trino_core::Color::BLACK);
                    px.push(c);
                }
            }
            (stats, off, px)
        };
        let (cpu_stats, _, cpu) = grab(renderer, false);
        let (gpu_stats, off_gpu, gpu) = grab(renderer, true);
        renderer.set_gpu_tnl(true);
        let diff = |a: trino_core::Color, b: trino_core::Color| {
            let d = |x: u8, y: u8| (x as i32 - y as i32).unsigned_abs();
            d(a.r, b.r).max(d(a.g, b.g)).max(d(a.b, b.b))
        };
        let off = cpu
            .iter()
            .zip(&gpu)
            .filter(|(a, b)| diff(**a, **b) > 24)
            .count();
        let total: u32 = cpu.iter().zip(&gpu).map(|(a, b)| diff(*a, *b)).sum();
        runtime::log(&format!(
            "TRINO_STEP:gpu tnl {scene} draws={} of {} gpu_tris={} off_gpu={} cpu_draws_reference={} differ={off}/{} mean={:.2}\n",
            gpu_stats.tnl.gpu_draws,
            gpu_stats.models,
            gpu_stats.tnl.gpu_tris,
            trino_platform_3ds::off_gpu_list(&off_gpu),
            cpu_stats.tnl.gpu_draws,
            cpu.len(),
            total as f32 / cpu.len() as f32,
        ));
        if cpu_stats.tnl.gpu_draws != 0 {
            return Err(format!(
                "{scene}: {} GPU draws with the GPU path off",
                cpu_stats.tnl.gpu_draws
            ));
        }
        if gpu_stats.tnl.gpu_draws == 0 {
            return Err(format!("{scene}: no draw took the GPU path"));
        }
        // A few samples on silhouettes may flip (float24 vs f32 edges).
        if off * 50 > cpu.len() {
            return Err(format!(
                "{scene}: {off} of {} samples differ by more than 24",
                cpu.len()
            ));
        }
        Ok(())
    }

    /// The showcase's game, built in its box. By value it takes 47 KB of the
    /// 256 KB stack where it stands and 138 KB while it is built.
    #[inline(never)]
    fn boxed_showcase() -> alloc::boxed::Box<showcase::ShowcaseGame> {
        let mut b = alloc::boxed::Box::<showcase::ShowcaseGame>::new_uninit();
        // SAFETY: `write_blank` initializes every field of the box's
        // memory, sized and aligned for it.
        let mut b = unsafe {
            showcase::ShowcaseGame::write_blank(b.as_mut_ptr());
            b.assume_init()
        };
        b.reset(Vec2::new(400.0, 240.0));
        b
    }

    /// Report how deep the main stack went, and fail the self-test before its
    /// end: past it the run hangs without a word.
    fn check_stack(after: &str) -> bool {
        let (used, size) = (runtime::stack_used(), runtime::stack_size());
        runtime::log(&format!(
            "TRINO_STACK:{used} of {size} bytes after {after}\n"
        ));
        if used > size - 16 * 1024 {
            runtime::log(&format!(
                "TRINO_TEST_FAIL:stack: {used} of {size} bytes used after {after}: \
                 a large value on the stack (box it, or move it out of line)\n"
            ));
            return false;
        }
        true
    }

    /// [`gpu_tnl_frame`] on the castle64 hub (fresh game, fixed camera:
    /// white light, no fog) and on the showcase's first frame (its
    /// authored look: colored light and distance fog, which the vertex
    /// shader applies per vertex).
    fn gpu_tnl_check(
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
    ) -> Result<(), alloc::string::String> {
        let hub = &castle64::perf::SCENES[0];
        let mut g = alloc::boxed::Box::new(castle64::perf::scene_game(
            hub,
            Vec2::new(400.0, 240.0),
            audio,
        ));
        gpu_tnl_frame(renderer, "hub", &mut |r| g.render(r))?;
        drop(g);
        let mut demo = boxed_showcase();
        gpu_tnl_frame(renderer, "showcase-fog", &mut |r| demo.render(r))?;
        drop(demo);
        // A floor that runs to near the eye (issue #378): its bounding
        // sphere crosses the near plane, its vertices don't, and the GPU
        // takes it, clipping in hardware what leaves the screen.
        let camera = trino_core::Camera3 {
            eye: trino_core::Vec3::new(0.0, 3.0, -1.0),
            target: trino_core::Vec3::new(0.0, 0.0, 6.0),
            ..trino_core::Camera3::default()
        };
        let floor = trino_core::Mat34::from_rotation_scale_translation(
            trino_core::Vec3::ZERO,
            trino_core::Vec3::new(12.0, 0.2, 12.0),
            trino_core::Vec3::new(0.0, 0.0, 6.0),
        );
        let block = trino_core::ModelId::from_path("models/c64_block_stone");
        gpu_tnl_frame(renderer, "near-floor", &mut |r| {
            use trino_core::Renderer;
            r.begin_frame(trino_core::Color::BLACK);
            r.set_camera(&camera);
            r.set_light(&trino_core::render3d::DEFAULT_LIGHT);
            r.draw_model_matrix(
                block,
                &floor,
                trino_core::Material::VertexLit,
                &trino_core::ModelParams::DEFAULT,
            );
            r.end_frame();
        })?;
        // Water (ADR 0015): the sheet through water.v.pica against the CPU's
        // water T&L (swell, a ripple, fog-free sky, glint, both layers).
        let (camera, params, time, ripples) = castle64::selftest::gpu_water_scene();
        gpu_tnl_frame(renderer, "water", &mut |r| {
            castle64::selftest::water_scene(r, &camera, &params, time, &ripples)
        })
    }

    /// `TRINO_FRAME:<scene> avg_us= max_us= frames= fps= cpu_us= heap=`:
    /// 30 frames of a castle64 perf scene (render only). `avg_us` is the
    /// wall clock, GPU and vsync waits included; `cpu_us` the ARM11's own
    /// work, what the New 3DS's speedup changes; `heap` the heap in use and
    /// its peak since boot (issue #56).
    fn time_scene(
        scene: &castle64::perf::PerfScene,
        label: &str,
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
        platform: &mut N3dsPlatform,
    ) {
        const FRAMES: u32 = 30;
        let mut g = alloc::boxed::Box::new(castle64::perf::scene_game(
            scene,
            Vec2::new(400.0, 240.0),
            audio,
        ));
        g.render(renderer);
        let _ = renderer.take_wait_us();
        // `--trace` builds: the scene's frames as a session (issue #62).
        let tracing = runtime::trace_start();
        trino_core::trace::restart();
        let (mut total, mut cpu, mut max) = (0u32, 0u32, 0u32);
        for _ in 0..FRAMES {
            let t0 = runtime::now_us();
            let zone = trino_core::trace::Zone::begin("render");
            g.render(renderer);
            zone.end();
            let us = runtime::now_us().wrapping_sub(t0);
            total += us;
            cpu += us.saturating_sub(renderer.take_wait_us());
            max = max.max(us);
        }
        if tracing {
            runtime::trace_flush(&format!("3ds-{}", scene.name), &mut 0);
        }
        let avg = total / FRAMES;
        platform.sample_heap();
        let mut stereo = alloc::string::String::new();
        let _ = trino_core::Renderer::stats(renderer)
            .stereo
            .write(&mut stereo);
        runtime::log(&format!(
            "TRINO_FRAME:{}{label} avg_us={avg} max_us={max} frames={FRAMES} fps={} cpu_us={} {} {stereo}\n",
            scene.name,
            1_000_000 / avg.max(1),
            cpu / FRAMES,
            trino_core::Platform::memory(platform).heap_field()
        ));
    }

    /// The `--trace` session of the worker check's jobs (`cargo xtask test
    /// 3ds --trace` finds them on the worker track, issue #130).
    const WORKER_SESSION: &str = "3ds-worker";

    /// The worker core (issue #54 Phase 3): eight jobs on the second core
    /// compute what the main thread computes meanwhile, and match it. Logs
    /// `TRINO_STEP:worker core=2 queued=8 …` (core -1: inline, no worker).
    fn worker_check() -> Result<alloc::string::String, alloc::string::String> {
        use core::sync::atomic::{AtomicU32, Ordering};
        use trino_platform_3ds::worker;
        const JOBS: usize = 8;
        static OUT: [AtomicU32; JOBS] = [const { AtomicU32::new(0) }; JOBS];
        fn work(i: u32) -> u32 {
            let mut x = 0x9E37_79B9u32 ^ i.wrapping_mul(0x85EB_CA6B);
            for _ in 0..40_000 {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
            }
            x
        }
        extern "C" fn job(i: u32) {
            OUT[i as usize].store(work(i), Ordering::Release);
        }
        let core = worker::start();
        // `--trace` builds: the jobs as a session of their own, each a `job`
        // zone on the worker track (issue #130).
        let tracing = runtime::trace_start();
        if tracing {
            trino_core::trace::restart();
        }
        let t0 = runtime::now_us();
        let queued = (0..JOBS as u32).filter(|&i| worker::submit(job, i)).count();
        let want: [u32; JOBS] = core::array::from_fn(|i| work(i as u32));
        worker::wait();
        let us = runtime::now_us().wrapping_sub(t0);
        if tracing {
            runtime::trace_flush(WORKER_SESSION, &mut 0);
        }
        for (i, w) in want.iter().enumerate() {
            if OUT[i].load(Ordering::Acquire) != *w {
                return Err(format!("worker: job {i} computed the wrong value"));
            }
        }
        Ok(format!(
            "TRINO_STEP:worker core={} queued={queued} us={us}\n",
            core.map_or(-1, i32::from)
        ))
    }

    /// Deterministic self-check exercising 3D physics + render + assets,
    /// reporting through the debug channel: settle on the ground, walk
    /// toward the castle (+Z), then jump and land back.
    fn run_self_test(
        game: &mut castle64::Castle64Game,
        renderer: &mut N3dsRenderer,
        audio: &mut N3dsAudio,
        platform: &mut N3dsPlatform,
    ) {
        const DT: f32 = 1.0 / 60.0;
        // The game's own SD save folder (GitHub #119), before any step saves:
        // `cargo xtask test 3ds` seeded the folder every game shared before
        // it, and the first read must migrate that save (`seed=1`).
        runtime::log("TRINO_STEP:save folder\n");
        {
            let mut buf = [0u8; 64];
            let n = trino_core::Platform::save_read(platform, &mut buf).map_or(0, |n| n.min(64));
            let status = trino_core::Platform::save_status(platform);
            runtime::log(&format!(
                "TRINO_STEP:save folder dir={} status={} len={n} seed={}\n",
                platform.save_dir(),
                status.label(),
                (&buf[..n] == b"trino-119-legacy-seed") as u8
            ));
        }
        // 0) Engine services through the portable traits (text, blobs, save).
        if let Err(e) = castle64::selftest::engine_checks(renderer, platform) {
            runtime::log(&format!("TRINO_TEST_FAIL:engine: {e}\n"));
            while runtime::running() {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
            return;
        }
        runtime::log("TRINO_STEP:worker\n");
        match worker_check() {
            Ok(line) => runtime::log(&line),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        runtime::log("TRINO_STEP:asset groups\n");
        if let Err(e) = asset_groups(renderer, audio, platform) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            while runtime::running() {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
            return;
        }
        runtime::log("TRINO_STEP:replay\n");
        if let Err(e) = replay_step(game, renderer, audio, platform) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            while runtime::running() {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
            return;
        }
        runtime::log("TRINO_STEP:audio\n");
        if let Err(e) = castle64::selftest::audio_checks(audio) {
            runtime::log(&format!("TRINO_TEST_FAIL:audio: {e}\n"));
            while runtime::running() {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
            return;
        }
        // Each codec plays and finishes, the music streams from the RomFS
        // with no underrun, a duck rule ramps (issue #53).
        runtime::log("TRINO_STEP:audio codecs\n");
        let codecs = castle64::selftest::audio_codecs(audio, |a| {
            a.poll();
            trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
            trino_core::Renderer::end_frame(renderer);
        })
        .map_err(alloc::string::String::from)
        .and_then(|s| {
            // The streaming thread shares the worker's second core (#54):
            // one grant, the same core on either model (0: neither had one).
            let worker = trino_platform_3ds::worker::core().map_or(0, u32::from);
            if audio.stream_core() == worker {
                Ok(s)
            } else {
                Err(format!(
                    "the audio thread runs on core {}, the worker on {worker}",
                    audio.stream_core()
                ))
            }
        });
        match codecs {
            Ok(s) => runtime::log(&format!(
                "TRINO_AUDIO: voices={} streams={} resident_bytes={} stream_bytes={} underruns={} streamed_frames={} stream_core={}\n",
                s.voices,
                s.streams,
                s.resident_bytes,
                s.stream_bytes,
                s.underruns,
                s.streamed_frames,
                audio.stream_core()
            )),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:audio codecs: {e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        // Pitch through the DSP's rate, a voice pool over its four voice
        // channels, the music's pause (Bongo-Kart #175, #177, #179).
        runtime::log("TRINO_STEP:audio control\n");
        let control = castle64::selftest::audio_control(audio, |a| {
            a.poll();
            trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
            trino_core::Renderer::end_frame(renderer);
            runtime::now_us()
        });
        match control {
            Ok(t) => runtime::log(&format!(
                "TRINO_STEP:audio control ok: pitch 2x {} us, 1x {} us, 0.5x {} us\n",
                t[0], t[1], t[2]
            )),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        runtime::log("TRINO_STEP:input\n");
        if let Err(e) = castle64::selftest::idle_input_checks(&mut N3dsInput::new()) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            while runtime::running() {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
            return;
        }
        // Local players (issue #67): one player on the 3DS.
        runtime::log("TRINO_STEP:players\n");
        match castle64::selftest::players_checks(&mut N3dsInput::new()) {
            Ok(r) => castle64::selftest::log_players(platform, &r),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        // The consoles' lockstep (issue #117) on the ARM11, then the local
        // wireless service it rides on (Azahar emulates `uds`; a failure is
        // reported, not fatal: no network is joined here).
        match castle64::selftest::lockstep_checks() {
            Ok(r) => castle64::selftest::log_lockstep(platform, &r),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        match trino_platform_3ds::uds::init() {
            Ok(()) => {
                runtime::log("TRINO_UDS: probe init=ok\n");
                trino_platform_3ds::uds::exit();
            }
            Err(r) => runtime::log(&format!("TRINO_UDS: probe init={r:#x}\n")),
        }
        runtime::log("TRINO_STEP:showcase demo\n");
        // 0b) Collision from scenes + runtime entities: the showcase demo
        // (editor scene exported to code) plays through every coin to the goal.
        {
            let mut demo = boxed_showcase();
            let mut n = 0u32;
            let result = showcase::run_demo(&mut demo, |g, input| {
                g.update(input, audio, 1.0 / 60.0);
                // Physics every frame; render 1:32 — the emulators run the
                // full-scene software T&L well below real time.
                if n % 32 == 0 {
                    g.render(renderer);
                }
                n += 1;
            });
            if let Err(e) = result {
                runtime::log(&format!("TRINO_TEST_FAIL:showcase: {e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
            // The route wades across the river (ripples, splashes, water).
            if demo.splashes == 0 {
                runtime::log("TRINO_TEST_FAIL:showcase: the demo never entered the river\n");
            }
        }
        if !check_stack("the showcase demo") {
            return;
        }
        runtime::log("TRINO_STEP:baked scene\n");
        // 0c) The same level baked as data ([scenes.showcase] -> TSCN blob),
        // parsed at runtime, must equal the exported code and play through.
        {
            let mut n = 0u32;
            let result = showcase::check_baked_in(platform, &mut boxed_showcase(), |g, input| {
                g.update(input, audio, 1.0 / 60.0);
                // Physics every frame; render 1:32 — the emulators run the
                // full-scene software T&L well below real time.
                if n % 32 == 0 {
                    g.render(renderer);
                }
                n += 1;
            });
            if let Err(e) = result {
                runtime::log(&format!("TRINO_TEST_FAIL:baked scene: {e}\n"));
                while runtime::running() {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
                return;
            }
        }
        // Render 1:4 — a lógica roda todo frame (determinismo intacto); o
        // Azahar emula a cena 3D cheia abaixo do tempo real.
        let mut frame_no = 0u32;
        let mut frame = |game: &mut castle64::Castle64Game,
                         renderer: &mut N3dsRenderer,
                         audio: &mut N3dsAudio,
                         input: &InputState| {
            game.update(input, audio, DT);
            if frame_no % 4 == 0 {
                game.render(renderer);
            }
            frame_no += 1;
            audio.poll();
        };
        let idle = InputState::default();
        let mut fwd = InputState::default();
        fwd.set(Button::DpadUp, true);
        let mut jump = InputState::default();
        jump.set(Button::A, true);

        let fail = |msg: alloc::string::String| {
            runtime::log(&format!("TRINO_TEST_FAIL:{msg}\n"));
        };

        // 1) Gravity settles the player on the hub floor.
        for _ in 0..60 {
            frame(game, renderer, audio, &idle);
        }
        if !game.on_ground || game.vel.y != 0.0 {
            fail(format!("did not settle: on_ground={}", game.on_ground));
        } else {
            let ground_y = game.pos.y;
            let z0 = game.pos.z;
            // 2) Walking moves toward the castle (+Z, world units).
            for _ in 0..30 {
                frame(game, renderer, audio, &fwd);
            }
            let walked = game.pos.z - z0;
            // 3) Jump rises (Y-up) and lands back at the same height.
            // Hold A through the ascent: releasing early cuts the jump
            // (variable-height jumps).
            for _ in 0..14 {
                frame(game, renderer, audio, &jump);
            }
            let mut peak = ground_y;
            let mut landed = false;
            for _ in 0..150 {
                frame(game, renderer, audio, &idle);
                if game.pos.y > peak {
                    peak = game.pos.y;
                }
                if game.on_ground {
                    landed = true;
                    break;
                }
            }
            if walked < 1.5 {
                fail(format!("walked only {walked}"));
            } else if peak < ground_y + 1.0 {
                fail(format!("jump peak {peak} vs ground {ground_y}"));
            } else if !landed || (game.pos.y - ground_y).abs() > 0.01 {
                fail(format!("landing y {} vs {ground_y}", game.pos.y));
            } else {
                // 4) E2E: o bot joga hub → green hills inteira → estrela.
                let mut bot = castle64::bot::Bot::new(castle64::bot::GREEN_RUN);
                let mut frames = 0u32;
                let mut bot_ok = true;
                while !bot.done() {
                    let input = bot.drive(game);
                    frame(game, renderer, audio, &input);
                    frames += 1;
                    if bot.frames_in_step() > 1800 || frames > 60 * 100 {
                        fail(format!("bot stuck at step {}", bot.step_index()));
                        bot_ok = false;
                        break;
                    }
                }
                if bot_ok && (game.star_count() != 1 || game.level != 0) {
                    fail(format!(
                        "bot run ended with {} stars, level {}",
                        game.star_count(),
                        game.level
                    ));
                } else if bot_ok {
                    // 5) Emulator frame of a fixed castle64 state (the hub
                    // perf scene, fresh game): `cargo xtask test 3ds`
                    // compares it with tests/golden/3ds/castle64_hub.png
                    // within a tolerance, and xtask/tests/n3ds_parity.rs
                    // holds the PC's N3ds look to the same image. Then the
                    // touch screen of the same frame (castle64's map panel:
                    // 2D plus a 3D star), castle64_hub_bottom.png.
                    let drawn = gpu_tnl_check(renderer, audio);
                    if !check_stack("gpu tnl") {
                        return;
                    }
                    if let Err(e) = drawn {
                        fail(format!("gpu tnl: {e}"));
                        while runtime::running() {
                            frame(game, renderer, audio, &idle);
                        }
                        return;
                    }
                    runtime::log("TRINO_STEP:golden frame\n");
                    let hub = &castle64::perf::SCENES[0];
                    let mut g = alloc::boxed::Box::new(castle64::perf::scene_game(
                        hub,
                        Vec2::new(400.0, 240.0),
                        audio,
                    ));
                    for _ in 0..3 {
                        g.render(renderer);
                    }
                    renderer.dump_framebuffer();
                    renderer.dump_framebuffer_bottom();
                    drop(g);
                    // Every castle64 level timed on this hardware (reported
                    // only: the New 3DS's speedup against the old clock,
                    // issue #54; `--accurate-timing` for the GPU's share).
                    for scene in castle64::perf::SCENES {
                        time_scene(scene, "", renderer, audio, platform);
                    }
                    // The same levels in stereo (issue #63): the slider
                    // fixed at full, both eyes per frame (`stereo=on@100%`,
                    // or `budget` where the Auto policy dropped an eye).
                    renderer.set_stereo_slider_override(Some(1.0));
                    for scene in castle64::perf::SCENES {
                        time_scene(scene, "-stereo", renderer, audio, platform);
                    }
                    renderer.set_stereo_slider_override(None);
                    // 6) The showcase's touch panel (metrics + look
                    // toggles) read back: button fills by state and edges,
                    // a top-screen click ignored, two FOG taps through
                    // `update`. Last, so the toggles leak into nothing;
                    // its final frame (the default panel) is the third
                    // golden, showcase_bottom.png.
                    runtime::log("TRINO_STEP:showcase panel\n");
                    match showcase::panel::check_panel_in(&mut boxed_showcase(), renderer, audio) {
                        Ok(true) => {
                            runtime::log("TRINO_STEP:showcase panel probed\n");
                            renderer.dump_framebuffer_bottom();
                            // 7) The showcase's river (ADR 0015) under its
                            // scene camera, the hero wading in: the fourth
                            // golden, showcase_river.png (top screen).
                            runtime::log("TRINO_STEP:river golden frame\n");
                            let mut g = boxed_showcase();
                            showcase::perf::river_scene(&mut g, Vec2::new(400.0, 240.0), audio);
                            for _ in 0..3 {
                                g.render(renderer);
                            }
                            renderer.dump_framebuffer();
                            drop(g);
                            // 8) One card per 3DS texture format (#52), as
                            // sprites and textured 3D: the fifth golden,
                            // texture_formats.png (top screen).
                            runtime::log("TRINO_STEP:texture formats golden frame\n");
                            castle64::selftest::draw_texture_formats(renderer, true);
                            renderer.dump_framebuffer();
                            // 9) Animation (issue #65): last, its group
                            // loaded and unloaded after everything else.
                            let mut host = GroupHost {
                                renderer: &mut *renderer,
                                audio: &mut *audio,
                                platform: &mut *platform,
                            };
                            let anim = castle64::selftest::anim_steps(&mut host);
                            if let Err(e) = anim {
                                fail(format!("{e}"));
                            }
                            // The demo story (issue #380), its groups in and
                            // out; its golden is the top screen and the
                            // captions' touch screen.
                            runtime::log("TRINO_STEP:story\n");
                            let mut host = GroupHost {
                                renderer: &mut *renderer,
                                audio: &mut *audio,
                                platform: &mut *platform,
                            };
                            let story = castle64::story_check::run(&mut host)
                                .and_then(|_| castle64::story_check::golden(&mut host));
                            match story {
                                Ok(()) => {
                                    renderer.dump_framebuffer();
                                    renderer.dump_framebuffer_bottom();
                                    castle64::story_check::release(platform);
                                }
                                Err(e) => fail(format!("{e}")),
                            }
                            // The whole run's streaming: castle64's music
                            // played through every step above.
                            let s = trino_core::Audio::audio_stats(audio);
                            runtime::log(&format!(
                                "TRINO_AUDIO: run voices={} streams={} resident_bytes={} stream_bytes={} underruns={} streamed_frames={} t={}ms\n",
                                s.voices,
                                s.streams,
                                s.resident_bytes,
                                s.stream_bytes,
                                s.underruns,
                                s.streamed_frames,
                                runtime::now_us() / 1000
                            ));
                            let fits = check_stack("the whole run");
                            if anim.is_ok() && story.is_ok() && fits {
                                runtime::log("TRINO_TEST_PASS\n");
                            }
                        }
                        Ok(false) => fail("showcase panel: no second screen to probe".into()),
                        Err(e) => fail(format!("{e}")),
                    }
                }
            }
        }
        while runtime::running() {
            frame(game, renderer, audio, &idle);
        }
    }
}
