//! The Forge's Autopilot section: it reads the world as a player would and presses keys.

use super::Forge;
use super::super::autopilot::{Hands, Section, Sight};
use super::super::player::Verb;
use voidlith::prelude::*;

/// The Forge's Autopilot: it reads the world as a player would and presses keys.
#[derive(Default)]
pub(super) struct ForgePilot {
    step: Step,
    /// The ticks the hero first stood on the plate and stood on it again, and frames
    /// waited in a step.
    on_plate: Option<u64>,
    back_on_plate: Option<u64>,
    waited: u32,
    /// The tick the hero stopped under the roof to look up at it.
    looked: Option<u64>,
}

#[derive(Copy, Clone, Debug, Default, PartialEq)]
enum Step {
    /// Walk to the bubble's edge.
    #[default]
    ToBubble,
    /// Wait there for a pulse of lava to pass, then cross.
    Cross,
    /// Wait for the fire in the oil channel to burn out, and cross it.
    Trough,
    /// Walk onto the plate and watch the gate open.
    ToPlate,
    /// Make for the gate, which drops before the hero gets there.
    TryGate,
    /// Back onto the plate.
    Back,
    /// Hold the hourglass, back to the walk onto the plate.
    Turn,
    /// Let the echo walk ahead, then go to the gate and through when it is up.
    ToGate,
    /// Look back at the echo on the plate.
    LookBack,
    /// Jump the hole in the hall's floor.
    OverHole,
    /// Walk under the cracked roof, stop and look up, walk on: it falls.
    UnderRoof,
    /// Lie hurt a moment.
    Buried,
    /// Hold the hourglass, back to before the roof fell.
    TurnBack,
    /// Go back to the hole and down it, the other way out.
    ToHole,
    /// Walk on.
    Onward,
}

/// How far back the hourglass is held from the tick the hero stood on the plate again.
const TURN_BACK: u64 = 60;
/// Ticks the hero stands looking up at the cracked roof.
const LOOK_UP: u64 = 120;

