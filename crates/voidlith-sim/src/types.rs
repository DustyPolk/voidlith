//! Shared pure-CPU handle, lighting, particle-command, panel, and stack-string value types.
//!
//! These types carry zero GPU or `wgpu` dependencies and are shared by `voidlith-sim`
//! (world, tilemaps, actors, fx, lights, assets) and `voidlith-gfx` (renderer, frame,
//! atlas, particles, panel).

use crate::color::Color;
use glam::Vec2;

/// Maximum texture dimension on one side (terrain, tileset, atlas).
pub const MAX_TEXTURE_SIDE: u32 = 8192;

/// One image (one animation frame). An index into the sprite table.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sprite(pub u16);

impl Sprite {
    /// A single white pixel.
    pub const WHITE: Sprite = Sprite(0);
    /// Magenta checker shown in place of an asset that failed to load.
    pub const MISSING: Sprite = Sprite(1);
}

/// A font the renderer holds. Copy it freely; it stays valid for the renderer's life.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct FontId(pub u16);

impl FontId {
    /// The built-in 3×5 font: upper case, digits and punctuation, 4 pixels to a character.
    /// Lower case is drawn as upper case.
    pub const BUILTIN: FontId = FontId(0);
}

/// Names one state of a part of a world that the renderer keeps a copy of: a terrain's back
/// wall and material looks, a tile map's animations, the shapes of the Moving Solids. Each
/// change takes a number that no change anywhere in the process took before, so two parts
/// hold one number only when one was copied from the other. A copy of a world keeps the
/// numbers with the state they name, and two copies changed apart never meet at one, so a
/// copy on the graphics card can trust the number whichever world it follows.
/// The default is the version of the state a part is made in.
#[doc(hidden)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Version(u64);

impl Version {
    /// The version of a change: a number no version had before.
    pub fn next() -> Version {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        Version(NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
    }
}

/// A material the renderer holds. Give it to sprites with `SpriteBuilder::material`, and to
/// tile layers with `TileLayer::material` or the Tiled layer property `material`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub struct MaterialId(#[doc(hidden)] pub u16);

/// Identifies one of the renderer's `MAX_PALETTES` palette slots.
///
/// `PaletteId::DEFAULT` (`PaletteId(0)`) is the global palette set via `Renderer::set_palette`.
/// Slots `1..MAX_PALETTES` are alternate palettes managed via `Renderer::register_palette`,
/// `Renderer::set_palette_slot`, and `Renderer::remove_palette`.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct PaletteId(pub u8);

impl PaletteId {
    /// Slot 0: the global default palette (`Renderer::set_palette`).
    pub const DEFAULT: PaletteId = PaletteId(0);
}

/// What kind of light (SPEC 9.4).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum LightKind {
    /// Shines all round, out to its radius.
    Point,
    /// Shines along `dir` within `half_angle` (radians) of it, out to its radius, fading over
    /// the outer `edge` share of the angle.
    Spot { dir: Vec2, half_angle: f32, edge: f32 },
    /// Shines over the whole view from far away, its rays travelling along `dir`: the sun or
    /// the moon. It has no position or radius, and its shadows reach across the view.
    Directional { dir: Vec2 },
}

/// A light: a point, a spot or a directional light. Colour is linear and may exceed 1 for
/// bright flashes.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Light {
    pub kind: LightKind,
    pub pos: Vec2,
    pub radius: f32,
    pub color: Color,
    pub intensity: f32,
    pub height: f32,
    pub shadow: Shadow,
    /// Volumetric SDF god-ray scatter strength (0 = off, default).
    pub volumetric: f32,
    /// Optional atlas sprite projected as a Light Cookie (`None` = uniform light).
    pub cookie: Option<Sprite>,
    /// Rotation of the projected Light Cookie in radians (default `0.0`).
    pub cookie_angle: f32,
    /// Scale of the projected Light Cookie: multiplier for Point/Spot (default `1.0`), or
    /// world-space tile size in pixels for Directional (default `64.0` when non-positive).
    pub cookie_scale: f32,
    /// Offset of the projected Light Cookie: local UV offset for Point/Spot, or world-space
    /// scroll offset in pixels for Directional (default `Vec2::ZERO`).
    pub cookie_offset: Vec2,
}

