//! Reads gamepads through `gilrs` and feeds them to `Input` (SPEC.md section 16.1).
//! Compiled only with the `gamepad` feature. Without it, pad buttons and sticks can still
//! be bound to actions and set by hand; nothing reads a real pad.
//!
//! Each pad is its own player's: the first pad to press a button is player 0,
//! the next player 1, and so on up to `MAX_PLAYERS` (`PadPlayers`). A game that names no
//! player still reads every pad as one through `Input`'s merged view.
//!
//! A pad that connects, or is already connected when the game starts, makes the gamepad the
//! device in use (`Input::device`), so that the prompts show its buttons; unplugging the
//! last one gives the prompts back to the keyboard.

use crate::input::{Input, InputDevice, MAX_PLAYERS, PadAxis, PadButton, PadFamily, Rumble};
use gilrs::ff::{BaseEffect, BaseEffectType, Effect, EffectBuilder, Envelope, Repeat, Replay};
use gilrs::{Axis, Button, EventType, Gamepad, GamepadId, Gilrs};

struct Motor {
    strong: Effect,
    weak: Effect,
    strong_gain: f32,
    weak_gain: f32,
}

impl Motor {
    fn new(gilrs: &mut Gilrs, id: GamepadId) -> Option<Motor> {
        if !gilrs.connected_gamepad(id)?.is_ff_supported() {
            return None;
        }
        let make = |kind: BaseEffectType, gilrs: &mut Gilrs| {
            EffectBuilder::new()
                .add_effect(BaseEffect { kind, scheduling: Replay::default(), envelope: Envelope::default() })
                .gamepads(&[id])
                .repeat(Repeat::Infinitely)
                .gain(0.0)
                .finish(gilrs)
                .ok()
        };
        let strong = make(BaseEffectType::Strong { magnitude: u16::MAX }, gilrs)?;
        let weak = make(BaseEffectType::Weak { magnitude: u16::MAX }, gilrs)?;
        Some(Motor { strong, weak, strong_gain: 0.0, weak_gain: 0.0 })
    }

    fn drive(effect: &Effect, current: &mut f32, target: f32) {
        if target > 0.0 {
            if target.to_bits() != (*current).to_bits() {
                let _ = effect.set_gain(target);
            }
            if *current == 0.0 {
                let _ = effect.play();
            }
            *current = target;
        } else if *current > 0.0 {
            let _ = effect.stop();
            let _ = effect.set_gain(0.0);
            *current = 0.0;
        }
    }

    fn set(&mut self, rumble: Rumble) {
        Motor::drive(&self.strong, &mut self.strong_gain, rumble.strong);
        Motor::drive(&self.weak, &mut self.weak_gain, rumble.weak);
    }

    fn stop(&mut self) {
        self.set(Rumble::ZERO);
    }
}

/// A force-feedback motor pair, kept for the pad that a player holds.
#[derive(Default)]
struct MotorSlot {
    /// The pad the motor below belongs to; when the player's pad changes the motor goes.
    id: Option<GamepadId>,
    motor: Option<Motor>,
    ff_probed: bool,
}

/// One thing a pad did, in the engine's terms.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PadEvent {
    Button(PadButton, bool),
    Axis(PadAxis, f32),
}

/// Which pad is which player's (SPEC.md 16.1). A pad is given to the lowest free
/// player when one of its buttons first goes down, or one of its sticks or triggers is
/// first pushed past half way, and keeps that player until it is unplugged. Until then
/// nothing it does reaches the game. A fifth pad, with four players holding one, is not
/// read. Generic over the pad's id so that tests need no pad.
pub(crate) struct PadPlayers<Id> {
    pads: [Option<Id>; MAX_PLAYERS],
}

impl<Id: Copy + PartialEq> Default for PadPlayers<Id> {
    fn default() -> Self {
        PadPlayers { pads: [None; MAX_PLAYERS] }
    }
}

impl<Id: Copy + PartialEq> PadPlayers<Id> {
    /// The player a pad has been given, if any.
    pub(crate) fn player(&self, id: Id) -> Option<usize> {
        self.pads.iter().position(|p| *p == Some(id))
    }

    /// The pad player `player` holds, if any.
    pub(crate) fn pad(&self, player: usize) -> Option<Id> {
        self.pads.get(player).copied().flatten()
    }

    /// Passes one event from pad `id` to its player, first giving the pad a player if the
    /// event claims one. Returns the player the event went to and whether the pad was given
    /// that player by this event; `None` when the event went nowhere.
    pub(crate) fn feed(&mut self, input: &mut Input, id: Id, event: PadEvent) -> Option<(usize, bool)> {
        let (player, new) = match self.player(id) {
            Some(player) => (player, false),
            None => {
                let claims = match event {
                    PadEvent::Button(_, down) => down,
                    PadEvent::Axis(_, value) => value.abs() >= 0.5,
                };
                if !claims {
                    return None;
                }
                let player = self.pads.iter().position(Option::is_none)?;
                self.pads[player] = Some(id);
                (player, true)
            }
        };
        match event {
            PadEvent::Button(b, down) => input.set_player_pad_button(player, b, down),
            PadEvent::Axis(a, value) => input.set_player_pad_axis(player, a, value),
        }
        Some((player, new))
    }

