//! The values a game tunes while it runs (SPEC 18.4): core `Tuning` and tuning-file support
//! live in `voidlith-gfx::tuning`; the engine debug panel (`panel`, `inspect`) and `Ctx`
//! helpers live here.

#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
mod inspect;
#[cfg(all(feature = "debug-overlay", feature = "tiled"))]
mod objects;
#[cfg(feature = "debug-overlay")]
mod panel;
#[cfg(all(feature = "debug-overlay", feature = "aseprite"))]
mod sheets;

pub use voidlith_gfx::tuning::{MAX_TUNED, TuneValue, Tuning};
#[cfg(feature = "debug-overlay")]
pub(crate) use voidlith_gfx::tuning::visit;

#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
pub use inspect::{MAX_NAME, MAX_VARS, VarValue, VarsView};
#[cfg(feature = "debug-overlay")]
pub use panel::{TuneKeys, TuneSide, TuneTab, WidgetRect};
#[cfg(all(feature = "debug-overlay", feature = "aseprite"))]
pub use sheets::SHEET_GRID;
#[cfg(feature = "debug-overlay")]
pub(crate) use panel::{Panel, draw_messages, draw_shader_errors};

use crate::color::Color;
use crate::engine::Ctx;
use std::ops::RangeInclusive;
use std::path::Path;

impl Ctx<'_> {
    /// The game's number `name` (SPEC 18.4): `ctx.tune("hero.jump", 4.0, 0.0..=10.0)`. See
    /// `Tuning::tune`.
    pub fn tune(&mut self, name: &str, default: f32, range: RangeInclusive<f32>) -> f32 {
        self.tuning.tune(name, default, range)
    }

    pub fn tune_bool(&mut self, name: &str, default: bool) -> bool {
        self.tuning.tune_bool(name, default)
    }

    pub fn tune_color(&mut self, name: &str, default: Color) -> Color {
        self.tuning.tune_color(name, default)
    }

    /// Reads a tuning file and applies it (SPEC 18.4): the engine's settings by name under
    /// `settings`, the game's `tune` values under `tune`. Call it last in the boot closure, so that the
    /// settings it changes are the ones the game set. With `hot_reload.enabled` on, a change to
    /// the file is applied while the game runs. A name nothing claims, or a value of the wrong
    /// kind, is shown and skipped (rule R10), and the rest applies. A file that is not there is
    /// empty, so a first Save makes it.
    pub fn load_tuning(&mut self, path: impl AsRef<Path>) {
        let weather_on = self.weather.is_on();
        self.tuning.load_file(path.as_ref(), self.gfx, weather_on);
    }
}
