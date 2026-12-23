//! Material sound (SPEC.md section 16.5): the material simulation heard
//! from where it happens. Fire crackles, water babbles and acid fizzes as loops whose
//! volume follows how much of it there is; sand that lands, a pixel that catches fire,
//! water that boils, ice that forms and a blast are brief sounds, each a little higher or
//! lower than the last. An actor that crosses a liquid surface (`Splash`) is one more brief
//! sound, louder the faster it crosses, in a slot of its own because it is not an event of the
//! terrain.
//!
//! It runs on the game thread, once a tick, after the materials have stepped: it reads
//! `Terrain::events()` (SPEC 13.3) and plays sounds with a place (SPEC 16.3), so that
//! distance, side, walls and time bubbles apply to them as to any. Until a game gives it
//! sounds (`ctx.audio.materials = MaterialSounds::made()`) it does nothing.

use super::output::AudioTransport;
use super::spatial::{Hearing, SpatialAudio};
use super::{Bus, Command, Fade, Noise, Play, Sound, VoiceId, looped};
#[cfg(feature = "sim-actors")]
use crate::actors::{MAX_SPLASHES, Splash};
use crate::world::events::{EventGroup, MAX_EVENT_GROUPS, MaterialEvent, MaterialEvents};
use crate::world::materials::Material;
use glam::Vec2;
use std::sync::OnceLock;

/// The most voices of the mixer's 64 that material sounds use at once, loops and brief
/// sounds together, counting a voice until the mixer reports it ended.
pub const MATERIAL_VOICES: usize = 16;

/// The most loops of one lasting kind: the groups nearest the listener.
pub const LOOPS_A_KIND: usize = 2;

/// The sound of one kind of event, and how it is played.
#[derive(Clone, Debug)]
pub struct MaterialSound {
    pub sound: Sound,
    /// The volume when `full` pixels or more of the kind are counted in a group in a tick.
    pub volume: f32,
    /// How many pixels in a group give the whole volume. Fewer give `volume` times the
    /// square root of their share, so that a little is heard and a lot is not deafening.
    pub full: u32,
    /// A group of fewer pixels than this is not heard: a pixel of water that slips along a
    /// still pool is not a stream.
    pub least: u32,
    /// For a kind that happens once: the fewest ticks between two of its sounds, so that
    /// sand pouring for a second patters rather than buzzes. At 0 every group plays in
    /// every tick it happens. A lasting kind is a loop and does not use it.
    pub gap: u32,
}

/// The sound of an actor crossing a liquid surface, and how it is played. Its loudness
/// follows the speed of the crossing, where the other kinds follow a count of pixels.
#[derive(Clone, Debug)]
pub struct SplashSound {
    pub sound: Sound,
    /// The volume at `full` speed or more.
    pub volume: f32,
    /// The speed, in pixels a tick, that gives the whole volume. Slower gives `volume` times
    /// the square root of the share of it, as with the other kinds.
    pub full: f32,
    /// A crossing slower than this is not heard: an actor that drifts over a surface, or
    /// that was spawned in the liquid at rest, splashes nothing.
    pub least: f32,
    /// The fewest ticks between two splash sounds, so that a crowd that wades in is one
    /// splash and not a buzz. At 0 every splash plays, up to the voice budget.
    pub gap: u32,
}

/// Which sound of the table: a kind's for every material, or a kind's for one material.
/// `MaterialEvent::Flowed.into()` and `(MaterialEvent::Flowed, Material::Lava).into()`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Of {
    pub kind: MaterialEvent,
    pub material: Option<Material>,
}

impl From<MaterialEvent> for Of {
    fn from(kind: MaterialEvent) -> Of {
        Of { kind, material: None }
    }
}

impl From<(MaterialEvent, Material)> for Of {
    fn from((kind, material): (MaterialEvent, Material)) -> Of {
        Of { kind, material: Some(material) }
    }
}

#[derive(Clone, Debug)]
struct Slot<S> {
    sound: S,
    made: bool,
}

#[derive(Clone, Debug)]
struct PerMaterial<S> {
    any: Option<Slot<S>>,
    own: Vec<(Material, Slot<S>)>,
}

impl<S> Default for PerMaterial<S> {
    fn default() -> PerMaterial<S> {
        PerMaterial { any: None, own: Vec::new() }
    }
}

impl<S> PerMaterial<S> {
    fn drop_made_own(&mut self) {
        self.own.retain(|(_, slot)| !slot.made);
    }

    fn put(&mut self, material: Option<Material>, sound: S, made: bool) {
        let slot = Slot { sound, made };
        match material {
            None => {
                self.drop_made_own();
                self.any = Some(slot);
            }
            Some(m) => match self.own.iter_mut().find(|(own, _)| *own == m) {
                Some(entry) => entry.1 = slot,
                None => self.own.push((m, slot)),
            },
        }
    }