    /// Frees the player pad `id` held, as when it is unplugged, and lets go of that player's
    /// pad (`Input::release_player`): its buttons, sticks, seat and rumble. Other players
    /// are untouched. Returns the player that was freed.
    pub(crate) fn unplug(&mut self, input: &mut Input, id: Id) -> Option<usize> {
        let player = self.player(id)?;
        self.pads[player] = None;
        input.release_player(player);
        Some(player)
    }
}

/// The connection to the system's gamepads. The window loop owns one and calls `poll`
/// once per displayed frame.
pub struct Gamepads {
    /// `None` when the system's gamepad interface could not be opened; the game then runs
    /// without pads.
    gilrs: Option<Gilrs>,
    connected: usize,
    /// Has `poll` run yet? The pads connected before the game began send no `Connected`
    /// event, so the first poll counts them instead.
    polled: bool,
    /// Which pad each player holds.
    players: PadPlayers<GamepadId>,
    /// Each player's force feedback, for the pad in `players`.
    motors: [MotorSlot; MAX_PLAYERS],
}

/// The engine's name for one of `gilrs`'s buttons, if it has one.
pub fn pad_button(button: Button) -> Option<PadButton> {
    Some(match button {
        Button::South => PadButton::South,
        Button::East => PadButton::East,
        Button::North => PadButton::North,
        Button::West => PadButton::West,
        Button::LeftTrigger => PadButton::L1,
        Button::RightTrigger => PadButton::R1,
        Button::LeftTrigger2 => PadButton::L2,
        Button::RightTrigger2 => PadButton::R2,
        Button::Select => PadButton::Select,
        Button::Start => PadButton::Start,
        Button::LeftThumb => PadButton::LeftStick,
        Button::RightThumb => PadButton::RightStick,
        Button::DPadUp => PadButton::DPadUp,
        Button::DPadDown => PadButton::DPadDown,
        Button::DPadLeft => PadButton::DPadLeft,
        Button::DPadRight => PadButton::DPadRight,
        // C, Z, Mode (the logo button) and unknown buttons have no place on the pad the engine describes.
        _ => return None,
    })
}

/// The engine's axis for one of `gilrs`'s, and the amount as the engine counts it:
/// `gilrs` has up as positive on a stick, the engine has down, as on the screen.
pub fn pad_axis(axis: Axis, value: f32) -> Option<(PadAxis, f32)> {
    Some(match axis {
        Axis::LeftStickX => (PadAxis::LeftX, value),
        Axis::LeftStickY => (PadAxis::LeftY, -value),
        Axis::RightStickX => (PadAxis::RightX, value),
        Axis::RightStickY => (PadAxis::RightY, -value),
        // Some pads report their triggers as axes.
        Axis::LeftZ => (PadAxis::LeftTrigger, value.abs()),
        Axis::RightZ => (PadAxis::RightTrigger, value.abs()),
        // The d-pad arrives as buttons: `gilrs` turns its axes into button events.
        _ => return None,
    })
}

/// Classifies one `gilrs` gamepad into its physical button family from vendor ID and name
/// metadata, falling back to `os_name()` when `name()` is generic.
pub fn pad_family(pad: Gamepad<'_>) -> PadFamily {
    let primary = PadFamily::classify(pad.vendor_id(), pad.name());
    if primary == PadFamily::Generic {
        PadFamily::classify(pad.vendor_id(), pad.os_name())
    } else {
        primary
    }
}

impl Default for Gamepads {
    fn default() -> Self {
        Gamepads::new()
    }
}

impl Gamepads {
    /// Opens the system's gamepad interface. Never fails: on a system without one, or
    /// where it cannot be opened, the result reads no pads and says why once.
    pub fn new() -> Gamepads {
        let gilrs = match Gilrs::new() {
            Ok(gilrs) => Some(gilrs),
            // A platform `gilrs` does not support still gives an object that reports no pads.
            Err(gilrs::Error::NotImplemented(gilrs)) => Some(gilrs),
            Err(e) => {
                eprintln!("voidlith: gamepads are off: {e}");
                None
            }
        };
        let connected = gilrs.as_ref().map_or(0, |g| g.gamepads().count());
        Gamepads {
            gilrs,
            connected,
            polled: false,
            players: PadPlayers::default(),
            motors: std::array::from_fn(|_| MotorSlot::default()),
        }
    }

