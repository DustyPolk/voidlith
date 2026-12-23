//! Pixel-perfect world primitives & ribbons.
//!
//! Immediate-mode low-res world geometry (`line`, `rect`, `rect_outline`, `circle`, `ring`,
//! `polyline`, `polygon`, `ribbon`) recorded into preallocated CPU staging buffers with zero
//! per-frame heap allocation (rule R4). Opaque primitives draw at the end of Pass 1 (`opaque`)
//! into the G-buffer; translucent primitives draw inside Pass 9 (`translucent`) with depth testing
//! and no depth writes. A frame with no primitives uploads and draws nothing (rule R9).

use super::atlas::Sprite;
use super::gpu::Gpu;
use super::translucent::Blend;
use voidlith_sim::color::Color;
use bytemuck::{Pod, Zeroable};
use glam::Vec2;

/// Flag bits packed into `PrimVertex::meta[0] >> 16`.
pub(crate) const PRIM_UNLIT: u32 = 1;
pub(crate) const PRIM_CASTS_SHADOW: u32 = 2;
pub(crate) const PRIM_HAS_SPRITE: u32 = 4;
pub(crate) const PRIM_SHAPE_CIRCLE: u32 = 8;
pub(crate) const PRIM_SHAPE_RING: u32 = 16;
pub(crate) const PRIM_BLEND_ADD: u32 = 32;
pub(crate) const PRIM_BLEND_MUL: u32 = 64;

/// Maximum vertex count for stack-bounded deterministic ear-clipping triangulation.
/// Polygons above this size fall back to a triangle fan with zero heap allocation.
const EAR_CLIP_LIMIT: usize = 256;

/// One primitive/ribbon vertex (64 bytes, `Pod`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub(crate) struct PrimVertex {
    /// World pixels.
    pub pos: [f32; 2],
    /// Sprite/ribbon UV `[0, 1]`, or signed local pixel offset for `circle`/`ring`.
    pub uv: [f32; 2],
    /// Linear RGBA.
    pub color: [f32; 4],
    /// `[emissive, gloss, opacity, trail]`.
    pub params: [f32; 4],
    /// `x`: `layer | (order << 8) | (flags << 16)`,
    /// `y`: `sprite_id`,
    /// `z`: `shape_param` (circle radius bits, or ring inner radius bits),
    /// `w`: `shape_param2` (ring outer radius bits).
    pub meta: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<PrimVertex>() == 64);

pub(crate) const PRIM_ATTRS: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
    0 => Float32x2,
    1 => Float32x2,
    2 => Float32x4,
    3 => Float32x4,
    4 => Uint32x4,
];

pub(crate) fn vertex_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<PrimVertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &PRIM_ATTRS,
    }
}

/// One control point of a variable-width ribbon (`Frame::ribbon`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct RibbonPoint {
    pub pos: Vec2,
    pub width: f32,
    pub color: Color,
    pub u: f32,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum IndexBucket {
    Opaque,
    TransAlpha,
    TransMul,
}

/// Preallocated per-frame CPU staging buffers for primitives and ribbons.
/// Cleared each frame; never reallocates past `max_verts` / `max_indices`.
pub(crate) struct PrimBatch {
    pub verts: Vec<PrimVertex>,
    pub opaque_indices: Vec<u32>,
    pub trans_alpha_indices: Vec<u32>,
    pub trans_mul_indices: Vec<u32>,
    pub pixel_snap: bool,
    max_verts: usize,
    max_indices: usize,
}

impl PrimBatch {
    pub fn new(max_verts: u32, max_indices: u32) -> PrimBatch {
        let max_verts = max_verts as usize;
        let max_indices = max_indices as usize;
        PrimBatch {
            verts: Vec::with_capacity(max_verts),
            opaque_indices: Vec::with_capacity(max_indices),
            trans_alpha_indices: Vec::with_capacity(max_indices),
            trans_mul_indices: Vec::with_capacity(max_indices),
            pixel_snap: false,
            max_verts,
            max_indices,
        }
    }

    pub fn clear(&mut self) {
        self.verts.clear();
        self.opaque_indices.clear();
        self.trans_alpha_indices.clear();
        self.trans_mul_indices.clear();
    }

    #[inline]
    pub fn total_indices(&self) -> usize {
        self.opaque_indices.len() + self.trans_alpha_indices.len() + self.trans_mul_indices.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.verts.is_empty() || self.total_indices() == 0
    }

    #[inline]
    pub fn has_translucent(&self) -> bool {
        !self.trans_alpha_indices.is_empty() || !self.trans_mul_indices.is_empty()
    }

    #[inline]
    fn has_room(&self, verts: usize, indices: usize) -> bool {
        self.verts.len() + verts <= self.max_verts && self.total_indices() + indices <= self.max_indices
    }

    #[inline]
    fn vertex(pos: Vec2, uv: Vec2, color: Color, flags: u32, shape_p1: u32, shape_p2: u32) -> PrimVertex {
        PrimVertex {
            pos: pos.into(),
            uv: uv.into(),
            color: [color.r, color.g, color.b, 1.0],
            params: [0.0, 0.0, 1.0, 0.0],
            meta: [flags << 16, 0, shape_p1, shape_p2],
        }
    }

