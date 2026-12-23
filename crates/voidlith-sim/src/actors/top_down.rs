//! How an actor moves in a world seen from above (`View::TopDown`, SPEC.md section 15.4).
//! The floor is under everything, so nothing pulls an actor along it: `Actor::gravity` and
//! `Actor::step_up` are not read, and it stands on the ground wherever it is.

use super::facing::Facing;
use super::{Actor, tame};
use crate::assets::SpriteSheet;
use crate::world::World;
use glam::Vec2;

/// One step of one actor. The way it faces is set once a tick, before its steps
/// (`Actors::step`).
pub(super) fn step(a: &mut Actor, world: &World, sheets: &[SpriteSheet], dt_ms: f32) {
    a.vel = tame(a.vel);
    // A liquid in its box slows it by its drag and does not lift it: it wades.
    if !a.ignores_liquid {
        a.vel *= 1.0 - a.contact.liquid_drag;
    }
    a.flash = (a.flash - 0.08).max(0.0);
    if let Some(sheet) = a.sheet.and_then(|s| sheets.get(s.0 as usize)) {
        a.anim.tick(sheet, dt_ms);
    }
    a.on_ground = true;
    if !a.collides {
        a.pos += a.vel;
        return;
    }
    let hits = |feet: Vec2| world.blocks_walker(feet + Vec2::new(-a.half_width, -a.height), feet + Vec2::new(a.half_width, 0.0));

    // An actor in solid ground (a pour, a paint, thrown matter that landed on it) goes to the
    // nearest free place among the eight directions, up to the larger side of its box away:
    // otherwise every move would hit and it could never move again.
    if hits(a.pos) {
        let reach = (a.half_width * 2.0).max(a.height).ceil() as i32;
        if let Some(free) = (1..=reach).flat_map(|far| Facing::ALL.map(|way| a.pos + (way.step() * far).as_vec2())).find(|&at| !hits(at)) {
            a.pos = free;
        }
    }

    // East and west, then north and south, one pixel at a time. A wall stops the axis it is
    // on and leaves the other, so the actor slides along it.
    for axis in [Vec2::X, Vec2::Y] {
        let mut left = a.vel.dot(axis);
        while left.abs() > 0.001 {
            let s = left.clamp(-1.0, 1.0);
            let next = a.pos + axis * s;
            if hits(next) {
                a.vel -= axis * a.vel.dot(axis);
                a.hit_wall = true;
                // Close the last fraction of a pixel, so that it rests against the wall.
                let along = a.pos.dot(axis);
                let snapped = a.pos + axis * (if s > 0.0 { along.ceil() } else { along.floor() } - along);
                if !hits(snapped) {
                    a.pos = snapped;
                }
                break;
            }
            a.pos = next;
            left -= s;
        }
    }
}
