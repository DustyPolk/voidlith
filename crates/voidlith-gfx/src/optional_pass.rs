//! The lifecycle every **Optional Pass** reports through (ADR-0008): a render pass that a Cargo
//! feature compiles in, or that is built on its first use. The renderer lists them in
//! `Renderer::passes`, and its VRAM and pipeline totals and its shader hot reload iterate that
//! list instead of naming each pass.
//!
//! Only the lifecycle is shared. Each pass keeps its own `encode`, inspector view and
//! diagnostics, called by name, because their inputs differ from pass to pass. A pass whose
//! feature is off is a zero-sized stand-in that implements this trait with its defaults.

#[cfg(feature = "gfx-hot-reload")]
use super::engine_shaders::Build;
#[cfg(feature = "gfx-hot-reload")]
use super::pipelines::Layouts;
#[cfg(feature = "gfx-hot-reload")]
use std::any::Any;

/// A pass's pipelines built again on a hot reload, held until every pass has built. `None`
/// when the pass has nothing built yet, or nothing to build.
#[cfg(feature = "gfx-hot-reload")]
pub(crate) type Staged = Option<Box<dyn Any>>;

/// Wraps the pipelines a pass built again, for [`OptionalPass::install_pipes`].
#[cfg(feature = "gfx-hot-reload")]
pub(crate) fn stage<T: 'static>(pipes: Option<T>) -> Staged {
    pipes.map(|p| Box::new(p) as Box<dyn Any>)
}

/// Unwraps what the same pass's [`OptionalPass::rebuild_pipes`] staged.
#[cfg(feature = "gfx-hot-reload")]
pub(crate) fn unstage<T: 'static>(staged: Staged) -> Option<T> {
    staged.map(|b| *b.downcast::<T>().expect("a pass installs only the pipelines it staged"))
}

/// A lazily built pass is an Optional Pass while it is built, and reports nothing before.
impl<T: OptionalPass> OptionalPass for Option<T> {
    fn vram_bytes(&self) -> u64 {
        self.as_ref().map_or(0, T::vram_bytes)
    }

    fn pipeline_count(&self) -> usize {
        self.as_ref().map_or(0, T::pipeline_count)
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, b: &Build, layouts: &Layouts) -> Staged {
        self.as_ref().and_then(|p| p.rebuild_pipes(b, layouts))
    }

    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, staged: Staged) {
        if let Some(p) = self {
            p.install_pipes(staged);
        }
    }
}

pub(crate) trait OptionalPass {
    /// Bytes of GPU render targets the pass holds now; 0 until it first runs.
    fn vram_bytes(&self) -> u64 {
        0
    }

    /// Render and compute pipelines the pass has compiled now; 0 until it first runs.
    fn pipeline_count(&self) -> usize {
        0
    }

    /// Builds the pass's pipelines again from the reloaded shaders. Runs inside one
    /// `Build::attempt` with every other pass, so nothing is installed unless all succeed.
    #[cfg(feature = "gfx-hot-reload")]
    fn rebuild_pipes(&self, _b: &Build, _layouts: &Layouts) -> Staged {
        None
    }

    /// Installs what [`OptionalPass::rebuild_pipes`] staged.
    #[cfg(feature = "gfx-hot-reload")]
    fn install_pipes(&mut self, _staged: Staged) {}
}
