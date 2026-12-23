//! Engine functions about sound: sounds and music, their voices, the buses, reverb and the
//! listener (SPEC 16.2).

use super::host::{Name, Params, Registrar, rt};
use crate::audio::{Audio, Bus, Play, VoiceId};
use crate::world::events::MaterialEvent;
use crate::world::materials::Material;
use crate::world_ctx::WorldCtx;
use glam::Vec2;

/// How to play a named sound. The part that loops is in frames; an end below zero is the
/// sound's end.
struct How {
    name: Name,
    volume: f32,
    pan: f32,
    pitch: f32,
    looped: bool,
    loop_start: f64,
    loop_end: f64,
    fade_in: f32,
    reverb: f32,
}

impl How {
    fn play(&self, audio: &Audio) -> mlua::Result<Play> {
        let sound = audio.sound(&self.name).ok_or_else(|| rt(format!("there is no sound named '{}'", self.name)))?;
        let mut play = Play::new(sound).volume(self.volume).pan(self.pan).pitch(self.pitch).fade_in(self.fade_in).reverb(self.reverb);
        if self.looped {
            let end = if self.loop_end < 0.0 { usize::MAX } else { self.loop_end as usize };
            play = play.loop_between(self.loop_start.max(0.0) as usize, end);
        }
        Ok(play)
    }
}

/// `host.play_sound`: how to play it, its bus, and where it is if it has a place.
struct PlaySoundParams {
    how: How,
    bus: Name,
    at: Option<Vec2>,
}

impl Params for PlaySoundParams {
    type Lua = (Name, f32, f32, f32, bool, f64, f64, f32, Name, bool, f32, f32, f32);
    fn from_lua((name, volume, pan, pitch, looped, loop_start, loop_end, fade_in, bus, placed, x, y, reverb): Self::Lua) -> Self {
        let how = How { name, volume, pan, pitch, looped, loop_start, loop_end, fade_in, reverb };
        PlaySoundParams { how, bus, at: placed.then(|| Vec2::new(x, y)) }
    }
}

struct PlayMusicParams {
    how: How,
    fade: f32,
}

impl Params for PlayMusicParams {
    type Lua = (Name, f32, f32, f32, bool, f64, f64, f32, f32);
    fn from_lua((name, volume, pan, pitch, looped, loop_start, loop_end, fade_in, fade): Self::Lua) -> Self {
        PlayMusicParams { how: How { name, volume, pan, pitch, looped, loop_start, loop_end, fade_in, reverb: 0.0 }, fade }
    }
}

/// A bus by its name; `None` is the master.
fn bus_named(name: &str) -> mlua::Result<Option<Bus>> {
    match name {
        "music" => Ok(Some(Bus::Music)),
        "effects" => Ok(Some(Bus::Effects)),
        "interface" => Ok(Some(Bus::Interface)),
        "master" => Ok(None),
        _ => Err(rt(format!("there is no sound bus named '{name}'; the buses are music, effects, interface and master"))),
    }
}

#[derive(Copy, Clone)]
enum Kind {
    Event(MaterialEvent),
    Splash,
}

fn kind_named(name: &str) -> mlua::Result<Kind> {
    if name == "splash" {
        return Ok(Kind::Splash);
    }
    MaterialEvent::named(name).map(Kind::Event).ok_or_else(|| {
        let kinds: Vec<&str> = MaterialEvent::ALL.iter().map(|k| k.name()).chain(["splash"]).collect();
        rt(format!("there is no kind of material sound named '{name}'; the kinds are {}", kinds.join(", ")))
    })
}

fn material_named(w: &WorldCtx, name: &str) -> mlua::Result<Option<Material>> {
    if name.is_empty() {
        return Ok(None);
    }
    let found = match w.world.terrain.as_ref() {
        Some(terrain) => terrain.material_named(name),
        None => Material::named(name),
    };
    found.map(Some).ok_or_else(|| rt(format!("there is no material named '{name}'")))
}

struct MaterialSoundParams {
    kind: Name,
    material: Name,
    sound: Option<Name>,
    volume: f32,
    full: f32,
    least: f32,
    gap: f32,
}

impl Params for MaterialSoundParams {
    type Lua = (Name, Name, bool, Name, f32, f32, f32, f32);
    fn from_lua((kind, material, has_sound, sound, volume, full, least, gap): Self::Lua) -> Self {
        MaterialSoundParams { kind, material, sound: has_sound.then_some(sound), volume, full, least, gap }
    }
}

