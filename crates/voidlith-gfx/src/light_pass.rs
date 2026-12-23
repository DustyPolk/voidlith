//! Direct lighting pass (SPEC.md section 9.4): CPU tile binning (`LightBinner`) and GPU
//! upload / pass encoding (`LightPass`).

use super::Targets;
use super::atlas::Atlas;
use super::frame::LightRaw;
use super::gpu::{Gpu, Standins, Tex, color_attachment, pass_label};
use super::terrain_gpu::{MATERIALS_BYTES, MaterialBindings};
use super::timing::GpuTimer;
use glam::Vec2;

/// The side of a light tile in pixels, and the most lights one tile lists (SPEC 9.4).
pub const LIGHT_TILE: u32 = 16;
pub const MAX_TILE_LIGHTS: usize = 64;

/// Pure-CPU light tile binner with preallocated buffers (zero steady-state allocations).
///
/// Puts each light of the frame into every 16x16 tile its circle reaches (or every tile for a
/// directional light, `radius <= 0.0`), in the order the lights were added, capping each tile at
/// `MAX_TILE_LIGHTS` (64) and counting dropped `(light, tile)` entries in `overflow()`.
///
/// Packs the result into `tile_words`: first `tiles * 2` words holding `(start, count)` per tile,
/// followed by the contiguous light-index lists matching `shaders/light.wgsl`.
pub(crate) struct LightBinner {
    tiles_x: u32,
    tiles_y: u32,
    tile_words: Vec<u32>,
    tile_slots: Vec<u32>,
    tile_counts: Vec<u8>,
    used_words: usize,
    overflow: u32,
}

impl LightBinner {
    pub(crate) fn new(internal: (u32, u32)) -> LightBinner {
        let tiles_x = internal.0.div_ceil(LIGHT_TILE);
        let tiles_y = internal.1.div_ceil(LIGHT_TILE);
        let tiles = (tiles_x * tiles_y) as usize;
        LightBinner {
            tiles_x,
            tiles_y,
            tile_words: vec![0u32; tiles * (2 + MAX_TILE_LIGHTS)],
            tile_slots: vec![0u32; tiles * MAX_TILE_LIGHTS],
            tile_counts: vec![0u8; tiles],
            used_words: tiles * 2,
            overflow: 0,
        }
    }

    pub(crate) fn tiles_x(&self) -> u32 {
        self.tiles_x
    }

    #[cfg(test)]
    pub(crate) fn tiles_y(&self) -> u32 {
        self.tiles_y
    }

    pub(crate) fn tile_count(&self) -> usize {
        (self.tiles_x * self.tiles_y) as usize
    }

    pub(crate) fn words_capacity_bytes(&self) -> u64 {
        (self.tile_words.len() * std::mem::size_of::<u32>()) as u64
    }

    /// Light-in-tile entries left out because a tile already had `MAX_TILE_LIGHTS` (64).
    pub(crate) fn overflow(&self) -> u32 {
        self.overflow
    }

    pub(crate) fn clear_overflow(&mut self) {
        self.overflow = 0;
    }

    pub(crate) fn words(&self) -> &[u32] {
        &self.tile_words[..self.used_words]
    }

    #[cfg(test)]
    pub(crate) fn tile_lights(&self, tx: u32, ty: u32) -> &[u32] {
        debug_assert!(tx < self.tiles_x && ty < self.tiles_y);
        let tiles = self.tile_count();
        let t = (ty * self.tiles_x + tx) as usize;
        let start = self.tile_words[t * 2] as usize;
        let count = self.tile_words[t * 2 + 1] as usize;
        &self.tile_words[tiles * 2 + start..tiles * 2 + start + count]
    }