    fn empty_builder(&mut self) -> PrimBuilder<'_> {
        PrimBuilder {
            batch: self,
            vert_start: 0,
            vert_end: 0,
            idx_start: 0,
            bucket: IndexBucket::Opaque,
            line_endpoints: None,
        }
    }

    fn builder(&mut self, vert_start: usize, idx_start: usize, line_endpoints: Option<(Vec2, Vec2)>) -> PrimBuilder<'_> {
        let vert_end = self.verts.len();
        PrimBuilder {
            batch: self,
            vert_start,
            vert_end,
            idx_start,
            bucket: IndexBucket::Opaque,
            line_endpoints,
        }
    }

    fn push_quad(&mut self, corners: [Vec2; 4], uvs: [Vec2; 4], color: Color, flags: u32, shape_p1: u32, shape_p2: u32) {
        let base = self.verts.len() as u32;
        for i in 0..4 {
            self.verts.push(Self::vertex(corners[i], uvs[i], color, flags, shape_p1, shape_p2));
        }
        self.opaque_indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }

    pub fn line(&mut self, a: Vec2, b: Vec2, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if !a.is_finite() || !b.is_finite() {
            return self.empty_builder();
        }
        if !self.has_room(4, 6) {
            *dropped += 1;
            return self.empty_builder();
        }
        let (pa, pb) = if self.pixel_snap { (a.floor() + Vec2::splat(0.5), b.floor() + Vec2::splat(0.5)) } else { (a + Vec2::splat(0.5), b + Vec2::splat(0.5)) };
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        let corners = line_quad_corners(pa, pb, 1.0);
        let uvs = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
        self.push_quad(corners, uvs, color, 0, 0, 0);
        self.builder(vert_start, idx_start, Some((pa, pb)))
    }

    pub fn rect(&mut self, min: Vec2, size: Vec2, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if !min.is_finite() || !size.is_finite() {
            return self.empty_builder();
        }
        let (x0, y0, x1, y1) = if self.pixel_snap {
            (min.x.floor(), min.y.floor(), (min.x + size.x).floor(), (min.y + size.y).floor())
        } else {
            (min.x, min.y, min.x + size.x, min.y + size.y)
        };
        if x1 <= x0 || y1 <= y0 {
            return self.empty_builder();
        }
        if !self.has_room(4, 6) {
            *dropped += 1;
            return self.empty_builder();
        }
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
        let uvs = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
        self.push_quad(corners, uvs, color, 0, 0, 0);
        self.builder(vert_start, idx_start, None)
    }

    pub fn rect_outline(&mut self, min: Vec2, size: Vec2, thickness: f32, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if !min.is_finite() || !size.is_finite() || !thickness.is_finite() || thickness <= 0.0 {
            return self.empty_builder();
        }
        let (x0, y0, x1, y1) = if self.pixel_snap {
            (min.x.floor(), min.y.floor(), (min.x + size.x).floor(), (min.y + size.y).floor())
        } else {
            (min.x, min.y, min.x + size.x, min.y + size.y)
        };
        let w = x1 - x0;
        let h = y1 - y0;
        if w <= 0.0 || h <= 0.0 {
            return self.empty_builder();
        }
        let t = if self.pixel_snap { thickness.round().max(1.0) } else { thickness.max(0.5) };
        if 2.0 * t >= w.min(h) {
            return self.rect(min, size, color, dropped);
        }
        if !self.has_room(16, 24) {
            *dropped += 1;
            return self.empty_builder();
        }
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        let uvs = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
        let edges = [
            // Top
            [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y0 + t), Vec2::new(x0, y0 + t)],
            // Bottom
            [Vec2::new(x0, y1 - t), Vec2::new(x1, y1 - t), Vec2::new(x1, y1), Vec2::new(x0, y1)],
            // Left (between top and bottom, zero overlap)
            [Vec2::new(x0, y0 + t), Vec2::new(x0 + t, y0 + t), Vec2::new(x0 + t, y1 - t), Vec2::new(x0, y1 - t)],
            // Right (between top and bottom, zero overlap)
            [Vec2::new(x1 - t, y0 + t), Vec2::new(x1, y0 + t), Vec2::new(x1, y1 - t), Vec2::new(x1 - t, y1 - t)],
        ];
        for corners in edges {
            self.push_quad(corners, uvs, color, 0, 0, 0);
        }
        self.builder(vert_start, idx_start, None)
    }

    pub fn circle(&mut self, center: Vec2, radius: f32, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return self.empty_builder();
        }
        if !self.has_room(4, 6) {
            *dropped += 1;
            return self.empty_builder();
        }
        let c = if self.pixel_snap { center.floor() + Vec2::splat(0.5) } else { center + Vec2::splat(0.5) };
        let pad = radius.ceil() + if self.pixel_snap { 1.0 } else { 2.0 };
        let x0 = (c.x - pad).floor();
        let y0 = (c.y - pad).floor();
        let x1 = (c.x + pad).ceil();
        let y1 = (c.y + pad).ceil();
        let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
        let uvs = [corners[0] - c, corners[1] - c, corners[2] - c, corners[3] - c];
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        self.push_quad(corners, uvs, color, PRIM_SHAPE_CIRCLE, radius.to_bits(), 0);
        self.builder(vert_start, idx_start, None)
    }

    pub fn ring(&mut self, center: Vec2, radius: f32, thickness: f32, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if !center.is_finite() || !radius.is_finite() || !thickness.is_finite() || radius <= 0.0 || thickness <= 0.0 {
            return self.empty_builder();
        }
        let inner = (radius - thickness).max(0.0);
        if inner <= 0.0 {
            return self.circle(center, radius, color, dropped);
        }
        if !self.has_room(4, 6) {
            *dropped += 1;
            return self.empty_builder();
        }
        let c = if self.pixel_snap { center.floor() + Vec2::splat(0.5) } else { center + Vec2::splat(0.5) };
        let pad = radius.ceil() + if self.pixel_snap { 1.0 } else { 2.0 };
        let x0 = (c.x - pad).floor();
        let y0 = (c.y - pad).floor();
        let x1 = (c.x + pad).ceil();
        let y1 = (c.y + pad).ceil();
        let corners = [Vec2::new(x0, y0), Vec2::new(x1, y0), Vec2::new(x1, y1), Vec2::new(x0, y1)];
        let uvs = [corners[0] - c, corners[1] - c, corners[2] - c, corners[3] - c];
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        self.push_quad(corners, uvs, color, PRIM_SHAPE_RING, inner.to_bits(), radius.to_bits());
        self.builder(vert_start, idx_start, None)
    }

    pub fn polyline(&mut self, points: &[Vec2], width: f32, color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        if points.len() < 2 || !width.is_finite() {
            return self.empty_builder();
        }
        let hw = 0.5 * width.max(1.0);
        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();

        // Find the first finite point.
        let mut cursor = 0;
        while cursor < points.len() && !points[cursor].is_finite() {
            cursor += 1;
        }
        if cursor >= points.len() {
            return self.empty_builder();
        }
        let snap_center = |p: Vec2| if self.pixel_snap { p.floor() + Vec2::splat(0.5) } else { p + Vec2::splat(0.5) };
        let p0 = snap_center(points[cursor]);
        cursor += 1;

        let next_distinct = |from: usize, prev: Vec2| -> Option<(usize, Vec2)> {
            let mut i = from;
            while i < points.len() {
                if points[i].is_finite() {
                    let s = snap_center(points[i]);
                    if (s - prev).length_squared() > 1e-6 {
                        return Some((i + 1, s));
                    }
                }
                i += 1;
            }
            None
        };

        let Some((next_cursor, mut cur)) = next_distinct(cursor, p0) else {
            // All points collapsed onto one pixel: draw a width x width square at p0.
            if !self.has_room(4, 6) {
                *dropped += 1;
                return self.empty_builder();
            }
            let corners = line_quad_corners(p0, p0, width.max(1.0));
            let uvs = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
            self.push_quad(corners, uvs, color, 0, 0, 0);
            return self.builder(vert_start, idx_start, None);
        };
        cursor = next_cursor;

        let mut prev_dir = (cur - p0).normalize();
        let n0 = Vec2::new(-prev_dir.y, prev_dir.x);
        if !self.has_room(2, 0) {
            *dropped += 1;
            return self.empty_builder();
        }
        let start_cap = p0 - prev_dir * 0.5;
        let mut prev_l = self.verts.len() as u32;
        self.verts.push(Self::vertex(start_cap - n0 * hw, Vec2::new(0.0, 0.0), color, 0, 0, 0));
        let mut prev_r = self.verts.len() as u32;
        self.verts.push(Self::vertex(start_cap + n0 * hw, Vec2::new(0.0, 1.0), color, 0, 0, 0));

        let mut seg_u = (cur - p0).length();
        loop {
            let Some((next_idx, next)) = next_distinct(cursor, cur) else {
                // Final segment end cap.
                if !self.has_room(2, 6) {
                    self.verts.truncate(vert_start);
                    self.opaque_indices.truncate(idx_start);
                    *dropped += 1;
                    return self.empty_builder();
                }
                let n = Vec2::new(-prev_dir.y, prev_dir.x);
                let end_cap = cur + prev_dir * 0.5;
                let cur_l = self.verts.len() as u32;
                self.verts.push(Self::vertex(end_cap - n * hw, Vec2::new(seg_u, 0.0), color, 0, 0, 0));
                let cur_r = self.verts.len() as u32;
                self.verts.push(Self::vertex(end_cap + n * hw, Vec2::new(seg_u, 1.0), color, 0, 0, 0));
                self.opaque_indices.extend_from_slice(&[prev_l, cur_l, cur_r, prev_l, cur_r, prev_r]);
                break;
            };
            cursor = next_idx;
            let next_dir = (next - cur).normalize();
            let n_prev = Vec2::new(-prev_dir.y, prev_dir.x);
            let n_next = Vec2::new(-next_dir.y, next_dir.x);
            let bisector = n_prev + n_next;
            let use_miter = if bisector.length_squared() > 1e-6 {
                let m = bisector.normalize();
                let dot_n = m.dot(n_prev);
                if dot_n >= 0.5 { Some(m * (hw / dot_n)) } else { None }
            } else {
                None
            };

            if let Some(miter_off) = use_miter {
                if !self.has_room(2, 6) {
                    self.verts.truncate(vert_start);
                    self.opaque_indices.truncate(idx_start);
                    *dropped += 1;
                    return self.empty_builder();
                }
                let cur_l = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur - miter_off, Vec2::new(seg_u, 0.0), color, 0, 0, 0));
                let cur_r = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur + miter_off, Vec2::new(seg_u, 1.0), color, 0, 0, 0));
                self.opaque_indices.extend_from_slice(&[prev_l, cur_l, cur_r, prev_l, cur_r, prev_r]);
                prev_l = cur_l;
                prev_r = cur_r;
            } else {
                // Sharp turn / hairpin: bevel join (bounded, zero spike).
                let foldback = prev_dir.dot(next_dir) < -0.99;
                let extra_indices = if foldback { 12 } else { 9 };
                if !self.has_room(5, extra_indices) {
                    self.verts.truncate(vert_start);
                    self.opaque_indices.truncate(idx_start);
                    *dropped += 1;
                    return self.empty_builder();
                }
                let la = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur - n_prev * hw, Vec2::new(seg_u, 0.0), color, 0, 0, 0));
                let ra = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur + n_prev * hw, Vec2::new(seg_u, 1.0), color, 0, 0, 0));
                let lb = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur - n_next * hw, Vec2::new(seg_u, 0.0), color, 0, 0, 0));
                let rb = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur + n_next * hw, Vec2::new(seg_u, 1.0), color, 0, 0, 0));
                let center = self.verts.len() as u32;
                self.verts.push(Self::vertex(cur, Vec2::new(seg_u, 0.5), color, 0, 0, 0));
                self.opaque_indices.extend_from_slice(&[prev_l, la, ra, prev_l, ra, prev_r]);
                if foldback {
                    self.opaque_indices.extend_from_slice(&[center, la, lb, center, ra, rb]);
                } else if prev_dir.perp_dot(next_dir) >= 0.0 {
                    self.opaque_indices.extend_from_slice(&[center, la, lb]);
                } else {
                    self.opaque_indices.extend_from_slice(&[center, ra, rb]);
                }
                prev_l = lb;
                prev_r = rb;
            }

            seg_u += (next - cur).length();
            cur = next;
            prev_dir = next_dir;
        }

        self.builder(vert_start, idx_start, None)
    }

    pub fn polygon(&mut self, points: &[Vec2], color: Color, dropped: &mut u32) -> PrimBuilder<'_> {
        let n = points.len();
        if n < 3 {
            return self.empty_builder();
        }
        let needed_indices = (n - 2) * 3;
        if !self.has_room(n, needed_indices) {
            *dropped += 1;
            return self.empty_builder();
        }
        for &p in points {
            if !p.is_finite() {
                return self.empty_builder();
            }
        }

        let snap = |p: Vec2| if self.pixel_snap { p.floor() } else { p };
        let mut min_p = snap(points[0]);
        let mut max_p = min_p;
        for &p in &points[1..] {
            let s = snap(p);
            min_p = min_p.min(s);
            max_p = max_p.max(s);
        }
        let span = (max_p - min_p).max(Vec2::ONE);

        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        let base = vert_start as u32;
        for &p in points {
            let s = snap(p);
            let uv = (s - min_p) / span;
            self.verts.push(Self::vertex(s, uv, color, 0, 0, 0));
        }

        if n > EAR_CLIP_LIMIT {
            // Deterministic fan fallback above 256 vertices (zero heap allocation).
            for i in 1..(n - 1) as u32 {
                self.opaque_indices.extend_from_slice(&[base, base + i, base + i + 1]);
            }
        } else {
            ear_clip(&self.verts[vert_start..vert_start + n], base, &mut self.opaque_indices);
        }

        self.builder(vert_start, idx_start, None)
    }

    pub fn ribbon(&mut self, points: &[RibbonPoint], dropped: &mut u32) -> PrimBuilder<'_> {
        let n = points.len();
        if n < 2 {
            return self.empty_builder();
        }
        let needed_verts = n * 2;
        let needed_indices = (n - 1) * 6;
        if !self.has_room(needed_verts, needed_indices) {
            *dropped += 1;
            return self.empty_builder();
        }
        for pt in points {
            if !pt.pos.is_finite() || !pt.width.is_finite() || !pt.u.is_finite() {
                return self.empty_builder();
            }
        }

        let vert_start = self.verts.len();
        let idx_start = self.opaque_indices.len();
        let base = vert_start as u32;

        // Find an initial non-zero fallback tangent.
        let mut prev_t = Vec2::X;
        for w in points.windows(2) {
            let d = w[1].pos - w[0].pos;
            if d.length_squared() > 1e-8 {
                prev_t = d.normalize();
                break;
            }
        }

        for (i, pt) in points.iter().enumerate() {
            let t = if i == 0 {
                (points[1].pos - pt.pos).normalize_or(prev_t)
            } else if i == n - 1 {
                (pt.pos - points[i - 1].pos).normalize_or(prev_t)
            } else {
                let d_in = (pt.pos - points[i - 1].pos).normalize_or_zero();
                let d_out = (points[i + 1].pos - pt.pos).normalize_or_zero();
                let sum = d_in + d_out;
                if sum.length_squared() > 1e-8 {
                    sum.normalize()
                } else if d_out.length_squared() > 1e-8 {
                    d_out
                } else if d_in.length_squared() > 1e-8 {
                    d_in
                } else {
                    prev_t
                }
            };
            prev_t = t;
            let normal = Vec2::new(-t.y, t.x);
            let hw = 0.5 * pt.width.max(0.0);
            self.verts.push(Self::vertex(pt.pos - normal * hw, Vec2::new(pt.u, 0.0), pt.color, 0, 0, 0));
            self.verts.push(Self::vertex(pt.pos + normal * hw, Vec2::new(pt.u, 1.0), pt.color, 0, 0, 0));
        }

        for i in 0..(n - 1) as u32 {
            let a = base + i * 2;
            let b = a + 1;
            let c = a + 2;
            let d = a + 3;
            self.opaque_indices.extend_from_slice(&[a, c, d, a, d, b]);
        }

        self.builder(vert_start, idx_start, None)
    }
}