    fn take(&mut self, material: Option<Material>) {
        match material {
            None => {
                self.drop_made_own();
                self.any = None;
            }
            Some(m) => self.own.retain(|(own, _)| *own != m),
        }
    }

    fn at(&self, material: Option<Material>) -> Option<&S> {
        match material {
            None => self.any.as_ref().map(|slot| &slot.sound),
            Some(m) => self.own.iter().find(|(own, _)| *own == m).map(|(_, slot)| &slot.sound),
        }
    }

    fn claim_mut(&mut self, material: Option<Material>) -> Option<&mut S> {
        let slot = match material {
            None => {
                self.drop_made_own();
                self.any.as_mut()
            }
            Some(m) => self.own.iter_mut().find(|(own, _)| *own == m).map(|(_, slot)| slot),
        }?;
        slot.made = false;
        Some(&mut slot.sound)
    }

    fn pick(&self, material: Material) -> Option<(Option<Material>, &S)> {
        match self.at(Some(material)) {
            Some(own) => Some((Some(material), own)),
            None => self.at(None).map(|any| (None, any)),
        }
    }

    fn is_empty(&self) -> bool {
        self.any.is_none() && self.own.is_empty()
    }

    fn strip_made(&mut self) {
        if self.any.as_ref().is_some_and(|slot| slot.made) {
            self.any = None;
        }
        self.drop_made_own();
    }

    fn game_set_any(&self) -> bool {
        self.any.as_ref().is_some_and(|slot| !slot.made)
    }

    fn fill_made(&mut self, made: &PerMaterial<S>)
    where
        S: Clone,
    {
        if self.any.is_none() {
            self.any = made.any.as_ref().map(|slot| Slot { sound: slot.sound.clone(), made: true });
        }
        if self.game_set_any() {
            return;
        }
        for (material, slot) in &made.own {
            if self.at(Some(*material)).is_none() {
                self.own.push((*material, Slot { sound: slot.sound.clone(), made: true }));
            }
        }
    }
}

/// What the materials sound like: `ctx.audio.materials`. Every sound is `None` by default,
/// and then nothing is played and nothing is looked at.
#[derive(Clone, Debug)]
pub struct MaterialSounds {
    events: [PerMaterial<MaterialSound>; MaterialEvent::COUNT],
    splash: PerMaterial<SplashSound>,
    /// How far the pitch of each sound may be from its own, either way: 0.08 is up to 8%
    /// higher or lower, chosen afresh for each brief sound and each loop as it starts.
    pub pitch_spread: f32,
}

impl Default for MaterialSounds {
    fn default() -> MaterialSounds {
        MaterialSounds { events: Default::default(), splash: PerMaterial::default(), pitch_spread: 0.08 }
    }
}

fn engine_numbers(kind: MaterialEvent) -> (f32, u32, u32, u32) {
    match kind {
        MaterialEvent::CaughtFire => (0.6, 24, 1, 6),
        MaterialEvent::Burning => (0.5, 160, 4, 0),
        MaterialEvent::Flowed => (0.4, 200, 12, 0),
        MaterialEvent::Landed => (0.35, 24, 1, 4),
        MaterialEvent::Boiled => (0.5, 16, 1, 5),
        MaterialEvent::Froze => (0.4, 16, 1, 6),
        MaterialEvent::Dissolved => (0.4, 40, 2, 0),
        MaterialEvent::Blast => (0.8, 4, 1, 8),
    }
}

impl MaterialSounds {
    fn sound_of(kind: MaterialEvent, sound: Sound) -> MaterialSound {
        let (volume, full, least, gap) = engine_numbers(kind);
        MaterialSound { sound, volume, full, least, gap }
    }

    fn splash_of(sound: Sound) -> SplashSound {
        SplashSound { sound, volume: 0.5, full: 4.0, least: 0.25, gap: 2 }
    }

    /// Gives a kind a sound, or a kind on one material its own, with the volume, the full
    /// and least counts and the gap the engine takes for that kind; `get_mut` changes them.
    /// A group plays its material's own sound when it has one, and the kind's otherwise.
    /// `set`, `remove` and `get_mut` of a kind take away the made sounds of its materials.
    pub fn set(&mut self, of: impl Into<Of>, sound: Sound) {
        let of = of.into();
        self.events[of.kind as usize].put(of.material, Self::sound_of(of.kind, sound), false);
    }

    /// `set`, for building: `MaterialSounds::default().with(MaterialEvent::Burning, crackle)`.
    pub fn with(mut self, of: impl Into<Of>, sound: Sound) -> MaterialSounds {
        self.set(of, sound);
        self
    }