    /// Bins `lights` against the internal image whose top-left world pixel is `origin` and returns
    /// the packed tile-buffer words ready for upload.
    pub(crate) fn bin(&mut self, lights: &[LightRaw], origin: Vec2) -> &[u32] {
        self.overflow = 0;
        let (tx, ty) = (self.tiles_x as i32, self.tiles_y as i32);
        let tiles = (tx * ty) as usize;
        // The tiles a light's circle reaches: its box in internal pixels, a pixel wider each way
        // so that a pixel at its edge is never left out by rounding.
        let reach = |l: &LightRaw| {
            // A directional light reaches every tile.
            if l.radius <= 0.0 {
                return (0, tx - 1, 0, ty - 1);
            }
            let c = Vec2::from(l.pos) - origin;
            let r = l.radius + 1.0;
            let tile = |v: f32| (v / LIGHT_TILE as f32).floor() as i32;
            (tile(c.x - r).max(0), tile(c.x + r).min(tx - 1), tile(c.y - r).max(0), tile(c.y + r).min(ty - 1))
        };

        self.tile_counts.fill(0);
        for (i, l) in lights.iter().enumerate() {
            let (x0, x1, y0, y1) = reach(l);
            for y in y0..=y1 {
                for x in x0..=x1 {
                    let t = (y * tx + x) as usize;
                    let n = self.tile_counts[t] as usize;
                    if n == MAX_TILE_LIGHTS {
                        self.overflow += 1;
                    } else {
                        self.tile_slots[t * MAX_TILE_LIGHTS + n] = i as u32;
                        self.tile_counts[t] = n as u8 + 1;
                    }
                }
            }
        }
        let (head, lists) = self.tile_words.split_at_mut(tiles * 2);
        let mut used = 0usize;
        for t in 0..tiles {
            let n = self.tile_counts[t] as usize;
            (head[t * 2], head[t * 2 + 1]) = (used as u32, n as u32);
            lists[used..used + n].copy_from_slice(&self.tile_slots[t * MAX_TILE_LIGHTS..t * MAX_TILE_LIGHTS + n]);
            used += n;
        }
        self.used_words = tiles * 2 + used;
        self.words()
    }
}

/// The direct-lighting GPU pass: owns the tile binner, light/tile storage buffers, info uniform,
/// and bind group while borrowing `&Targets` during encoding.
pub(crate) struct LightPass {
    binner: LightBinner,
    bg: wgpu::BindGroup,
    lights_buf: wgpu::Buffer,
    info_buf: wgpu::Buffer,
    tiles_buf: wgpu::Buffer,
    /// Whether the tile buffer on the GPU already holds no lights, so consecutive empty frames skip
    /// the upload.
    tiles_empty: bool,
    terrain_bg: wgpu::BindGroup,
    #[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
    terrain_serial: u64,
    #[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
    empty_materials: wgpu::Buffer,
    #[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
    empty_terrain: wgpu::Buffer,
}

impl LightPass {
    fn make_terrain_bg(gpu: &Gpu, layout: &wgpu::BindGroupLayout, mat: &wgpu::TextureView, materials: &wgpu::Buffer, terrain: &wgpu::Buffer, cells: &wgpu::TextureView, cells_box: &wgpu::Buffer) -> wgpu::BindGroup {
        gpu.bind(
            "light terrain",
            layout,
            &[wgpu::BindingResource::TextureView(mat), materials.as_entire_binding(), terrain.as_entire_binding(), wgpu::BindingResource::TextureView(cells), cells_box.as_entire_binding()],
        )
    }

    #[cfg_attr(not(feature = "gfx-world-mirrors"), allow(dead_code))]
    pub(crate) fn bind_terrain(&mut self, gpu: &Gpu, layout: &wgpu::BindGroupLayout, standins: &Standins, shown: Option<MaterialBindings<'_>>) {
        let serial = shown.map_or(0, |b| b.serial);
        if serial == self.terrain_serial {
            return;
        }
        self.terrain_bg = match shown {
            Some(b) => Self::make_terrain_bg(gpu, layout, b.mat, b.materials, b.terrain, b.liquid_cells, b.liquid_box),
            None => Self::make_terrain_bg(gpu, layout, &standins.r8uint.view, &self.empty_materials, &self.empty_terrain, &standins.r8uint.view, &self.empty_terrain),
        };
        self.terrain_serial = serial;
    }