/// Computes the 4 world-space quad corners for a pixel-center-aligned line segment from `pa` to `pb`.
fn line_quad_corners(pa: Vec2, pb: Vec2, width: f32) -> [Vec2; 4] {
    let hw = 0.5 * width.max(1.0);
    let delta = pb - pa;
    let dir = if delta.length_squared() > 1e-12 { delta.normalize() } else { Vec2::X };
    let perp = Vec2::new(-dir.y, dir.x);
    let a = pa - dir * 0.5;
    let b = pb + dir * 0.5;
    [a - perp * hw, b - perp * hw, b + perp * hw, a + perp * hw]
}

#[inline]
fn cross2d(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
}

#[inline]
fn point_in_tri(p: [f32; 2], a: [f32; 2], b: [f32; 2], c: [f32; 2], orient: f32) -> bool {
    if (p[0] == a[0] && p[1] == a[1]) || (p[0] == b[0] && p[1] == b[1]) || (p[0] == c[0] && p[1] == c[1]) {
        return false;
    }
    cross2d(a, b, p) * orient >= 0.0 && cross2d(b, c, p) * orient >= 0.0 && cross2d(c, a, p) * orient >= 0.0
}

/// Deterministic stack-bounded ear-clipping triangulation for up to `EAR_CLIP_LIMIT` vertices.
/// Handles both CW and CCW simple convex and concave polygons with zero heap allocation.
fn ear_clip(verts: &[PrimVertex], base: u32, out: &mut Vec<u32>) {
    let n = verts.len();
    debug_assert!(n >= 3 && n <= EAR_CLIP_LIMIT);

    let mut ring = [0u16; EAR_CLIP_LIMIT];
    for (i, slot) in ring.iter_mut().take(n).enumerate() {
        *slot = i as u16;
    }
    let mut rem = n;

    // Signed doubled area determines winding orientation so both CW and CCW inputs work.
    let mut area2 = 0.0f32;
    for i in 0..n {
        let p = verts[i].pos;
        let q = verts[(i + 1) % n].pos;
        area2 += p[0] * q[1] - q[0] * p[1];
    }
    let orient = if area2 >= 0.0 { 1.0 } else { -1.0 };

    while rem > 3 {
        let mut clipped = false;
        for i in 0..rem {
            let ia = ring[(i + rem - 1) % rem] as usize;
            let ib = ring[i] as usize;
            let ic = ring[(i + 1) % rem] as usize;
            let a = verts[ia].pos;
            let b = verts[ib].pos;
            let c = verts[ic].pos;
            if cross2d(a, b, c) * orient <= 1e-6 {
                continue;
            }
            let mut contains = false;
            for j in 0..rem {
                let ij = ring[j] as usize;
                if ij == ia || ij == ib || ij == ic {
                    continue;
                }
                if point_in_tri(verts[ij].pos, a, b, c, orient) {
                    contains = true;
                    break;
                }
            }
            if !contains {
                out.extend_from_slice(&[base + ia as u32, base + ib as u32, base + ic as u32]);
                ring.copy_within(i + 1..rem, i);
                rem -= 1;
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate/collinear vertex pass: drop a zero-area ear if present.
            let mut dropped_collinear = false;
            for i in 0..rem {
                let ia = ring[(i + rem - 1) % rem] as usize;
                let ib = ring[i] as usize;
                let ic = ring[(i + 1) % rem] as usize;
                if cross2d(verts[ia].pos, verts[ib].pos, verts[ic].pos).abs() <= 1e-6 {
                    ring.copy_within(i + 1..rem, i);
                    rem -= 1;
                    dropped_collinear = true;
                    break;
                }
            }
            if !dropped_collinear {
                // Self-intersecting polygon fallback: clip ring[0..3] so termination is guaranteed.
                out.extend_from_slice(&[base + ring[0] as u32, base + ring[1] as u32, base + ring[2] as u32]);
                ring.copy_within(2..rem, 1);
                rem -= 1;
            }
        }
    }

    if rem == 3 {
        out.extend_from_slice(&[base + ring[0] as u32, base + ring[1] as u32, base + ring[2] as u32]);
    }
}

/// Fluent builder for mutating a just-recorded primitive or ribbon in-place with zero allocation.
pub struct PrimBuilder<'a> {
    batch: &'a mut PrimBatch,
    vert_start: usize,
    vert_end: usize,
    idx_start: usize,
    bucket: IndexBucket,
    line_endpoints: Option<(Vec2, Vec2)>,
}