fn set_material_sound(w: &mut WorldCtx<'static>, p: MaterialSoundParams) -> mlua::Result<()> {
    let kind = kind_named(&p.kind)?;
    let material = material_named(w, &p.material)?;
    let sound = match &p.sound {
        Some(name) => Some(w.audio.sound(name).ok_or_else(|| rt(format!("there is no sound named '{name}'")))?.clone()),
        None => None,
    };
    let (volume, full, least, gap) = ((p.volume >= 0.0).then_some(p.volume), (p.full >= 0.0).then_some(p.full), (p.least >= 0.0).then_some(p.least), (p.gap >= 0.0).then_some(p.gap.round() as u32));
    let table = &mut w.audio.materials;
    match (kind, sound) {
        (Kind::Event(kind), None) => table.remove(crate::audio::Of { kind, material }),
        (Kind::Splash, None) => match material {
            Some(liquid) => table.remove_splash_in(liquid),
            None => table.remove_splash(),
        },
        (Kind::Event(kind), Some(sound)) => {
            let of = crate::audio::Of { kind, material };
            table.set(of, sound);
            let set = table.get_mut(of).expect("just set");
            set.volume = volume.unwrap_or(set.volume);
            set.full = full.map_or(set.full, |f| f as u32);
            set.least = least.map_or(set.least, |l| l as u32);
            set.gap = gap.unwrap_or(set.gap);
        }
        (Kind::Splash, Some(sound)) => {
            match material {
                Some(liquid) => table.set_splash_in(liquid, sound),
                None => table.set_splash(sound),
            }
            let set = match material {
                Some(liquid) => table.splash_in_mut(liquid),
                None => table.splash_mut(),
            }
            .expect("just set");
            set.volume = volume.unwrap_or(set.volume);
            set.full = full.unwrap_or(set.full);
            set.least = least.unwrap_or(set.least);
            set.gap = gap.unwrap_or(set.gap);
        }
    }
    Ok(())
}

fn voice(id: f64) -> VoiceId {
    VoiceId(id.max(0.0) as u64)
}

pub(super) fn register(r: &Registrar) -> mlua::Result<()> {
    r.add_params("play_sound", |w, p: PlaySoundParams| {
        let bus = bus_named(&p.bus)?.ok_or_else(|| rt("a sound plays on music, effects or interface, not on master"))?;
        let play = p.how.play(w.audio)?.bus(bus);
        let voice = match p.at {
            Some(at) => w.audio.play_at(play, at),
            None => w.audio.play(play),
        };
        // A handle is a whole number well below 2^53, so a Lua number holds it exactly.
        Ok(voice.0 as f64)
    })?;
    r.add("move_sound", |w, (id, x, y): (f64, f32, f32)| {
        w.audio.set_position(voice(id), Vec2::new(x, y));
        Ok(())
    })?;
    r.add("set_reverb", |w, (amount, seconds): (f32, Option<f32>)| {
        w.audio.set_reverb(amount, seconds.unwrap_or(1.0));
        Ok(())
    })?;
    r.add("set_listener", |w, (x, y): (f32, f32)| {
        w.audio.set_listener(Vec2::new(x, y));
        Ok(())
    })?;
    r.add_params("play_music", |w, p: PlayMusicParams| Ok(w.audio.play_music(p.how.play(w.audio)?, p.fade).0 as f64))?;
    r.add_params("cross_fade_music", |w, p: PlayMusicParams| Ok(w.audio.cross_fade(p.how.play(w.audio)?, p.fade).0 as f64))?;
    r.add("stop_music", |w, fade: Option<f32>| {
        w.audio.stop_music(fade.unwrap_or(0.0));
        Ok(())
    })?;
    r.add("stop_sound", |w, (id, fade): (f64, Option<f32>)| {
        match fade {
            Some(seconds) if seconds > 0.0 => w.audio.fade_out(voice(id), seconds),
            _ => w.audio.stop(voice(id)),
        }
        Ok(())
    })?;
    r.add("pause_sound", |w, (id, on): (f64, bool)| {
        if on { w.audio.pause(voice(id)) } else { w.audio.resume(voice(id)) }
        Ok(())
    })?;
    r.add("pause_bus", |w, (bus, on): (Name, bool)| {
        match (bus_named(&bus)?, on) {
            (Some(bus), true) => w.audio.pause_bus(bus),
            (Some(bus), false) => w.audio.resume_bus(bus),
            (None, true) => w.audio.pause_all(),
            (None, false) => w.audio.resume_all(),
        }
        Ok(())
    })?;
    r.add("material_made", |w, on: bool| {
        w.audio.materials.set_made(on);
        Ok(())
    })?;
    r.add_params("material_sound", |w, p: MaterialSoundParams| set_material_sound(w, p))?;
    r.add("play_material", |w, (kind, material, x, y, volume): (Name, Name, f32, f32, f32)| {
        let (kind, material) = (kind_named(&kind)?, material_named(w, &material)?);
        let at = Vec2::new(x, y);
        let id = match kind {
            Kind::Event(kind) => match material {
                Some(m) => w.audio.play_material((kind, m), at, volume),
                None => w.audio.play_material(kind, at, volume),
            },
            Kind::Splash => w.audio.play_splash(material, at, volume),
        };
        Ok(id.map(|id| id.0 as f64))
    })?;
    r.add("sound_volume", |w, (bus, volume): (Name, f32)| {
        match bus_named(&bus)? {
            Some(bus) => w.audio.set_bus_volume(bus, volume),
            None => w.audio.set_master_volume(volume),
        }
        Ok(())
    })
}
