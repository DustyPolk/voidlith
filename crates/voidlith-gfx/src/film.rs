//! What a frame shows of Foresight's film (SPEC.md section 6).
//!
//! While a film is shown, the frame draws the film's world in place of the live one, through
//! the normal renderer, lit as any frame is. This module says which pixels of that frame are
//! the film's: one mark for each internal pixel, read by the composite and the quantizer
//! (`film.wgsl`). A pixel the film changed is drawn as ever. Every other pixel is the held
//! present, drawn in the palette the game named for it, or in a cold tint. A bar says how
//! far the film has played. A palette mask or a palette region of the game's overrides the
//! present's palette, as it overrides the default palette in any frame.

use super::gpu::Standins;
use super::optional_pass::OptionalPass;
#[cfg(feature = "gfx-foresight")]
use voidlith_sim::types::PaletteId;

/// The binding of the film's marks in group 1 of the composite and of the quantizer, the
/// number `film.wgsl` declares: the first the quantizer has free.
pub(crate) const MARKS_BINDING: u32 = 10;

/// What a frame shows of Foresight's film, as `Renderer::render_film` is told it.
#[cfg(feature = "gfx-foresight")]
#[derive(Copy, Clone)]
pub struct Film<'a> {
    /// The palette the held present is drawn in. `None`, or a slot that holds no palette:
    /// the engine's cold tint, quantized as the frame is.
    pub present: Option<PaletteId>,
    /// The film's world, in a frame that shows it. `None` while the world is held for a film
    /// that the frame does not show: the aim has not rested yet, or the film is between two
    /// showings.
    pub future: Option<Future<'a>>,
}

/// The film's world in a frame that shows it.
#[cfg(feature = "gfx-foresight")]
#[derive(Copy, Clone)]
pub struct Future<'a> {
    /// A copy of the live world with the action done and `tick` future ticks played.
    pub world: &'a voidlith_sim::world::World,
    /// Which showing this is. Each showing starts from a fresh copy of the live world, so a
    /// frame with another number than the last frame's draws another copy.
    pub run: u64,
    /// Future ticks the film's world has played, of the `ticks` the film has.
    pub tick: u32,
    pub ticks: u32,
}

/// `Film` without its world, for the renderer's own use: it exists in every build.
#[derive(Copy, Clone, PartialEq)]
pub(crate) enum Shot {
    Off,
    #[cfg(feature = "gfx-foresight")]
    Held { present: Option<PaletteId>, playing: Option<Playing> },
}

#[cfg(feature = "gfx-foresight")]
#[derive(Copy, Clone, PartialEq)]
pub(crate) struct Playing {
    pub run: u64,
    pub tick: u32,
    pub ticks: u32,
}

#[cfg(not(feature = "gfx-foresight"))]
#[derive(Default)]
pub(crate) struct FilmAdapter;

#[cfg(not(feature = "gfx-foresight"))]
const _: () = assert!(std::mem::size_of::<FilmAdapter>() == 0);

#[cfg(not(feature = "gfx-foresight"))]
impl FilmAdapter {
    pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
        &standins.r8uint.view
    }
}

#[cfg(not(feature = "gfx-foresight"))]
impl OptionalPass for FilmAdapter {}

#[cfg(feature = "gfx-foresight")]
pub(crate) use marks::{FilmAdapter, View};

#[cfg(feature = "gfx-foresight")]
mod marks {
    use super::{OptionalPass, Playing, Standins};
    use crate::gpu::Gpu;
    use glam::{IVec2, Vec2};
    use voidlith_sim::world::World;

    /// The marks of `film.wgsl`.
    const AS_EVER: u8 = 0;
    const PRESENT: u8 = 1;
    const BAR_DARK: u8 = 2;
    const BAR_LIGHT: u8 = 3;

