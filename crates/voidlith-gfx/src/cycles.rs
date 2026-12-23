//! Colour cycling (SPEC 9.15): ramps of palette colours that rotate where sprites, tile layers
//! and terrain write their colour, so that water, fire and lava move without new frames, and
//! glow where they move. The table the shaders read is built here (`Cycles` in
//! `paint_read.wgsl`).

use crate::palette::Palette;

/// Most cycles at once. Those past it are ignored.
pub const MAX_CYCLES: usize = 8;
/// Most colours all cycles hold together. A cycle whose ramp would pass it is ignored.
pub const MAX_CYCLE_COLOURS: usize = 128;
/// Maximum colour-cycling speed (in ramp entries per second) when `reduce_flashes` is active,
/// keeping brightness transitions well below photosensitivity flash limits.
pub const MAX_REDUCED_CYCLE_SPEED: f32 = 1.5;

/// One colour cycle: every pixel painted with a colour of the ramp shows the colour `speed`
/// entries a second further along it, wrapping round at its end.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cycle {
    /// Which of the palette's ramps (`Palette::ramps`), counted from 0. A ramp is kept from
    /// dark to light, so a cycle forward moves each colour one step lighter, and the lightest
    /// to the darkest.
    pub ramp: usize,
    /// Entries a second. 0 holds it still.
    pub speed: f32,
    /// Moves from light to dark instead.
    pub reverse: bool,
    /// Between two steps, a share of the pixels already shows the next colour, chosen by an
    /// ordered dither fixed to the world, so the cycle moves smoothly and stays on the palette.
    /// Off, every pixel steps at once.
    pub blend: bool,
}

impl Cycle {
    /// Cycles ramp `ramp` forward at `speed` entries a second, stepping without blending.
    pub fn new(ramp: usize, speed: f32) -> Cycle {
        Cycle { ramp, speed, reverse: false, blend: false }
    }

    /// From light to dark.
    pub fn reversed(self) -> Cycle {
        Cycle { reverse: true, ..self }
    }

    /// Blends between steps by dithering.
    pub fn blended(self) -> Cycle {
        Cycle { blend: true, ..self }
    }
}

/// Size of the table: the count, 8 cycles, their blend shares, the colours as keys, and the
/// colours themselves.
pub(crate) const TABLE_SIZE: usize = 16 + MAX_CYCLES * 16 + MAX_CYCLES * 4 + MAX_CYCLE_COLOURS * 4 + MAX_CYCLE_COLOURS * 16;

