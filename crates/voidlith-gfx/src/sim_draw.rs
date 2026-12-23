//! Drawing bridges from `voidlith-sim` simulation types onto `Frame`.
//!
//! Keeps `voidlith-sim` completely free of `Frame` / GPU types while preserving
//! zero-allocation rendering for actors, placed lights, pooled effects, and Verlet ropes.

use crate::frame::{Distort, Frame};
use crate::primitives::{PrimBuilder, RibbonPoint};
use glam::Vec2;
#[cfg(feature = "sim-actors")]
use crate::custom_material::MaterialId;
#[cfg(feature = "sim-actors")]
use voidlith_sim::actors::{ActorDrawCmd, Actors};
#[cfg(feature = "sim-actors")]
use voidlith_sim::script_materials::{MAX_SCRIPT_MATERIALS, ScriptMaterials};
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
use crate::shader_source::ShaderSource;
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
use voidlith_sim::script_materials::MaterialSource;
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders", feature = "gfx-hot-reload"))]
use voidlith_sim::stamp::{Stamp, stamp};
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders", feature = "gfx-hot-reload"))]
use std::path::Path;
use voidlith_sim::assets::SpriteSheet;
#[cfg(any(feature = "sim-actors", test))]
use voidlith_sim::color::Color;
use voidlith_sim::fx::{FxDrawCmd, FxPool, ScriptPrimKind};
use voidlith_sim::lights::Lights;
use voidlith_sim::sim::{MAX_ROPE_NODES, Rope, RopeStyle};
use voidlith_sim::types::Sprite;

/// Extension trait providing `SpriteSheet::unload` on `voidlith_sim::assets::SpriteSheet`.
pub trait SpriteSheetUnload {
    /// Frees every frame and panel so their atlas space and ids can be reused. For sheets
    /// held by value; a sheet in the asset store is freed with `Assets::unload_sheet`.
    fn unload(self, gfx: &mut crate::Renderer);
}

impl SpriteSheetUnload for SpriteSheet {
    fn unload(self, gfx: &mut crate::Renderer) {
        for s in self.sprites() {
            gfx.free_sprite(s);
        }
    }
}

/// Extension trait providing `Rope::draw` on `voidlith_sim::sim::Rope`.
///
/// Games may call either `frame.rope(&rope, alpha, style)` or `rope.draw(frame, alpha, style)`
/// with `RopeDraw` in scope.
pub trait RopeDraw {
    /// Draws the rope interpolated between `prev` and `pos` by `alpha` (`0.0..=1.0`) with zero
    /// heap allocation, using `Frame::polyline`, `Frame::ribbon`, or rotated `Frame::sprite`
    /// chain links.
    fn draw(&self, frame: &mut Frame, alpha: f32, style: RopeStyle);
}

impl RopeDraw for Rope {
    fn draw(&self, frame: &mut Frame, alpha: f32, style: RopeStyle) {
        frame.rope(self, alpha, style);
    }
}

#[cfg(feature = "sim-actors")]
const _: () = assert!(MAX_SCRIPT_MATERIALS == crate::custom_material::MAX_MATERIALS);

#[cfg(feature = "sim-actors")]
#[derive(Copy, Clone, Default)]
#[doc(hidden)]
pub struct ScriptMaterialIds([Option<MaterialId>; MAX_SCRIPT_MATERIALS]);

#[cfg(feature = "sim-actors")]
impl ScriptMaterialIds {
    fn get(&self, slot: u8) -> Option<MaterialId> {
        self.0.get(slot as usize).copied().flatten()
    }
}

/// What the renderer compiled for one script material: its source, and the material it became.
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
struct Compiled {
    source: MaterialSource,
    id: Option<MaterialId>,
    /// For a file that was refused, how it stood when it was read, so hot reload reads it
    /// again once it is saved.
    #[cfg(feature = "gfx-hot-reload")]
    stamp: Stamp,
}

#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
fn same_slot(a: &MaterialSource, b: &MaterialSource) -> bool {
    match (a, b) {
        (MaterialSource::Path(a), MaterialSource::Path(b)) => a == b,
        (MaterialSource::Wgsl { name: a, .. }, MaterialSource::Wgsl { name: b, .. }) => a == b,
        _ => false,
    }
}

