#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
use voidlith_sim::actors::{Actor, Actors, Burn, MAX_SPEED};
use voidlith_sim::color::Color;
use crate::fluid::FluidSettings;
#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
use crate::frame::StackStr;
use crate::{BufferView, DitherAnchor, DitherPattern, FeedbackBlend, Gi, MAX_CASCADES, Scaling, Settings, TextureFilter};
#[cfg(all(feature = "debug-overlay", feature = "sim-weather"))]
use voidlith_sim::weather::WeatherState;
#[cfg(feature = "debug-overlay")]
use super::{TuneValue, Tuning};
use std::fmt;
#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
use std::fmt::Write;
use std::ops::RangeInclusive;

#[doc(hidden)]
pub trait Visitor {
    fn group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor));
    /// A group whose values are state (SPEC 18.4): the panel applies an edit to them at once
    /// and commits it to the history when the gesture ends.
    fn state_group(&mut self, label: &str, contents: &mut dyn FnMut(&mut dyn Visitor)) {
        self.group(label, contents);
    }
    fn number(&mut self, key: &str, v: &mut f32, range: RangeInclusive<f32>);
    /// A number with no range, such as a position: a drag moves it by `step` for each unit of
    /// the panel, and any number can be typed.
    fn free(&mut self, key: &str, v: &mut f32, step: f32);
    fn whole(&mut self, key: &str, v: &mut u32, range: RangeInclusive<u32>);
    fn switch(&mut self, key: &str, v: &mut bool);
    fn color(&mut self, key: &str, v: &mut Color);
    fn choice(&mut self, key: &str, at: &mut usize, names: &[&str]);
    fn show(&mut self, key: &str, value: fmt::Arguments);
}

/// The world's values the panel edits as state: the weather, the wind and the day clock.
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(hidden)]
pub struct World {
    pub weather_on: bool,
    pub weather: usize,
    pub wind: f32,
    /// The time of day and the ticks a day takes, while the day clock runs.
    pub day: Option<(f32, u32)>,
}

impl World {
    #[cfg(all(feature = "debug-overlay", feature = "sim-weather"))]
    #[doc(hidden)]
    pub fn state(&self) -> WeatherState {
        WeatherState::ALL[self.weather.min(3)]
    }
}

const SCALINGS: [Scaling; 3] = [Scaling::Integer, Scaling::Fit, Scaling::Stretch];
const FILTERS: [TextureFilter; 2] = [TextureFilter::Linear, TextureFilter::Nearest];
const WEATHER_NAMES: [&str; 4] = ["clear", "cloudy", "rain", "storm"];

/// The keys of each colour cycle's ramp, speed, direction and blending, by its place in `Settings::cycles`.
const CYCLE_KEYS: [[&str; 4]; crate::cycles::MAX_CYCLES] = {
    macro_rules! keys {
        ($($i:literal),*) => { [$([concat!("cycle", $i, ".ramp"), concat!("cycle", $i, ".speed"), concat!("cycle", $i, ".reverse"), concat!("cycle", $i, ".blend")]),*] };
    }
    keys!(0, 1, 2, 3, 4, 5, 6, 7)
};