impl<'a> PrimBuilder<'a> {
    #[inline]
    fn verts_mut(&mut self) -> &mut [PrimVertex] {
        &mut self.batch.verts[self.vert_start..self.vert_end]
    }

    pub fn layer(mut self, layer: u8) -> Self {
        let l = layer as u32;
        for v in self.verts_mut() {
            v.meta[0] = (v.meta[0] & !0xff) | l;
        }
        self
    }

    pub fn order(mut self, order: u8) -> Self {
        let o = (order as u32) << 8;
        for v in self.verts_mut() {
            v.meta[0] = (v.meta[0] & !0xff00) | o;
        }
        self
    }

    /// Ignore lighting; always full brightness.
    pub fn unlit(mut self) -> Self {
        for v in self.verts_mut() {
            v.meta[0] |= PRIM_UNLIT << 16;
        }
        self
    }

    /// Glow strength: emits light (including Radiance Cascades GI when opaque).
    pub fn emissive(mut self, strength: f32) -> Self {
        let s = if strength.is_finite() { strength.max(0.0) } else { 0.0 };
        for v in self.verts_mut() {
            v.params[0] = s;
        }
        self
    }

    /// Per-primitive specular gloss in `0.0..=1.0`, written into `normal.a`.
    pub fn gloss(mut self, gloss: f32) -> Self {
        let g = if gloss.is_finite() { gloss.clamp(0.0, 1.0) } else { 0.0 };
        for v in self.verts_mut() {
            v.params[1] = g;
        }
        self
    }