/// A spot's cosines of its outer and inner half-angles, as the light pass takes them.
#[doc(hidden)]
pub fn spot_cone(half_angle: f32, edge: f32) -> [f32; 2] {
    let outer = half_angle.clamp(0.0, std::f32::consts::PI);
    [outer.cos(), (outer * (1.0 - edge)).cos()]
}

#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Shadow {
    None,
    Hard,
    Soft(f32),
}

impl Light {
    pub fn point(pos: Vec2, radius: f32) -> Light {
        Light {
            kind: LightKind::Point,
            pos,
            radius,
            color: Color::WHITE,
            intensity: 1.0,
            height: 12.0,
            shadow: Shadow::Soft(8.0),
            volumetric: 0.0,
            cookie: None,
            cookie_angle: 0.0,
            cookie_scale: 1.0,
            cookie_offset: Vec2::ZERO,
        }
    }
    /// A spot at `pos` shining along `dir`, lighting within `half_angle` radians of it out to
    /// `radius`; its edge fades over the outer quarter of the angle (`edge` to change it).
    pub fn spot(pos: Vec2, radius: f32, dir: Vec2, half_angle: f32) -> Light {
        Light { kind: LightKind::Spot { dir, half_angle, edge: 0.25 }, ..Light::point(pos, radius) }
    }
    /// A light from far away whose rays travel along `dir`, over the whole view: (1, 1) is a
    /// sun low in the upper left. Its shadows are marched across the view.
    pub fn directional(dir: Vec2) -> Light {
        Light { kind: LightKind::Directional { dir }, cookie_scale: 64.0, ..Light::point(Vec2::ZERO, 0.0) }
    }
    /// For a spot: the share of its half-angle, from the outside, over which it fades, 0 to 1.
    pub fn edge(mut self, edge: f32) -> Light {
        if let LightKind::Spot { edge: e, .. } = &mut self.kind {
            *e = edge.clamp(0.0, 1.0);
        }
        self
    }
    pub fn color(mut self, c: Color) -> Light {
        self.color = c;
        self
    }
    pub fn intensity(mut self, i: f32) -> Light {
        self.intensity = i;
        self
    }
    pub fn height(mut self, h: f32) -> Light {
        self.height = h;
        self
    }
    pub fn shadow(mut self, s: Shadow) -> Light {
        self.shadow = s;
        self
    }
    /// Enables volumetric SDF god rays for this light with scatter strength `strength` (0 = off).
    pub fn volumetric(mut self, strength: f32) -> Light {
        self.volumetric = if strength.is_finite() { strength.max(0.0) } else { 0.0 };
        self
    }
    /// Attaches an atlas sprite as a Light Cookie (`None` by default).
    pub fn cookie(mut self, sprite: Sprite) -> Light {
        self.cookie = Some(sprite);
        self
    }
    /// Sets the Light Cookie rotation in radians (default `0.0`).
    pub fn cookie_angle(mut self, radians: f32) -> Light {
        self.cookie_angle = if radians.is_finite() { radians } else { 0.0 };
        self
    }
    /// Sets the Light Cookie scale: multiplier for Point/Spot (default `1.0`), or world-space
    /// tile size in pixels for Directional (default `64.0` when unset or non-positive).
    pub fn cookie_scale(mut self, scale: f32) -> Light {
        self.cookie_scale = if scale.is_finite() { scale } else { 0.0 };
        self
    }
    /// Sets the Light Cookie offset: local UV offset for Point/Spot, or world-space scroll
    /// offset in pixels for Directional (default `Vec2::ZERO`).
    pub fn cookie_offset(mut self, offset: Vec2) -> Light {
        self.cookie_offset = if offset.is_finite() { offset } else { Vec2::ZERO };
        self
    }
}

/// A fixed-size string buffer, so per-frame text formatting never allocates.
#[derive(Copy, Clone)]
pub struct StackStr<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> StackStr<N> {
    pub const fn new() -> Self {
        StackStr { buf: [0; N], len: 0 }
    }
    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
    /// Adds `c` if all of it fits. False, and nothing added, if not.
    pub fn push(&mut self, c: char) -> bool {
        let n = c.len_utf8();
        if self.len + n > N {
            return false;
        }
        c.encode_utf8(&mut self.buf[self.len..self.len + n]);
        self.len += n;
        true
    }
    /// Empties the buffer without touching the heap.
    pub fn clear(&mut self) {
        self.len = 0;
    }
    /// Takes the last character off.
    pub fn pop(&mut self) {
        if let Some(c) = self.as_str().chars().next_back() {
            self.len -= c.len_utf8();
        }
    }
}