/// Every field of `Settings`, once, with its key and range. The destructure names them all, so
/// a new field fails the build here until it is visited or left out with a reason.
#[doc(hidden)]
pub fn visit_settings(s: &mut Settings, world: &mut World, v: &mut dyn Visitor) {
    let Settings {
        scaling,
        pixel_snap,
        default_filter,
        lighting,
        ambient,
        ambient_bottom,
        sky_top,
        sky_bottom,
        emissive_scale,
        light_bands,
        penetration,
        dither,
        dither_bias,
        dither_hold,
        dither_pattern,
        dither_anchor,
        bloom,
        bloom_threshold,
        show_stats,
        gpu_timings,
        buffer_view,
        gi,
        fluid,
        trail_ticks,
        ramp_lighting,
        reduce_flashes,
        wind: _, // state: the world group edits it
        gust,
        gust_length,
        gust_speed,
        cycles,
        volumetrics,
        specular_strength,
        specular_shininess,
        rim_strength,
        wet_gloss,
        ao_strength,
        ao_radius,
        ao_bias,
        screen_filters,
        feedback,
        clean_rotation,
        fog,
        liquid_waves,
    } = s;
    v.group("light", &mut |v| {
        v.switch("lighting", lighting);
        v.color("ambient", ambient);
        let mut gradient = ambient_bottom.is_some();
        v.switch("ambient_gradient", &mut gradient);
        match (gradient, ambient_bottom.is_some()) {
            (true, false) => *ambient_bottom = Some(*ambient),
            (false, true) => *ambient_bottom = None,
            _ => {}
        }
        if let Some(bottom) = ambient_bottom {
            v.color("ambient_bottom", bottom);
        }
        v.color("sky_top", sky_top);
        v.color("sky_bottom", sky_bottom);
        v.number("emissive_scale", emissive_scale, 0.0..=4.0);
        v.number("light_bands", light_bands, 0.0..=16.0);
        v.number("penetration", penetration, 0.0..=64.0);
        v.number("ramp_lighting", ramp_lighting, 0.0..=1.0);
        v.number("specular_strength", specular_strength, 0.0..=4.0);
        v.number("specular_shininess", specular_shininess, 2.0..=128.0);
        v.number("rim_strength", rim_strength, 0.0..=4.0);
        v.number("wet_gloss", wet_gloss, 0.0..=1.0);
        v.number("ao_strength", ao_strength, 0.0..=1.0);
        v.number("ao_radius", ao_radius, 1.0..=32.0);
        v.number("ao_bias.x", &mut ao_bias.x, -16.0..=16.0);
        v.number("ao_bias.y", &mut ao_bias.y, -16.0..=16.0);
        v.switch("reduce_flashes", reduce_flashes);
        // The game's colour cycles: each one's fields, but not how many there are.
        for (cycle, keys) in cycles.iter_mut().zip(CYCLE_KEYS) {
            let mut ramp = cycle.ramp.min(255) as u32;
            v.whole(keys[0], &mut ramp, 0..=255);
            cycle.ramp = ramp as usize;
            v.number(keys[1], &mut cycle.speed, 0.0..=30.0);
            v.switch(keys[2], &mut cycle.reverse);
            v.switch(keys[3], &mut cycle.blend);
        }
    });
    v.group("global illumination", &mut |v| {
        let mut at = matches!(gi, Gi::RadianceCascades { .. }) as usize;
        v.choice("gi", &mut at, &["off", "radiance_cascades"]);
        match (at, &*gi) {
            (1, Gi::Off) => *gi = Gi::radiance_cascades(),
            (0, Gi::RadianceCascades { .. }) => *gi = Gi::Off,
            _ => {}
        }
        if let Gi::RadianceCascades { cascades, interval, strength, bounce } = gi {
            v.whole("gi.cascades", cascades, 1..=MAX_CASCADES);
            v.number("gi.interval", interval, 0.25..=8.0);
            v.number("gi.strength", strength, 0.0..=10.0);
            v.number("gi.bounce", bounce, 0.0..=1.0);
        }
    });
    v.group("glow and trails", &mut |v| {
        v.number("bloom", bloom, 0.0..=4.0);
        v.number("bloom_threshold", bloom_threshold, 0.0..=4.0);
        v.number("trail_ticks", trail_ticks, 0.0..=60.0);
    });
    v.group("dither", &mut |v| {
        v.number("dither", dither, 0.0..=1.0);
        v.number("dither_bias", dither_bias, 0.0..=0.5);
        v.number("dither_hold", dither_hold, 0.0..=0.2);
        let mut pat = DitherPattern::ALL.iter().position(|&x| x == *dither_pattern).unwrap_or(1);
        v.choice("dither_pattern", &mut pat, &DitherPattern::ALL.map(DitherPattern::name));
        *dither_pattern = DitherPattern::ALL[pat];
        let mut anc = DitherAnchor::ALL.iter().position(|&x| x == *dither_anchor).unwrap_or(0);
        v.choice("dither_anchor", &mut anc, &DitherAnchor::ALL.map(DitherAnchor::name));
        *dither_anchor = DitherAnchor::ALL[anc];
    });
    v.group("gusts", &mut |v| {
        if world.weather_on {
            v.show("gust", format_args!("{gust:.2}, set by weather"));
        } else {
            v.number("gust", gust, 0.0..=1.0);
        }
        v.number("gust_length", gust_length, 10.0..=1000.0);
        v.number("gust_speed", gust_speed, 0.0..=0.05);
    });
    v.group("fluid settings", &mut |v| {
        let mut on = fluid.is_some();
        v.switch("fluid", &mut on);
        match (on, fluid.is_some()) {
            (true, false) => *fluid = Some(FluidSettings::default()),
            (false, true) => *fluid = None,
            _ => {}
        }
        if let Some(f) = fluid {
            v.switch("fluid.half", &mut f.half);
            v.whole("fluid.iterations", &mut f.iterations, 1..=60);
            v.number("fluid.buoyancy", &mut f.buoyancy, 0.0..=0.3);
            v.number("fluid.keep_dye", &mut f.keep_dye, 0.9..=1.0);
            v.number("fluid.keep_velocity", &mut f.keep_velocity, 0.9..=1.0);
            v.number("fluid.wind", &mut f.wind, 0.0..=1.0);
            v.number("fluid.liquid_push", &mut f.liquid_push, 0.0..=1.0);
            v.color("fluid.look.thin", &mut f.look.thin);
            v.color("fluid.look.thick", &mut f.look.thick);
            v.color("fluid.look.warm", &mut f.look.warm);
            v.color("fluid.look.hot", &mut f.look.hot);
            v.number("fluid.look.opacity", &mut f.look.opacity, 0.0..=1.0);
            v.number("fluid.look.glow", &mut f.look.glow, 0.0..=4.0);
            v.switch("fluid.look.lit", &mut f.look.lit);
            v.number("fluid.look.gi_emit", &mut f.look.gi_emit, 0.0..=4.0);
            v.number("fluid.look.smoke_occlude", &mut f.look.smoke_occlude, 0.0..=2.0);
        }
    });
    v.group("volumetrics", &mut |v| {
        v.switch("volumetrics.enabled", &mut volumetrics.enabled);
        v.whole("volumetrics.steps", &mut volumetrics.steps, 8..=48);
        v.number("volumetrics.density", &mut volumetrics.density, 0.0..=4.0);
        v.number("volumetrics.dust_strength", &mut volumetrics.dust_strength, 0.0..=1.0);
        v.number("volumetrics.dust_scale", &mut volumetrics.dust_scale, 4.0..=256.0);
        v.number("volumetrics.dust_speed", &mut volumetrics.dust_speed, 0.0..=8.0);
        v.whole("volumetrics.bands", &mut volumetrics.bands, 0..=16);
        v.number("volumetrics.sun", &mut volumetrics.sun_volumetric, 0.0..=4.0);
        v.number("volumetrics.moon", &mut volumetrics.moon_volumetric, 0.0..=4.0);
    });
    v.group("screen filters", &mut |v| {
        v.number("screen_filters.crt_scanlines", &mut screen_filters.crt_scanlines, 0.0..=1.0);
        v.number("screen_filters.crt_mask", &mut screen_filters.crt_mask, 0.0..=1.0);
        v.number("screen_filters.crt_curvature", &mut screen_filters.crt_curvature, 0.0..=1.0);
        v.number("screen_filters.chromatic_aberration", &mut screen_filters.chromatic_aberration, 0.0..=1.0);
        v.number("screen_filters.vignette", &mut screen_filters.vignette, 0.0..=1.0);
        v.switch("screen_filters.affect_ui", &mut screen_filters.affect_ui);
    });
    v.group("post", &mut |v| {
        v.number("feedback.decay", &mut feedback.decay, 0.0..=0.98);
        v.number("feedback.zoom", &mut feedback.zoom, 0.8..=1.2);
        v.number("feedback.center.x", &mut feedback.center.x, 0.0..=1.0);
        v.number("feedback.center.y", &mut feedback.center.y, 0.0..=1.0);
        v.number("feedback.offset.x", &mut feedback.offset.x, -16.0..=16.0);
        v.number("feedback.offset.y", &mut feedback.offset.y, -16.0..=16.0);
        v.number("feedback.threshold", &mut feedback.threshold, 0.0..=4.0);
        v.color("feedback.tint", &mut feedback.tint);
        v.switch("feedback.world_locked", &mut feedback.world_locked);
        let mut blend = FeedbackBlend::ALL.iter().position(|&x| x == feedback.blend).unwrap_or(1);
        v.choice("feedback.blend", &mut blend, &FeedbackBlend::ALL.map(FeedbackBlend::name));
        feedback.blend = FeedbackBlend::ALL[blend];
    });
    v.group("sprites", &mut |v| {
        v.switch("pixel_snap", pixel_snap);
        let mut f = FILTERS.iter().position(|&x| x == *default_filter).unwrap_or(0);
        v.choice("default_filter", &mut f, &["linear", "nearest"]);
        *default_filter = FILTERS[f];
        v.switch("clean_rotation", clean_rotation);
    });
    v.group("fog", &mut |v| {
        v.switch("fog.enabled", &mut fog.enabled);
        v.color("fog.unexplored_color", &mut fog.unexplored_color);
        v.color("fog.explored_tint", &mut fog.explored_tint);
        v.number("fog.explored_desaturate", &mut fog.explored_desaturate, 0.0..=1.0);
        v.number("fog.penetration", &mut fog.penetration, 0.0..=32.0);
        v.number("fog.soft_edge", &mut fog.soft_edge, 0.0..=32.0);
    });
    v.group("terrain", &mut |v| {
        v.number("liquid_waves", liquid_waves, 0.0..=3.0);
    });
    visit_world(world, v);
    v.group("view", &mut |v| {
        let mut at = SCALINGS.iter().position(|&x| x == *scaling).unwrap_or(0);
        v.choice("scaling", &mut at, &["integer", "fit", "stretch"]);
        *scaling = SCALINGS[at];
        let views: [BufferView; BufferView::ALL.len() + 1] = std::array::from_fn(|i| if i == 0 { BufferView::Off } else { BufferView::ALL[i - 1] });
        let mut at = views.iter().position(|&x| x == *buffer_view).unwrap_or(0);
        v.choice("buffer_view", &mut at, &views.map(BufferView::name));
        *buffer_view = views[at];
        v.switch("show_stats", show_stats);
        v.switch("gpu_timings", gpu_timings);
    });
}