    /// Block light and collide particles via the SDF occluder mask (opaque primitives).
    pub fn casts_shadow(mut self) -> Self {
        for v in self.verts_mut() {
            v.meta[0] |= PRIM_CASTS_SHADOW << 16;
        }
        self
    }

    /// `0.0..=1.0`. Opaque primitives use world-anchored 4×4 Bayer dithering; translucent
    /// primitives blend smoothly by opacity.
    pub fn opacity(mut self, alpha: f32) -> Self {
        let a = if alpha.is_finite() { alpha.clamp(0.0, 1.0) } else { 0.0 };
        for v in self.verts_mut() {
            v.params[2] = a;
        }
        self
    }

    /// `0.0..=1.0`. Motion trail strength (when `Settings::trail_ticks > 0`).
    pub fn trail(mut self, amount: f32) -> Self {
        let t = if amount.is_finite() { amount.clamp(0.0, 1.0) } else { 0.0 };
        for v in self.verts_mut() {
            v.params[3] = t;
        }
        self
    }

    /// Expands a recorded `Frame::line` quad to `width` pixels (clamped to `>= 1.0`).
    /// No-op on non-line primitives.
    pub fn width(mut self, width: f32) -> Self {
        if let Some((pa, pb)) = self.line_endpoints
            && width.is_finite()
            && self.vert_end - self.vert_start == 4
        {
            let corners = line_quad_corners(pa, pb, width);
            for (v, c) in self.verts_mut().iter_mut().zip(corners) {
                v.pos = c.into();
            }
        }
        self
    }