    /// Takes a sound away: a kind on a material falls back to the kind's sound, and the kind's
    /// own is silent from the next tick.
    pub fn remove(&mut self, of: impl Into<Of>) {
        let of = of.into();
        self.events[of.kind as usize].take(of.material);
    }

    /// The sound at exactly this key, with no fallback.
    pub fn get(&self, of: impl Into<Of>) -> Option<&MaterialSound> {
        let of = of.into();
        self.events[of.kind as usize].at(of.material)
    }

    /// The sound at exactly this key, to change; it is the game's own from then on, so
    /// `set_made` leaves it alone.
    pub fn get_mut(&mut self, of: impl Into<Of>) -> Option<&mut MaterialSound> {
        let of = of.into();
        self.events[of.kind as usize].claim_mut(of.material)
    }

    /// What a group of `kind` that was mostly `material` plays: the material's own sound, else
    /// the kind's.
    pub fn heard_as(&self, kind: MaterialEvent, material: Material) -> Option<&MaterialSound> {
        self.events[kind as usize].pick(material).map(|(_, sound)| sound)
    }

    /// Gives every `Splash` a sound, with the engine's numbers for it; `splash_mut` changes
    /// them. A liquid with a sound of its own (`set_splash_in`) plays that instead.
    /// `set_splash`, `remove_splash` and `splash_mut` take away the made splash of a liquid.
    pub fn set_splash(&mut self, sound: Sound) {
        self.splash.put(None, Self::splash_of(sound), false);
    }

    /// `set_splash`, for building.
    pub fn with_splash(mut self, sound: Sound) -> MaterialSounds {
        self.set_splash(sound);
        self
    }

    /// Takes the splash sound away.
    pub fn remove_splash(&mut self) {
        self.splash.take(None);
    }

    pub fn splash(&self) -> Option<&SplashSound> {
        self.splash.at(None)
    }

    pub fn splash_mut(&mut self) -> Option<&mut SplashSound> {
        self.splash.claim_mut(None)
    }

    /// Gives a splash in `liquid` a sound of its own.
    pub fn set_splash_in(&mut self, liquid: Material, sound: Sound) {
        self.splash.put(Some(liquid), Self::splash_of(sound), false);
    }

    /// `set_splash_in`, for building.
    pub fn with_splash_in(mut self, liquid: Material, sound: Sound) -> MaterialSounds {
        self.set_splash_in(liquid, sound);
        self
    }

    /// Takes the sound of splashes in `liquid` away: they play the splash sound for any liquid.
    pub fn remove_splash_in(&mut self, liquid: Material) {
        self.splash.take(Some(liquid));
    }

    /// The splash sound of exactly this liquid, with no fallback.
    pub fn splash_in(&self, liquid: Material) -> Option<&SplashSound> {
        self.splash.at(Some(liquid))
    }

    pub fn splash_in_mut(&mut self, liquid: Material) -> Option<&mut SplashSound> {
        self.splash.claim_mut(Some(liquid))
    }

    /// What a splash in `liquid` plays: the liquid's own sound, else the one for any liquid.
    pub fn splash_heard_as(&self, liquid: Material) -> Option<&SplashSound> {
        self.splash.pick(liquid).map(|(_, sound)| sound)
    }

    fn any(&self) -> bool {
        !self.splash.is_empty() || self.events.iter().any(|per| !per.is_empty())
    }

    /// Turns the engine's made sounds (`made()`) on or off. On gives every key of the made set
    /// that has no sound the engine's, marked as made, and leaves a key the game set or changed
    /// (`get_mut`, `splash_mut`) alone, and a material's made sound stays out of a kind whose
    /// sound the game set or changed. Off takes away every sound marked as made, and leaves the
    /// game's own. Doing either twice changes nothing more.
    pub fn set_made(&mut self, on: bool) {
        if !on {
            self.events.iter_mut().for_each(PerMaterial::strip_made);
            self.splash.strip_made();
            return;
        }
        let made = MaterialSounds::engine_set();
        for (mine, made) in self.events.iter_mut().zip(&made.events) {
            mine.fill_made(made);
        }
        self.splash.fill_made(&made.splash);
    }

    /// Material sounds made by the engine from noise, so that a game has some without
    /// files, the same every time: loops of fire, running water, flowing lava and acid, and
    /// brief sounds for landing, catching fire, boiling, freezing, a blast and a splash, with
    /// a heavier one for a splash in lava. About 890 KB of samples at 22,050 frames a second,
    /// made the first time they are asked for and shared by every table that has them after.
    /// The sounds are marked as made: `set_made(false)` takes them away.
    pub fn made() -> MaterialSounds {
        let mut sounds = MaterialSounds::default();
        sounds.set_made(true);
        sounds
    }