impl<const N: usize> Default for StackStr<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> std::fmt::Write for StackStr<N> {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let n = s.floor_char_boundary(N - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&s.as_bytes()[..n]);
        self.len += n;
        Ok(())
    }
}

/// A panel made from an Aseprite slice with nine-slice data (`SpriteSheet::panel`). Plain
/// data: copy it out of the sheet and draw it with `Frame::panel` or `Frame::ui_panel`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    /// The nine pieces row by row: the top-left corner, the top edge, the top-right corner,
    /// the left edge, the middle, the right edge, then the bottom row. A piece in a column of
    /// no width or a row of no height is never drawn.
    pub pieces: [Sprite; 9],
    /// The widths of the left column, the middle one and the right one.
    pub columns: [u32; 3],
    /// The heights of the top row, the middle one and the bottom one.
    pub rows: [u32; 3],
}

impl Panel {
    /// The smallest it is drawn: its corners side by side. A panel whose middle column has
    /// no width is never wider than this, and one whose middle row has no height never taller.
    pub fn min_size(&self) -> (u32, u32) {
        (self.columns[0] + self.columns[2], self.rows[0] + self.rows[2])
    }

    /// The size it is drawn at when asked for `w` by `h`.
    pub fn fit(&self, w: i32, h: i32) -> (u32, u32) {
        let (mw, mh) = self.min_size();
        let fit = |want: i32, min: u32, middle: u32| if middle == 0 { min } else { (want.max(0) as u32).max(min) };
        (fit(w, mw, self.columns[1]), fit(h, mh, self.rows[1]))
    }
}

/// Maximum stops in a [`ParticleRamp`].
pub const MAX_RAMP_STOPS: usize = 4;

/// One colour-and-emissive stop in a [`ParticleRamp`], evaluated at normalized lifetime `t` in `0.0..=1.0`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParticleRampStop {
    pub color: Color,
    pub emissive: f32,
    pub t: f32,
}

impl ParticleRampStop {
    /// Creates a ramp stop with `emissive` set to `0.0`.
    pub const fn new(color: Color, t: f32) -> Self {
        ParticleRampStop { color, emissive: 0.0, t }
    }

    /// Sets the stop's emissive strength (`>= 0.0`).
    pub const fn emissive(mut self, emissive: f32) -> Self {
        self.emissive = emissive;
        self
    }

    fn sanitized(self) -> Self {
        let clean = |v: f32| {
            let v = if v.is_finite() { v.max(0.0) } else { 0.0 };
            if v == 0.0 { 0.0 } else { v }
        };
        let t = if self.t.is_finite() { self.t.clamp(0.0, 1.0) } else { 0.0 };
        ParticleRampStop {
            color: Color::linear(clean(self.color.r), clean(self.color.g), clean(self.color.b)),
            emissive: clean(self.emissive),
            t: if t == 0.0 { 0.0 } else { t },
        }
    }
}

/// Up to [`MAX_RAMP_STOPS`] (4) colour-and-emissive stops evaluated over a particle's
/// normalized lifetime (`age / (age + life)`), multiplying its spawned colour.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct ParticleRamp {
    stops: [ParticleRampStop; MAX_RAMP_STOPS],
    len: u8,
}

impl ParticleRamp {
    /// Two-stop Particle Ramp, sanitized and sorted by `t` ascending.
    pub fn two(a: ParticleRampStop, b: ParticleRampStop) -> Self {
        Self::from_stops(&[a, b]).unwrap()
    }

    /// Three-stop Particle Ramp, sanitized and sorted by `t` ascending.
    pub fn three(a: ParticleRampStop, b: ParticleRampStop, c: ParticleRampStop) -> Self {
        Self::from_stops(&[a, b, c]).unwrap()
    }