    /// Samples atlas texels nearest-neighbor along the primitive's UV coordinates, multiplying
    /// by vertex colour and reading `aux_atlas` (normal/emissive/occluder/gloss) when present.
    pub fn sprite(mut self, sprite: Sprite) -> Self {
        let id = sprite.0 as u32;
        for v in self.verts_mut() {
            v.meta[0] |= PRIM_HAS_SPRITE << 16;
            v.meta[1] = id;
        }
        self
    }

    /// Draws this primitive in Pass 9 (`translucent`) with `blend` instead of Pass 1 (`opaque`).
    pub fn translucent(mut self, blend: Blend) -> Self {
        if self.vert_start == self.vert_end {
            return self;
        }
        let target = match blend {
            Blend::Alpha | Blend::Additive => IndexBucket::TransAlpha,
            Blend::Multiply => IndexBucket::TransMul,
        };
        let blend_flag = match blend {
            Blend::Alpha => 0,
            Blend::Additive => PRIM_BLEND_ADD << 16,
            Blend::Multiply => PRIM_BLEND_MUL << 16,
        };
        let clear_mask = !((PRIM_BLEND_ADD | PRIM_BLEND_MUL) << 16);
        for v in self.verts_mut() {
            v.meta[0] = (v.meta[0] & clear_mask) | blend_flag;
        }
        if self.bucket != target {
            let start = self.idx_start;
            let batch = &mut *self.batch;
            let new_start = match (self.bucket, target) {
                (IndexBucket::Opaque, IndexBucket::TransAlpha) => {
                    let s = batch.trans_alpha_indices.len();
                    batch.trans_alpha_indices.extend_from_slice(&batch.opaque_indices[start..]);
                    batch.opaque_indices.truncate(start);
                    s
                }
                (IndexBucket::Opaque, IndexBucket::TransMul) => {
                    let s = batch.trans_mul_indices.len();
                    batch.trans_mul_indices.extend_from_slice(&batch.opaque_indices[start..]);
                    batch.opaque_indices.truncate(start);
                    s
                }
                (IndexBucket::TransAlpha, IndexBucket::TransMul) => {
                    let s = batch.trans_mul_indices.len();
                    batch.trans_mul_indices.extend_from_slice(&batch.trans_alpha_indices[start..]);
                    batch.trans_alpha_indices.truncate(start);
                    s
                }
                (IndexBucket::TransMul, IndexBucket::TransAlpha) => {
                    let s = batch.trans_alpha_indices.len();
                    batch.trans_alpha_indices.extend_from_slice(&batch.trans_mul_indices[start..]);
                    batch.trans_mul_indices.truncate(start);
                    s
                }
                _ => start,
            };
            self.idx_start = new_start;
            self.bucket = target;
        }
        self
    }
}