/// The weather and the day clock. They have no switch here on purpose: turning the weather on
/// is the game's decision, and the day clock shows only while it runs.
fn visit_world(world: &mut World, v: &mut dyn Visitor) {
    let World { weather_on, weather, wind, day } = world;
    v.state_group("world", &mut |v| {
        if *weather_on {
            v.choice("weather", weather, &WEATHER_NAMES);
            v.show("wind", format_args!("{wind:.2}, set by weather"));
        } else {
            v.number("wind", wind, -2.0..=2.0);
        }
        if let Some((time, ticks)) = day {
            v.number("time_of_day", time, 0.0..=1.0);
            v.whole("day_ticks", ticks, 0..=36_000);
        }
    });
}

/// The game's registered tuned values (not those a file put in that no call has asked for), in a group per prefix before a name's first dot, in the order the
/// names were first registered. A group's heading keeps the dot (`hero.`), so it never shares
/// a heading with an engine group; names without a dot are in a group called `game`.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub fn visit_tune(t: &mut Tuning, v: &mut dyn Visitor) {
    fn group_of(name: &str) -> &str {
        name.find('.').map_or("game", |dot| &name[..=dot])
    }
    let entries = t.entries_mut();
    let mut changed = false;
    for first in 0..entries.len() {
        let group = group_of(entries[first].name);
        if !entries[first].claimed || entries[..first].iter().any(|e| e.claimed && group_of(e.name) == group) {
            continue;
        }
        v.group(group, &mut |v| {
            for e in entries[first..].iter_mut().filter(|e| e.claimed && group_of(e.name) == group) {
                let before = e.value;
                match &mut e.value {
                    TuneValue::Number(x) => v.number(e.name, x, e.range.0..=e.range.1),
                    TuneValue::Switch(on) => v.switch(e.name, on),
                    TuneValue::Color(c) => v.color(e.name, c),
                }
                changed |= e.value != before;
            }
        });
    }
    if changed {
        t.changed();
    }
}