    fn engine_set() -> &'static MaterialSounds {
        static MADE: OnceLock<MaterialSounds> = OnceLock::new();
        MADE.get_or_init(MaterialSounds::make_engine_set)
    }

    fn make_engine_set() -> MaterialSounds {
        const RATE: u32 = 22_050;
        let r = RATE as usize;
        let sound = |samples: Vec<f32>| Sound::from_samples(RATE, 1, samples).expect("made sound");
        let mut made = MaterialSounds::default()
            .with(MaterialEvent::Burning, sound(looped(r * 2, 0x1b87_3593, crackle())))
            .with(MaterialEvent::Flowed, sound(looped(r * 2, 0xcc9e_2d51, babble(RATE as f32))))
            .with(MaterialEvent::Dissolved, sound(looped(r * 3 / 2, 0xe654_6b64, fizz())))
            .with(MaterialEvent::Landed, sound(once(r / 16, RATE, 0x5bd1_e995, landing)))
            .with(MaterialEvent::CaughtFire, sound(once(r * 2 / 5, RATE, 0x27d4_eb2f, whoomp())))
            .with(MaterialEvent::Boiled, sound(once(r / 4, RATE, 0x1656_67b1, sizzle())))
            .with(MaterialEvent::Froze, sound(once(r * 3 / 10, RATE, 0x85eb_ca77, ping)))
            .with(MaterialEvent::Blast, sound(once(r, RATE, 0xc2b2_ae3d, boom())))
            .with_splash(sound(once(r * 3 / 10, RATE, 0x9e37_79b9, splash())))
            .with((MaterialEvent::Flowed, Material::Lava), sound(looped(r * 2, 0x7f4a_7c15, glug(RATE as f32))))
            .with_splash_in(Material::Lava, sound(once(r / 2, RATE, 0x2545_f491, heavy_splash())));
        if let Some(lava) = made.get_mut((MaterialEvent::Flowed, Material::Lava)) {
            (lava.volume, lava.full, lava.least) = (0.45, 60, 3);
        }
        made
    }
}

/// `frames` samples of a sound that plays once, made by `make` from the noise and the
/// time in seconds, kept between -1 and 1.
fn once(frames: usize, rate: u32, seed: u32, mut make: impl FnMut(&mut Noise, f32) -> f32) -> Vec<f32> {
    let mut noise = Noise(seed);
    (0..frames).map(|i| make(&mut noise, i as f32 / rate as f32).clamp(-1.0, 1.0)).collect()
}

/// Fire: a low roar with pops on it.
fn crackle() -> impl FnMut(&mut Noise) -> f32 {
    let (mut low, mut pop) = (0.0f32, 0.0f32);
    move |n| {
        low += 0.03 * (n.next() - low);
        pop = if n.next() > 0.996 { 0.7 * n.next().signum() } else { pop * -0.82 };
        low * 1.6 + pop * 0.6
    }
}

/// Running water: a band of noise that gurgles, and bubbles that rise in pitch.
fn babble(rate: f32) -> impl FnMut(&mut Noise) -> f32 {
    let (mut low, mut lower, mut gurgle) = (0.0f32, 0.0f32, 0.5f32);
    let (mut phase, mut hz, mut bubble) = (0.0f32, 0.0f32, 0.0f32);
    move |n| {
        low += 0.2 * (n.next() - low);
        lower += 0.02 * (low - lower);
        gurgle = (gurgle + 0.002 * n.next()).clamp(0.2, 1.0);
        if bubble < 0.01 && n.next() > 0.9994 {
            (hz, bubble) = (300.0 + 300.0 * (n.next() + 1.0), 0.5);
        }
        hz *= 1.0002;
        bubble *= 0.9992;
        phase = (phase + hz / rate).fract();
        (low - lower) * gurgle * 1.4 + (phase * std::f32::consts::TAU).sin() * bubble * 0.4
    }
}

/// Acid: a high hiss with tiny crackles.
fn fizz() -> impl FnMut(&mut Noise) -> f32 {
    let (mut last, mut tick) = (0.0f32, 0.0f32);
    move |n| {
        let white = n.next();
        let hiss = (white - last) * 0.12;
        last = white;
        tick = if n.next() > 0.99 { 0.35 * n.next() } else { tick * 0.6 };
        hiss + tick
    }
}

/// A grain landing: a soft tick.
fn landing(n: &mut Noise, t: f32) -> f32 {
    n.next() * (-t / 0.008).exp() * 0.8
}

/// Catching fire: a dull whoomp that swells and dies away.
fn whoomp() -> impl FnMut(&mut Noise, f32) -> f32 {
    let mut low = 0.0f32;
    move |n, t| {
        low += 0.05 * (n.next() - low);
        low * 6.0 * (1.0 - (-t / 0.03).exp()) * (-t / 0.12).exp()
    }
}