/// How messages and the screen name slot `i`'s text.
#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
fn label(i: usize, name: &str) -> String {
    format!("lua material {i} '{name}'")
}

#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
#[derive(Default)]
pub(crate) struct ScriptMaterialCache {
    compiled: Vec<Compiled>,
}

#[cfg(all(feature = "sim-actors", feature = "gfx-custom-shaders"))]
impl ScriptMaterialCache {
    /// Forgets each refused file saved since it was read, so the next frame compiles it again.
    /// `Renderer::reload_shaders` calls this, so a refused file is looked at only while hot
    /// reload is on (SPEC 10.4).
    #[cfg(feature = "gfx-hot-reload")]
    pub fn retry_saved_files(&mut self) {
        self.compiled.retain(|c| match (&c.source, c.id) {
            (MaterialSource::Path(path), None) => stamp(Path::new(&**path)) == c.stamp,
            _ => true,
        });
    }
}

#[cfg(feature = "sim-actors")]
impl crate::Renderer {
    /// The renderer's material for each script material slot in `in_use` (`Actors::material_slots_in_use`).
    /// A slot is compiled the first time it is in use, and again, in place, when its text
    /// changes. One that is refused is drawn plain and tried again when its text changes, or
    /// when its file is saved while hot reload is on.
    #[cfg(feature = "gfx-custom-shaders")]
    #[doc(hidden)]
    pub fn script_material_ids(&mut self, slots: &ScriptMaterials, in_use: u16) -> ScriptMaterialIds {
        let mut ids = ScriptMaterialIds::default();
        for (i, slot) in slots.iter().enumerate().filter(|(i, _)| in_use >> i & 1 != 0) {
            ids.0[i] = self.script_material(i, slots, &slot.source);
        }
        ids
    }

    /// Without `gfx-custom-shaders` every actor is drawn plain.
    #[cfg(not(feature = "gfx-custom-shaders"))]
    #[doc(hidden)]
    pub fn script_material_ids(&mut self, _slots: &ScriptMaterials, _in_use: u16) -> ScriptMaterialIds {
        ScriptMaterialIds::default()
    }

    #[cfg(feature = "gfx-custom-shaders")]
    fn script_material(&mut self, i: usize, slots: &ScriptMaterials, source: &MaterialSource) -> Option<MaterialId> {
        let Some(at) = self.script_materials.compiled.iter().position(|c| same_slot(&c.source, source)) else {
            let compiled = self.compile_script_material(i, slots, source);
            let id = compiled.id;
            self.script_materials.compiled.push(compiled);
            return id;
        };
        let c = &self.script_materials.compiled[at];
        let MaterialSource::Wgsl { name, source: new } = source else { return c.id };
        let (id, MaterialSource::Wgsl { source: old, .. }) = (c.id, &c.source) else { return c.id };
        if std::sync::Arc::ptr_eq(new, old) || **new == **old {
            return id;
        }
        let label = label(i, name);
        let id = match id {
            Some(id) => {
                self.compile_script_text(Some((id, "material not replaced, the old one stays")), &label, new);
                Some(id)
            }
            None => self.compile_script_text(None, &label, new),
        };
        self.script_materials.compiled[at] = Compiled {
            source: source.clone(),
            id,
            #[cfg(feature = "gfx-hot-reload")]
            stamp: None,
        };
        id
    }