    /// Four-stop Particle Ramp, sanitized and sorted by `t` ascending.
    pub fn four(a: ParticleRampStop, b: ParticleRampStop, c: ParticleRampStop, d: ParticleRampStop) -> Self {
        Self::from_stops(&[a, b, c, d]).unwrap()
    }

    /// Builds a Particle Ramp from a slice of stops. Returns `None` if fewer than 2 stops are
    /// given; truncates to [`MAX_RAMP_STOPS`], sanitizes non-finite `t`/`emissive`/colour
    /// channels, clamps `t` to `0.0..=1.0` and `emissive >= 0.0`, and sorts stops by `t` ascending.
    pub fn from_stops(stops: &[ParticleRampStop]) -> Option<Self> {
        if stops.len() < 2 {
            return None;
        }
        let len = stops.len().min(MAX_RAMP_STOPS);
        let mut out = [ParticleRampStop::new(Color::BLACK, 0.0); MAX_RAMP_STOPS];
        for (dst, &src) in out[..len].iter_mut().zip(&stops[..len]) {
            *dst = src.sanitized();
        }
        // Stable insertion sort on at most 4 elements (zero heap allocations).
        for i in 1..len {
            let key = out[i];
            let mut j = i;
            while j > 0 && out[j - 1].t > key.t {
                out[j] = out[j - 1];
                j -= 1;
            }
            out[j] = key;
        }
        Some(ParticleRamp { stops: out, len: len as u8 })
    }

    /// The sanitized, sorted stops of this Particle Ramp.
    pub fn stops(&self) -> &[ParticleRampStop] {
        &self.stops[..self.len as usize]
    }

    /// Number of stops (`2..=MAX_RAMP_STOPS`).
    pub fn len(&self) -> usize {
        self.len as usize
    }

    /// Always `false` for a valid Particle Ramp (which has at least 2 stops).
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Behaviour shared by all particles of one kind. Up to `MAX_KINDS` (64) kinds.
#[derive(Copy, Clone, Debug)]
pub struct ParticleKind {
    /// Downward acceleration in pixels per tick squared.
    pub gravity: f32,
    /// Fraction of velocity lost per tick.
    pub drag: f32,
    /// 0 = stops dead on impact, 1 = perfectly bouncy.
    pub bounce: f32,
    /// Fraction of sliding speed lost on impact.
    pub friction: f32,
    /// Glow strength.
    pub emissive: f32,
    /// Ticks over which the particle dithers away at the end of its life.
    pub fade_ticks: f32,
    /// Collide with solids in the distance field.
    pub collide: bool,
    pub layer: u8,
    /// How much the wind carries it, 0 to 1: each tick its velocity moves this fraction of
    /// the way to the wind where it is (`Settings::wind`, with its gusts). With gravity this
    /// also sets how fast it falls at most. It is pushed by distortion rings by the same
    /// share. 0, the default, the wind does nothing to it.
    pub wind: f32,
    /// Length in pixels of a line drawn back along the velocity, behind the particle's own
    /// pixel. 0, the default, draws a point. A particle of a kind with a streak is spawned
    /// into the streak slice (`GfxConfig::max_streaks`), so set the streak before spawning.
    pub streak: f32,
    /// On touching a solid, the life left becomes at most this many ticks: rain that hops once
    /// and is gone. 0, the default, changes nothing.
    pub hit_life: f32,
    /// How much the fluid carries it, 0 to 1: each tick its velocity moves this fraction of
    /// the way to the fluid's where it is (SPEC 11, 12), so embers ride the smoke.
    /// 0, the default, the fluid does nothing to it; nor does it while the fluid is off.
    pub fluid: f32,
    /// How far it sways to the sides as it goes, in pixels, as a snowflake flutters: each particle on its own phase and at its own pace, a sway every one to two
    /// seconds. It moves the particle, not its velocity, so the wind still carries it as
    /// before. 0, the default, none.
    pub flutter: f32,
    /// Optional lifetime colour-and-emissive Particle Ramp. When `Some`, RGB multiplies the
    /// particle's spawned colour and emissive overrides `ParticleKind::emissive`. `None`
    /// preserves the spawned colour and flat `emissive`.
    pub ramp: Option<ParticleRamp>,
    /// When `true`, particles of this kind skip the opaque G-buffer (Pass 4) and blend
    /// additively onto HDR `lit` in Pass 9 (`translucent`), depth-tested against opaque
    /// geometry with depth writes disabled. Default `false`.
    pub additive: bool,
}

impl Default for ParticleKind {
    fn default() -> Self {
        ParticleKind {
            gravity: 0.12,
            drag: 0.01,
            bounce: 0.35,
            friction: 0.3,
            emissive: 0.0,
            fade_ticks: 20.0,
            collide: true,
            layer: 128,
            wind: 0.0,
            streak: 0.0,
            hit_life: 0.0,
            fluid: 0.0,
            flutter: 0.0,
            ramp: None,
            additive: false,
        }
    }
}

/// One particle to spawn.
#[derive(Copy, Clone)]
pub struct Spawn {
    pub pos: Vec2,
    pub vel: Vec2,
    /// sRGB bytes.
    pub rgb: [u8; 3],
    /// Lifetime in ticks.
    pub life: f32,
    pub kind: u8,
}

/// Visual-only sink for particle emission from CPU simulation (e.g. `Actors::burn_world`).
/// Implemented by `Particles` in `voidlith-gfx` and by `()` as a no-op for headless CPU runs.
pub trait ParticleSink {
    fn set_kind(&mut self, id: u8, kind: ParticleKind);
    fn spawn(&mut self, s: Spawn);
}

impl ParticleSink for () {
    fn set_kind(&mut self, _id: u8, _kind: ParticleKind) {}
    fn spawn(&mut self, _s: Spawn) {}
}

/// How the pieces of a shattered sprite set off.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Impulse {
    /// Away from a point, each piece at its own speed up to `speed` pixels per tick.
    /// `origin` is measured from the centre of the sprite, in pixels.
    Explode { origin: Vec2, speed: f32 },
    /// A cut through the centre along `dir`: the two halves slide apart along the cut at
    /// `speed` pixels per tick and stay in one piece until they hit something.
    Slice { dir: Vec2, speed: f32 },
    /// Falls apart from the bottom up with almost no speed of its own. Each row leaves
    /// `row_delay` ticks after the row below it.
    Crumble { row_delay: f32 },
    /// Carried off by a wind of `wind` pixels per tick, wearing away from the downwind side first.
    BlowAway { wind: Vec2 },
}