/// Boiling: a pop and a short sizzle.
fn sizzle() -> impl FnMut(&mut Noise, f32) -> f32 {
    let mut last = 0.0f32;
    move |n, t| {
        let white = n.next();
        let hiss = (white - last) * 0.3 * (-t / 0.08).exp();
        last = white;
        hiss + white * 0.5 * (-t / 0.004).exp()
    }
}

/// Freezing: a crack and two high rings.
fn ping(n: &mut Noise, t: f32) -> f32 {
    let tau = std::f32::consts::TAU;
    (tau * 2400.0 * t).sin() * (-t / 0.05).exp() * 0.3 + (tau * 3700.0 * t).sin() * (-t / 0.03).exp() * 0.2 + n.next() * (-t / 0.004).exp() * 0.4
}

/// A splash: a slap of noise and a burble of low water that dies away.
fn splash() -> impl FnMut(&mut Noise, f32) -> f32 {
    let (mut low, mut band) = (0.0f32, 0.0f32);
    move |n, t| {
        let white = n.next();
        low += 0.15 * (white - low);
        band += 0.02 * (low - band);
        white * 0.5 * (-t / 0.006).exp() + (low - band) * 3.0 * (1.0 - (-t / 0.01).exp()) * (-t / 0.09).exp()
    }
}

fn glug(rate: f32) -> impl FnMut(&mut Noise) -> f32 {
    let (mut low, mut lower, mut rumble) = (0.0f32, 0.0f32, 0.0f32);
    let (mut phase, mut hz, mut bubble) = (0.0f32, 0.0f32, 0.0f32);
    move |n| {
        low += 0.03 * (n.next() - low);
        lower += 0.004 * (low - lower);
        rumble = (rumble + 0.001 * n.next()).clamp(0.3, 1.0);
        if bubble < 0.01 && n.next() > 0.9997 {
            (hz, bubble) = (60.0 + 50.0 * (n.next() + 1.0), 0.9);
        }
        hz *= 1.00008;
        bubble *= 0.9996;
        phase = (phase + hz / rate).fract();
        (low - lower) * rumble * 5.0 + (phase * std::f32::consts::TAU).sin() * bubble * 0.5
    }
}

fn heavy_splash() -> impl FnMut(&mut Noise, f32) -> f32 {
    let (mut low, mut band) = (0.0f32, 0.0f32);
    move |n, t| {
        let white = n.next();
        low += 0.04 * (white - low);
        band += 0.006 * (low - band);
        low * 2.0 * (-t / 0.015).exp() + (low - band) * 6.0 * (1.0 - (-t / 0.03).exp()) * (-t / 0.2).exp()
    }
}

/// A blast: a crack and a rumble that dies away.
fn boom() -> impl FnMut(&mut Noise, f32) -> f32 {
    let mut brown = 0.0f32;
    move |n, t| {
        brown = (brown + 0.1 * n.next()) * 0.993;
        n.next() * (-t / 0.03).exp() * 0.8 + brown * 0.8 * (1.0 - (-t / 0.01).exp()) * (-t / 0.25).exp()
    }
}

/// How fast a loop's volume may fall in a tick: a fire that goes out fades over a quarter of
/// a second, and a count that flickers from tick to tick does not.
const RELEASE: f32 = 0.04;
/// How far a group may have moved since the last tick and still be heard by the same loop.
const SAME_GROUP: f32 = 64.0;
/// With both loops of a kind taken, how many ticks in a row a group must come to play another
/// sound than its loop's before its loop changes to it: a quarter of a second at 60 ticks a second.
const CHANGE_AFTER: u32 = 15;
/// A brief sound heard at less than this, after distance, is not played.
const INAUDIBLE: f32 = 0.002;

/// One loop of a lasting kind.
#[derive(Copy, Clone, Default)]
struct Loop {
    id: Option<VoiceId>,
    pos: Vec2,
    /// The volume the sound was last given, before distance and walls.
    level: f32,
    own: Option<Material>,
    ticks_wanting_other: u32,
}

/// Encapsulated controller for material loops, brief event sounds, splash sounds, and the
/// `MATERIAL_VOICES` voice budget.
pub(super) struct MaterialAudio {
    loops: [[Loop; LOOPS_A_KIND]; MaterialEvent::COUNT],
    /// Every voice the material sounds started that the mixer has not yet reported ended.
    alive: [Option<VoiceId>; MATERIAL_VOICES],
    /// For each kind, the ticks since its last brief sound.
    since: [u32; MaterialEvent::COUNT],
    /// The same for the splash sound.
    #[cfg_attr(not(feature = "sim-actors"), allow(dead_code))]
    splash_since: u32,
    /// The pitch changes. Sound is not the game's state, so they do not come from the
    /// game's generator, and a replay draws the same numbers there with or without sound.
    noise: Noise,
}