    /// The player a connected pad has been given, if any (SPEC.md 16.1).
    pub fn player_of(&self, id: GamepadId) -> Option<usize> {
        self.players.player(id)
    }

    /// Drives each player's pad from `Input::rumble_state`. Silently does nothing for
    /// players without a pad or whose pad does not support rumble.
    pub fn sync_rumble(&mut self, input: &Input) {
        let Some(gilrs) = &mut self.gilrs else { return };
        for (player, slot) in self.motors.iter_mut().enumerate() {
            let pad = self.players.pad(player);
            if slot.id != pad {
                if let Some(motor) = &mut slot.motor {
                    motor.stop();
                }
                *slot = MotorSlot { id: pad, motor: None, ff_probed: false };
            }
            let Some(id) = pad else { continue };
            let rumble = input.rumble_state(player);
            if rumble.is_zero() {
                if let Some(motor) = &mut slot.motor {
                    motor.stop();
                }
                continue;
            }
            if slot.motor.is_none() && !slot.ff_probed {
                slot.ff_probed = true;
                slot.motor = Motor::new(gilrs, id);
            }
            if let Some(motor) = &mut slot.motor {
                motor.set(rumble);
            }
        }
    }

    /// Immediately stops force feedback on every connected pad.
    pub fn stop_rumble(&mut self) {
        for slot in &mut self.motors {
            if let Some(motor) = &mut slot.motor {
                motor.stop();
            }
        }
    }

    /// How many pads are connected.
    pub fn connected(&self) -> usize {
        self.connected
    }

    /// Passes on everything the pads did since the last call, each pad to its own player.
    /// The dead zone of the sticks is `gilrs`'s default.
    pub fn poll(&mut self, input: &mut Input) {
        let Some(gilrs) = &mut self.gilrs else { return };
        if !self.polled {
            self.polled = true;
            if self.connected > 0 {
                input.set_device(InputDevice::Gamepad);
                // Until a pad is pressed, the prompts show the first connected pad's buttons.
                if let Some((_, pad)) = gilrs.gamepads().next() {
                    input.set_pad_family(0, pad_family(pad));
                }
            }
        }
        while let Some(event) = gilrs.next_event() {
            let id = event.id;
            let pad_event = match event.event {
                EventType::ButtonPressed(button, _) => pad_button(button).map(|b| PadEvent::Button(b, true)),
                EventType::ButtonReleased(button, _) => pad_button(button).map(|b| PadEvent::Button(b, false)),
                // How far a trigger is pulled, for pads that report triggers as buttons with an amount.
                EventType::ButtonChanged(Button::LeftTrigger2, value, _) => Some(PadEvent::Axis(PadAxis::LeftTrigger, value)),
                EventType::ButtonChanged(Button::RightTrigger2, value, _) => Some(PadEvent::Axis(PadAxis::RightTrigger, value)),
                EventType::AxisChanged(axis, value, _) => pad_axis(axis, value).map(|(a, amount)| PadEvent::Axis(a, amount)),
                EventType::Connected => {
                    self.connected += 1;
                    if self.players.pad(0).is_none() {
                        input.set_pad_family(0, pad_family(gilrs.gamepad(id)));
                    }
                    input.set_device(InputDevice::Gamepad);
                    None
                }
                EventType::Disconnected => {
                    self.connected = self.connected.saturating_sub(1);
                    // An unplugged pad sends no releases: without this its held buttons would stay held.
                    self.players.unplug(input, id);
                    if self.connected == 0 {
                        input.set_device(InputDevice::Keyboard);
                    }
                    None
                }
                _ => None,
            };
            if let Some(pad_event) = pad_event
                && let Some((player, true)) = self.players.feed(input, id, pad_event)
            {
                input.set_pad_family(player, pad_family(gilrs.gamepad(id)));
            }
        }
    }
}

