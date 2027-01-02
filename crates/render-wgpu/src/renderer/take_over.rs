//! A renderer in the place of another whose GPU is gone (issue #287, ADR
//! 0091): a browser that took a page's WebGL2 context away gives it back
//! empty, and the game goes on with what it asked for once at its start.

use trino_core::PrecompileMode;

use super::PcRenderer;
use super::memory::{KeptMeshes, Memory};

impl PcRenderer {
    /// Go on for `old`, whose device was lost: everything the game, the host
    /// and the player told it once is this renderer's from here on, and the
    /// ids it gave (`Renderer::surface_layers`, `liquid`, `toon`) mean the
    /// same. Before the first asset of a renderer of the same profile.
    ///
    /// The host loads the textures, the grading LUTs and the assets of its
    /// packs again. The meshes and fonts uploaded so far come along, all but
    /// the meshes whose vertices only the GPU had
    /// ([`MemoryPolicy::release_meshes`](super::MemoryPolicy::release_meshes)).
    /// Gone with the device: what the game wrote itself
    /// (`Renderer::write_texture`; `texture_version` says `None`, so it writes
    /// it again) and the pictures of its render targets, which show nothing
    /// until they are drawn again.
    pub fn take_over(&mut self, mut old: PcRenderer) {
        // Every field by name, on purpose: a new one does not compile until
        // somebody decided whether it comes along. `_`: made for one device,
        // or one frame's (`begin_frame` starts it over).
        let PcRenderer {
            // The device, and what is made on it.
            device: _,
            queue: _,
            surface: _,
            offscreen_view: _,
            offscreen_tex: _,
            depth_view: _,
            depth_tex: _,
            scene_pipes: _,
            tri2d_buf: _,
            sources: _,
            ms_pipelines: _,
            msaa_targets: _,
            webgl2: _,
            depth_blit: _,
            lights_buf: _,
            lights_bg: _,
            blit_pipeline: _,
            blit_bind_group: _,
            blit_sampler: _,
            sprite_bgl: _,
            sampler: _,
            globals_bg: _,
            globals_buf: _,
            instance_buf: _,
            instance_capacity: _,
            tri_buf: _,
            tri_capacity: _,
            tex3d: _,
            scrolled3d: _,
            tex3d_bgl: _,
            tex3d_nearest: _,
            tex3d_linear: _,
            clamp_nearest: _,
            clamp_linear: _,
            tex3d_linear_mip: _,
            clamp_linear_mip: _,
            tex3d_aniso: _,
            white_view: _,
            white_bg: _,
            no_layers: _,
            ao_pass: _,
            ao_pass_ms: _,
            ao_copy: _,
            atmos_passes: _,
            linear_gpu: _,
            blend_gpu: _,
            toon_gpu: _,
            surface_gpu: _,
            last_surface: _,
            view_formats: _,
            msaa_sampled: _,
            paced,
            // Looked for again once the new renderer's frames compile.
            follow_ups: _,
            blend_drawn,
            drawn,
            cascades_asked,
            cascades_lit,
            shadow_pipes: _,
            shadow_pipes_ms: _,
            blob_softness: _,
            shadow_map: _,
            shadow_map_ms: _,
            water: _,
            vi_pipeline: _,
            vi_tex: _,
            cvd: _,
            post_targets: _,
            hdr_sets: _,
            post_pass: _,
            post_scaled: _,
            hdr_ok: _,
            packed_ok: _,
            float: _,
            parked: _,
            layer: _,
            stereo_pass: _,
            second: _,
            adapter_name: _,
            gpu: _,
            pipe_entry: _,
            cache_file: _,
            warm: _,
            warm_float: _,
            warm_waiting: _,
            warm_hold: _,
            cache_unsaved: _,
            pipes_at_begin: _,
            globals_bgl: _,
            scene: _,
            upscale: _,
            gpu_timer: _,
            gpu_timer_tried: _,
            gpu_zones: _,
            gpu_zones_tried: _,
            gpu_class: _,
            // Textures: the host's to load, the game's to write and draw.
            sprites: _,
            luts: _,
            runtime: _,
            targets: _,
            // Which content a kept shadow map shows: there is none.
            mesh_revs: _,
            mesh_rev: _,
            sprite_rev: _,
            sampling_rev: _,
            shapes: _,
            lamp_own: _,
            // The frame's.
            tri2d_verts: _,
            scissor: _,
            alpha_cutoff: _,
            fading: _,
            back_faces: _,
            probing: _,
            kept_plants: _,
            translucent_shadows: _,
            layer_phases: _,
            dyn_used: _,
            dyn_kept: _,
            dyn_drawing: _,
            dyn_calls: _,
            both: _,
            dyn_shape: _,
            dyn_dropped: _,
            commands: _,
            frame_stats: _,
            n64: _,
            pc_gpu_off: _,
            times: _,
            tri_verts: _,
            pending_tris: _,
            pending_tex: _,
            pending_mix: _,
            pending_glow: _,
            pending_paint: _,
            pending_surf: _,
            locals: _,
            wetness: _,
            poses: _,
            ao: _,
            atmos: _,
            light_sets: _,
            linear: _,
            linear_sets: _,
            base_lit: _,
            linear_blend: _,
            in_text: _,
            cmd_linear: _,
            scene_asked: _,
            shadows: _,
            shadow_game: _,
            pending_shadow: _,
            map_casters: _,
            joint_poses: _,
            map_own: _,
            sun_casters: _,
            cascade_atlas: _,
            cascade_maps: _,
            map_cuts: _,
            cast_surfaces: _,
            lamp_marks: _,
            lamp_casters: _,
            map_world: _,
            water_state: _,
            water_sets: _,
            waterline: _,
            // The host uploads the palettes again with its textures.
            palettes: _,
            before: _,
            wind: _,
            sway: _,
            post: _,
            speed_blur: _,
            stereo: _,
            stereo_start: _,
            flash_level: _,
            screen: _,
            main_cmds: _,
            main_tris: _,
            target: _,
            cpu_jobs: _,
            job_ctxs: _,
            // Worked out again, or memory to work in.
            tex_filter: _,
            pose_cache: _,
            tnl_ctx: _,
            surf_scratch: _,
            tnl_scratch: _,
            workers: _,
            // The renderer is made with them.
            profile: _,
            internal_size: _,

            // What was told once.
            msaa,
            texture_formats,
            layer_sets,
            layer_slots,
            liquids,
            liquid_slots,
            liquid_warned,
            palette_misnamed,
            toons,
            toon_slots,
            surfaces,
            surface_slots,
            mipmaps_on,
            meshes,
            dyn_slots,
            dyn_limit,
            kept,
            fonts,
            masks,
            last_stats,
            last_pc_gpu_off,
            draw_report,
            last_times,
            ao_view,
            mix_warned,
            unnamed_warned,
            data_maps,
            skies,
            blend_copies,
            shadow_view,
            view,
            camera,
            light,
            clear,
            caps,
            n64_look,
            vi_dedither,
            memory,
            cvd_view,
            cvd_filter,
            post_view,
            post_used,
            post_seed,
            stereo_view,
            stereo_slider,
            flash_monitor,
            flash_frames,
            strict,
            safe_area,
            window_safe,
            ui_stats,
            bc,
            hw_tnl,
            asked,
            precompile_threads,
            tnl_threads,
            quality,
            dynres,
            opaque_bands,
            march_cut,
            plain_march,
            host_frame_us,
            last_gpu_us,
            game_filter,
            no_present,
        } = &mut old;
        use std::mem::take;

        // How much memory there is comes first: nothing bigger is made.
        self.take_over_memory(memory);

        self.layer_sets = take(layer_sets);
        self.layer_slots = take(layer_slots);
        self.liquids = take(liquids);
        self.liquid_slots = take(liquid_slots);
        self.liquid_warned = *liquid_warned;
        self.palette_misnamed = *palette_misnamed;
        self.toons = take(toons);
        self.toon_slots = take(toon_slots);
        self.surfaces = take(surfaces);
        self.surface_slots = take(surface_slots);
        self.camera = *camera;
        self.light = *light;
        self.tnl_ctx = None;
        self.clear = *clear;
        self.dyn_limit = *dyn_limit;
        self.game_filter = *game_filter;
        self.skies = take(skies);

        // A dynamic mesh's slot is the frame's, and a mesh without its
        // vertices is nothing to draw from.
        // (A kept one comes back with the game's next draw of it.)
        let slots = dyn_slots.iter().map(|s| s.0).chain(kept.keys());
        let slots: std::collections::HashSet<u32> = slots.collect();
        for (id, mesh) in take(meshes) {
            if slots.contains(&id) {
                continue;
            }
            if mesh.1.has_vertices() {
                self.meshes.insert(id, mesh);
                self.mesh_written(id);
            } else {
                self.memory.kept.short.insert(id, mesh.0.len());
            }
        }
        self.fonts = take(fonts);
        // A mask lies over its mesh: it comes along with it.
        self.masks = take(masks);
        self.masks.current = None;
        self.texture_formats = take(texture_formats);

        self.strict = *strict;
        self.set_hw_tier(caps.hw_tier);
        if self.n64_look != *n64_look {
            self.set_n64_look(*n64_look);
        }
        self.vi_dedither = *vi_dedither;
        self.cvd_view = *cvd_view;
        self.cvd_filter = *cvd_filter;
        self.post_view = *post_view;
        self.post_used = *post_used;
        self.post_seed = *post_seed;
        self.ao_view = *ao_view;
        self.shadow_view = *shadow_view;
        self.view.take_over(view);
        self.stereo_view = *stereo_view;
        self.stereo_slider = *stereo_slider;
        self.safe_area = *safe_area;
        self.window_safe = *window_safe;
        self.hw_tnl = *hw_tnl;
        self.tnl_threads = *tnl_threads;
        self.precompile_threads = *precompile_threads;
        self.opaque_bands = *opaque_bands;
        self.march_cut = *march_cut;
        self.plain_march = *plain_march;
        self.blend_copies = *blend_copies;
        self.set_mipmaps(*mipmaps_on);
        // (Off by choice or for want of a GPU that samples them.)
        self.bc &= *bc;
        self.no_present = *no_present;

        self.last_stats = *last_stats;
        self.last_times = *last_times;
        self.last_pc_gpu_off = *last_pc_gpu_off;
        self.last_gpu_us = *last_gpu_us;
        self.host_frame_us = *host_frame_us;
        self.draw_report = take(draw_report);
        self.ui_stats = *ui_stats;
        self.flash_monitor = *flash_monitor;
        self.flash_frames = *flash_frames;
        self.mix_warned = *mix_warned;
        self.unnamed_warned = *unnamed_warned;
        self.data_maps = *data_maps;

        // The quality as it was, dynamic resolution where it had got to.
        self.quality.refresh_hz = quality.refresh_hz;
        if let Some(q) = quality.applied {
            self.apply_quality(&q);
        }
        // (After the preset, which has one of its own: a host may have chosen
        // another since.)
        self.set_msaa(*msaa > 1);
        self.dynres = dynres.take();
        self.quality = *quality;
        self.rebuild_scene_targets(false);
        self.tex_filter = self.resolve_filter(self.game_filter);

        // What the game and the host asked to have built, in their order; the
        // frames go on meanwhile.
        self.paced = *paced;
        self.blend_drawn = *blend_drawn;
        self.drawn = *drawn;
        self.cascades_asked = *cascades_asked;
        self.cascades_lit = *cascades_lit;
        for mut request in take(asked) {
            request.mode = PrecompileMode::Background;
            self.precompile(&request);
        }
    }

    fn take_over_memory(&mut self, old: &mut Memory) {
        let Memory {
            policy,
            fit,
            maps,
            // (The new renderer's targets are of their own size.)
            stale: _,
            // The old device's.
            errors: _,
            // (The new GPU memory may have the room.)
            refused: _,
            mesh_budget,
            mesh_burst,
            peak,
            grown: _,
            kept,
        } = old;
        let KeptMeshes {
            read,
            up: _,
            released: _,
            changes,
            // (Lost again before they were read again.)
            short,
        } = kept;
        self.memory.policy = *policy;
        self.memory.mesh_budget = *mesh_budget;
        self.memory.mesh_burst = *mesh_burst;
        self.memory.peak = *peak;
        self.set_memory_fit(*fit, *maps);
        let k = &mut self.memory.kept;
        k.read = std::mem::take(read);
        k.changes = std::mem::take(changes);
        k.short = std::mem::take(short);
    }
}