/// How far a drag of one panel unit moves a number with no range: a hundredth of its size,
/// and at least a hundredth.
#[cfg(feature = "debug-overlay")]
#[doc(hidden)]
pub fn free_step(v: f32) -> f32 {
    v.abs().max(1.0) * 0.01
}

#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
fn byte(v: &mut dyn Visitor, key: &str, x: &mut u8, range: RangeInclusive<u32>) {
    let mut wide = *x as u32;
    v.whole(key, &mut wide, range);
    *x = wide as u8;
}

/// Every field of an actor, once, for the inspector. The destructure names them all, so a new
/// field fails the build here until it is visited or left out with a reason.
#[cfg(all(feature = "debug-overlay", feature = "sim-actors"))]
#[doc(hidden)]
pub fn visit_actor(a: &mut Actor, actors: &Actors, v: &mut dyn Visitor) {
    let Actor {
        pos,
        prev: _, // moves with `pos`, so that a move is not drawn as a streak
        vel,
        half_width,
        height,
        gravity,
        collides,
        step_up,
        on_ground,
        hit_wall,
        sheet,
        anim: _, // where its animation is, which `play` and the frames drive
        layer,
        flip,
        flash,
        visible,
        tags,
        light_radius,
        light_color,
        light_intensity,
        light_angle,
        light_dir: _, // where a spot points, which its script turns
        senses,
        ignores_liquid,
        density,
        contact: _, // what its box touches, which the engine finds at every tick
        health,
        flammability,
        ignition_heat,
        burn_ticks,
        burn,
        time,
        frame_events,
        hearing,
        survives_level,
    } = a;
    v.free("pos.x", &mut pos.x, 0.25);
    v.free("pos.y", &mut pos.y, 0.25);
    v.number("vel.x", &mut vel.x, -MAX_SPEED..=MAX_SPEED);
    v.number("vel.y", &mut vel.y, -MAX_SPEED..=MAX_SPEED);
    v.free("health", health, free_step(*health));
    v.number("light_radius", light_radius, 0.0..=256.0);
    v.color("light_color", light_color);
    v.number("light_intensity", light_intensity, 0.0..=8.0);
    v.number("light_angle", light_angle, 0.0..=std::f32::consts::PI);
    v.group("tags", &mut |v| {
        for (i, name) in (0..32).map_while(|i| Some((i, actors.tag_name(i)?))) {
            let mut on = *tags & 1 << i != 0;
            let mut key = StackStr::<48>::new();
            let _ = write!(key, "tag.{name}");
            v.switch(key.as_str(), &mut on);
            *tags = *tags & !(1 << i) | (on as u32) << i;
        }
    });
    v.group("body", &mut |v| {
        v.number("half_width", half_width, 0.0..=64.0);
        v.number("height", height, 0.0..=128.0);
        v.number("gravity", gravity, -1.0..=1.0);
        v.switch("collides", collides);
        byte(v, "step_up", step_up, 0..=16);
        v.show("on_ground", format_args!("{on_ground}"));
        v.show("hit_wall", format_args!("{hit_wall}"));
        byte(v, "layer", layer, 0..=255);
        v.switch("flip", flip);
        v.number("flash", flash, 0.0..=1.0);
        v.switch("visible", visible);
        v.show("sheet", format_args!("{:?}", sheet.map(|s| s.0)));
        v.switch("senses", senses);
        v.switch("ignores_liquid", ignores_liquid);
        v.switch("frame_events", frame_events);
        v.switch("survives_level", survives_level);
        v.number("density", density, 0.0..=300.0);
        v.number("hearing", hearing, 0.0..=8.0);
        // Set by the time bubbles round it at every tick.
        v.show("time.rate", format_args!("{} ({} steps)", time.rate, time.steps));
    });
    let Burn { ticks_left, strength, ticks, charred } = burn;
    v.group("fire", &mut |v| {
        v.number("flammability", flammability, 0.0..=1.0);
        byte(v, "ignition_heat", ignition_heat, 0..=255);
        v.whole("burn_ticks", burn_ticks, 0..=3600);
        v.whole("burn.ticks_left", ticks_left, 0..=3600);
        v.number("burn.strength", strength, 0.0..=1.0);
        v.show("burn.ticks", format_args!("{ticks}"));
        v.whole("burn.charred", charred, 0..=600);
    });
}
