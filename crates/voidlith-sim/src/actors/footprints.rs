//! Footprints (SPEC.md sections 13.3 and 15.4): an actor that presses snow leaves a dip
//! where its feet were, its snow pushed aside onto the snow beside it through the terrain's
//! edit log, so a rewind puts it back.
//!
//! Prints lie on a grid of columns fixed to the terrain: in every run of `stride` columns,
//! the actor's width, the first `stride / 3` are a print. So whatever its place the actor
//! stands on at least two thirds of its width of snow it does not press, and never sinks
//! into its own trail. A print is pressed once the actor's box has left it, so the snow
//! pushed out of it never lands in the box.

use super::Actor;
use crate::world::materials::Material;
use crate::world::terrain::Terrain;

/// How far up the column beside a print its snow may be pushed, onto what lies there.
const LIFT: i32 = 8;
/// Further than this in a tick is a jump the game made, not a walk: it presses nothing.
const MAX_STRIDE: f32 = 64.0;

/// The columns whose middles are in `[min, max)`.
fn columns(min: f32, max: f32) -> std::ops::Range<i32> {
    (min - 0.5).ceil() as i32..(max - 0.5).ceil() as i32
}

/// Presses the prints the actor's box left in its last tick, `depth` pixels deep.
pub(super) fn press(a: &Actor, depth: u8, terrain: &mut Terrain) {
    if !a.on_ground || (a.pos.x - a.prev.x).abs() > MAX_STRIDE {
        return;
    }
    let o = terrain.origin;
    let (now_x, prev_x) = (a.pos.x - o.x, a.prev.x - o.x);
    let under = columns(now_x - a.half_width, now_x + a.half_width);
    let swept = columns(now_x.min(prev_x) - a.half_width, now_x.max(prev_x) + a.half_width);
    let stride = ((a.half_width * 2.0).round() as i32).max(2);
    let foot = (stride / 3).max(1);
    // The row it stood on as the tick began, when the box was over what it has left.
    let row = (a.prev.y - o.y + 0.5).floor() as i32;
    let empty = |t: &Terrain, x: i32, y: i32| t.pixel(x, y).is_some_and(|p| p[3] == 0);
    for c in swept.filter(|c| !under.contains(c)) {
        let k = c.rem_euclid(stride);
        if k >= foot {
            continue;
        }
        // What it stood on: the first solid pixel with something under it, at its feet or up
        // to a step above, past gas, liquid and a grain in mid-fall. A print already pressed
        // lies lower and is not pressed again.
        let Some(top) = (row - a.step_up as i32..=row).find(|&y| terrain.solid_at(c, y) && !empty(terrain, c, y + 1)) else { continue };
        for y in top..top + depth as i32 {
            if terrain.material_at(c, y) != Some(Material::Snow) {
                break;
            }
            let leftward = match (2 * k + 1).cmp(&foot) {
                std::cmp::Ordering::Less => true,
                std::cmp::Ordering::Greater => false,
                std::cmp::Ordering::Equal => y % 2 == 0,
            };
            let sides = if leftward { [-1, 1] } else { [1, -1] };
            let pushed = sides.into_iter().any(|side| {
                // The columns of snow it does not press on that side, from the print outward.
                let edge = if side < 0 { c - k - 1 } else { c + foot - k };
                let rim = stride - foot;
                // Not onto the columns at the rim's ends, while it has others: from there a grain
                // would slide back into a print.
                let inner = if rim >= 3 { 1..rim - 1 } else { 0..rim };
                let landing = inner.map(|j| edge + side * j).filter(|n| !under.contains(n)).filter_map(|n| Some((n, (y - LIFT..=y).rev().find(|&to| empty(terrain, n, to))?)));
                // The lowest landing first, so the pushed snow lies in an even layer.
                let best = landing.fold(None, |best: Option<(i32, i32)>, (n, to)| if best.is_some_and(|(_, b)| b >= to) { best } else { Some((n, to)) });
                best.is_some_and(|(n, to)| terrain.move_pixel((c, y), (n, to)))
            });
            if !pushed {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec2;

    const SNOW: [u8; 4] = [236, 242, 250, 255];

    /// Snow from row 10 down, and on column 18, a print, `above` at row 9 and `higher` at row 8.
    fn snowfield(above: Option<Material>, higher: Option<Material>) -> Terrain {
        let mut t = Terrain::new(40, 20, Vec2::ZERO, 0);
        t.generate_materials(|x, y| match (x, y) {
            (_, 10..) => Some((SNOW, Material::Snow)),
            (18, 9) => above.map(|m| ([200, 200, 200, 255], m)),
            (18, 8) => higher.map(|m| ([200, 200, 200, 255], m)),
            _ => None,
        });
        t
    }

    #[test]
    fn a_print_is_pressed_under_what_is_not_standing_snow() {
        // Its box leaves column 18, the first of a print, in this tick.
        let a = Actor { prev: Vec2::new(21.5, 10.0), pos: Vec2::new(22.5, 10.0), on_ground: true, ..Default::default() };
        for (above, higher) in [(None, None), (Some(Material::Steam), None), (Some(Material::Water), None), (None, Some(Material::Snow))] {
            let mut t = snowfield(above, higher);
            press(&a, 2, &mut t);
            assert!((10..12).all(|y| t.material_at(18, y).is_none()), "a dip two deep under {above:?} and {higher:?}: {:?}", (8..13).map(|y| t.material_at(18, y)).collect::<Vec<_>>());
            assert_eq!(t.material_at(18, 9), above, "what lay on the snow stays");
        }
    }
}
