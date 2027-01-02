//! Shader and pipeline precompilation (issue #101, ADR 0031): what a game
//! asks for at a loading screen, and the progress it draws.
//!
//! Where shaders compile, per target:
//!
//! - **N64:** nowhere at run time. The RSP overlays are assembled by the
//!   build and registered once at boot; the RDP combiner is register state.
//! - **3DS:** nowhere at run time. The PICA200 vertex shaders are assembled
//!   by picasso at build time and parsed at boot; TexEnv is register state.
//! - **PC and Web:** the GPU driver (or the browser) compiles each render
//!   pipeline when it is created. The renderer creates most of them up front
//!   and the rest (MSAA twins, the shadow map, ambient occlusion, the
//!   upscale, color-vision views, the GPU T&L) the first time a frame needs
//!   one: a hitch in that frame. [`Renderer::precompile`] builds those ahead.
//!
//! Trino has no user shaders (a surface is `ModelParams` data), so the set
//! of pipelines is finite and known: a complete warm-up is possible.
//!
//! ```ignore
//! // A loading screen (any target; consoles report done at once).
//! if !self.warm_started {
//!     // A browser builds one pipeline a frame at most: there `EVERYTHING`
//!     // holds the bar for seconds (239 pipelines in castle64), so ask for
//!     // what the settings draw with.
//!     let web = cfg!(target_arch = "wasm32");
//!     r.precompile(if web {
//!         &PrecompileRequest::CURRENT
//!     } else {
//!         &PrecompileRequest::EVERYTHING
//!     });
//!     self.warm_started = true;
//! }
//! let p = r.precompile_status();
//! draw_bar(r, p.fraction());
//! if p.is_done() && level_loaded { self.state = State::Play; }
//! ```
//!
//! [`Renderer::precompile`]: crate::Renderer::precompile

/// When the work runs.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum PrecompileMode {
    /// On worker threads while the game keeps drawing: poll
    /// [`Renderer::precompile_status`](crate::Renderer::precompile_status)
    /// once a frame. The Web has none: after each frame it hands the browser
    /// one pipeline, or one pass that is no set of them, once the last one is
    /// compiled (ADR 0113), and hears of it only between its tasks.
    #[default]
    Background,
    /// Before `precompile` returns, on the thread budget's workers.
    Blocking,
}

/// What to build. [`PrecompileRequest::EVERYTHING`] covers every pipeline
/// the active profile can reach; [`PrecompileRequest::CURRENT`] only what
/// the current settings (quality preset, MSAA) draw with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PrecompileRequest {
    pub mode: PrecompileMode,
    /// Every pipeline the profile can reach (any quality preset, MSAA on
    /// and off, every color-vision view), not only the current settings':
    /// the options page then never hitches.
    pub all_settings: bool,
    /// The linear-light tier's pipelines too, for a game that draws under
    /// it ([`with_linear`](Self::with_linear)). `None`: they are built in
    /// the first frame that needs them, as `EVERYTHING` can't know which.
    pub linear: Option<LinearPasses>,
    /// The pipelines of [`crate::Renderer::set_linear_blend`] too, for a
    /// game that draws under it ([`with_linear_blend`](Self::with_linear_blend)):
    /// every draw's twin, with [`linear`](Self::linear) the linear tier's
    /// as well. `None`: they are built in the first frame that needs them.
    pub linear_blend: Option<crate::lit::LinearBlend>,
    /// The bits of the post stack's scene its passes are built for: one
    /// format, never both ([`with_precision`](Self::with_precision)).
    pub precision: crate::post::ScenePrecision,
    /// Stylized toon ramp and outline pipelines ([`with_toon`](Self::with_toon)).
    /// `false`: built on first use, so games that never use toon pay nothing.
    pub toon: bool,
    /// The sun's cascades' pipelines ([`with_cascades`](Self::with_cascades)).
    /// `false`: built on first use, so one map pays nothing.
    pub cascades: bool,
    /// The pipelines of the draws with maps ([`with_surfaces`](Self::with_surfaces)).
    /// `false`: built on first use.
    pub surfaces: bool,
}

/// What a game's frames under [`Renderer::set_linear_light`] ask for
/// ([`PrecompileRequest::with_linear`]).
///
/// ```
/// use trino_core::{PrecompileRequest, LinearPasses, lit::LinearLight};
/// # let night = LinearLight::DEFAULT;
/// // A room under one marked lamp (`Renderer::set_light_shadows`).
/// let request =
///     PrecompileRequest::EVERYTHING.with_linear(LinearPasses::of(&night).with_lamp_shadows());
/// # assert!(request.linear.unwrap().lamp_shadows);
/// ```
///
/// [`Renderer::set_linear_light`]: crate::Renderer::set_linear_light
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct LinearPasses {
    /// Some light has a [`crate::reflection::Reflection`].
    pub reflection: bool,
    /// Some light has `Reflection::grazing` or `LinearLight::metal_shine`.
    pub measured: bool,
    /// Some light has a [`crate::lit::LinearLight::sky_table`].
    pub sky_table: bool,
    /// Some lamp is marked ([`crate::Renderer::set_light_shadows`]).
    pub lamp_shadows: bool,
}