impl Default for MaterialAudio {
    fn default() -> MaterialAudio {
        MaterialAudio { loops: Default::default(), alive: [None; MATERIAL_VOICES], since: [u32::MAX; MaterialEvent::COUNT], splash_since: u32::MAX, noise: Noise(0x6a09_e667) }
    }
}

impl MaterialAudio {
    /// The mixer reports a voice ended (or an unsent `play_at` was discarded before reaching
    /// the mixer): its place in the budget is free, and a loop it was is gone.
    pub(super) fn on_retired(&mut self, id: VoiceId) {
        for slot in self.alive.iter_mut().filter(|a| **a == Some(id)) {
            *slot = None;
        }
        for lp in self.loops.iter_mut().flatten().filter(|l| l.id == Some(id)) {
            *lp = Loop::default();
        }
    }

    /// A voice that already reached the mixer was asked to stop or fade out: detach any loop
    /// handle so the next tick can start a fresh loop while `alive` stays occupied until the
    /// mixer reports `Retired`.
    pub(super) fn on_stopped(&mut self, id: VoiceId) {
        for lp in self.loops.iter_mut().flatten().filter(|l| l.id == Some(id)) {
            *lp = Loop::default();
        }
    }

    pub(super) fn on_stop_bus(&mut self, bus: Bus) {
        if bus == Bus::Effects {
            self.loops = Default::default();
        }
    }

    pub(super) fn on_stop_all(&mut self) {
        self.loops = Default::default();
    }

    pub(super) fn voices(&self) -> usize {
        self.alive.iter().flatten().count()
    }

    fn free(&self) -> bool {
        self.alive.contains(&None)
    }

    /// Counts a voice just started. The caller has checked `free`.
    fn take(&mut self, id: VoiceId) {
        if let Some(slot) = self.alive.iter_mut().find(|a| a.is_none()) {
            *slot = Some(id);
        }
    }

    fn pitch(&mut self, spread: f32) -> f32 {
        1.0 + spread * self.noise.next()
    }

    fn start_placed(&mut self, play: Play, pos: Vec2, spatial: &mut SpatialAudio, transport: &mut AudioTransport) -> VoiceId {
        let id = transport.alloc_id();
        spatial.play_at(id, play, pos);
        self.take(id);
        id
    }