/// Preallocated GPU vertex and index buffers for primitives and ribbons.
pub(crate) struct PrimPass {
    vert_buf: wgpu::Buffer,
    index_buf: wgpu::Buffer,
}

impl PrimPass {
    pub fn new(gpu: &Gpu, max_verts: u32, max_indices: u32) -> PrimPass {
        let vert_bytes = (max_verts.max(1) as u64) * (std::mem::size_of::<PrimVertex>() as u64);
        let index_bytes = (max_indices.max(1) as u64) * 4;
        let vert_buf = gpu.buffer("primitive vertices", vert_bytes, wgpu::BufferUsages::VERTEX);
        let index_buf = gpu.buffer("primitive indices", index_bytes, wgpu::BufferUsages::INDEX);
        PrimPass { vert_buf, index_buf }
    }

    /// Uploads only the active vertex and index ranges for this frame.
    /// Does nothing when the frame recorded zero primitives (rule R9).
    pub fn upload(&self, gpu: &Gpu, batch: &PrimBatch) {
        if batch.is_empty() {
            return;
        }
        gpu.queue.write_buffer(&self.vert_buf, 0, bytemuck::cast_slice(&batch.verts));
        let mut offset = 0u64;
        if !batch.opaque_indices.is_empty() {
            let bytes = bytemuck::cast_slice(&batch.opaque_indices);
            gpu.queue.write_buffer(&self.index_buf, offset, bytes);
            offset += bytes.len() as u64;
        }
        if !batch.trans_alpha_indices.is_empty() {
            let bytes = bytemuck::cast_slice(&batch.trans_alpha_indices);
            gpu.queue.write_buffer(&self.index_buf, offset, bytes);
            offset += bytes.len() as u64;
        }
        if !batch.trans_mul_indices.is_empty() {
            let bytes = bytemuck::cast_slice(&batch.trans_mul_indices);
            gpu.queue.write_buffer(&self.index_buf, offset, bytes);
        }
    }

