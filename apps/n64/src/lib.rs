//! N64 glue crate. Builds as a **staticlib** for the mips-nintendo64-none
//! target; the final ELF is linked inside the Docker toolchain image against
//! the C shim + libdragon (see `xtask/src/n64.rs`). On host targets it
//! compiles to an empty staticlib so `--workspace` stays green.
//!
//! The C shim's `main()` (libdragon entry) calls `trino_rust_main`;
//! everything else is Rust.
//!
//! Test protocol: when the DFS contains `test_mode` (written by
//! `cargo xtask test n64`), the ROM runs a self-check and prints
//! `TRINO_TEST_PASS` / `TRINO_TEST_FAIL:<reason>` over ISViewer, then keeps
//! rendering forever (the harness kills the emulator on match or timeout).

#![cfg_attr(target_os = "none", no_std)]
// `--features old-street` boots the walk instead: castle64's self-test is not
// in that ROM.
#![cfg_attr(feature = "old-street", allow(dead_code, unreachable_code, unused))]

#[cfg(target_os = "none")]
mod n64 {
    extern crate alloc;

    mod micro;

    use alloc::format;
    use trino_core::{Button, Game, InputState, Vec2};
    use trino_platform_n64::{N64Assets, N64Audio, N64Input, N64Platform, N64Renderer, runtime};

    /// Print the trace ring as `session` and log what printing it cost
    /// (`TRINO_TRACE_FLUSH:` lines, ISViewer's cost per line; issue #79).
    fn trace_flush_logged(session: &str) {
        let (lines, us) = runtime::trace_flush_timed(session, &mut 0);
        runtime::log(&format!(
            "TRINO_TRACE_FLUSH:{session} lines={lines} us={us} us_per_line={}\n",
            us.checked_div(lines).unwrap_or(0)
        ));
    }

    /// See `trino_rust_main`.
    const RSP_ARENA_BYTES: u32 = 64 * 1024;

