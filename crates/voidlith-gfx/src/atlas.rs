//! Sprite atlas: a texture array packed with a shelf packer, plus the GPU sprite table.
//!
//! The array starts with one page and gains a page each time the packer needs one, up to the
//! configured limit, so a game pays only for the pages its art fills.
//!
//! Color pages store premultiplied-alpha sRGB texels with extruded borders and linear-space
//! mipmaps so rotated, scaled, and minified hand-drawn art stays smooth and halo-free.
//!
//! A second, optional array with the same layout (the aux atlas) holds per-pixel normal,
//! emissive and occluder data. It is created the first time a sprite brings such data.

use super::gpu::Gpu;
use bytemuck::{Pod, Zeroable};
use std::collections::{BTreeMap, btree_map::Entry};
use std::sync::LazyLock;

pub use voidlith_sim::types::Sprite;

/// Per-sprite texture filtering mode (default: `Linear` for smooth HD hand-drawn art).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureFilter {
    /// Bilinear filtering with linear-space mipmaps.
    #[default]
    Linear,
    /// Point-sampled nearest-neighbour texels for crisp pixel art.
    Nearest,
}

/// Bits in `SpriteInfo::page` above the low 16-bit page index.
const PAGE_MASK: u32 = 0xffff;
const HAS_AUX: u32 = 1 << 16;
const FILTER_NEAREST: u32 = 1 << 17;
const HAS_SOFT_ALPHA: u32 = 1 << 18;

static SRGB_TO_LINEAR: LazyLock<[f32; 256]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        let c = i as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    })
});

#[inline]
fn linear_to_srgb_u8(l: f32) -> u8 {
    let l = l.clamp(0.0, 1.0);
    let s = if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// Converts straight-alpha sRGB RGBA8 bytes into premultiplied-alpha sRGB RGBA8 bytes using
/// exact IEC 61966-2-1 sRGB <-> linear transfer. Fully opaque (`a == 255`) pixels are preserved
/// bit-for-bit; fully transparent (`a == 0`) pixels become `[0, 0, 0, 0]`.
/// Also returns whether any pixel has soft alpha (`0 < a < 255`).
fn premultiply_srgb_rgba(rgba: &[u8]) -> (Vec<u8>, bool) {
    let lut = &*SRGB_TO_LINEAR;
    let mut out = vec![0u8; rgba.len()];
    let mut soft = false;
    for (src, dst) in rgba.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
        let a = src[3];
        if a == 255 {
            dst.copy_from_slice(src);
        } else if a == 0 {
            dst.copy_from_slice(&[0, 0, 0, 0]);
        } else {
            soft = true;
            let af = a as f32 / 255.0;
            dst[0] = linear_to_srgb_u8(lut[src[0] as usize] * af);
            dst[1] = linear_to_srgb_u8(lut[src[1] as usize] * af);
            dst[2] = linear_to_srgb_u8(lut[src[2] as usize] * af);
            dst[3] = a;
        }
    }
    (out, soft)
}

#[inline]
fn round_up(v: u32, align: u32) -> u32 {
    if align <= 1 { v } else { v.div_ceil(align) * align }
}

/// Chooses `(mip_count, pad, align)` so every padded sprite slab has exact alignment for all
/// mip levels (`align == 1 << (mip_count - 1)`) and zero bleed across adjacent atlas slabs.
fn mip_layout(page_size: u32) -> (u32, u32, u32) {
    if page_size >= 256 && page_size.is_multiple_of(8) {
        (4, 4, 8)
    } else if page_size >= 64 && page_size.is_multiple_of(4) {
        (3, 2, 4)
    } else {
        (1, 0, 1)
    }
}

/// Builds a `(slab_w, slab_h)` mip-0 buffer with clamped edge extrusion around `[pad_x..pad_x+w, pad_y..pad_y+h)`.
fn build_extruded_slab(premul: Vec<u8>, w: u32, h: u32, pad_x: u32, pad_y: u32, slab_w: u32, slab_h: u32) -> Vec<u8> {
    if pad_x == 0 && pad_y == 0 && slab_w == w && slab_h == h {
        return premul;
    }
    let mut out = vec![0u8; (slab_w * slab_h * 4) as usize];
    let w_max = (w - 1) as i32;
    let h_max = (h - 1) as i32;
    let px = pad_x as i32;
    let py = pad_y as i32;
    for sy in 0..slab_h {
        let src_y = (sy as i32 - py).clamp(0, h_max) as u32;
        let src_row = (src_y * w * 4) as usize;
        let dst_row = (sy * slab_w * 4) as usize;
        for sx in 0..slab_w {
            let src_x = (sx as i32 - px).clamp(0, w_max) as u32;
            let si = src_row + (src_x * 4) as usize;
            let di = dst_row + (sx * 4) as usize;
            out[di..di + 4].copy_from_slice(&premul[si..si + 4]);
        }
    }
    out
}