    /// Compiles a slot the renderer has not compiled. A text takes the place of a material
    /// whose slot a rewind or a load dropped, if there is one, so the renderer's materials do
    /// not fill up with them.
    #[cfg(feature = "gfx-custom-shaders")]
    fn compile_script_material(&mut self, i: usize, slots: &ScriptMaterials, source: &MaterialSource) -> Compiled {
        let held = |c: &Compiled| slots.iter().any(|s| same_slot(&s.source, &c.source));
        self.script_materials.compiled.retain(|c| c.id.is_some() || held(c));
        match source {
            MaterialSource::Path(path) => {
                #[cfg(feature = "gfx-hot-reload")]
                let stamp = stamp(Path::new(&**path));
                let new = self.materials.find(path).is_none();
                let id = self.material(&**path).ok();
                if new && id.is_some() {
                    self.custom.forget(path);
                }
                Compiled {
                    source: source.clone(),
                    id,
                    #[cfg(feature = "gfx-hot-reload")]
                    stamp,
                }
            }
            MaterialSource::Wgsl { name, source: text } => {
                let label = label(i, name);
                let spare = self.script_materials.compiled.iter().enumerate().filter(|(_, c)| matches!(c.source, MaterialSource::Wgsl { .. }) && !held(c)).find_map(|(at, c)| Some((at, c.id?)));
                let id = match spare {
                    Some((at, id)) => {
                        let id = self.compile_script_text(Some((id, "material refused")), &label, text);
                        if id.is_some() {
                            self.script_materials.compiled.swap_remove(at);
                        }
                        id
                    }
                    None => self.compile_script_text(None, &label, text),
                };
                Compiled {
                    source: source.clone(),
                    id,
                    #[cfg(feature = "gfx-hot-reload")]
                    stamp: None,
                }
            }
        }
    }

    /// Compiles a script's text as a new material, or in the place of a material's shader,
    /// which stays if it is refused: `into` names that material and what its refusal says.
    /// A refusal is kept for the screen; a text that compiles takes the earlier messages
    /// about `name` off it.
    #[cfg(feature = "gfx-custom-shaders")]
    fn compile_script_text(&mut self, into: Option<(MaterialId, &str)>, name: &str, text: &str) -> Option<MaterialId> {
        let src = ShaderSource::script(name, text);
        let made = match into {
            Some((id, refused)) => self.materials.replace(&self.gpu, &self.shaders, id, src).map(|()| id).map_err(|e| format!("{refused}: {e}")),
            None => self.materials.add(&self.gpu, &self.shaders, src),
        };
        match made {
            Ok(id) => {
                self.custom.forget(name);
                Some(id)
            }
            Err(e) => {
                self.custom.refuse(name, e);
                None
            }
        }
    }
}