/// A sprite to break into particles with `Renderer::shatter`, or to build from particles with
/// `Renderer::assemble`. One particle per opaque texel, in the texel's colour.
#[derive(Copy, Clone, Debug)]
pub struct Shatter {
    pub sprite: Sprite,
    /// Where the sprite was drawn: the same position that was given to `Frame::sprite`.
    pub pos: Vec2,
    pub impulse: Impulse,
    /// The particle kind of the pieces, which sets their gravity, bounce, glow and layer.
    pub kind: u8,
    /// Ticks a piece lives after it has left.
    pub life: f32,
    /// Picks the random part of the motion. The same seed gives the same motion, so a sprite
    /// assembled with the seed it was shattered with comes back the way it went.
    pub seed: u32,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Shatter {
    /// The sprite as drawn at `pos`, exploding from its centre at up to 2 pixels per tick,
    /// in pieces of kind 0 that live 90 ticks.
    pub fn sprite(sprite: Sprite, pos: Vec2) -> Shatter {
        let impulse = Impulse::Explode { origin: Vec2::ZERO, speed: 2.0 };
        Shatter { sprite, pos, impulse, kind: 0, life: 90.0, seed: 0, flip_x: false, flip_y: false }
    }
    pub fn impulse(mut self, impulse: Impulse) -> Shatter {
        self.impulse = impulse;
        self
    }
    pub fn kind(mut self, kind: u8) -> Shatter {
        self.kind = kind;
        self
    }
    pub fn life(mut self, ticks: f32) -> Shatter {
        self.life = ticks;
        self
    }
    pub fn seed(mut self, seed: u32) -> Shatter {
        self.seed = seed;
        self
    }
    pub fn flip_x(mut self, on: bool) -> Shatter {
        self.flip_x = on;
        self
    }
    pub fn flip_y(mut self, on: bool) -> Shatter {
        self.flip_y = on;
        self
    }
}

/// Particle Bursts that can be expanded on the GPU in one frame.
pub const MAX_BURSTS: usize = 32;

/// Geometric shape over which a GPU **Particle Burst** distributes spawned particles.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum BurstShape {
    /// All particles start at `Burst::pos` with uniform random directions in `0..TAU`.
    Point,
    /// Uniform area distribution inside a disc of `radius` pixels; velocities point radially outward.
    Circle { radius: f32 },
    /// Uniform circumference distribution at `radius` pixels; velocities point radially outward.
    Ring { radius: f32 },
    /// Starts at `Burst::pos` with velocity angles uniformly in `[angle - spread * 0.5, angle + spread * 0.5]`.
    Cone { angle: f32, spread: f32 },
    /// Uniform distribution inside `[-half, +half]` around `Burst::pos` with uniform random directions in `0..TAU`.
    Box { half: Vec2 },
}