impl LinearPasses {
    /// What frames whose richest light is `light` ask for.
    pub fn of(light: &crate::lit::LinearLight) -> LinearPasses {
        LinearPasses {
            reflection: light.reflection.is_on(),
            measured: light.reflection.grazing > 0.0 || light.metal_shine > 0.0,
            // (Tables live a frame: at the load no light has one yet.)
            sky_table: light.sky_table.is_some(),
            lamp_shadows: false,
        }
    }

    /// The game pushes a sky ([`crate::Renderer::push_sky`]).
    pub const fn with_sky_table(self) -> LinearPasses {
        LinearPasses {
            sky_table: true,
            ..self
        }
    }

    pub const fn with_lamp_shadows(self) -> LinearPasses {
        LinearPasses {
            lamp_shadows: true,
            ..self
        }
    }
}

impl PrecompileRequest {
    pub const EVERYTHING: PrecompileRequest = PrecompileRequest {
        mode: PrecompileMode::Background,
        all_settings: true,
        linear: None,
        linear_blend: None,
        precision: crate::post::ScenePrecision::Bits64,
        toon: false,
        cascades: false,
        surfaces: false,
    };
    pub const CURRENT: PrecompileRequest = PrecompileRequest {
        mode: PrecompileMode::Background,
        all_settings: false,
        linear: None,
        linear_blend: None,
        precision: crate::post::ScenePrecision::Bits64,
        toon: false,
        cascades: false,
        surfaces: false,
    };

    pub const fn blocking(self) -> PrecompileRequest {
        PrecompileRequest {
            mode: PrecompileMode::Blocking,
            ..self
        }
    }

    /// The same and the linear-light tier's pipelines.
    pub const fn with_linear(self, passes: LinearPasses) -> PrecompileRequest {
        PrecompileRequest {
            linear: Some(passes),
            ..self
        }
    }

    /// The same and what frames under `blend` draw with. A blend that is
    /// off asks for nothing.
    ///
    /// ```
    /// use trino_core::{PrecompileRequest, LinearPasses, lit::LinearBlend};
    /// let blend = LinearBlend { scene: true, ui: true, text: false };
    /// let request = PrecompileRequest::EVERYTHING
    ///     .with_linear(LinearPasses::default().with_lamp_shadows())
    ///     .with_linear_blend(blend);
    /// # assert_eq!(request.linear_blend, Some(blend));
    /// ```
    pub const fn with_linear_blend(self, blend: crate::lit::LinearBlend) -> PrecompileRequest {
        PrecompileRequest {
            linear_blend: Some(blend),
            ..self
        }
    }

    /// The post stack's passes for `PostSettings::precision` = `precision`,
    /// in place of the 64-bit ones. (`CURRENT` follows the last frame's
    /// format by itself.) Where the GPU can't blend into the 32-bit format,
    /// the frame's fallback is what is built.
    pub const fn with_precision(self, precision: crate::post::ScenePrecision) -> PrecompileRequest {
        PrecompileRequest { precision, ..self }
    }

    /// The same and the stylized toon ramp and outline pipelines (ADR 0115).
    pub const fn with_toon(self) -> PrecompileRequest {
        PrecompileRequest { toon: true, ..self }
    }

    /// The same and the sun's cascades' pipelines (ADR 0135), for a game
    /// that sets [`crate::ShadowSettings::cascades`] or lets the preset.
    pub const fn with_cascades(self) -> PrecompileRequest {
        PrecompileRequest {
            cascades: true,
            ..self
        }
    }

    /// The same and the pipelines of the draws with maps
    /// ([`crate::Renderer::surface`], ADR 0121): of the base light, and with
    /// [`with_linear`](Self::with_linear) of the linear one.
    pub const fn with_surfaces(self) -> PrecompileRequest {
        PrecompileRequest {
            surfaces: true,
            ..self
        }
    }
}

impl Default for PrecompileRequest {
    fn default() -> Self {
        PrecompileRequest::EVERYTHING
    }
}

/// Progress of [`Renderer::precompile`](crate::Renderer::precompile): of the
/// last request, and of the ones it was queued behind.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PrecompileStatus {
    /// Jobs finished (each builds one pass: a few pipelines).
    pub done: u32,
    /// Jobs planned; 0 when nothing compiles at run time (consoles).
    pub total: u32,
    /// Wall time since the request, in microseconds (0 on consoles).
    pub elapsed_us: u32,
    /// Threads the work runs on (0: none needed).
    pub threads: u32,
}

impl PrecompileStatus {
    /// Nothing to do: what every console answers.
    pub const DONE: PrecompileStatus = PrecompileStatus {
        done: 0,
        total: 0,
        elapsed_us: 0,
        threads: 0,
    };

    pub fn is_done(&self) -> bool {
        self.done >= self.total
    }

    /// 0.0..=1.0 for a progress bar (1.0 when there is nothing to do).
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            1.0
        } else {
            self.done.min(self.total) as f32 / self.total as f32
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn consoles_are_done_at_once() {
        assert!(PrecompileStatus::DONE.is_done());
        assert_eq!(PrecompileStatus::DONE.fraction(), 1.0);
        let half = PrecompileStatus {
            done: 3,
            total: 6,
            ..PrecompileStatus::DONE
        };
        assert!(!half.is_done());
        assert_eq!(half.fraction(), 0.5);
        assert_eq!(
            PrecompileRequest::CURRENT.blocking().mode,
            PrecompileMode::Blocking
        );
    }
}