impl Drop for Gamepads {
    fn drop(&mut self) {
        self.stop_rumble();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buttons_and_axes_are_named_as_the_engine_names_them() {
        assert_eq!(pad_button(Button::South), Some(PadButton::South));
        assert_eq!(pad_button(Button::LeftTrigger), Some(PadButton::L1));
        assert_eq!(pad_button(Button::RightTrigger2), Some(PadButton::R2));
        assert_eq!(pad_button(Button::DPadLeft), Some(PadButton::DPadLeft));
        assert_eq!(pad_button(Button::Mode), None);
        assert_eq!(pad_button(Button::Unknown), None);
        // Up on a stick is negative, as on the screen; sideways is unchanged.
        assert_eq!(pad_axis(Axis::LeftStickY, 1.0), Some((PadAxis::LeftY, -1.0)));
        assert_eq!(pad_axis(Axis::RightStickX, 0.5), Some((PadAxis::RightX, 0.5)));
        assert_eq!(pad_axis(Axis::LeftZ, -0.75), Some((PadAxis::LeftTrigger, 0.75)));
        assert_eq!(pad_axis(Axis::DPadX, 1.0), None);
    }

    #[test]
    fn opening_and_polling_work_with_no_pad_to_read() {
        // Whatever this machine has plugged in, or no gamepad interface at all: no panic,
        // and with nothing pressed nothing is reported.
        let mut pads = Gamepads::new();
        let mut input = Input::default();
        pads.poll(&mut input);
        pads.poll(&mut input);
        let _ = pads.connected();
    }

    #[test]
    fn rumble_sync_and_stop_are_silent_no_ops_without_an_ff_pad() {
        let mut pads = Gamepads::new();
        let mut input = Input::default();
        input.rumble(0, 0.8, 0.4, 3);
        input.rumble(1, 0.2, 0.9, 2);
        pads.sync_rumble(&input);
        pads.stop_rumble();
        input.stop_rumble();
        pads.sync_rumble(&input);
    }
}

#[cfg(test)]
mod pad_player_tests {
    use super::*;

    const A: u32 = 10;
    const B: u32 = 20;

    fn tick(input: &mut Input) {
        input.begin_tick();
    }

    #[test]
    fn each_pad_takes_the_next_free_player_on_its_first_press() {
        let mut pads = PadPlayers::<u32>::default();
        let mut input = Input::default();
        input.bind("jump", [PadButton::South]);
        // A stick nudged less than half way claims nothing and reaches no one.
        assert_eq!(pads.feed(&mut input, B, PadEvent::Axis(PadAxis::LeftX, 0.3)), None);
        assert_eq!(pads.feed(&mut input, B, PadEvent::Button(PadButton::South, false)), None);
        assert_eq!(pads.feed(&mut input, A, PadEvent::Button(PadButton::South, true)), Some((0, true)));
        assert_eq!(pads.feed(&mut input, B, PadEvent::Button(PadButton::East, true)), Some((1, true)));
        assert_eq!(pads.feed(&mut input, A, PadEvent::Button(PadButton::South, false)), Some((0, false)));
        assert_eq!(pads.player(A), Some(0));
        assert_eq!(pads.player(B), Some(1));
        tick(&mut input);
        assert!(input.player(0).pressed("jump"));
        assert!(!input.player(1).pressed("jump"));
        assert!(input.player(1).pad_pressed(PadButton::East));
        assert!(!input.player(0).pad_pressed(PadButton::East));
        assert!(input.player(0).joined() && input.player(1).joined());
        // The merged view still sees both pads.
        assert!(input.pressed("jump") && input.pad_pressed(PadButton::East));
    }

    #[test]
    fn a_stick_past_half_way_claims_a_player_but_seats_no_one() {
        let mut pads = PadPlayers::<u32>::default();
        let mut input = Input::default();
        assert_eq!(pads.feed(&mut input, A, PadEvent::Axis(PadAxis::LeftX, -0.8)), Some((0, true)));
        tick(&mut input);
        assert_eq!(input.player(0).pad_axis(PadAxis::LeftX), -0.8);
        assert!(!input.player(0).seated());
    }

    #[test]
    fn unplugging_a_pad_frees_its_player_alone() {
        let mut pads = PadPlayers::<u32>::default();
        let mut input = Input::default();
        pads.feed(&mut input, A, PadEvent::Button(PadButton::South, true));
        pads.feed(&mut input, B, PadEvent::Button(PadButton::South, true));
        pads.feed(&mut input, B, PadEvent::Axis(PadAxis::LeftY, 1.0));
        tick(&mut input);
        assert_eq!(pads.unplug(&mut input, A), Some(0));
        assert_eq!(pads.unplug(&mut input, A), None);
        tick(&mut input);
        assert!(input.player(0).left() && !input.player(0).pad_down(PadButton::South));
        assert!(input.player(1).seated() && input.player(1).pad_down(PadButton::South));
        assert_eq!(input.player(1).pad_axis(PadAxis::LeftY), 1.0);
        // A new pad takes the freed seat, the lowest free one.
        let c = 30;
        assert_eq!(pads.feed(&mut input, c, PadEvent::Button(PadButton::North, true)), Some((0, true)));
    }

    #[test]
    fn a_fifth_pad_is_not_read() {
        let mut pads = PadPlayers::<u32>::default();
        let mut input = Input::default();
        for id in 0..MAX_PLAYERS as u32 {
            assert_eq!(pads.feed(&mut input, id, PadEvent::Button(PadButton::South, true)), Some((id as usize, true)));
        }
        assert_eq!(pads.feed(&mut input, 99, PadEvent::Button(PadButton::North, true)), None);
        tick(&mut input);
        assert!(!input.pad_pressed(PadButton::North));
    }
}