/// Downsamples a premultiplied sRGB RGBA8 buffer by 2×2 in linear space.
fn downsample_mip_2x2(src: &[u8], sw: u32, sh: u32) -> Vec<u8> {
    let lut = &*SRGB_TO_LINEAR;
    let dw = (sw / 2).max(1);
    let dh = (sh / 2).max(1);
    let mut dst = vec![0u8; (dw * dh * 4) as usize];
    let sw_us = sw as usize;
    for dy in 0..dh as usize {
        let sy0 = dy * 2;
        let sy1 = (sy0 + 1).min(sh as usize - 1);
        for dx in 0..dw as usize {
            let sx0 = dx * 2;
            let sx1 = (sx0 + 1).min(sw_us - 1);
            let i00 = (sy0 * sw_us + sx0) * 4;
            let i10 = (sy0 * sw_us + sx1) * 4;
            let i01 = (sy1 * sw_us + sx0) * 4;
            let i11 = (sy1 * sw_us + sx1) * 4;
            let p00 = &src[i00..i00 + 4];
            let p10 = &src[i10..i10 + 4];
            let p01 = &src[i01..i01 + 4];
            let p11 = &src[i11..i11 + 4];
            let di = (dy * dw as usize + dx) * 4;
            if p00 == p10 && p00 == p01 && p00 == p11 {
                dst[di..di + 4].copy_from_slice(p00);
                continue;
            }
            let r = 0.25 * (lut[p00[0] as usize] + lut[p10[0] as usize] + lut[p01[0] as usize] + lut[p11[0] as usize]);
            let g = 0.25 * (lut[p00[1] as usize] + lut[p10[1] as usize] + lut[p01[1] as usize] + lut[p11[1] as usize]);
            let b = 0.25 * (lut[p00[2] as usize] + lut[p10[2] as usize] + lut[p01[2] as usize] + lut[p11[2] as usize]);
            let a = 0.25 * (p00[3] as f32 + p10[3] as f32 + p01[3] as f32 + p11[3] as f32);
            dst[di] = linear_to_srgb_u8(r);
            dst[di + 1] = linear_to_srgb_u8(g);
            dst[di + 2] = linear_to_srgb_u8(b);
            dst[di + 3] = (a + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
    dst
}

#[repr(C)]
#[derive(Copy, Clone, Pod, Zeroable)]
pub struct SpriteInfo {
    xy: u32,
    wh: u32,
    pivot: u32,
    page: u32,
}

struct Shelf {
    y: u32,
    h: u32,
    x: u32,
}

/// A slab of a shelf: always the shelf's full height, so freed slabs can be joined again.
#[derive(Copy, Clone, Default)]
struct Rect {
    page: u32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

pub struct Atlas {
    page_size: u32,
    mip_count: u32,
    pad: u32,
    align: u32,
    /// The shelves of each page in use; the textures have this many layers.
    pages: Vec<Vec<Shelf>>,
    /// How many pages the atlas may grow to (`GfxConfig::atlas_pages`).
    max_pages: u32,
    /// Slabs given back by freed or moved sprites.
    free: Vec<Rect>,
    pub tex: wgpu::Texture,
    pub view: wgpu::TextureView,
    aux: Option<wgpu::Texture>,
    /// The aux atlas, or a 1x1 stand-in while no sprite has aux data.
    pub aux_view: wgpu::TextureView,
    /// The atlas grew or the aux atlas was just created: bind groups that hold `view` or
    /// `aux_view` must be rebuilt.
    rebind: bool,
    infos: Vec<SpriteInfo>,
    /// How many texels of each sprite are opaque, which is how many particles it shatters into.
    opaque: Vec<u32>,
    /// The slab each sprite owns. A width of 0 marks a freed table slot.
    rects: Vec<Rect>,
    free_ids: Vec<u16>,
    /// Ids below this belong to the engine (white pixel, placeholder, font) and cannot be freed.
    protected: usize,
    pub table: wgpu::Buffer,
    capacity: usize,
    dirty: bool,
    /// What the glowing sprites send out, from their colour and lighting data, for the glow
    /// of tiles in the light the game reads; one that does not glow is not in it.
    #[cfg(feature = "sim-world")]
    glows: BTreeMap<u16, voidlith_sim::world::glow::Glow>,
    /// Counts every change to `glows`, so that what was worked out from them can tell it is
    /// out of date.
    #[cfg(feature = "sim-world")]
    pub(crate) glow_generation: u64,
    /// Per-sprite opaque (`alpha >= 128`) sRGB colour counts for tracked user-owned sprites.
    sprite_colors: BTreeMap<u16, Vec<([u8; 3], u32)>>,
    /// Aggregate opaque sRGB colour counts across all tracked user-owned sprites, for `Palette::from_assets`.
    color_counts: BTreeMap<[u8; 3], u64>,
    /// Whether user sprite uploads maintain the CPU colour histogram (`GfxConfig::track_palette_colors`).
    track_colors: bool,
    /// True once any sprite with soft alpha (`0 < a < 255`) has been uploaded.
    any_soft_alpha: bool,
}

fn array_texture(gpu: &Gpu, label: &str, size: u32, pages: u32, mip_level_count: u32, format: wgpu::TextureFormat) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d { width: size, height: size, depth_or_array_layers: pages },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        // COPY_SRC: growing copies the pages into a larger array.
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    (tex, view)
}

/// A copy of `old` with `pages` layers: every mip level of the old layers is copied on the
/// graphics card, and the new layers start empty. Queued uploads to `old` land before the
/// copy, since they run at the start of the submission that holds it.
fn grow_texture(gpu: &Gpu, label: &str, old: &wgpu::Texture, pages: u32) -> (wgpu::Texture, wgpu::TextureView) {
    let mips = old.mip_level_count();
    let (tex, view) = array_texture(gpu, label, old.width(), pages, mips, old.format());
    let mut enc = gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("grow atlas") });
    let layers = old.depth_or_array_layers();
    for mip in 0..mips {
        let size = wgpu::Extent3d {
            width: (old.width() >> mip).max(1),
            height: (old.height() >> mip).max(1),
            depth_or_array_layers: layers,
        };
        let mut src = old.as_image_copy();
        src.mip_level = mip;
        let mut dst = tex.as_image_copy();
        dst.mip_level = mip;
        enc.copy_texture_to_texture(src, dst, size);
    }
    gpu.queue.submit([enc.finish()]);
    (tex, view)
}

impl Atlas {
    pub fn new(gpu: &Gpu, page_size: u32, pages: u32, capacity: usize) -> Atlas {
        let (mip_count, pad, align) = mip_layout(page_size);
        let (tex, view) = array_texture(gpu, "atlas", page_size, 1, mip_count, wgpu::TextureFormat::Rgba8UnormSrgb);
        let (_, aux_view) = array_texture(gpu, "aux atlas (unused)", 1, 1, 1, wgpu::TextureFormat::Rgba8Unorm);
        let capacity = capacity.clamp(1, u16::MAX as usize + 1);
        let table = gpu.buffer("sprite table", (capacity * 16) as u64, wgpu::BufferUsages::STORAGE);
        let mut atlas = Atlas {
            page_size,
            mip_count,
            pad,
            align,
            pages: vec![Vec::new()],
            max_pages: pages.max(1),
            free: Vec::new(),
            tex,
            view,
            aux: None,
            aux_view,
            rebind: false,
            infos: Vec::with_capacity(capacity),
            opaque: Vec::with_capacity(capacity),
            rects: Vec::with_capacity(capacity),
            free_ids: Vec::new(),
            protected: 0,
            table,
            capacity,
            dirty: true,
            #[cfg(feature = "sim-world")]
            glows: Default::default(),
            #[cfg(feature = "sim-world")]
            glow_generation: 0,
            sprite_colors: BTreeMap::new(),
            color_counts: BTreeMap::new(),
            track_colors: true,
            any_soft_alpha: false,
        };
        atlas.add_internal(gpu, 1, 1, &[255; 4], None, (0, 0)).expect("atlas too small");
        let mut checker = [0u8; 8 * 8 * 4];
        for (i, px) in checker.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let on = ((i % 8) / 4 + (i / 8) / 4) % 2 == 0;
            px.copy_from_slice(if on { &[255, 0, 255, 255] } else { &[20, 0, 20, 255] });
        }
        atlas.add_internal(gpu, 8, 8, &checker, None, (0, 0)).expect("atlas too small");
        atlas.protect();
        atlas
    }

    /// Number of mip levels generated for colour atlas pages.
    pub fn mip_level_count(&self) -> u32 {
        self.mip_count
    }

    /// Extruded border padding in pixels around each padded sprite (0 for full-page sprites).
    pub fn padding(&self) -> u32 {
        self.pad
    }

    /// Page side length in pixels.
    pub fn page_size(&self) -> u32 {
        self.page_size
    }

    fn padded_slab(&self, w: u32, h: u32, padded: bool) -> (u32, u32, u32, u32) {
        if !padded || self.align <= 1 || w > self.page_size || h > self.page_size {
            return (0, 0, w, h);
        }
        let pad_x = ((self.page_size - w) / 2).min(self.pad);
        let pad_y = ((self.page_size - h) / 2).min(self.pad);
        let slab_w = round_up(w + 2 * pad_x, self.align).min(self.page_size);
        let slab_h = round_up(h + 2 * pad_y, self.align).min(self.page_size);
        (pad_x, pad_y, slab_w, slab_h)
    }

    /// Marks every sprite added so far as built in: `free` and `replace` refuse them,
    /// and their pixels are excluded from asset palette extraction. Also seals any unaligned
    /// built-in shelves (e.g. tightly packed 3×5 font glyphs) so subsequent user sprites always
    /// land on exact mip-aligned coordinates.
    pub(crate) fn protect(&mut self) {
        self.protected = self.infos.len();
        let protected_ids: Vec<u16> = self.sprite_colors.keys().copied().take_while(|&id| (id as usize) < self.protected).collect();
        for id in protected_ids {
            self.subtract_sprite_colors(id);
        }
        if self.align > 1 {
            let align = self.align;
            let page_size = self.page_size;
            for shelves in &mut self.pages {
                for s in shelves.iter_mut() {
                    if !s.y.is_multiple_of(align) || !s.h.is_multiple_of(align) || !s.x.is_multiple_of(align) {
                        s.x = page_size;
                    }
                }
                if let Some(last) = shelves.last_mut() {
                    let end = last.y + last.h;
                    let aligned_end = round_up(end, align).min(page_size);
                    if aligned_end > end {
                        last.h = aligned_end - last.y;
                        last.x = page_size;
                    }
                }
            }
        }
    }

    fn subtract_sprite_colors(&mut self, id: u16) {
        if let Some(prev) = self.sprite_colors.remove(&id) {
            for (rgb, count) in prev {
                if let Entry::Occupied(mut e) = self.color_counts.entry(rgb) {
                    let next = e.get().saturating_sub(u64::from(count));
                    if next == 0 {
                        e.remove();
                    } else {
                        *e.get_mut() = next;
                    }
                }
            }
        }
    }

    fn set_sprite_colors(&mut self, id: u16, colors: Vec<([u8; 3], u32)>) {
        self.subtract_sprite_colors(id);
        if !colors.is_empty() {
            for &(rgb, count) in &colors {
                let entry = self.color_counts.entry(rgb).or_insert(0);
                *entry = entry.saturating_add(u64::from(count));
            }
            self.sprite_colors.insert(id, colors);
        }
    }

    fn place(&mut self, w: u32, h: u32) -> Option<Rect> {
        if w > self.page_size || h > self.page_size {
            return None;
        }
        // Slabs that waste little height come first; when none is left, any slab tall enough will do.
        self.place_within(w, h, h + h / 4 + 2).or_else(|| self.place_within(w, h, self.page_size))
    }

    fn place_within(&mut self, w: u32, h: u32, max_h: u32) -> Option<Rect> {
        let fits = |slab_h: u32| slab_h >= h && slab_h <= max_h;
        // First choice: the smallest freed slab that fits. What is left of its width stays free.
        let best = (0..self.free.len()).filter(|&i| self.free[i].w >= w && fits(self.free[i].h)).min_by_key(|&i| (self.free[i].h, self.free[i].w));
        if let Some(i) = best {
            let slab = self.free[i];
            if slab.w == w {
                self.free.swap_remove(i);
            } else {
                self.free[i].x += w;
                self.free[i].w -= w;
            }
            return Some(Rect { w, ..slab });
        }
        for (page, shelves) in self.pages.iter_mut().enumerate() {
            for s in shelves.iter_mut() {
                if fits(s.h) && s.x + w <= self.page_size {
                    let x = s.x;
                    s.x += w;
                    return Some(Rect { page: page as u32, x, y: s.y, w, h: s.h });
                }
            }
            let y = shelves.last().map_or(0, |s| s.y + s.h);
            if y + h <= self.page_size {
                shelves.push(Shelf { y, h, x: w });
                return Some(Rect { page: page as u32, x: 0, y, w, h });
            }
        }
        // A new page; `write` gives the textures the layer before anything is uploaded to it.
        if (self.pages.len() as u32) < self.max_pages {
            self.pages.push(vec![Shelf { y: 0, h, x: w }]);
            return Some(Rect { page: self.pages.len() as u32 - 1, x: 0, y: 0, w, h });
        }
        None
    }

    /// Gives the textures a layer for every page the packer has opened.
    fn grow(&mut self, gpu: &Gpu) {
        let pages = self.pages.len() as u32;
        if self.tex.depth_or_array_layers() == pages {
            return;
        }
        (self.tex, self.view) = grow_texture(gpu, "atlas", &self.tex, pages);
        if let Some(aux) = &self.aux {
            let (tex, view) = grow_texture(gpu, "aux atlas", aux, pages);
            self.aux = Some(tex);
            self.aux_view = view;
        }
        self.rebind = true;
    }

    /// Returns a slab to the packer, joining it with free neighbours on its shelf.
    fn release(&mut self, mut r: Rect) {
        while let Some(i) = self.free.iter().position(|f| f.page == r.page && f.y == r.y && (f.x + f.w == r.x || r.x + r.w == f.x)) {
            let f = self.free.swap_remove(i);
            r.x = r.x.min(f.x);
            r.w += f.w;
        }
        let shelves = &mut self.pages[r.page as usize];
        match shelves.iter_mut().find(|s| s.y == r.y && s.x == r.x + r.w) {
            // The slab is the end of its shelf: the shelf simply gets shorter.
            Some(s) => s.x = r.x,
            None => return self.free.push(r),
        }
        while shelves.last().is_some_and(|s| s.x == 0) {
            shelves.pop();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn upload_mip(&self, gpu: &Gpu, tex: &wgpu::Texture, mip_level: u32, x: u32, y: u32, page: u32, w: u32, h: u32, pixels: &[u8]) {
        gpu.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: tex, mip_level, origin: wgpu::Origin3d { x, y, z: page }, aspect: wgpu::TextureAspect::All },
            pixels,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }

    /// Uploads an image into a slab (with premultiplied alpha, extruded borders, and linear-space
    /// mipmaps when `padded` is true) and points the table entry at it.
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        gpu: &Gpu,
        id: usize,
        r: Rect,
        w: u32,
        h: u32,
        pad_x: u32,
        pad_y: u32,
        slab_w: u32,
        slab_h: u32,
        rgba: &[u8],
        aux: Option<&[u8]>,
        pivot: (i32, i32),
        track_colors: bool,
        filter: TextureFilter,
        padded: bool,
    ) {
        self.grow(gpu);
        // Compute colour histogram, opaque count, and sprite glow from the original straight-alpha pixels.
        if track_colors {
            let (opaque, hist) = super::palette::count_opaque_rgba(rgba);
            self.opaque[id] = opaque;
            self.set_sprite_colors(id as u16, hist);
        } else {
            self.opaque[id] = rgba.as_chunks::<4>().0.iter().filter(|px| px[3] >= 128).count() as u32;
            self.subtract_sprite_colors(id as u16);
        }
        #[cfg(feature = "sim-world")]
        {
            let glow = aux.and_then(|aux| voidlith_sim::world::glow::sprite_glow(w, rgba, aux));
            if glow.is_some() || self.glows.contains_key(&(id as u16)) {
                match glow {
                    Some(g) => self.glows.insert(id as u16, g),
                    None => self.glows.remove(&(id as u16)),
                };
                self.glow_generation += 1;
            }
        }

        let (premul, has_soft_alpha) = premultiply_srgb_rgba(rgba);
        if padded && self.mip_count > 1 {
            let mut cur = build_extruded_slab(premul, w, h, pad_x, pad_y, slab_w, slab_h);
            let (mut cw, mut ch) = (slab_w, slab_h);
            self.upload_mip(gpu, &self.tex, 0, r.x, r.y, r.page, cw, ch, &cur);
            for mip in 1..self.mip_count {
                cur = downsample_mip_2x2(&cur, cw, ch);
                cw = (cw / 2).max(1);
                ch = (ch / 2).max(1);
                self.upload_mip(gpu, &self.tex, mip, r.x >> mip, r.y >> mip, r.page, cw, ch, &cur);
            }
        } else if padded {
            let slab = build_extruded_slab(premul, w, h, pad_x, pad_y, slab_w, slab_h);
            self.upload_mip(gpu, &self.tex, 0, r.x, r.y, r.page, slab_w, slab_h, &slab);
        } else {
            self.upload_mip(gpu, &self.tex, 0, r.x, r.y, r.page, w, h, &premul);
        }

        if let Some(aux) = aux {
            if self.aux.is_none() {
                let (tex, view) = array_texture(gpu, "aux atlas", self.page_size, self.pages.len() as u32, 1, wgpu::TextureFormat::Rgba8Unorm);
                self.aux = Some(tex);
                self.aux_view = view;
                self.rebind = true;
            }
            self.upload_mip(gpu, self.aux.as_ref().unwrap(), 0, r.x + pad_x, r.y + pad_y, r.page, w, h, aux);
        }
        let pack16 = |v: i32| (v as i16 as u16) as u32;
        let mut page_bits = r.page & PAGE_MASK;
        if aux.is_some() {
            page_bits |= HAS_AUX;
        }
        if filter == TextureFilter::Nearest {
            page_bits |= FILTER_NEAREST;
        }
        if has_soft_alpha {
            page_bits |= HAS_SOFT_ALPHA;
            self.any_soft_alpha = true;
        }
        self.infos[id] = SpriteInfo {
            xy: (r.x + pad_x) | ((r.y + pad_y) << 16),
            wh: w | (h << 16),
            pivot: pack16(pivot.0) | (pack16(pivot.1) << 16),
            page: page_bits,
        };
        self.rects[id] = r;
        self.dirty = true;
    }

    /// What a sprite's glowing pixels send out, in its own pixels; `None` if none glows.
    #[cfg(feature = "sim-world")]
    pub(crate) fn glow(&self, s: Sprite) -> Option<voidlith_sim::world::glow::Glow> {
        self.glows.get(&s.0).copied()
    }

    /// The glow of a sprite and its size, for tile maps.
    #[cfg(feature = "sim-world")]
    pub(crate) fn tile_glow(&self, sprite: u32) -> Option<(voidlith_sim::world::glow::Glow, glam::Vec2)> {
        let s = Sprite(sprite as u16);
        let g = self.glow(s)?;
        let (w, h) = self.size(s);
        Some((g, glam::Vec2::new(w as f32, h as f32)))
    }

    /// Aggregate opaque (`alpha >= 128`) sRGB colour counts across all user-owned sprites.
    /// Excludes built-in protected sprites and internal engine glyphs. Empty when
    /// `GfxConfig::track_palette_colors` is `false`.
    pub fn color_counts(&self) -> &BTreeMap<[u8; 3], u64> {
        &self.color_counts
    }

    /// Whether user sprite uploads maintain the CPU colour histogram for `Palette::from_assets`.
    pub fn tracks_colors(&self) -> bool {
        self.track_colors
    }

    /// Enables or disables CPU colour-histogram tracking for subsequent user sprite uploads.
    /// Disabling clears any previously tracked histogram entries.
    pub fn set_track_colors(&mut self, track: bool) {
        self.track_colors = track;
        if !track {
            self.sprite_colors.clear();
            self.color_counts.clear();
        }
    }

    fn check(w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>) -> Result<(), String> {
        if w == 0 || h == 0 {
            return Err("a sprite needs at least one pixel".into());
        }
        let len = (w as usize).checked_mul(h as usize).and_then(|n| n.checked_mul(4)).ok_or_else(|| format!("sprite size {w}x{h} overflows"))?;
        if rgba.len() != len || aux.is_some_and(|a| a.len() != len) {
            return Err(format!("sprite pixel data has the wrong length for {w}x{h}"));
        }
        Ok(())
    }

    /// Adds an image with the default linear filter (`TextureFilter::Linear`). `rgba` is
    /// `w * h * 4` bytes of straight-alpha sRGB RGBA, top row first; `pivot` is the pixel that
    /// lands on the draw position. `aux` is the same size: `rg` = normal (128 = flat, y pointing
    /// down the screen), `b` = emissive strength, `a` = occluder.
    pub fn add(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<Sprite, String> {
        self.add_with_filter(gpu, w, h, rgba, aux, pivot, TextureFilter::Linear)
    }

    /// Adds an image with an explicit per-sprite [`TextureFilter`] (`Linear` or `Nearest`).
    #[allow(clippy::too_many_arguments)]
    pub fn add_with_filter(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32), filter: TextureFilter) -> Result<Sprite, String> {
        self.add_inner(gpu, w, h, rgba, aux, pivot, self.track_colors, filter, true)
    }

    /// Adds an internal engine sprite (built-in placeholder or small font glyph) without
    /// recording its pixels in the user-asset colour histogram.
    pub(crate) fn add_internal(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<Sprite, String> {
        self.add_inner(gpu, w, h, rgba, aux, pivot, false, TextureFilter::Linear, true)
    }

    /// Adds a tightly packed nearest-filtered built-in glyph (0 padding, mip 0 only) so tiny
    /// 64×64 test atlases fit the built-in 3×5 font without wasting alignment rows.
    pub(crate) fn add_internal_nearest(&mut self, gpu: &Gpu, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<Sprite, String> {
        self.add_inner(gpu, w, h, rgba, aux, pivot, false, TextureFilter::Nearest, false)
    }

    #[allow(clippy::too_many_arguments)]
    fn add_inner(
        &mut self,
        gpu: &Gpu,
        w: u32,
        h: u32,
        rgba: &[u8],
        aux: Option<&[u8]>,
        pivot: (i32, i32),
        track_colors: bool,
        filter: TextureFilter,
        padded: bool,
    ) -> Result<Sprite, String> {
        Self::check(w, h, rgba, aux)?;
        if self.free_ids.is_empty() && self.infos.len() >= self.capacity {
            return Err(format!("the sprite table is full ({} sprites); raise GfxConfig::max_sprite_ids", self.capacity));
        }
        let (pad_x, pad_y, slab_w, slab_h) = self.padded_slab(w, h, padded);
        let rect = self.place(slab_w, slab_h).ok_or_else(|| {
            format!("the atlas is full; cannot fit a {w}x{h} sprite. Raise GfxConfig::atlas_pages (now {}) or atlas_page_size (now {})", self.max_pages, self.page_size)
        })?;
        let id = match self.free_ids.pop() {
            Some(id) => id as usize,
            None => {
                self.infos.push(SpriteInfo::zeroed());
                self.opaque.push(0);
                self.rects.push(Rect::default());
                self.infos.len() - 1
            }
        };
        self.write(gpu, id, rect, w, h, pad_x, pad_y, slab_w, slab_h, rgba, aux, pivot, track_colors, filter, padded);
        Ok(Sprite(id as u16))
    }

    fn owned(&self, s: Sprite) -> bool {
        let i = s.0 as usize;
        i >= self.protected && i < self.infos.len() && self.rects[i].w != 0
    }

    /// Gives a sprite new pixels, size and pivot while keeping its id (hot reload) and filter.
    /// An image that still fits its slab is rewritten in place; a larger one moves to a new slab
    /// and the old one is released. On an error the sprite is unchanged.
    #[allow(clippy::too_many_arguments)]
    pub fn replace(&mut self, gpu: &Gpu, s: Sprite, w: u32, h: u32, rgba: &[u8], aux: Option<&[u8]>, pivot: (i32, i32)) -> Result<(), String> {
        Self::check(w, h, rgba, aux)?;
        if !self.owned(s) {
            return Err(format!("sprite {} is built in or was freed", s.0));
        }
        let id = s.0 as usize;
        let old = self.rects[id];
        let track = self.track_colors;
        let filter = self.filter(s);
        let (pad_x, pad_y, slab_w, slab_h) = self.padded_slab(w, h, true);
        if slab_w <= old.w && slab_h <= old.h {
            self.write(gpu, id, old, w, h, pad_x, pad_y, slab_w, slab_h, rgba, aux, pivot, track, filter, true);
            return Ok(());
        }
        let rect = self.place(slab_w, slab_h).ok_or_else(|| format!("the atlas is full; cannot fit a {w}x{h} sprite"))?;
        self.write(gpu, id, rect, w, h, pad_x, pad_y, slab_w, slab_h, rgba, aux, pivot, track, filter, true);
        self.release(old);
        Ok(())
    }

    /// Changes the texture filter mode of an existing sprite.
    pub fn set_filter(&mut self, s: Sprite, filter: TextureFilter) {
        let id = s.0 as usize;
        if let Some(info) = self.infos.get_mut(id) {
            match filter {
                TextureFilter::Linear => info.page &= !FILTER_NEAREST,
                TextureFilter::Nearest => info.page |= FILTER_NEAREST,
            }
            self.dirty = true;
        }
    }

    /// Returns the per-sprite texture filter mode.
    pub fn filter(&self, s: Sprite) -> TextureFilter {
        if self.infos.get(s.0 as usize).is_some_and(|i| i.page & FILTER_NEAREST != 0) {
            TextureFilter::Nearest
        } else {
            TextureFilter::Linear
        }
    }

    /// Returns true if the sprite has any semi-transparent pixels (`0 < alpha < 255`).
    pub fn has_soft_alpha(&self, s: Sprite) -> bool {
        self.infos.get(s.0 as usize).is_some_and(|i| i.page & HAS_SOFT_ALPHA != 0)
    }

    /// True if any sprite uploaded to this atlas has semi-transparent pixels (`0 < alpha < 255`).
    pub fn any_soft_alpha(&self) -> bool {
        self.any_soft_alpha
    }

    /// Frees a sprite: its atlas space and its id become available to later `add` calls.
    /// Anything still drawing the id shows the placeholder until the id is reused.
    /// Returns false for built-in sprites and ids that are not in use.
    pub fn free(&mut self, s: Sprite) -> bool {
        if !self.owned(s) {
            return false;
        }
        let id = s.0 as usize;
        self.release(self.rects[id]);
        self.rects[id] = Rect::default();
        self.infos[id] = self.infos[Sprite::MISSING.0 as usize];
        self.opaque[id] = self.opaque[Sprite::MISSING.0 as usize];
        self.subtract_sprite_colors(s.0);
        #[cfg(feature = "sim-world")]
        if self.glows.remove(&s.0).is_some() {
            self.glow_generation += 1;
        }
        self.free_ids.push(s.0);
        self.dirty = true;
        true
    }

    pub fn size(&self, s: Sprite) -> (u32, u32) {
        let wh = self.infos[s.0 as usize].wh;
        (wh & 0xffff, wh >> 16)
    }

    /// The size and pivot of a sprite, or `None` for an id the atlas never gave out.
    pub fn extent(&self, s: Sprite) -> Option<((u32, u32), (i32, i32))> {
        ((s.0 as usize) < self.infos.len()).then(|| (self.size(s), self.pivot(s)))
    }

    /// The pixel of the sprite that lands on its draw position.
    pub fn pivot(&self, s: Sprite) -> (i32, i32) {
        let p = self.infos[s.0 as usize].pivot;
        ((p & 0xffff) as u16 as i16 as i32, (p >> 16) as u16 as i16 as i32)
    }

    /// How many texels of the sprite are drawn: those with an alpha of at least a half.
    pub fn opaque_texels(&self, s: Sprite) -> u32 {
        self.opaque[s.0 as usize]
    }

    /// Does the sprite carry normal, emissive or occluder data?
    pub fn has_aux(&self, s: Sprite) -> bool {
        self.infos[s.0 as usize].page & HAS_AUX != 0
    }

    /// Number of sprites in use, including the built-in ones.
    pub fn count(&self) -> usize {
        self.infos.len() - self.free_ids.len()
    }

    /// True once after the atlas grew or the aux atlas was created. The caller rebuilds the bind
    /// groups that hold `view` or `aux_view`.
    pub(crate) fn take_rebind(&mut self) -> bool {
        std::mem::take(&mut self.rebind)
    }

    /// Uploads the sprite table if it changed since the last frame.
    pub fn flush(&mut self, gpu: &Gpu) {
        if self.dirty {
            gpu.queue.write_buffer(&self.table, 0, bytemuck::cast_slice(&self.infos));
            self.dirty = false;
        }
    }
}