impl Frame<'_> {
    /// Draws all living actors and their carried/burning lights.
    #[cfg(feature = "sim-actors")]
    #[doc(hidden)]
    pub fn draw_actors(&mut self, actors: &Actors, sheets: &[SpriteSheet], materials: &ScriptMaterialIds) {
        let alpha = self.alpha();
        for (slot, id) in actors.script_materials.iter().zip(&materials.0) {
            if let Some(id) = id {
                self.material_uniform(*id, slot.uniform);
            }
        }
        actors.for_each_draw(alpha, sheets, |cmd| match cmd {
            ActorDrawCmd::Sprite { sprite, pos, layer, flip, flash, tint, material } => {
                let mut s = self.sprite(sprite, pos).layer(layer).flip_x(flip).flash(Color::WHITE, flash);
                if let Some(c) = tint {
                    s = s.tint(c);
                }
                if let Some(id) = material.and_then(|m| materials.get(m)) {
                    s = s.material(id);
                }
                let _ = s;
            }
            ActorDrawCmd::Light(light) => self.light(light),
        });
    }

    /// Draws all placed lights.
    #[doc(hidden)]
    pub fn draw_lights(&mut self, lights: &Lights) {
        for (_, light) in lights.iter() {
            self.light(*light);
        }
    }

    /// Draws active transitions, pending particle bursts, timed effects, and script primitives.
    /// `real_alpha` is how far real time is into its current tick; effects on game time use the frame's.
    #[doc(hidden)]
    pub fn draw_fx(&mut self, fx: &mut FxPool, real_alpha: f32) {
        let game_alpha = self.alpha();
        fx.for_each_draw(game_alpha, real_alpha, |cmd| match cmd {
            FxDrawCmd::Transition(look) => self.transition(look),
            FxDrawCmd::Burst(burst) => self.burst(burst),
            FxDrawCmd::Shatter(what) => self.shatter(what),
            FxDrawCmd::DistortRing { pos, radius, width, strength } => self.distort_ring(pos, radius, width, strength),
            FxDrawCmd::Light(mut light) => {
                if self.d.reduce_flashes {
                    light.intensity = crate::attenuate_flash_intensity(light.intensity);
                }
                self.light(light);
            }
            FxDrawCmd::Shake(offset) => self.shake(offset),
            FxDrawCmd::Haze { sprite, pos, strength, wavelength, speed } => {
                let _ = self.distort(sprite, pos, Distort::Haze { strength, wavelength, speed });
            }
            FxDrawCmd::Trail { sprite, pos, amount, layer } => {
                let _ = self.sprite(sprite, pos).layer(layer).trail(amount);
            }
            FxDrawCmd::Prim(p) => {
                let mut b = match p.kind {
                    ScriptPrimKind::Line => self.line(p.a, p.b, p.color).width(p.width),
                    ScriptPrimKind::Circle => self.circle(p.a, p.b.x, p.color),
                    ScriptPrimKind::Ring => self.ring(p.a, p.b.x, p.b.y, p.color),
                    ScriptPrimKind::Rect => self.rect(p.a, p.b, p.color),
                }
                .layer(p.layer)
                .emissive(p.emissive)
                .gloss(p.gloss)
                .opacity(p.opacity);
                if p.unlit {
                    b = b.unlit();
                }
                if p.casts_shadow {
                    b = b.casts_shadow();
                }
                let _ = b;
            }
        });
    }

    /// Draws a deterministic Verlet [`Rope`] interpolated between `prev` and `pos` by `alpha`
    /// (`0.0..=1.0`) with zero heap allocation.
    pub fn rope(&mut self, rope: &Rope, alpha: f32, style: RopeStyle) {
        let n = rope.len();
        if n < 2 {
            return;
        }
        let t = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 1.0 };
        let mut pts = [Vec2::ZERO; MAX_ROPE_NODES];
        for (i, pt) in pts.iter_mut().enumerate().take(n) {
            *pt = rope.prev[i].lerp(rope.pos[i], t);
        }

        match style {
            RopeStyle::Line {
                width,
                color,
                layer,
                unlit,
                emissive,
                casts_shadow,
            } => {
                let b = self.polyline(&pts[..n], width, color);
                apply_prim_style(b, layer, unlit, emissive, casts_shadow);
            }
            RopeStyle::Ribbon {
                width,
                sprite,
                color,
                layer,
                unlit,
                emissive,
                casts_shadow,
            } => {
                let mut rpts = [RibbonPoint {
                    pos: Vec2::ZERO,
                    width: 0.0,
                    color,
                    u: 0.0,
                }; MAX_ROPE_NODES];
                let tile_len = if width.is_finite() { width.max(1.0) } else { 1.0 };
                let mut arc = 0.0f32;
                for i in 0..n {
                    if i > 0 {
                        arc += pts[i].distance(pts[i - 1]);
                    }
                    rpts[i] = RibbonPoint {
                        pos: pts[i],
                        width,
                        color,
                        u: arc / tile_len,
                    };
                }
                let mut b = self.ribbon(&rpts[..n]);
                if let Some(s) = sprite {
                    b = b.sprite(s);
                }
                apply_prim_style(b, layer, unlit, emissive, casts_shadow);
            }
            RopeStyle::Chain {
                sprite,
                spacing,
                layer,
                unlit,
                emissive,
                casts_shadow,
            } => {
                let step = if spacing.is_finite() { spacing.max(1.0) } else { 1.0 };
                let mut next_d = 0.0f32;
                let mut accum = 0.0f32;
                let mut emitted = false;
                for i in 0..(n - 1) {
                    let a = pts[i];
                    let b = pts[i + 1];
                    let seg = b - a;
                    let seg_len = seg.length();
                    if seg_len <= 1e-6 {
                        continue;
                    }
                    let angle = seg.y.atan2(seg.x);
                    let seg_end = accum + seg_len;
                    while next_d <= seg_end + 1e-4 {
                        let frac = ((next_d - accum) / seg_len).clamp(0.0, 1.0);
                        let p = a.lerp(b, frac);
                        emit_chain_link(self, sprite, p, angle, layer, unlit, emissive, casts_shadow);
                        emitted = true;
                        next_d += step;
                    }
                    accum = seg_end;
                }
                if !emitted {
                    emit_chain_link(self, sprite, pts[0], 0.0, layer, unlit, emissive, casts_shadow);
                }
            }
        }
    }
}