    /// The frame the marks are for.
    #[derive(Copy, Clone)]
    pub(crate) struct View<'a> {
        /// The world position of internal pixel (0, 0): whole pixels.
        pub origin: Vec2,
        pub internal: (u32, u32),
        pub guard: u32,
        pub virt: (u32, u32),
        pub layers: &'a [[f32; 4]],
    }

    impl View<'_> {
        /// How far a layer's pixels are shifted on the internal image, as the shaders find it.
        fn shift(&self, layer: u8) -> IVec2 {
            let lay = self.layers[layer as usize];
            (self.origin * Vec2::new(lay[0], lay[1]) + 0.5).floor().as_ivec2()
        }
    }

    /// The marks of a frame that shows a film, and their image on the graphics card, made
    /// the first time a film is shown.
    #[derive(Default)]
    pub(crate) struct FilmAdapter {
        /// One mark for each pixel of the internal image, row by row.
        marks: Vec<u8>,
        size: (i32, i32),
        tex: Option<(wgpu::Texture, wgpu::TextureView)>,
    }

    impl FilmAdapter {
        pub(crate) fn view<'a>(&'a self, standins: &'a Standins) -> &'a wgpu::TextureView {
            self.tex.as_ref().map_or(&standins.r8uint.view, |t| &t.1)
        }

        /// Marks the frame that shows `future` in place of `live`, and returns how many of
        /// its pixels are the film's. Works in memory it keeps.
        pub(crate) fn mark(&mut self, view: View<'_>, live: &World, future: &World, playing: Playing) -> usize {
            let (w, h) = view.internal;
            self.size = (w as i32, h as i32);
            self.marks.clear();
            self.marks.resize((w * h) as usize, PRESENT);
            self.mark_terrain(view, live, future);
            self.mark_solids(view, live, future);
            self.mark_tiles(view, live, future);
            let changed = self.marks.iter().filter(|&&mark| mark == AS_EVER).count();
            self.mark_bar(view, playing);
            changed
        }

        /// Sends the marks to the graphics card. Returns whether their image was made by
        /// this call: the bind groups that hold its stand-in are then made again.
        pub(crate) fn upload(&mut self, gpu: &Gpu) -> bool {
            let (w, h) = (self.size.0 as u32, self.size.1 as u32);
            let made = self.tex.is_none();
            let (tex, _) = self.tex.get_or_insert_with(|| {
                let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("film marks"),
                    size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::R8Uint,
                    usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                });
                let view = tex.create_view(&Default::default());
                (tex, view)
            });
            gpu.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &self.marks,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: None },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            made
        }

        fn set(&mut self, x: i32, y: i32, mark: u8) {
            if x >= 0 && y >= 0 && x < self.size.0 && y < self.size.1 {
                self.marks[(y * self.size.0 + x) as usize] = mark;
            }
        }

        /// Marks a pixel the film changed, and the four beside it, so that a thin stream and
        /// a single pixel in the air read.
        fn changed(&mut self, x: i32, y: i32) {
            for (dx, dy) in [(0, 0), (1, 0), (-1, 0), (0, 1), (0, -1)] {
                self.set(x + dx, y + dy, AS_EVER);
            }
        }

        fn fill(&mut self, min: IVec2, size: IVec2, mark: u8) {
            for y in min.y..min.y + size.y {
                for x in min.x..min.x + size.x {
                    if mark == AS_EVER { self.changed(x, y) } else { self.set(x, y, mark) }
                }
            }
        }

        /// The terrain: every pixel that holds another material in the film's world than in
        /// the live one, and every pixel in the air. A pixel that is gone, and smoke and
        /// steam, stay the present's: what shows there is behind the change, not the change.
        fn mark_terrain(&mut self, view: View<'_>, live: &World, future: &World) {
            let (Some(now), Some(then)) = (&live.terrain, &future.terrain) else { return };
            if now.size() != then.size() {
                return;
            }
            let (tw, th) = (then.size().0 as i32, then.size().1 as i32);
            // The terrain's pixel under internal pixel (0, 0), as `terrain.wgsl` finds it: the two must agree.
            let first = (view.origin + 0.5 - then.origin).floor().as_ivec2();
            let (x0, x1) = ((-first.x).max(0), (tw - first.x).min(self.size.0));
            if x0 < x1 {
                for y in (-first.y).max(0)..(th - first.y).min(self.size.1) {
                    let ty = y + first.y;
                    let row = ((ty * tw + x0 + first.x) as usize, (ty * tw + x1 + first.x) as usize);
                    if now.mat_bytes()[row.0..row.1] == then.mat_bytes()[row.0..row.1] && now.px_bytes()[row.0 * 4..row.1 * 4] == then.px_bytes()[row.0 * 4..row.1 * 4] {
                        continue;
                    }
                    for x in x0..x1 {
                        let tx = x + first.x;
                        let material = then.material_at(tx, ty);
                        if material.is_some() && material != now.material_at(tx, ty) && !then.gas_at(tx, ty) {
                            self.changed(x, y);
                        }
                    }
                }
            }
            let shift = view.shift(then.layer);
            for p in then.flying() {
                let at = (then.origin + p.pos.floor()).as_ivec2() - shift;
                self.changed(at.x, at.y);
            }
        }

        /// The Moving Solids and Fragments that the live world does not have where the
        /// film's world has them.
        fn mark_solids(&mut self, view: View<'_>, live: &World, future: &World) {
            for (id, solid) in future.solids.iter() {
                if live.solids.get(id).is_some_and(|now| now.pos == solid.pos && now.size == solid.size && now.pixels == solid.pixels) {
                    continue;
                }
                let at = solid.pos - view.shift(solid.layer);
                if solid.pixels == 0 {
                    self.fill(at, solid.size.as_ivec2(), AS_EVER);
                } else {
                    for (pixel, _) in future.solids.pixels(id) {
                        self.changed(at.x + pixel.x as i32, at.y + pixel.y as i32);
                    }
                }
            }
        }

        /// The tile cells in view that hold another tile in the film's world.
        fn mark_tiles(&mut self, view: View<'_>, live: &World, future: &World) {
            for (now, then) in live.tilemaps.iter().zip(&future.tilemaps) {
                if now.size != then.size || now.layers.len() != then.layers.len() {
                    continue;
                }
                let tile = IVec2::new(then.tile.0 as i32, then.tile.1 as i32);
                let start = IVec2::new(then.start().0, then.start().1);
                for (index, layer) in then.layers.iter().enumerate().filter(|(_, l)| l.visible) {
                    // Internal pixel x shows the layer's pixel x + first.x, as `tilemap.wgsl` finds it: the two must agree.
                    let scroll = (view.origin * layer.parallax + 0.5).floor();
                    let first = (scroll - (then.origin + layer.offset) + 0.5).floor().as_ivec2();
                    let cells = |pixels: i32, first: i32, tile: i32, n: u32| (first.div_euclid(tile).max(0), ((first + pixels - 1).div_euclid(tile) + 1).min(n as i32));
                    let (cx, cy) = (cells(self.size.0, first.x, tile.x, then.size.0), cells(self.size.1, first.y, tile.y, then.size.1));
                    for y in cy.0..cy.1 {
                        for x in cx.0..cx.1 {
                            let (tx, ty) = (x + start.x, y + start.y);
                            if then.cell(index, tx, ty) != now.cell(index, tx, ty) {
                                self.fill(IVec2::new(x, y) * tile - first, tile, AS_EVER);
                            }
                        }
                    }
                }
            }
        }

        /// The bar at the bottom of the view: a track that fills as the film plays, and two
        /// play marks beside it, on a dark ground.
        fn mark_bar(&mut self, view: View<'_>, playing: Playing) {
            let (vw, vh) = (view.virt.0 as i32, view.virt.1 as i32);
            let track = 120.min(vw - 48);
            if track < 8 || vh < 24 {
                return;
            }
            let at = IVec2::new((vw - track) / 2, vh - 12) + view.guard as i32;
            let played = (track as i64 * playing.tick.min(playing.ticks) as i64 / playing.ticks.max(1) as i64) as i32;
            self.fill(at + IVec2::new(-20, -3), IVec2::new(track + 23, 9), BAR_DARK);
            for (min, size) in [((-1, -1), (track + 2, 1)), ((-1, 3), (track + 2, 1)), ((-1, 0), (1, 3)), ((track, 0), (1, 3)), ((0, 0), (played, 3))] {
                self.fill(at + IVec2::from(min), IVec2::from(size), BAR_LIGHT);
            }
            for mark in [0, 6] {
                for row in 0..5 {
                    self.fill(at + IVec2::new(mark - 16, row - 1), IVec2::new(3 - (row - 2).abs(), 1), BAR_LIGHT);
                }
            }
        }
    }

    impl OptionalPass for FilmAdapter {
        fn vram_bytes(&self) -> u64 {
            self.tex.as_ref().map_or(0, |t| crate::gpu::tex_vram_bytes(&t.0))
        }
    }
}