    fn fade_out_loop(&mut self, id: VoiceId, spatial: &mut SpatialAudio, transport: &mut AudioTransport) {
        if spatial.forget_unsent(id) {
            self.on_retired(id);
        } else {
            transport.send(Command::FadeOut { id, seconds: 0.05, curve: Fade::Linear });
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn hear_materials(
        &mut self,
        sounds: &MaterialSounds,
        hearing: Hearing,
        events: Option<&MaterialEvents>,
        #[cfg(feature = "sim-actors")] splashes: &[Splash],
        spatial: &mut SpatialAudio,
        transport: &mut AudioTransport,
    ) {
        if !transport.connected() || !sounds.any() {
            if self.loops.iter().flatten().any(|l| l.id.is_some()) {
                for kind in MaterialEvent::ALL {
                    self.end_loops(kind, spatial, transport);
                }
            }
            return;
        }
        let spread = sounds.pitch_spread.clamp(0.0, 0.5);
        for kind in MaterialEvent::ALL {
            let k = kind as usize;
            self.since[k] = self.since[k].saturating_add(1);
            if sounds.events[k].is_empty() {
                self.end_loops(kind, spatial, transport);
                continue;
            }
            let groups = events.map_or(&[][..], |e| e.groups(kind));
            let picked: [Option<(Option<Material>, &MaterialSound)>; MAX_EVENT_GROUPS] =
                std::array::from_fn(|i| groups.get(i).and_then(|g| sounds.events[k].pick(g.material)));
            let picked = &picked[..groups.len()];
            if kind.lasts() {
                self.update_loops(kind, picked, groups, spread, hearing, spatial, transport);
            } else {
                self.play_brief(kind, picked, groups, spread, hearing, spatial, transport);
            }
        }
        #[cfg(feature = "sim-actors")]
        self.play_splashes(&sounds.splash, splashes, spread, hearing, spatial, transport);
    }

    pub(super) fn play_material_once(
        &mut self,
        sound: &Sound,
        volume: f32,
        at: Vec2,
        pitch_spread: f32,
        spatial: &mut SpatialAudio,
        transport: &mut AudioTransport,
    ) -> Option<VoiceId> {
        if !transport.connected() || !self.free() {
            return None;
        }
        let pitch = self.pitch(pitch_spread.clamp(0.0, 0.5));
        Some(self.start_placed(Play::new(sound).volume(volume.max(0.0)).pitch(pitch), at, spatial, transport))
    }

    #[allow(clippy::too_many_arguments)]
    fn update_loops(
        &mut self,
        kind: MaterialEvent,
        sounds: &[Option<(Option<Material>, &MaterialSound)>],
        groups: &[EventGroup],
        spread: f32,
        hearing: Hearing,
        spatial: &mut SpatialAudio,
        transport: &mut AudioTransport,
    ) {
        let (listener, k) = (spatial.listener(), kind as usize);
        let mut order: [usize; MAX_EVENT_GROUPS] = std::array::from_fn(|i| i);
        let order = &mut order[..groups.len()];
        if let Some(at) = listener {
            order.sort_by(|&a, &b| groups[a].middle.distance_squared(at).total_cmp(&groups[b].middle.distance_squared(at)));
        }
        let mut claimed = [None::<usize>; LOOPS_A_KIND];
        let mut holding = [false; LOOPS_A_KIND];
        let mut targets = [0.0f32; LOOPS_A_KIND];
        let mut places = [Vec2::ZERO; LOOPS_A_KIND];
        let heard = |g: usize| sounds[g].is_some_and(|(_, s)| level(s, groups[g].count) * reach(&hearing, listener, groups[g].middle) > 0.0);
        for &g in order.iter().filter(|&&g| heard(g)).take(LOOPS_A_KIND) {
            let (group, (own, sound)) = (groups[g], sounds[g].expect("heard"));
            let loops = &self.loops[k];
            let near = |same: bool| {
                (0..LOOPS_A_KIND)
                    .filter(|&i| claimed[i].is_none() && loops[i].id.is_some() && (loops[i].own == own) == same)
                    .map(|i| (i, loops[i].pos.distance(group.middle)))
                    .filter(|&(_, d)| d < SAME_GROUP)
                    .min_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(i, _)| i)
            };
            let not_playing = (0..LOOPS_A_KIND).find(|&i| claimed[i].is_none() && loops[i].id.is_none());
            let (playing_this, playing_other) = (near(true), near(false));
            let slot = match (playing_this, not_playing, playing_other) {
                (Some(i), ..) | (None, Some(i), _) => i,
                (None, None, Some(i)) => {
                    let lp = &mut self.loops[k][i];
                    lp.ticks_wanting_other += 1;
                    holding[i] = lp.ticks_wanting_other < CHANGE_AFTER;
                    i
                }
                (None, None, None) => match (0..LOOPS_A_KIND).find(|&i| claimed[i].is_none()) {
                    Some(i) => i,
                    None => break,
                },
            };
            claimed[slot] = Some(g);
            targets[slot] = level(sound, group.count);
            places[slot] = group.middle;
        }
        for slot in 0..LOOPS_A_KIND {
            if !holding[slot] {
                self.loops[k][slot].ticks_wanting_other = 0;
            }
            let want = claimed[slot].map(|g| sounds[g].expect("heard"));
            if let (Some(id), Some((own, _))) = (self.loops[k][slot].id, want)
                && self.loops[k][slot].own != own
                && !holding[slot]
            {
                self.loops[k][slot] = Loop::default();
                self.fade_out_loop(id, spatial, transport);
            }
            let (id, level_now) = (self.loops[k][slot].id, self.loops[k][slot].level);
            match (id, want) {
                (None, Some((own, want))) if targets[slot] > INAUDIBLE && self.free() => {
                    let pitch = self.pitch(spread);
                    let id = self.start_placed(Play::new(&want.sound).looped(true).volume(targets[slot]).pitch(pitch), places[slot], spatial, transport);
                    self.loops[k][slot] = Loop { id: Some(id), pos: places[slot], level: targets[slot], own, ticks_wanting_other: 0 };
                }
                (None, _) => {}
                (Some(id), _) => {
                    let now = targets[slot].max(level_now - RELEASE);
                    if now <= 0.0 {
                        self.loops[k][slot] = Loop::default();
                        self.fade_out_loop(id, spatial, transport);
                        continue;
                    }
                    if now != level_now && !spatial.set_volume(id, now) {
                        transport.send(Command::SetVolume { id, volume: now });
                    }
                    if claimed[slot].is_some() {
                        self.loops[k][slot].pos = places[slot];
                    }
                    let pos = self.loops[k][slot].pos;
                    spatial.set_position(id, pos);
                    self.loops[k][slot].level = now;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn play_brief(
        &mut self,
        kind: MaterialEvent,
        sounds: &[Option<(Option<Material>, &MaterialSound)>],
        groups: &[EventGroup],
        spread: f32,
        hearing: Hearing,
        spatial: &mut SpatialAudio,
        transport: &mut AudioTransport,
    ) {
        let (listener, k) = (spatial.listener(), kind as usize);
        if groups.is_empty() {
            return;
        }
        let mut candidates = [None; MAX_EVENT_GROUPS];
        for (c, (g, sound)) in candidates.iter_mut().zip(groups.iter().zip(sounds)) {
            *c = sound.map(|(_, s)| (s as *const MaterialSound as usize, s.gap, level(s, g.count) * reach(&hearing, listener, g.middle)));
        }
        let chosen = choose(self.since[k], &candidates[..groups.len()]);
        for (i, (g, sound)) in groups.iter().zip(sounds).enumerate() {
            let Some((_, sound)) = sound.filter(|_| chosen >> i & 1 == 1) else { continue };
            if !self.free() {
                break;
            }
            let pitch = self.pitch(spread);
            self.start_placed(Play::new(&sound.sound).volume(level(sound, g.count)).pitch(pitch), g.middle, spatial, transport);
            self.since[k] = 0;
        }
    }

    #[cfg(feature = "sim-actors")]
    fn play_splashes(
        &mut self,
        sounds: &PerMaterial<SplashSound>,
        splashes: &[Splash],
        spread: f32,
        hearing: Hearing,
        spatial: &mut SpatialAudio,
        transport: &mut AudioTransport,
    ) {
        self.splash_since = self.splash_since.saturating_add(1);
        if sounds.is_empty() || splashes.is_empty() {
            return;
        }
        let listener = spatial.listener();
        let n = splashes.len().min(MAX_SPLASHES);
        let splashes = &splashes[..n];
        let mut picked = [None::<&SplashSound>; MAX_SPLASHES];
        for (slot, s) in picked.iter_mut().zip(splashes) {
            *slot = sounds.pick(s.liquid).map(|(_, sound)| sound);
        }
        let mut candidates = [None; MAX_SPLASHES];
        for (c, (s, sound)) in candidates.iter_mut().zip(splashes.iter().zip(&picked[..n])) {
            *c = sound.map(|p| (p as *const SplashSound as usize, p.gap, splash_level(p, s.vel.length()) * reach(&hearing, listener, s.pos)));
        }
        let chosen = choose(self.splash_since, &candidates[..n]);
        for (i, (s, sound)) in splashes.iter().zip(&picked[..n]).enumerate() {
            let Some(sound) = sound.filter(|_| chosen >> i & 1 == 1) else { continue };
            if !self.free() {
                break;
            }
            let pitch = self.pitch(spread);
            self.start_placed(Play::new(&sound.sound).volume(splash_level(sound, s.vel.length())).pitch(pitch), s.pos, spatial, transport);
            self.splash_since = 0;
        }
    }

    /// Stops the loops of one kind, with a short fade.
    fn end_loops(&mut self, kind: MaterialEvent, spatial: &mut SpatialAudio, transport: &mut AudioTransport) {
        for slot in 0..LOOPS_A_KIND {
            if let Some(id) = self.loops[kind as usize][slot].id {
                self.loops[kind as usize][slot] = Loop::default();
                self.fade_out_loop(id, spatial, transport);
            }
        }
    }
}

/// The volume of `count` pixels of a kind in a group, before distance: none under `least`.
fn level(sound: &MaterialSound, count: u32) -> f32 {
    if count < sound.least {
        return 0.0;
    }
    sound.volume.max(0.0) * (count as f32 / sound.full.max(1) as f32).min(1.0).sqrt()
}

/// The volume of a splash crossing at `speed` pixels a tick, before distance: none under `least`.
#[cfg(feature = "sim-actors")]
fn splash_level(sound: &SplashSound, speed: f32) -> f32 {
    if speed < sound.least {
        return 0.0;
    }
    sound.volume.max(0.0) * (speed / sound.full.max(f32::EPSILON)).min(1.0).sqrt()
}

/// How much of a sound at `at` reaches the listener over distance alone: 1 with no listener.
fn reach(hearing: &Hearing, listener: Option<Vec2>, at: Vec2) -> f32 {
    hearing.heard(listener.unwrap_or(at), at, 0.0).volume
}

fn choose(since: u32, candidates: &[Option<(usize, u32, f32)>]) -> u64 {
    let mut mask = 0;
    let audible = |c: &Option<(usize, u32, f32)>| c.filter(|&(_, _, heard)| heard >= INAUDIBLE);
    for (i, candidate) in candidates.iter().enumerate() {
        let Some((sound, gap, heard)) = audible(candidate) else { continue };
        if gap == 0 {
            mask |= 1 << i;
        } else if since >= gap && !candidates.iter().enumerate().any(|(j, other)| audible(other).is_some_and(|(s, _, h)| s == sound && (h > heard || (h == heard && j > i)))) {
            mask |= 1 << i;
        }
    }
    mask
}