/// The table for the cycles at world tick `tick`, `rate` ticks a second, written into `out`
/// (`TABLE_SIZE` bytes). Without a palette, or with no cycle that names one of its ramps, the
/// count is 0 and the shaders do nothing more than test it. When `reduce_flashes` is true,
/// cycle speeds are capped to [`MAX_REDUCED_CYCLE_SPEED`] and dithered blending is forced on
/// so fast colour cycling never causes abrupt full-frame brightness steps.
pub(crate) fn write_table(cycles: &[Cycle], palette: Option<&Palette>, tick: u64, rate: f32, reduce_flashes: bool, out: &mut [u8]) {
    out.fill(0);
    let Some(palette) = palette else { return };
    let ramps = palette.ramps();
    let (mut count, mut used) = (0usize, 0usize);
    let put = |out: &mut [u8], at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let header = 16;
    let shares = header + MAX_CYCLES * 16;
    let keys = shares + MAX_CYCLES * 4;
    let colours = keys + MAX_CYCLE_COLOURS * 4;
    for cycle in cycles.iter().take(MAX_CYCLES) {
        let Some(ramp) = ramps.get(cycle.ramp) else { continue };
        let n = ramp.len();
        if n < 2 || used + n > MAX_CYCLE_COLOURS {
            continue;
        }
        let speed = if reduce_flashes { cycle.speed.max(0.0).min(MAX_REDUCED_CYCLE_SPEED) } else { cycle.speed.max(0.0) };
        // How far it has moved, from the tick alone, so a held world holds it and a rewind
        // takes it back. In f64: a tick count of hours times a speed keeps its fraction.
        let moved = tick as f64 * speed as f64 / rate.max(1.0) as f64;
        let (whole, frac) = (moved.floor(), moved.fract());
        let whole = (whole % n as f64) as usize;
        // The step every pixel has made, and the one a dithered share has made already.
        let (from, to) = if cycle.reverse { ((n - whole) % n, (2 * n - whole - 1) % n) } else { (whole, (whole + 1) % n) };
        let share = if cycle.blend || reduce_flashes { frac as f32 } else { 0.0 };
        let at = header + count * 16;
        for (k, v) in [used as u32, n as u32, from as u32, to as u32].into_iter().enumerate() {
            put(out, at + k * 4, v);
        }
        put(out, shares + count * 4, share.to_bits());
        for (k, &i) in ramp.iter().enumerate() {
            let c = palette.colors[i as usize];
            let [r, g, b] = c.to_rgb8();
            put(out, keys + (used + k) * 4, (r as u32) << 16 | (g as u32) << 8 | b as u32);
            let luminance = 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b;
            for (j, v) in [c.r, c.g, c.b, luminance].into_iter().enumerate() {
                put(out, colours + (used + k) * 16 + j * 4, v.to_bits());
            }
        }
        used += n;
        count += 1;
    }
    put(out, 0, count as u32);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn word(t: &[u8], at: usize) -> u32 {
        u32::from_le_bytes(t[at..at + 4].try_into().unwrap())
    }

    fn table_with(cycles: &[Cycle], tick: u64, reduce_flashes: bool) -> Vec<u8> {
        let palette = Palette::from_hex(&[0x100000, 0x400000, 0x800000, 0xff0000, 0x00ff00]).with_ramps(&[&[0x100000, 0x400000, 0x800000, 0xff0000]]);
        let mut t = vec![0; TABLE_SIZE];
        write_table(cycles, Some(&palette), tick, 60.0, reduce_flashes, &mut t);
        t
    }

    fn table(cycles: &[Cycle], tick: u64) -> Vec<u8> {
        table_with(cycles, tick, false)
    }

    #[test]
    fn the_steps_come_from_the_tick_in_either_direction() {
        // 2 entries a second at 60 ticks a second: a step every 30 ticks, the 15th halfway.
        let at = |c: Cycle, tick| {
            let t = table(&[c], tick);
            (word(&t, 0), word(&t, 24), word(&t, 28), f32::from_bits(word(&t, 16 + 8 * 16)))
        };
        let c = Cycle::new(0, 2.0);
        assert_eq!(at(c, 0), (1, 0, 1, 0.0));
        assert_eq!(at(c, 30), (1, 1, 2, 0.0));
        assert_eq!(at(c.blended(), 45), (1, 1, 2, 0.5));
        assert_eq!(at(c, 120), (1, 0, 1, 0.0), "four steps wrap round a ramp of four");
        assert_eq!(at(c.reversed(), 0), (1, 0, 3, 0.0));
        assert_eq!(at(c.reversed(), 30), (1, 3, 2, 0.0));
    }

    #[test]
    fn reduce_flashes_caps_fast_cycle_speed_and_forces_blending() {
        // Fast unblended cycle at 20 entries/s: without comfort override, 10 ticks moves 3 steps unblended.
        let fast = Cycle::new(0, 20.0);
        let normal = table_with(&[fast], 10, false);
        assert_eq!(word(&normal, 24), 3);
        assert_eq!(f32::from_bits(word(&normal, 16 + 8 * 16)), 0.0);

        // With reduce_flashes, speed caps to MAX_REDUCED_CYCLE_SPEED (1.5/s -> 0.25 step at 10 ticks) and blends.
        let reduced = table_with(&[fast], 10, true);
        assert_eq!(word(&reduced, 24), 0, "step must stay at 0 after 10 ticks when capped to 1.5 entries/s");
        assert_eq!(word(&reduced, 28), 1);
        let share = f32::from_bits(word(&reduced, 16 + 8 * 16));
        assert!((share - 0.25).abs() < 1e-5, "dithered blend share must be forced on: {share}");
    }

    #[test]
    fn a_ramp_that_does_not_exist_or_no_palette_makes_no_cycle() {
        assert_eq!(word(&table(&[Cycle::new(3, 1.0)], 10), 0), 0);
        let mut t = vec![1; TABLE_SIZE];
        write_table(&[Cycle::new(0, 1.0)], None, 10, 60.0, false, &mut t);
        assert_eq!(word(&t, 0), 0);
    }
}