    pub(crate) fn terrain_bg(&self) -> &wgpu::BindGroup {
        &self.terrain_bg
    }

    #[allow(clippy::too_many_arguments)]
    fn make_bg(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        seeds_final: &Tex,
        linear: &wgpu::Sampler,
        info_buf: &wgpu::Buffer,
        lights_buf: &wgpu::Buffer,
        tiles_buf: &wgpu::Buffer,
        atlas: &Atlas,
    ) -> wgpu::BindGroup {
        fn view(tex: &Tex) -> wgpu::BindingResource<'_> {
            wgpu::BindingResource::TextureView(&tex.view)
        }
        gpu.bind(
            "light",
            layout,
            &[
                info_buf.as_entire_binding(),
                view(&t.normal),
                view(&t.material),
                view(&t.sdf),
                view(seeds_final),
                wgpu::BindingResource::Sampler(linear),
                lights_buf.as_entire_binding(),
                tiles_buf.as_entire_binding(),
                view(&t.sky_line),
                atlas.table.as_entire_binding(),
                wgpu::BindingResource::TextureView(&atlas.view),
            ],
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        seeds_final: &Tex,
        linear: &wgpu::Sampler,
        atlas: &Atlas,
        internal: (u32, u32),
        max_lights: usize,
        terrain_layout: &wgpu::BindGroupLayout,
        standins: &Standins,
    ) -> LightPass {
        let binner = LightBinner::new(internal);
        let info_buf = gpu.uniform_buffer("light tiles info", 16);
        let lights_buf = gpu.buffer("lights", (max_lights.clamp(1, 65_536) * std::mem::size_of::<LightRaw>()) as u64, wgpu::BufferUsages::STORAGE);
        let tiles_buf = gpu.buffer("light tiles", binner.words_capacity_bytes(), wgpu::BufferUsages::STORAGE);
        let bg = Self::make_bg(gpu, layout, t, seeds_final, linear, &info_buf, &lights_buf, &tiles_buf, atlas);
        let empty_materials = gpu.uniform_buffer("light no materials", MATERIALS_BYTES);
        let empty_terrain = gpu.uniform_buffer("light no terrain", 48);
        let terrain_bg = Self::make_terrain_bg(gpu, terrain_layout, &standins.r8uint.view, &empty_materials, &empty_terrain, &standins.r8uint.view, &empty_terrain);
        LightPass { binner, bg, lights_buf, info_buf, tiles_buf, tiles_empty: false, terrain_bg, terrain_serial: 0, empty_materials, empty_terrain }
    }