impl Section for ForgePilot {
    fn drive(&mut self, sight: &Sight, hands: &mut Hands) {
        let (Some(forge), Some(hero)) = (sight.piece::<Forge>(), sight.hero()) else { return };
        let lay = forge.lay;
        let x = hero.pos.x;
        match self.step {
            Step::ToBubble => {
                // A look at the lavafall first.
                self.waited += 1;
                if self.waited < 120 {
                    return;
                }
                if x < lay.bubble.min[0] - 12.0 {
                    hands.walk(1.0);
                } else {
                    self.step = Step::Cross;
                }
            }
            Step::Cross => {
                // Lava falling into the hero's way, from the bridge up: wait for it to pass.
                let stream = lay.lavafall.center().x;
                let top = lay.bridge.min[1];
                let falling = sight.world.terrain.as_ref().is_some_and(|t| {
                    (0..54).any(|dy| (-6..=6).any(|dx| t.liquid(Vec2::new(stream + dx as f32, top - 1.0 - dy as f32))))
                });
                // Short of the stream it waits for a gap; once under it, it keeps going.
                let committed = x >= stream - 22.0;
                if x < stream - 30.0 || committed || !falling {
                    hands.walk(1.0);
                }
                if x > lay.bubble.max[0] {
                    self.step = Step::Trough;
                }
            }
            Step::Trough => {
                // Wait at the oil channel until its fire has burnt out.
                let burning = sight.world.terrain.as_ref().is_some_and(|t| {
                    let (a, b) = (lay.trough.min(), lay.trough.max());
                    (a.x as i32 - 2..b.x as i32 + 2).any(|px| (a.y as i32 - 6..b.y as i32).any(|py| matches!(t.material_at(px, py), Some(m) if m == Material::BurningOil || m == Material::Fire)))
                });
                let lit = forge.st.dripped.is_some();
                if x < lay.trough.min[0] - 24.0 || (lit && !burning && self.waited > 30) {
                    hands.walk(1.0);
                } else if lit {
                    self.waited += 1;
                }
                if x > lay.trough.max[0] + 6.0 {
                    (self.step, self.waited) = (Step::ToPlate, 0);
                }
            }
            Step::ToPlate => {
                if x < lay.plate[0] - 1.0 {
                    hands.walk(1.0);
                    return;
                }
                let since = *self.on_plate.get_or_insert(sight.tick);
                // Watch the gate go up, then make for it.
                if forge.gate_open() && sight.tick >= since + 40 {
                    (self.step, self.waited) = (Step::TryGate, 0);
                }
            }
            Step::TryGate => {
                // Off the plate the gate drops before the hero gets there: stop, and look.
                if forge.gate_open() || x < lay.plate[0] + 30.0 {
                    hands.walk(1.0);
                    return;
                }
                self.waited += 1;
                if self.waited >= 60 {
                    self.step = Step::Back;
                }
            }
            Step::Back => {
                // Back onto the plate, and up goes the gate again.
                if x > lay.plate[0] + 1.0 {
                    hands.walk(-1.0);
                    return;
                }
                let since = *self.back_on_plate.get_or_insert(sight.tick);
                if sight.tick >= since + 60 {
                    self.step = Step::Turn;
                    hands.hold(Verb::Hourglass);
                }
            }
            Step::Turn => {
                // Back to the walk onto the plate: its echo will stand there instead.
                let back_to = self.back_on_plate.unwrap_or(0).saturating_sub(TURN_BACK);
                if sight.tick > back_to {
                    hands.hold(Verb::Hourglass);
                } else {
                    (self.step, self.waited) = (Step::ToGate, 0);
                }
            }
            Step::ToGate => {
                // Stand a moment while the echo walks out ahead.
                self.waited += 1;
                if self.waited < 40 {
                    return;
                }
                let blocked = !forge.gate_open() && x > lay.gate.min[0] - 16.0;
                if !blocked {
                    hands.walk(1.0);
                }
                if x > lay.gate.max[0] + 28.0 {
                    (self.step, self.waited) = (Step::LookBack, 0);
                }
            }
            Step::LookBack => {
                // Turn and look back at the echo holding the plate, then on.
                self.waited += 1;
                if self.waited <= 2 {
                    hands.walk(-1.0);
                } else if self.waited > 100 {
                    (self.step, self.waited) = (Step::OverHole, 0);
                }
            }
            Step::OverHole => {
                // A look down the hole, then over it.
                if x >= lay.hole.min[0] - 36.0 && self.waited < 40 {
                    self.waited += 1;
                    return;
                }
                hands.walk(1.0);
                if hero.on_ground && x >= lay.hole.min[0] - 12.0 && x < lay.hole.min[0] {
                    hands.hold(Verb::Jump);
                }
                if hero.on_ground && x > lay.hole.max[0] + 4.0 {
                    self.step = Step::UnderRoof;
                }
            }
            Step::UnderRoof => {
                // Walk in under the cracked roof, stop to look up at it, walk on.
                if x < lay.cave_in.min[0] - 6.0 {
                    hands.walk(1.0);
                    return;
                }
                let since = *self.looked.get_or_insert(sight.tick);
                if sight.tick >= since + LOOK_UP {
                    hands.walk(1.0);
                }
                if forge.caved() {
                    (self.step, self.waited) = (Step::Buried, 0);
                }
            }
            Step::Buried => {
                // Hurt and buried: try to dig out, give up, then the hourglass.
                self.waited += 1;
                if (60..150).contains(&self.waited) && self.waited % 18 < 2 {
                    hands.hold(Verb::Dig);
                }
                if self.waited >= 300 {
                    self.step = Step::TurnBack;
                    hands.hold(Verb::Hourglass);
                }
            }
            Step::TurnBack => {
                // Back to the middle of the look up at the roof, before it fell.
                let back_to = self.looked.unwrap_or(0) + LOOK_UP / 2;
                if sight.tick > back_to {
                    hands.hold(Verb::Hourglass);
                } else {
                    (self.step, self.waited) = (Step::ToHole, 0);
                }
            }
            Step::ToHole => {
                // A moment's thought, then back to the hole and down it.
                self.waited += 1;
                if self.waited < 75 {
                    return;
                }
                if x > lay.hole.center().x + 2.0 && hero.pos.y <= lay.bridge.min[1] + 1.0 {
                    hands.walk(-1.0);
                } else if hero.pos.y > lay.hole.max[1] + 8.0 && hero.on_ground {
                    (self.step, self.waited) = (Step::Onward, 0);
                }
            }
            Step::Onward => {
                // Landed in the undercroft: a breath, then on and up the steps.
                self.waited += 1;
                if self.waited < 45 {
                    return;
                }
                hands.walk(1.0);
                if hero.hit_wall && hero.on_ground {
                    hands.hold(Verb::Jump);
                }
            }
        }
    }
}