    /// Encodes opaque primitives inside Pass 1 (`opaque`).
    pub fn draw_opaque<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, pipe: &'a wgpu::RenderPipeline, globals: &'a wgpu::BindGroup, sprite: &'a wgpu::BindGroup, batch: &PrimBatch) {
        if batch.opaque_indices.is_empty() {
            return;
        }
        pass.set_pipeline(pipe);
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, sprite, &[]);
        pass.set_vertex_buffer(0, self.vert_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..batch.opaque_indices.len() as u32, 0, 0..1);
    }

    /// Encodes translucent primitives inside Pass 9 (`translucent`).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_translucent<'a>(
        &'a self,
        pass: &mut wgpu::RenderPass<'a>,
        alpha_pipe: &'a wgpu::RenderPipeline,
        mul_pipe: &'a wgpu::RenderPipeline,
        globals: &'a wgpu::BindGroup,
        sprite: &'a wgpu::BindGroup,
        light: &'a wgpu::BindGroup,
        batch: &PrimBatch,
    ) {
        let alpha_start = batch.opaque_indices.len() as u32;
        let alpha_len = batch.trans_alpha_indices.len() as u32;
        let mul_start = alpha_start + alpha_len;
        let mul_len = batch.trans_mul_indices.len() as u32;
        if alpha_len == 0 && mul_len == 0 {
            return;
        }
        pass.set_bind_group(0, globals, &[]);
        pass.set_bind_group(1, sprite, &[]);
        pass.set_bind_group(3, light, &[]);
        pass.set_vertex_buffer(0, self.vert_buf.slice(..));
        pass.set_index_buffer(self.index_buf.slice(..), wgpu::IndexFormat::Uint32);
        if alpha_len > 0 {
            pass.set_pipeline(alpha_pipe);
            pass.draw_indexed(alpha_start..alpha_start + alpha_len, 0, 0..1);
        }
        if mul_len > 0 {
            pass.set_pipeline(mul_pipe);
            pass.draw_indexed(mul_start..mul_start + mul_len, 0, 0..1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ear_clipping_handles_concave_l_shape_in_both_windings() {
        // Concave L-shape (6 vertices -> 4 triangles, total area = 100 - 25 = 75).
        let cw = [
            Vec2::new(0.0, 0.0),
            Vec2::new(10.0, 0.0),
            Vec2::new(10.0, 5.0),
            Vec2::new(5.0, 5.0),
            Vec2::new(5.0, 10.0),
            Vec2::new(0.0, 10.0),
        ];
        let mut ccw = cw;
        ccw.reverse();

        for pts in [cw, ccw] {
            let mut batch = PrimBatch::new(64, 192);
            let mut dropped = 0;
            batch.polygon(&pts, Color::WHITE, &mut dropped);
            assert_eq!(dropped, 0);
            assert_eq!(batch.opaque_indices.len(), 12, "6-vert polygon produces 4 triangles");
            let mut area = 0.0f32;
            for tri in batch.opaque_indices.chunks_exact(3) {
                let a = batch.verts[tri[0] as usize].pos;
                let b = batch.verts[tri[1] as usize].pos;
                let c = batch.verts[tri[2] as usize].pos;
                area += 0.5 * cross2d(a, b, c).abs();
            }
            assert!((area - 75.0).abs() < 1e-3, "expected area 75.0, got {area}");
        }
    }

    #[test]
    fn polygon_above_256_verts_falls_back_to_fan_without_allocating() {
        let pts: Vec<Vec2> = (0..300)
            .map(|i| {
                let a = i as f32 / 300.0 * std::f32::consts::TAU;
                Vec2::new(100.0 + a.cos() * 40.0, 100.0 + a.sin() * 40.0)
            })
            .collect();
        let mut batch = PrimBatch::new(512, 2048);
        let mut dropped = 0;
        let before = super::super::translucent::tests::alloc_count();
        batch.polygon(&pts, Color::WHITE, &mut dropped);
        let after = super::super::translucent::tests::alloc_count();
        assert_eq!(after - before, 0, "polygon allocated {} times", after - before);
        assert_eq!(dropped, 0);
        assert_eq!(batch.opaque_indices.len(), (300 - 2) * 3);
    }

    #[test]
    fn recording_primitives_allocates_nothing_once_preallocated() {
        let mut batch = PrimBatch::new(2048, 8192);
        let poly = [
            Vec2::new(0.0, 0.0),
            Vec2::new(20.0, 0.0),
            Vec2::new(20.0, 8.0),
            Vec2::new(8.0, 8.0),
            Vec2::new(8.0, 20.0),
            Vec2::new(0.0, 20.0),
        ];
        let line_pts = [Vec2::new(0.0, 0.0), Vec2::new(10.0, 2.0), Vec2::new(15.0, 12.0), Vec2::new(4.0, 18.0)];
        let ribbon_pts = [
            RibbonPoint {
                pos: Vec2::new(0.0, 0.0),
                width: 2.0,
                color: Color::WHITE,
                u: 0.0,
            },
            RibbonPoint {
                pos: Vec2::new(10.0, 4.0),
                width: 6.0,
                color: Color::WHITE,
                u: 0.5,
            },
            RibbonPoint {
                pos: Vec2::new(20.0, 0.0),
                width: 1.0,
                color: Color::WHITE,
                u: 1.0,
            },
        ];
        let mut dropped = 0;
        let before = super::super::translucent::tests::alloc_count();
        for _ in 0..5 {
            batch.clear();
            batch.line(Vec2::ZERO, Vec2::new(15.0, 7.0), Color::WHITE, &mut dropped).width(2.0).layer(5);
            batch.rect(Vec2::new(2.0, 2.0), Vec2::new(8.0, 6.0), Color::WHITE, &mut dropped).casts_shadow();
            batch.rect_outline(Vec2::new(12.0, 2.0), Vec2::new(10.0, 10.0), 1.0, Color::WHITE, &mut dropped);
            batch.circle(Vec2::new(30.0, 10.0), 6.0, Color::WHITE, &mut dropped).emissive(1.0);
            batch.ring(Vec2::new(45.0, 10.0), 6.0, 2.0, Color::WHITE, &mut dropped).translucent(Blend::Additive);
            batch.polyline(&line_pts, 2.0, Color::WHITE, &mut dropped).translucent(Blend::Alpha);
            batch.polygon(&poly, Color::WHITE, &mut dropped).translucent(Blend::Multiply);
            batch.ribbon(&ribbon_pts, &mut dropped).sprite(Sprite::WHITE).translucent(Blend::Alpha).translucent(Blend::Multiply);
        }
        let after = super::super::translucent::tests::alloc_count();
        assert_eq!(dropped, 0);
        assert_eq!(after - before, 0, "primitives allocated {} times", after - before);
    }

    #[test]
    fn overflow_drops_cleanly_without_panicking() {
        let mut batch = PrimBatch::new(8, 12);
        let mut dropped = 0;
        batch.rect(Vec2::ZERO, Vec2::new(4.0, 4.0), Color::WHITE, &mut dropped);
        batch.circle(Vec2::new(10.0, 10.0), 3.0, Color::WHITE, &mut dropped);
        assert_eq!(dropped, 0);
        assert_eq!(batch.verts.len(), 8);
        assert_eq!(batch.opaque_indices.len(), 12);
        // Third primitive exceeds capacity: dropped cleanly, builder calls are safe no-ops.
        batch.line(Vec2::ZERO, Vec2::new(5.0, 5.0), Color::WHITE, &mut dropped).width(3.0).layer(4).translucent(Blend::Additive);
        assert_eq!(dropped, 1);
        assert_eq!(batch.verts.len(), 8);
        assert_eq!(batch.total_indices(), 12);
    }
}