    /// MEASUREMENT ONLY (not committed): the replay, each frame timed.
    #[cfg(feature = "old-street")]
    fn walk_times(host: &mut trino_platform_n64::N64Host, walk: &mut old_street::OldStreetGame) {
        let Some(mut s) = host.channel_session(walk) else {
            return;
        };
        let mut i = 0u32;
        loop {
            let live = host.poll_players();
            let Some((players, dt)) = s.input(&live, 1.0 / 60.0) else {
                break;
            };
            host.platform.players.publish_players(&players);
            N64Assets::pump(&mut host.renderer, &mut host.audio, &mut host.platform);
            let input = players.players[0];
            let r = host.measure(walk, 1, dt, |_| input);
            host.platform.sample_heap();
            host.platform.tick();
            runtime::log(&format!(
                "TRINO_FT:{i} us={} upd={} tnl={} sort={} sub={} spr={} end={} drain={} draws={} rsp={} culled={} d2={}\n",
                r.avg_us, r.update_us, r.tnl_us, r.sort_us, r.submit_us, r.sprites_us,
                r.end_us, r.drain_us, r.draws, r.rsp_draws, r.culled, r.draws2d
            ));
            let c = trino_platform_n64::prof::window();
            if c.iter().any(|v| *v != 0) {
                let mut line = format!("TRINO_CNT:{i}");
                for (n, v) in trino_platform_n64::prof::NAMES.iter().zip(c) {
                    line.push_str(&format!(" {n}={v}"));
                }
                line.push('\n');
                runtime::log(&line);
            }
            if option_env!("TRINO_WALK_DUMP").is_some() && [120, 300, 500, 700, 880].contains(&i) {
                host.dump_framebuffer();
            }
            s.after(walk, &players, dt);
            i += 1;
        }
        s.finish();
        runtime::log(&format!(
            "TRINO_SLACK: heap={:?} stack={} {:?}\n",
            runtime::heap(),
            host.stack_used(),
            trino_core::Platform::memory(&host.platform)
        ));
        runtime::log("TRINO_REPLAY_DONE\n");
        loop {
            walk.render(&mut host.renderer);
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn trino_rust_main() {
        runtime::init();
        runtime::log("TRINO_BOOT\n");

        // A small region of its own for the RSP mesh copies (GitHub #110),
        // before anything else takes the heap: the boot copies fill it and
        // the rest share the heap, so every run exercises the arena's
        // alloc, spill and free. Measured on the base tier: a region with
        // room to spare costs the heap its big blocks (416 KB: a 79 KB
        // batch no longer fit), and without one the strider group's load
        // and unload leave `top=` intact.
        N64Renderer::reserve_rsp_arena(RSP_ARENA_BYTES);
        let mut renderer = N64Renderer::new();
        let mut audio = N64Audio::new();
        let input = N64Input::new();
        let mut platform = N64Platform::new();
        N64Assets::load_all(&mut renderer, &mut audio, &mut platform);

        // `TRINO_N64_GAME=old-street`: the walk into house A
        // (`examples/old-street`, issue #361), replaying `/replay.trec` when
        // the ROM has one. It never returns, so castle64 is not in that ROM.
        // (Not a function of its own for castle64: moving the renderer and
        // the platform into one cost 9 KB of the 64 KB stack.)
        #[cfg(feature = "old-street")]
        {
            let mut walk = old_street::OldStreetGame::new(Vec2::new(320.0, 240.0));
            let mut host = trino_platform_n64::N64Host {
                renderer,
                audio,
                input,
                platform,
            };
            walk_times(&mut host, &mut walk);
            host.run_named(&mut walk, "n64-old-street")
        }

        let mut game = castle64::Castle64Game::new(Vec2::new(320.0, 240.0));

        // `cargo xtask save soak n64` (issue #121): save a counter, an
        // EEPROM block a frame, until the power goes.
        if N64Assets::exists("/save_soak") {
            let mut soak = castle64::soak::SaveSoak::boot(&mut platform);
            loop {
                soak.step(&mut platform);
                trino_core::Renderer::begin_frame(&mut renderer, trino_core::Color::rgb(60, 0, 0));
                trino_core::Renderer::end_frame(&mut renderer);
            }
        }
        if N64Assets::exists("/test_mode") {
            run_self_test(&mut game, &mut renderer, &mut audio, &mut platform);
        } else {
            // The player's progress on the EEPROM (issue #121).
            game.set_saves(true);
        }

        // Play (or replay / record, issue #67) through the engine's host
        // loop; `run n64 --trace` names the session after castle64.
        let mut host = trino_platform_n64::N64Host {
            renderer,
            audio,
            input,
            platform,
        };
        host.run_named(&mut game, "n64-castle64")
    }

    /// The `asset groups` step's backends and the loader's frame.
    struct GroupHost<'a> {
        renderer: &'a mut N64Renderer,
        audio: &'a mut N64Audio,
        platform: &'a mut N64Platform,
    }

    impl castle64::selftest::GroupHost for GroupHost<'_> {
        fn parts(&mut self) -> (&mut dyn trino_core::Renderer, &mut dyn trino_core::Platform) {
            (self.renderer, self.platform)
        }

        fn pump(&mut self) {
            N64Assets::pump(self.renderer, self.audio, self.platform);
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

        /// The RSP's skeleton path against the CPU T&L (issue #112's parity
        /// check for layered poses).
        fn set_hardware_tnl(&mut self, on: bool) -> bool {
            self.renderer.set_rsp(on);
            true
        }
    }

    /// Asset groups (issue #56): load behind a loading bar, draw, unload,
    /// the heap back to its baseline, then 1 000 frames of load/unload.
    #[inline(never)]
    fn asset_groups(renderer: &mut N64Renderer, audio: &mut N64Audio, platform: &mut N64Platform) {
        runtime::log("TRINO_STEP:asset groups\n");
        let t0 = runtime::now_us();
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        match castle64::selftest::asset_groups(&mut host, 1_000) {
            Ok(r) => {
                castle64::selftest::log_groups(host.platform, &r);
                runtime::log(&format!(
                    "TRINO_STEP:asset groups took {}ms\n",
                    runtime::now_us().wrapping_sub(t0) / 1000
                ));
            }
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                loop {
                    trino_core::Renderer::begin_frame(host.renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(host.renderer);
                }
            }
        }
    }

    /// The cross-platform replay (issue #67): the PC's recording of
    /// castle64's bot, every state hash compared; the FPU's control word
    /// beside it.
    #[inline(never)]
    fn replay_step(
        game: &mut castle64::Castle64Game,
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
        platform: &mut N64Platform,
    ) {
        runtime::log("TRINO_STEP:replay\n");
        let t0 = runtime::now_us();
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        // What the N64 fed and hashed goes back over ISViewer as
        // `TRINO_REC:` lines: `test n64` holds it to the PC's file.
        let mut rec = trino_core::replay::LineSink::new(runtime::log);
        match castle64::selftest::replay(&mut host, game, false, Some(&mut rec)) {
            Ok(r) => {
                rec.end();
                castle64::selftest::log_replay(host.platform, &r);
                runtime::log(&format!(
                    "TRINO_STEP:replay took {}ms fcr31={:#010x}\n",
                    runtime::now_us().wrapping_sub(t0) / 1000,
                    runtime::fpu_control()
                ));
            }
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                loop {
                    trino_core::Renderer::begin_frame(host.renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(host.renderer);
                }
            }
        }
    }

    /// The demo story through its asset groups (issue #380), and its
    /// golden frame.
    #[cfg(feature = "story-check")]
    #[inline(never)]
    fn story_step(renderer: &mut N64Renderer, audio: &mut N64Audio, platform: &mut N64Platform) {
        runtime::log("TRINO_STEP:story\n");
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        let done = castle64::story_check::run(&mut host)
            .and_then(|_| castle64::story_check::golden(&mut host));
        if let Err(e) = done {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            loop {
                trino_core::Renderer::begin_frame(host.renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(host.renderer);
            }
        }
        host.renderer.dump_framebuffer();
        castle64::story_check::release(host.platform);
    }

    /// The `decals` step's corner (issue #373), kept as the `decals_corner`
    /// golden.
    #[inline(never)]
    fn decals_golden(renderer: &mut N64Renderer, audio: &mut N64Audio, platform: &mut N64Platform) {
        runtime::log("TRINO_STEP:decals golden frame\n");
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        if let Err(e) = castle64::selftest::decals_picture(&mut host) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            return;
        }
        host.renderer.dump_framebuffer();
        decals_cost(host.renderer);
        trino_core::Platform::unload_group(host.platform, castle64::selftest::DECALS_GROUP);
    }

    /// What the corner's mark adds to its frame, on the console's clock, less
    /// the vsync wait (`TRINO_DECAL_COST:`, ADR 0129).
    #[inline(never)]
    fn decals_cost(renderer: &mut N64Renderer) {
        const CALLS: u32 = 8;
        let mut measure = |mark: bool| {
            castle64::selftest::decals_frames(renderer, mark);
            renderer.start_profile();
            let t0 = runtime::now_us();
            for _ in 0..CALLS {
                castle64::selftest::decals_frames(renderer, mark);
            }
            let total = runtime::now_us().wrapping_sub(t0);
            let wait = renderer.take_profile().map_or(0, |p| p.stages.begin);
            let stats = trino_core::Renderer::stats(renderer);
            // (Three frames a call.)
            let us = total.saturating_sub(wait) / (3 * CALLS);
            (us, stats.tris + stats.tnl.rsp_tris)
        };
        let (off, walls) = measure(false);
        let (on, all) = measure(true);
        runtime::log(&format!(
            "TRINO_DECAL_COST: tris={} frame_us={off}->{on}\n",
            all.saturating_sub(walls)
        ));
    }

    /// The animation steps with the strider's group (issue #65).
    #[inline(never)]
    fn anim_steps(renderer: &mut N64Renderer, audio: &mut N64Audio, platform: &mut N64Platform) {
        // The heap's top block and the copies' largest free block around
        // the strider group's load and unload (#110: what a later big
        // copy can still get).
        let holes = |when: &str| {
            let [live, _, arena, used, largest] = N64Renderer::rsp_copy_stats();
            runtime::log(&format!(
                "TRINO_HEAP:top={} rsp={live} arena={used}/{arena} arena_free={largest} {when} \
                 the anim steps\n",
                runtime::heap_top_free()
            ));
        };
        holes("before");
        anim_steps_run(renderer, audio, platform);
        holes("after");
    }

    #[inline(never)]
    fn anim_steps_run(
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
        platform: &mut N64Platform,
    ) {
        let mut host = GroupHost {
            renderer,
            audio,
            platform,
        };
        if let Err(e) = castle64::selftest::anim_steps(&mut host) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            loop {
                trino_core::Renderer::begin_frame(host.renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(host.renderer);
            }
        }
    }

    /// The heap's high-water mark (issue #56), like [`check_stack`]: the
    /// peak since boot must leave [`HEAP_MARGIN`] of libdragon's heap free —
    /// what a game's next allocation (a level, a display list) needs to
    /// not fail at a random point.
    fn check_heap(after: &str, platform: &N64Platform, sampled: u32) -> bool {
        const HEAP_MARGIN: u32 = 128 * 1024;
        let mut m = trino_core::Platform::memory(platform);
        m.heap_peak = m.heap_peak.max(sampled);
        let [live, live_peak, arena, arena_used, _] = N64Renderer::rsp_copy_stats();
        runtime::log(&format!(
            "TRINO_HEAP:{}/{} peak={} top={} rsp={live}/{live_peak} arena={arena_used}/{arena} \
             after {after}\n",
            m.heap_used,
            m.heap_total,
            m.heap_peak,
            runtime::heap_top_free()
        ));
        if m.heap_peak + HEAP_MARGIN > m.heap_total {
            runtime::log(&format!(
                "TRINO_TEST_FAIL:heap: peak {} of {} bytes after {after} — less than {} KB \
                 left (move assets to a group, or shrink them: cargo xtask assets report)\n",
                m.heap_peak,
                m.heap_total,
                HEAP_MARGIN / 1024
            ));
            return false;
        }
        true
    }

    /// The heap's room at its tightest over the whole self-test (GitHub
    /// #186). The self-test's own code is taken from the heap: on the 4 MB
    /// console a step more once ran it out of memory in the middle of the
    /// palette meshes, on a layout of code no other machine had. Say how near
    /// that is, and fail here, by name, before it is.
    #[inline(never)]
    fn check_slack() -> bool {
        const SLACK: u32 = 32 * 1024;
        let low = runtime::heap_low();
        runtime::log(&format!(
            "TRINO_HEAP:slack={low} of {SLACK} at the least, over the whole self-test\n"
        ));
        if low < SLACK {
            runtime::log(&format!(
                "TRINO_TEST_FAIL:heap: {low} bytes were left at the tightest, under {SLACK} \
                 (give back what a step no longer needs: `forget_meshes` in micro.rs)\n"
            ));
        }
        low >= SLACK
    }

    // Steps 0b–0d share one ShowcaseGame (~25 KB), boxed once and reset in
    // place by each step: libdragon's main stack is 64 KB, and a game built
    // by value per step (constructor frame + the caller's slot) stacked
    // main + run_self_test + check_baked + from_baked past it — the
    // overflow corrupted memory and hung the ROM at random points. Each
    // step still runs out of line; `check_stack` guards the limit.

    /// An empty showcase game, written field by field into its box: never
    /// on the stack (`b.write(ShowcaseGame::with_screen(..))` still built it
    /// there first, 63.5 KB of the 64), and no 44 KB `static` blank to copy
    /// from (issue #66 gave that RDRAM back to the base N64's heap). The
    /// steps reset it in place.
    #[inline(never)]
    fn boxed_showcase() -> alloc::boxed::Box<showcase::ShowcaseGame> {
        let mut b = alloc::boxed::Box::<showcase::ShowcaseGame>::new_uninit();
        // SAFETY: `write_blank` initializes every field of the box's
        // memory, sized and aligned for it.
        unsafe {
            showcase::ShowcaseGame::write_blank(b.as_mut_ptr());
            b.assume_init()
        }
    }

    #[inline(never)]
    fn showcase_demo(
        demo: &mut showcase::ShowcaseGame,
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
    ) {
        runtime::log("TRINO_STEP:showcase demo\n");
        // 0b) Collision from scenes + runtime entities: the showcase demo
        // (editor scene exported to code) plays through every coin to the
        // goal, wading across the river (ripples, splashes, the water draws).
        demo.reset(Vec2::new(320.0, 240.0));
        let mut n = 0u32;
        let result = showcase::run_demo(demo, |g, input| {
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
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
        if demo.splashes == 0 {
            runtime::log("TRINO_TEST_FAIL:showcase: the demo never entered the river\n");
        }
    }

    #[inline(never)]
    fn showcase_baked(
        game: &mut showcase::ShowcaseGame,
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
        platform: &mut N64Platform,
    ) {
        runtime::log("TRINO_STEP:baked scene\n");
        // 0c) The same level baked as data ([scenes.showcase] -> TSCN blob),
        // parsed at runtime, must equal the exported code and play through.
        let mut n = 0u32;
        let result = showcase::check_baked_in(platform, game, |g, input| {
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
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
    }

    #[inline(never)]
    fn showcase_golden(g: &mut showcase::ShowcaseGame, renderer: &mut N64Renderer) {
        // 0d) Emulator golden image: the showcase's first frame (fixed state,
        // deterministic T&L), dumped over ISViewer; `cargo xtask test n64`
        // compares it with tests/golden/n64/showcase.png (--bless writes it).
        runtime::log("TRINO_STEP:golden frame\n");
        g.reset(Vec2::new(320.0, 240.0));
        g.render(renderer);
        renderer.dump_framebuffer();
    }

    /// The `showcase-river` perf scene (`showcase::perf`): its frames timed
    /// per stage and per model on the console's clock.
    #[inline(never)]
    fn water_perf(renderer: &mut N64Renderer, audio: &mut N64Audio) {
        // Streamed RSP draws (`set_rsp_stream`, as the football template's
        // host sets them): the river's surfaces go to the overlay as they
        // are issued, so the RSP draws while the CPU builds the next.
        let stream0 = renderer.rsp_stream();
        renderer.set_rsp_stream(true);
        let mut g = boxed_showcase();
        // `micro-river` first: the river alone (issue #69's 1.2 ms budget
        // read directly), gated like the scenes.
        showcase::perf::micro_river_scene(&mut g, Vec2::new(320.0, 240.0));
        let (ids, n_ids) = showcase::perf::micro_river_ids(&g);
        // Unmeasured frames first: the draw memo is built on the first.
        for _ in 0..showcase::perf::WARM_FRAMES {
            showcase::perf::micro_river_render(&g, &ids[..n_ids], renderer);
        }
        let mut times = trino_core::perf::FrameTimes::default();
        let v0 = runtime::vblanks();
        // `--trace` builds: each measured scene is a session (issue #62).
        trino_core::trace::restart();
        renderer.start_profile();
        for _ in 0..showcase::perf::MEASURE_FRAMES {
            let t0 = runtime::now_us();
            showcase::perf::micro_river_update(&mut g);
            let t1 = runtime::now_us();
            showcase::perf::micro_river_render(&g, &ids[..n_ids], renderer);
            let t2 = runtime::now_us();
            times.update += t1.wrapping_sub(t0);
            times.render += t2.wrapping_sub(t1);
        }
        times.vblanks = runtime::vblanks().wrapping_sub(v0);
        if let Some(p) = renderer.take_profile() {
            let mut report = alloc::string::String::new();
            renderer.write_report(&p, showcase::perf::MICRO_RIVER, &times, &mut report);
            runtime::log(&report);
        }
        if trino_core::trace::is_on() {
            trace_flush_logged(&format!("n64-{}", showcase::perf::MICRO_RIVER));
        }
        showcase::perf::river_scene(&mut g, Vec2::new(320.0, 240.0), audio);
        for _ in 0..showcase::perf::WARM_FRAMES {
            g.render(renderer);
        }
        let idle = InputState::default();
        let mut times = trino_core::perf::FrameTimes::default();
        let v0 = runtime::vblanks();
        trino_core::trace::restart();
        renderer.start_profile();
        for _ in 0..showcase::perf::MEASURE_FRAMES {
            let t0 = runtime::now_us();
            g.update(&idle, audio, showcase::perf::DT);
            let t1 = runtime::now_us();
            g.render(renderer);
            let t2 = runtime::now_us();
            times.update += t1.wrapping_sub(t0);
            times.render += t2.wrapping_sub(t1);
            audio.poll();
        }
        times.vblanks = runtime::vblanks().wrapping_sub(v0);
        if let Some(p) = renderer.take_profile() {
            let mut report = alloc::string::String::new();
            renderer.write_report(&p, showcase::perf::NAME, &times, &mut report);
            runtime::log(&report);
        }
        if trino_core::trace::is_on() {
            trace_flush_logged(&format!("n64-{}", showcase::perf::NAME));
        }
        // The third emulator golden: the river under the scene camera
        // (`tests/golden/n64/showcase_river.png`).
        runtime::log("TRINO_STEP:river golden frame\n");
        g.render(renderer);
        renderer.dump_framebuffer();
        renderer.set_rsp_stream(stream0);
    }

    /// The fourth emulator golden: blobs on a 256 m floor out to 100 m
    /// (`tests/golden/n64/shadows_far.png`), where the RDP's compressed z
    /// is coarsest: none may fight the floor.
    #[inline(never)]
    fn shadows_golden(renderer: &mut N64Renderer) {
        runtime::log("TRINO_STEP:shadows golden frame\n");
        castle64::selftest::shadow_far_scene(renderer);
        renderer.dump_framebuffer();
    }

    /// Step `shadow cost`: the 22 blob casters of `shadow_crowd_scene`
    /// timed with their blobs and without, per stage on the console's
    /// clock; the difference per blob is `N64_COST`'s blob term. Reported
    /// as `TRINO_SHADOW_COST:`; the frame with every blob must fit 30 fps
    /// (a Solid Eleven match's crowd, ADR 0025).
    #[inline(never)]
    fn shadow_cost(renderer: &mut N64Renderer) {
        use castle64::selftest::{SHADOW_CROWD, shadow_crowd_scene};
        const FRAMES: u32 = 16;
        runtime::log("TRINO_STEP:shadow cost\n");
        let mut measure = |shadows: bool| {
            for _ in 0..4 {
                shadow_crowd_scene(renderer, shadows);
            }
            renderer.start_profile();
            let t0 = runtime::now_us();
            for _ in 0..FRAMES {
                shadow_crowd_scene(renderer, shadows);
            }
            let total = runtime::now_us().wrapping_sub(t0) / FRAMES;
            let p = renderer.take_profile();
            let stage = |f: fn(&trino_core::perf::StageTimes) -> u32| {
                p.as_ref().map_or(0, |p| f(&p.stages) / FRAMES)
            };
            let blobs = trino_core::Renderer::stats(renderer).shadows.blobs;
            // The frame without its vsync wait (`begin`), as the perf
            // ceilings count it.
            (
                total.saturating_sub(stage(|s| s.begin)),
                stage(|s| s.tnl),
                stage(|s| s.sort + s.submit),
                blobs,
            )
        };
        let (off, off_tnl, off_submit, _) = measure(false);
        let (on, on_tnl, on_submit, blobs) = measure(true);
        let per = |a: u32, b: u32| a.saturating_sub(b) / (blobs as u32).max(1);
        runtime::log(&format!(
            "TRINO_SHADOW_COST: casters={SHADOW_CROWD} blobs={blobs} frame_us={off}->{on} \
             blob_us={} tnl_us_per_blob={} submit_us_per_blob={}\n",
            per(on, off),
            per(on_tnl, off_tnl),
            per(on_submit, off_submit),
        ));
        if blobs as usize != SHADOW_CROWD {
            runtime::log("TRINO_TEST_FAIL:shadow cost: not every caster drew its blob\n");
        }
        if on > trino_core::perf::FRAME_30FPS_US {
            runtime::log(&format!(
                "TRINO_TEST_FAIL:shadow cost: {SHADOW_CROWD} blob casters take {on} us, past \
                 the 30 fps frame\n"
            ));
        }
    }

    /// The hub perf scene's first frame, dumped for the second golden.
    #[inline(never)]
    fn castle64_golden(
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
        g: &mut castle64::Castle64Game,
    ) {
        // The RSP T&L path against the CPU path on a real frame: the hub
        // drawn both ways, 40x30 samples. Different cells mean the two
        // paths disagree (depth ties, lighting, a dropped mesh).
        let mut maps = alloc::vec![[[0u8; 40]; 30]; 2];
        for (k, rsp) in [false, true].into_iter().enumerate() {
            renderer.set_rsp(rsp);
            *g = castle64::perf::scene_game(
                &castle64::perf::SCENES[0],
                Vec2::new(320.0, 240.0),
                audio,
            );
            g.render(renderer);
            for y in 0..30u32 {
                for x in 0..40u32 {
                    let c = trino_core::Renderer::read_pixel(renderer, x * 8 + 4, y * 8 + 4)
                        .unwrap_or(trino_core::Color::BLACK);
                    maps[k][y as usize][x as usize] =
                        ((c.r as u32 + c.g as u32 * 3 + c.b as u32) / 5) as u8;
                }
            }
        }
        let mut differ = 0;
        for y in 0..30 {
            for x in 0..40 {
                differ += (maps[0][y][x].abs_diff(maps[1][y][x]) > 20) as u32;
            }
        }
        runtime::log(&format!(
            "TRINO_RSP:hub frame, RSP vs CPU T&L: {differ} of 1200 samples differ\n"
        ));
        if differ > 24 {
            for y in 0..30 {
                let line: alloc::string::String = (0..40)
                    .map(|x| {
                        if maps[0][y][x].abs_diff(maps[1][y][x]) > 20 {
                            '#'
                        } else {
                            '.'
                        }
                    })
                    .collect();
                runtime::log(&format!("TRINO_RSP:diff {y:02} {line}\n"));
            }
            runtime::log("TRINO_TEST_FAIL:rsp: the hub frame differs from the CPU path\n");
        }
        renderer.set_rsp(true);
        runtime::log("TRINO_STEP:castle64 golden frame\n");
        *g = castle64::perf::scene_game(&castle64::perf::SCENES[0], Vec2::new(320.0, 240.0), audio);
        g.render(renderer);
        renderer.dump_framebuffer();
    }

    /// One empty frame: the audio polled, a vblank passes.
    fn audio_frame(renderer: &mut N64Renderer, audio: &mut N64Audio) {
        audio.poll();
        trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
        trino_core::Renderer::end_frame(renderer);
    }

    /// Step `audio control` (Bongo-Kart #175, #177, #179): pitch scales a
    /// sound's length, a voice pool keeps its budget over the four voice
    /// channels, and what the N64 leaves to the defaults reads back so.
    #[inline(never)]
    fn audio_control(renderer: &mut N64Renderer, audio: &mut N64Audio) {
        runtime::log("TRINO_STEP:audio control\n");
        let run = castle64::selftest::audio_control(audio, |a| {
            audio_frame(renderer, a);
            runtime::now_us()
        });
        match run {
            Ok(t) => runtime::log(&format!(
                "TRINO_STEP:audio control ok: pitch 2x {} us, 1x {} us, 0.5x {} us\n",
                t[0], t[1], t[2]
            )),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                loop {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
            }
        }
    }

    /// Step `audio codecs` (issue #53): each codec plays and finishes, the
    /// stream delivers with no underrun, a duck rule ramps (castle64's
    /// `AudioCodecs`), then the counters as `TRINO_AUDIO:`.
    #[inline(never)]
    fn audio_codecs(renderer: &mut N64Renderer, audio: &mut N64Audio) {
        runtime::log("TRINO_STEP:audio codecs\n");
        match castle64::selftest::audio_codecs(audio, |a| audio_frame(renderer, a)) {
            Ok(s) => runtime::log(&format!(
                "TRINO_AUDIO: voices={} streams={} resident_bytes={} stream_bytes={} \
                 underruns={} streamed_frames={}\n",
                s.voices,
                s.streams,
                s.resident_bytes,
                s.stream_bytes,
                s.underruns,
                s.streamed_frames
            )),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:audio codecs: {e}\n"));
                loop {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
            }
        }
    }

    /// A menu's cost at the UI budget on the console's clock (issue #95):
    /// a 126-node screen laid out (a new data revision each time) and
    /// drawn, mean of 16. Reported as `TRINO_UI_COST:`, never gated.
    #[inline(never)]
    fn ui_cost(renderer: &mut N64Renderer) {
        use castle64::selftest::{UI_COST_SCREEN, UiCostData};
        use trino_core::{Renderer, UiEnv};
        const RUNS: u32 = 16;
        runtime::log("TRINO_STEP:ui cost\n");
        let mut ui = alloc::boxed::Box::new(trino_core::Ui::<128>::new());
        let (mut layout_us, mut draw_us) = (0u32, 0u32);
        for k in 0..RUNS + 1 {
            let data = UiCostData { revision: k };
            let env = UiEnv::of(renderer).with_data(&data);
            renderer.begin_frame(trino_core::Color::BLACK);
            let t0 = runtime::now_us();
            ui.prepare(renderer, &UI_COST_SCREEN, &env);
            let t1 = runtime::now_us();
            ui.draw(renderer, &UI_COST_SCREEN, &env);
            let t2 = runtime::now_us();
            renderer.end_frame();
            // The first run warms the caches.
            if k > 0 {
                layout_us += t1.wrapping_sub(t0);
                draw_us += t2.wrapping_sub(t1);
            }
        }
        let s = ui.stats();
        runtime::log(&format!(
            "TRINO_UI_COST: nodes={} draws={} layout_us={} draw_us={}\n",
            s.nodes,
            s.draws,
            layout_us / RUNS,
            draw_us / RUNS
        ));
    }

    /// The audio's cost on the console's clock (issue #53, the audio terms
    /// of `N64_COST`): `poll` timed with nothing playing, the theme
    /// (VADPCM, 44.1 kHz) alone, with two more VADPCM loops (22.05 kHz), and
    /// the Opus track; per second of output, so the frame rate drops out.
    /// Reported as `TRINO_AUDIO_COST:`, never gated.
    #[inline(never)]
    fn audio_cost(renderer: &mut N64Renderer, audio: &mut N64Audio) {
        use castle64::selftest::{AUDIO_OPUS, AUDIO_STREAM, WATER};
        use trino_core::{Audio, SoundId, SoundParams};
        const FLOW: SoundId = SoundId::from_path("sounds/river_flow");
        const WARM: u32 = 8;
        const FRAMES: u32 = 60;
        runtime::log("TRINO_STEP:audio cost\n");
        let mut measure = |name: &str, audio: &mut N64Audio, frames: u32| {
            for _ in 0..WARM {
                audio_frame(renderer, audio);
            }
            let c0 = audio.cost();
            for _ in 0..frames {
                audio_frame(renderer, audio);
            }
            let c1 = audio.cost();
            let samples = c1.samples().saturating_sub(c0.samples()).max(1);
            let per_s = |us: u32| us as u64 * c1.rate as u64 / samples;
            runtime::log(&format!(
                "TRINO_AUDIO_COST:{name} us_per_s={} rsp_us_per_s={} voices={} buffers={}\n",
                per_s(c1.poll_us.wrapping_sub(c0.poll_us)),
                per_s(c1.rsp_us.wrapping_sub(c0.rsp_us)),
                audio.audio_stats().voices,
                c1.buffers.wrapping_sub(c0.buffers)
            ));
        };
        audio.stop_music();
        measure("idle", audio, FRAMES);
        audio.play_music(AUDIO_STREAM, true);
        measure("vadpcm-1", audio, FRAMES);
        let a = audio.play_voice(WATER, &SoundParams::DEFAULT, true);
        let b = audio.play_voice(FLOW, &SoundParams::DEFAULT, true);
        measure("vadpcm-3", audio, FRAMES);
        for v in [a, b].into_iter().flatten() {
            audio.stop_voice(v);
        }
        audio.stop_music();
        // The Opus track is 0.66 s: measured while it plays.
        audio.play_music(AUDIO_OPUS, false);
        measure("opus-1", audio, 30);
        audio.stop_music();
    }

    /// Libdragon's main stack is 64 KB and nothing stops an overflow: it
    /// silently corrupts memory (interrupts push onto it too). Report the
    /// high-water mark and fail the self-test well before the limit.
    fn check_stack(after: &str) -> bool {
        const LIMIT: u32 = 60 * 1024;
        let used = runtime::stack_used();
        runtime::log(&format!("TRINO_STACK:{used} bytes after {after}\n"));
        if used > LIMIT {
            runtime::log(&format!(
                "TRINO_TEST_FAIL:stack: {used} of 65536 bytes used after {after} — \
                 a large value on the stack (boxed or out-of-line it)\n"
            ));
            return false;
        }
        true
    }

    /// Deterministic self-check exercising 3D physics + render + assets,
    /// reporting through the ISViewer channel: settle on the ground, walk
    /// toward the castle (+Z), then jump and land back.
    fn run_self_test(
        game: &mut castle64::Castle64Game,
        renderer: &mut N64Renderer,
        audio: &mut N64Audio,
        platform: &mut N64Platform,
    ) -> ! {
        const DT: f32 = 1.0 / 60.0;
        runtime::watchdog_start();
        // The micro scenes' big flat copy, cached first (GitHub #110).
        let micro_ready = micro::prewarm(renderer);
        // One castle64 game for every perf scene and golden below, boxed
        // first, while the heap is whole: a fresh 45 KB box per scene found
        // no block left on the base N64 once the later steps fragmented
        // the heap (issue #66). Dropped before the micro scenes, so their
        // growing batch buffers find that block free.
        let mut perf_game = alloc::boxed::Box::new(castle64::perf::scene_game(
            &castle64::perf::SCENES[0],
            Vec2::new(320.0, 240.0),
            audio,
        ));
        // 0) Engine services through the portable traits (text, blobs, save).
        if let Err(e) = castle64::selftest::engine_checks(renderer, platform) {
            runtime::log(&format!("TRINO_TEST_FAIL:engine: {e}\n"));
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
        runtime::log(&format!(
            "TRINO_STACK:{} bytes t={}ms\n",
            runtime::stack_used(),
            runtime::now_us() / 1000
        ));
        asset_groups(renderer, audio, platform);
        runtime::log("TRINO_STEP:audio\n");

        if let Err(e) = castle64::selftest::audio_checks(audio) {
            runtime::log(&format!("TRINO_TEST_FAIL:audio: {e}\n"));
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
        audio_codecs(renderer, audio);
        audio_cost(renderer, audio);
        ui_cost(renderer);
        runtime::log("TRINO_STEP:input\n");
        if let Err(e) = castle64::selftest::idle_input_checks(&mut N64Input::new()) {
            runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
        // Local players (issue #67): the four controller ports.
        runtime::log("TRINO_STEP:players\n");
        match castle64::selftest::players_checks(&mut N64Input::new()) {
            Ok(r) => castle64::selftest::log_players(platform, &r),
            Err(e) => {
                runtime::log(&format!("TRINO_TEST_FAIL:{e}\n"));
                loop {
                    trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                    trino_core::Renderer::end_frame(renderer);
                }
            }
        }
        // Its own frame: the showcase games (~22 KB each) must be gone from
        // the stack before castle64 renders on top of this function.
        let mut showcase = boxed_showcase();
        showcase_demo(&mut showcase, renderer, audio);
        showcase_baked(&mut showcase, renderer, audio, platform);
        showcase_golden(&mut showcase, renderer);
        drop(showcase);

        if !check_stack("the showcase steps") {
            loop {
                trino_core::Renderer::begin_frame(renderer, trino_core::Color::BLACK);
                trino_core::Renderer::end_frame(renderer);
            }
        }
        // Render 1:4 — a lógica roda todo frame (determinismo intacto); o
        // T&L em software da cena completa a cada frame estourava o timeout
        // do harness no emulador.
        let mut frame_no = 0u32;
        // Timing of the last frame (emulated clock) and a switch that
        // renders every frame while measuring (step 5).
        let force_render = core::cell::Cell::new(false);
        let heap_peak = core::cell::Cell::new(0u32);
        let last_update_us = core::cell::Cell::new(0u32);
        let last_render_us = core::cell::Cell::new(0u32);
        let mut frame = |game: &mut castle64::Castle64Game,
                         renderer: &mut N64Renderer,
                         audio: &mut N64Audio,
                         input: &InputState| {
            let t0 = runtime::now_us();
            let zone = trino_core::trace::Zone::begin("update");
            game.update(input, audio, DT);
            zone.end();
            let t1 = runtime::now_us();
            if force_render.get() || frame_no % 4 == 0 {
                trino_core::zone!("render");
                game.render(renderer);
            }
            let t2 = runtime::now_us();
            last_update_us.set(t1.wrapping_sub(t0));
            last_render_us.set(t2.wrapping_sub(t1));
            frame_no += 1;
            let zone = trino_core::trace::Zone::begin("audio");
            audio.poll();
            zone.end();
            // The heap's peak for `check_heap`, every 8th frame (outside the
            // timed part: `mallinfo` walks the free lists).
            if frame_no % 8 == 0 {
                heap_peak.set(heap_peak.get().max(runtime::heap().0));
            }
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
                    if bot.frames_in_step() > 1800 || frames > 60 * 120 {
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
                    // 5) Frame cost on the console's own clock (ares
                    // emulates the CPU count register, so this is emulated
                    // N64 time, not host time): every castle64 perf scene
                    // (`castle64::perf`), per stage and per model. xtask
                    // compares the lines with tests/perf/n64.toml.
                    force_render.set(true);
                    // `--trace` builds: each scene's frames as a trace
                    // session (`n64-<scene>`, issue #62).
                    let tracing = runtime::trace_start();
                    // RSP T&L on (the default, gated), then the same scenes
                    // on the CPU path as `cpu-<scene>` (same ROM, ungated):
                    // the A/B without code-layout noise.
                    for (prefix, rsp) in [("", true), ("cpu-", false)] {
                        renderer.set_rsp(rsp);
                        for scene in castle64::perf::SCENES {
                            *perf_game =
                                castle64::perf::scene_game(scene, Vec2::new(320.0, 240.0), audio);
                            let g: &mut castle64::Castle64Game = &mut perf_game;
                            let mut times = trino_core::perf::FrameTimes::default();
                            let v0 = runtime::vblanks();
                            trino_core::trace::restart();
                            renderer.start_profile();
                            for _ in 0..castle64::perf::MEASURE_FRAMES {
                                frame(&mut *g, renderer, audio, &idle);
                                times.update += last_update_us.get();
                                times.render += last_render_us.get();
                            }
                            times.vblanks = runtime::vblanks().wrapping_sub(v0);
                            if tracing {
                                let session = format!("n64-{prefix}{}", scene.name);
                                trace_flush_logged(&session);
                            }
                            if let Some(p) = renderer.take_profile() {
                                let mut report = alloc::string::String::new();
                                let name = format!("{prefix}{}", scene.name);
                                renderer.write_report(&p, &name, &times, &mut report);
                                runtime::log(&report);
                            }
                            if scene.name == "hub" {
                                let n = castle64::perf::MEASURE_FRAMES;
                                runtime::log(&format!(
                                    "TRINO_PERF:castle64 hub frame update={}us render={}us \
                                 total={}us (emulated N64 time; 60 fps = 16667us, \
                                 30 fps = 33333us)\n",
                                    times.update / n,
                                    times.render / n,
                                    (times.update + times.render) / n
                                ));
                            }
                        }
                    }
                    renderer.set_rsp(true);
                    force_render.set(false);
                    // A second emulator golden: castle64's hub through the
                    // RSP T&L path (`tests/golden/n64/castle64_hub.png`).
                    castle64_golden(renderer, audio, &mut perf_game);
                    drop(perf_game);
                    // 6) Fixed costs of the T&L (synthetic draw sets,
                    // ungated): after the castle64 scenes, so their camera
                    // and light cannot leak into those.
                    // The perf scenes' frames grew the batch buffers: give
                    // them back so the micro scenes' flat copies find a
                    // block (GitHub #110).
                    renderer.trim_buffers();
                    let (used, total) = runtime::heap();
                    let [live, live_peak, arena, arena_used, arena_free] =
                        N64Renderer::rsp_copy_stats();
                    runtime::log(&format!(
                        "TRINO_HEAP:{used}/{total} top={} batch={} rsp={live}/{live_peak} \
                         arena={arena_used}/{arena} arena_free={arena_free} before the micro \
                         scenes\n",
                        runtime::heap_top_free(),
                        renderer.batch_bytes()
                    ));
                    // The micro scenes' biggest batch, exactly and while
                    // the trim left its block free: a 512 → 1 024 doubling
                    // later held 45 + 90 KB at once (#110, #67).
                    renderer.reserve_batch(micro::BATCH_TRIS);
                    micro::run(renderer, castle64::perf::MEASURE_FRAMES, micro_ready);
                    // The automatic trim (#110) must not have undone the
                    // reserved batch: `trims=` counts every shrink so far.
                    runtime::log(&format!(
                        "TRINO_HEAP:batch={} trims={} after the micro scenes\n",
                        renderer.batch_bytes(),
                        renderer.trims()
                    ));
                    // That batch (100 KB) was the micro scenes' alone, and the
                    // river's copy needs 47 KB in one piece (GitHub #186).
                    renderer.trim_buffers();
                    runtime::log(&format!(
                        "TRINO_HEAP:top={} low={} batch={} before the water scenes\n",
                        runtime::heap_top_free(),
                        runtime::heap_low(),
                        renderer.batch_bytes()
                    ));
                    // 7) Water (ADR 0015): the showcase's river under its
                    // scene camera, the hero wading in (gated like the
                    // castle64 scenes; the river's own line is `models/river`).
                    water_perf(renderer, audio);
                    // 8) Shadows (ADR 0025): the far-blob golden and what
                    // a blob costs (ungated, the `N64_COST` blob term).
                    shadows_golden(renderer);
                    shadow_cost(renderer);
                    // High-water marks of the game's run (bot, perf scenes),
                    // before the test-only strider below raises the peak.
                    if check_stack("the bot and the perf scenes")
                        && check_heap("the bot and the perf scenes", platform, heap_peak.get())
                    {
                        // 9) Animation (issue #65): last, its own group
                        // (test-only content) loaded and unloaded where
                        // nothing big allocates after it.
                        anim_steps(renderer, audio, platform);
                        // 10) The cross-platform replay (issue #67): also a
                        // group load, so after every big allocation (#110).
                        replay_step(game, renderer, audio, platform);
                        decals_golden(renderer, audio, platform);
                        // The demo story (issue #380): its panels' groups
                        // in and out, and a golden frame.
                        #[cfg(feature = "story-check")]
                        story_step(renderer, audio, platform);
                        // 11) Audio control (Bongo-Kart #175, #177, #179):
                        // last, since the voice channels it plays on keep
                        // their sample buffers.
                        audio_control(renderer, audio);
                        if check_slack() {
                            runtime::log("TRINO_TEST_PASS\n");
                        }
                    }
                }
            }
        }
        loop {
            frame(game, renderer, audio, &idle);
        }
    }
}