fn apply_prim_style(mut b: PrimBuilder<'_>, layer: u8, unlit: bool, emissive: f32, casts_shadow: bool) {
    b = b.layer(layer);
    if unlit {
        b = b.unlit();
    }
    if emissive > 0.0 {
        b = b.emissive(emissive);
    }
    if casts_shadow {
        let _ = b.casts_shadow();
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_chain_link(frame: &mut Frame, sprite: Sprite, pos: Vec2, angle: f32, layer: u8, unlit: bool, emissive: f32, casts_shadow: bool) {
    let mut sb = frame.sprite(sprite, pos).layer(layer).rotate(angle);
    if unlit {
        sb = sb.unlit();
    }
    if emissive > 0.0 {
        sb = sb.emissive(emissive);
    }
    if casts_shadow {
        let _ = sb.casts_shadow();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::FrameData;
    use crate::translucent::tests::alloc_count;
    use voidlith_sim::fx::{BurstFx, MAX_SCRIPT_PRIMS, ScriptPrim};
    use voidlith_sim::sim::StateHash;
    use voidlith_sim::tween::tween;
    use voidlith_sim::types::{Burst as ParticleBurst, MAX_BURSTS};

    fn sample_prim(kind: ScriptPrimKind, duration: u32) -> ScriptPrim {
        ScriptPrim {
            kind,
            a: Vec2::new(4.0, 6.0),
            b: match kind {
                ScriptPrimKind::Line => Vec2::new(20.0, 6.0),
                ScriptPrimKind::Circle => Vec2::new(5.0, 0.0),
                ScriptPrimKind::Ring => Vec2::new(7.0, 2.0),
                ScriptPrimKind::Rect => Vec2::new(8.0, 6.0),
            },
            width: 2.0,
            color: Color::hex(0xff8040),
            layer: 128,
            emissive: 0.5,
            gloss: 0.25,
            opacity: 1.0,
            unlit: true,
            casts_shadow: false,
            age: 0,
            duration,
        }
    }

    fn make_frame_data() -> FrameData {
        FrameData::new(64, 64, 64, 16, 16, 16, 16, 16, 16, 8192, 16384)
    }

    fn make_frame(d: &mut FrameData) -> Frame<'_> {
        d.clear();
        Frame { d, alpha: 0.0, virt: Vec2::new(64.0, 36.0), guard: 0, time: 0.0, tick: 0, input: None, tuning: None, locale: None, rewinding: false }
    }

    #[test]
    fn queuing_and_drawing_script_prims_does_not_allocate() {
        let mut fx = FxPool::new();
        let mut snap = FxPool::new();
        let mut fd = make_frame_data();

        let mut h0 = StateHash::new();
        fx.hash_into(&mut h0);
        let empty_hash = h0.finish();

        fx.set_in_tick(true);
        assert!(fx.push_prim(sample_prim(ScriptPrimKind::Line, 0)));
        fx.set_in_tick(false);
        fx.tick(false);
        assert_eq!(fx.active_prims(), 1);
        fx.tick(true);
        assert_eq!(fx.active_prims(), 1);
        {
            let mut frame = make_frame(&mut fd);
            frame.draw_fx(&mut fx, 0.0);
        }
        assert!(!fd.prims.is_empty());
        let mut h_nonempty = StateHash::new();
        fx.hash_into(&mut h_nonempty);
        assert_ne!(h_nonempty.finish(), empty_hash);
        fx.tick(false);
        assert_eq!(fx.active_prims(), 0);

        let mut h_after = StateHash::new();
        fx.hash_into(&mut h_after);
        assert_eq!(h_after.finish(), empty_hash);

        let kinds = [ScriptPrimKind::Line, ScriptPrimKind::Circle, ScriptPrimKind::Ring, ScriptPrimKind::Rect];
        let before = alloc_count();
        for round in 0..8usize {
            fx.set_in_tick(true);
            let mut pushed = 0usize;
            let mut dropped = 0usize;
            for i in 0..(MAX_SCRIPT_PRIMS + 32) {
                let kind = kinds[(i + round) & 3];
                if fx.push_prim(sample_prim(kind, 1)) {
                    pushed += 1;
                } else {
                    dropped += 1;
                }
            }
            fx.set_in_tick(false);
            assert_eq!(pushed, MAX_SCRIPT_PRIMS);
            assert_eq!(dropped, 32);
            fx.tick(false);
            assert_eq!(fx.active_prims(), MAX_SCRIPT_PRIMS);
            fx.save(&mut snap);
            let mut h = StateHash::new();
            fx.hash_into(&mut h);
            let _ = std::hint::black_box(h.finish());
            {
                let mut frame = make_frame(&mut fd);
                frame.draw_fx(&mut fx, 0.0);
            }
            fx.tick(false);
            assert_eq!(fx.active_prims(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "script prim queue allocated {} times", after - before);
    }

    #[test]
    fn burst_fx_steady_state_tick_draw_save_and_hash_allocate_nothing() {
        let mut fx = FxPool::new();
        let mut snap = FxPool::new();
        let mut fd = make_frame_data();
        let b = ParticleBurst::new(Vec2::ZERO, 16).fluid_push(2.0).distortion(3.0);

        fx.set_in_tick(true);
        fx.spawn(BurstFx::new(tween(Vec2::ZERO, Vec2::new(32.0, 0.0), 4), b).every_ticks(2).seed(9));
        fx.set_in_tick(false);
        fx.tick(false);
        fx.save(&mut snap);
        {
            let mut frame = make_frame(&mut fd);
            frame.draw_fx(&mut fx, 0.0);
        }
        for _ in 0..4 {
            fx.tick(false);
            let mut frame = make_frame(&mut fd);
            frame.draw_fx(&mut fx, 0.0);
        }
        assert_eq!(fx.active(), 0);

        let before = alloc_count();
        for round in 0..8u32 {
            fx.set_in_tick(true);
            for i in 0..(MAX_BURSTS + 8) {
                fx.spawn(BurstFx::new(tween(Vec2::ZERO, Vec2::new(20.0, 0.0), 4), b).every_ticks(2).seed(round * 100 + i as u32));
            }
            fx.set_in_tick(false);
            for _ in 0..5 {
                fx.tick(false);
                fx.save(&mut snap);
                let mut h = StateHash::new();
                fx.hash_into(&mut h);
                let _ = std::hint::black_box(h.finish());
                let mut frame = make_frame(&mut fd);
                frame.draw_fx(&mut fx, 0.0);
                let mut frame2 = make_frame(&mut fd);
                frame2.draw_fx(&mut fx, 0.5);
                assert!(fd.bursts.is_empty());
            }
            assert_eq!(fx.active(), 0);
        }
        let after = alloc_count();
        assert_eq!(after - before, 0, "BurstFx steady state allocated {} times", after - before);
    }

    #[test]
    fn reduce_flashes_attenuates_fx_flash_light_without_mutating_fx_pool_hash() {
        let mut fx_a = FxPool::new();
        let mut fx_b = FxPool::new();
        fx_a.flash(Vec2::new(40.0, 20.0), 120.0, Color::WHITE, 4.0, 12);
        fx_b.flash(Vec2::new(40.0, 20.0), 120.0, Color::WHITE, 4.0, 12);

        let mut fd_a = make_frame_data();
        let mut fd_b = make_frame_data();

        {
            let mut frame_a = make_frame(&mut fd_a);
            frame_a.d.reduce_flashes = false;
            frame_a.draw_fx(&mut fx_a, 0.0);
        }
        {
            let mut frame_b = make_frame(&mut fd_b);
            frame_b.d.reduce_flashes = true;
            frame_b.draw_fx(&mut fx_b, 0.0);
        }

        assert_eq!(fd_a.lights.len(), 1);
        assert_eq!(fd_b.lights.len(), 1);
        assert!((fd_a.lights[0].color[0] - 4.0).abs() < 1e-4);
        assert!(fd_b.lights[0].color[0] <= 0.45 + 1e-4 && fd_b.lights[0].color[0] > 0.0, "attenuated intensity: {}", fd_b.lights[0].color[0]);

        let (mut ha, mut hb) = (StateHash::new(), StateHash::new());
        fx_a.hash_into(&mut ha);
        fx_b.hash_into(&mut hb);
        assert_eq!(ha.finish(), hb.finish(), "FxPool state hash must stay bit-identical regardless of reduce_flashes");
    }
}