/// A compact GPU-expanded **Particle Burst** emission command.
/// Recorded with `Frame::burst` or `Renderer::burst` and expanded in a compute pass
/// (`shaders/particle_spawn.wgsl`) with zero per-particle CPU work.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Burst {
    pub pos: Vec2,
    pub count: u32,
    pub kind: u8,
    pub shape: BurstShape,
    /// Speed range `(min, max)` in pixels per tick.
    pub speed: (f32, f32),
    /// Lifetime range `(min, max)` in ticks.
    pub life: (f32, f32),
    /// sRGB colour bytes.
    pub rgb: [u8; 3],
    /// Deterministic RNG seed for GPU expansion.
    pub seed: u32,
    /// Optional radial fluid blast speed in pixels per tick (`> 0` emits `FluidSplat::Burst` when fluid is active).
    pub fluid_push: f32,
    /// Optional distortion ring push strength in pixels (`> 0` pushes a distortion ring).
    pub distortion: f32,
}

impl Burst {
    /// A point Particle Burst at `pos` spawning `count` white particles of kind 0.
    pub fn new(pos: Vec2, count: u32) -> Burst {
        Burst {
            pos,
            count,
            kind: 0,
            shape: BurstShape::Point,
            speed: (0.5, 2.0),
            life: (20.0, 45.0),
            rgb: [255, 255, 255],
            seed: 0,
            fluid_push: 0.0,
            distortion: 0.0,
        }
    }

    pub fn kind(mut self, kind: u8) -> Burst {
        self.kind = kind;
        self
    }

    pub fn shape(mut self, shape: BurstShape) -> Burst {
        self.shape = shape;
        self
    }

    pub fn speed(mut self, min: f32, max: f32) -> Burst {
        self.speed = (min, max);
        self
    }

    pub fn life(mut self, min: f32, max: f32) -> Burst {
        self.life = (min, max);
        self
    }

    pub fn rgb(mut self, rgb: [u8; 3]) -> Burst {
        self.rgb = rgb;
        self
    }

    pub fn color(mut self, color: Color) -> Burst {
        self.rgb = color.to_rgb8();
        self
    }

    pub fn seed(mut self, seed: u32) -> Burst {
        self.seed = seed;
        self
    }

    pub fn fluid_push(mut self, push: f32) -> Burst {
        self.fluid_push = push;
        self
    }

    pub fn distortion(mut self, strength: f32) -> Burst {
        self.distortion = strength;
        self
    }

    /// World position with non-finite components sanitized to `0.0`.
    #[doc(hidden)]
    pub fn sanitized_pos(&self) -> Vec2 {
        Vec2::new(finite_or(self.pos.x, 0.0), finite_or(self.pos.y, 0.0))
    }

    /// Effective radius in pixels for opt-in fluid blast and distortion ring coupling.
    #[doc(hidden)]
    pub fn coupling_radius(&self) -> f32 {
        match self.shape {
            BurstShape::Point | BurstShape::Cone { .. } => 12.0,
            BurstShape::Circle { radius } | BurstShape::Ring { radius } => {
                if radius.is_finite() { radius.abs().max(8.0) } else { 12.0 }
            }
            BurstShape::Box { half } => {
                if half.is_finite() { half.x.abs().max(half.y.abs()).max(8.0) } else { 12.0 }
            }
        }
    }
}

fn finite_or(v: f32, default: f32) -> f32 {
    if v.is_finite() { v } else { default }
}