    /// Rebuilds the lighting bind group after the sprite atlas grows a page (ADR-0001).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebind_atlas(
        &mut self,
        gpu: &Gpu,
        layout: &wgpu::BindGroupLayout,
        t: &Targets,
        seeds_final: &Tex,
        linear: &wgpu::Sampler,
        atlas: &Atlas,
    ) {
        self.bg = Self::make_bg(gpu, layout, t, seeds_final, linear, &self.info_buf, &self.lights_buf, &self.tiles_buf, atlas);
    }

    /// Light-in-tile entries left out of the last frame because a tile already had 64 lights.
    pub(crate) fn overflow(&self) -> u32 {
        self.binner.overflow()
    }

    /// Bins `lights` on CPU and uploads the light and tile buffers. Skipped while `lighting` is
    /// off; a frame with no lights uploads only a cleared count, once.
    pub(crate) fn prepare(&mut self, gpu: &Gpu, lighting: bool, lights: &[LightRaw], origin: Vec2) {
        self.binner.clear_overflow();
        if !lighting || (lights.is_empty() && self.tiles_empty) {
            return;
        }
        let tiles_x = self.binner.tiles_x();
        let tiles = self.binner.tile_count() as u32;
        let words = self.binner.bin(lights, origin);
        gpu.queue.write_buffer(&self.info_buf, 0, bytemuck::cast_slice(&[lights.len() as u32, tiles_x, tiles, 0]));
        if !lights.is_empty() {
            gpu.queue.write_buffer(&self.lights_buf, 0, bytemuck::cast_slice(lights));
        }
        gpu.queue.write_buffer(&self.tiles_buf, 0, bytemuck::cast_slice(words));
        self.tiles_empty = lights.is_empty();
    }

    /// Encodes the direct lighting pass into `t.light`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn encode(
        &self,
        enc: &mut wgpu::CommandEncoder,
        timer: &mut GpuTimer,
        row: usize,
        pipe: &wgpu::RenderPipeline,
        globals: &wgpu::BindGroup,
        t: &Targets,
    ) {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: pass_label("light"),
            color_attachments: &[color_attachment(&t.light.view, Some(wgpu::Color::BLACK))],
            timestamp_writes: timer.pass(row),
            ..Default::default()
        });
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, &self.bg, &[]);
        pass.set_bind_group(2, &self.terrain_bg, &[]);
        pass.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn point(x: f32, y: f32, radius: f32) -> LightRaw {
        LightRaw {
            pos: [x, y],
            height: 12.0,
            radius,
            color: [1.0; 3],
            softness: 0.0,
            dir: [0.0; 2],
            cone: [-2.0; 2],
            cookie_xform: [1.0, 0.0, 1.0, 0.0],
            cookie_offset: [0.0; 2],
            cookie_id: 0,
            _cookie_pad: 0,
        }
    }

    fn directional() -> LightRaw {
        LightRaw {
            pos: [0.0, 0.0],
            height: 12.0,
            radius: 0.0,
            color: [1.0; 3],
            softness: 0.0,
            dir: [1.0, 0.0],
            cone: [-2.0; 2],
            cookie_xform: [1.0, 0.0, 64.0, 0.0],
            cookie_offset: [0.0; 2],
            cookie_id: 0,
            _cookie_pad: 0,
        }
    }

    #[test]
    fn point_lights_bin_into_reached_tiles_and_cull_offscreen() {
        // 48x32 internal image -> 3x2 tiles of 16x16 pixels.
        let mut binner = LightBinner::new((48, 32));
        assert_eq!((binner.tiles_x(), binner.tiles_y(), binner.tile_count()), (3, 2, 6));

        let origin = Vec2::new(100.0, 200.0);
        let lights = [
            // Light 0: center at internal (8, 8), radius 4 -> box [3, 13] -> only tile (0, 0).
            point(108.0, 208.0, 4.0),
            // Light 1: on tile corner internal (16, 16), radius 4 -> box [11, 21] -> tiles (0..=1, 0..=1).
            point(116.0, 216.0, 4.0),
            // Light 2: completely offscreen left (internal x = -20, radius 5 -> max x = -14).
            point(80.0, 210.0, 5.0),
            // Light 3: completely offscreen bottom-right (internal (70, 50), radius 5).
            point(170.0, 250.0, 5.0),
            // Light 4: partially offscreen right edge (internal (46, 24), radius 4 -> box [41..51, 19..29] -> tile (2, 1)).
            point(146.0, 224.0, 4.0),
        ];

        binner.bin(&lights, origin);
        assert_eq!(binner.overflow(), 0);
        assert_eq!(binner.tile_lights(0, 0), &[0, 1]);
        assert_eq!(binner.tile_lights(1, 0), &[1]);
        assert_eq!(binner.tile_lights(2, 0), &[] as &[u32]);
        assert_eq!(binner.tile_lights(0, 1), &[1]);
        assert_eq!(binner.tile_lights(1, 1), &[1]);
        assert_eq!(binner.tile_lights(2, 1), &[4]);
    }

    #[test]
    fn directional_lights_broadcast_to_every_tile_preserving_order_and_packed_layout() {
        // Non-multiple-of-16 size: 30x17 -> ceil(30/16)=2 by ceil(17/16)=2 tiles (4 tiles).
        let mut binner = LightBinner::new((30, 17));
        assert_eq!((binner.tiles_x(), binner.tiles_y(), binner.tile_count()), (2, 2, 4));

        let lights = [
            point(8.0, 8.0, 4.0),   // 0: tile (0, 0)
            directional(),          // 1: every tile
            point(24.0, 24.0, 4.0), // 2: tile (1, 1)
        ];
        let words = binner.bin(&lights, Vec2::ZERO).to_vec();
        assert_eq!(words, binner.words());
        assert_eq!(binner.overflow(), 0);
        assert_eq!(binner.tile_lights(0, 0), &[0, 1]);
        assert_eq!(binner.tile_lights(1, 0), &[1]);
        assert_eq!(binner.tile_lights(0, 1), &[1]);
        assert_eq!(binner.tile_lights(1, 1), &[1, 2]);

        // Verify the exact GPU buffer layout: [start0, count0, ..., start3, count3, lists...]
        // Tile 0: start=0, count=2 ([0, 1])
        // Tile 1: start=2, count=1 ([1])
        // Tile 2: start=3, count=1 ([1])
        // Tile 3: start=4, count=2 ([1, 2])
        assert_eq!(words, [0, 2, 2, 1, 3, 1, 4, 2, 0, 1, 1, 1, 1, 2]);
    }

    #[test]
    fn more_than_sixty_four_lights_in_a_tile_drops_the_rest_and_counts_overflow() {
        let mut binner = LightBinner::new((32, 16)); // 2x1 tiles
        let mut lights = Vec::new();
        // 70 lights in tile (0, 0) only -> 6 dropped in tile 0.
        for _ in 0..70 {
            lights.push(point(8.0, 8.0, 4.0));
        }
        // 2 directional lights -> tile 0 already full (+2 overflow), tile 1 gets both (indices 70, 71).
        lights.push(directional());
        lights.push(directional());

        binner.bin(&lights, Vec2::ZERO);
        assert_eq!(binner.overflow(), 8, "6 point lights + 2 directional lights dropped in tile (0, 0)");
        let first_64: Vec<u32> = (0..MAX_TILE_LIGHTS as u32).collect();
        assert_eq!(binner.tile_lights(0, 0), first_64.as_slice());
        assert_eq!(binner.tile_lights(1, 0), &[70, 71]);

        binner.clear_overflow();
        assert_eq!(binner.overflow(), 0);

        // Binning an empty slice clears every tile and resets overflow.
        let words = binner.bin(&[], Vec2::ZERO);
        assert_eq!(words, &[0, 0, 0, 0]);
        assert_eq!(binner.overflow(), 0);
        assert_eq!(binner.tile_lights(0, 0), &[] as &[u32]);
        assert_eq!(binner.tile_lights(1, 0), &[] as &[u32]);
    }

    #[test]
    fn repeated_binning_allocates_nothing_once_warm() {
        let mut binner = LightBinner::new((384, 244));
        let mut lights = Vec::with_capacity(256);
        lights.push(directional());
        for i in 0..255u32 {
            lights.push(point((i * 19 % 384) as f32, (i * 29 % 244) as f32, 12.0 + (i % 48) as f32));
        }
        binner.bin(&lights, Vec2::new(-32.0, -32.0));

        let before = super::super::translucent::tests::alloc_count();
        for step in 0..10 {
            let origin = Vec2::new(-32.0 + step as f32 * 5.0, -32.0 - step as f32 * 3.0);
            let words = binner.bin(&lights, origin);
            assert!(words.len() >= binner.tile_count() * 2);
        }
        let empty = binner.bin(&[], Vec2::ZERO);
        assert_eq!(empty.len(), binner.tile_count() * 2);
        let after = super::super::translucent::tests::alloc_count();
        assert_eq!(after - before, 0, "LightBinner::bin allocated {} times", after - before);
    }
}
