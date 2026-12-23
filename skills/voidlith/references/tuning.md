# Tuning: `ctx.tune`, `ctx.load_tuning`, and the tuning file

Tuning lets you change a number, a switch or a colour while the game runs, then keep the result in a JSON file. Use it for values you set by eye: jump height, lamp radius, ambient light, bloom. It needs the `tuning` feature, which `game-2d` includes. The panel needs `debug-overlay`, which `game-2d` includes too.

## Ask for a value: `ctx.tune`, `ctx.tune_bool`, `ctx.tune_color`

Call them where the value is used, every tick or every frame. The first call registers the name with its default. Later calls return the current value and ignore the default and range.

```rust
let jump = ctx.tune("hero.jump", 3.6, 1.0..=8.0);          // f32, kept inside the range
let lamp_on = ctx.tune_bool("lamp.on", true);               // bool
let glow = ctx.tune_color("lamp.color", Color::hex(0xf9b83a));
```

`Frame` has the same three methods (`frame.tune(...)`), so `draw` reads tuned values too.

Rules that matter:

- Name values `thing.what`, such as `hero.jump`. A name is one kind for the whole run. Asking for `hero.jump` as a number and then as a switch returns the default and shows a message.
- At most 256 names (`MAX_TUNED`). A name past it returns its default.
- The default is what the game runs with when no file or panel changes it, so write the number you would ship.
- Tuned values are not in snapshots, rewinds or saves. They are development settings, like code.
- Without the `tuning` feature every call returns its default, with no cost. A shipped build can drop `tuning` and `debug-overlay`. Before you ship, copy the final values from the file into the defaults in code, because the shipped build ignores the file.

## Load a file: `ctx.load_tuning`

```rust
ctx.load_tuning("assets/tuning/game.json");
```

Call it last in the boot closure, so the engine settings it changes are the ones your boot code set. With `hot_reload.enabled` on, which is the default in debug builds, saving the file applies the change while the game runs. A file that does not exist counts as empty, so the panel's first Save creates it.

To keep a setting that the game assigns per scene out of Save, call `ctx.tuning.leave_out_of_save(&["ambient", "gi"])` before `load_tuning`. A name covers its parts, so `"gi"` covers `gi.cascades`. The file still loads those settings.

## The tuning file

```json
{
  "settings": { "bloom": 0.3, "ambient": "#303040", "lighting": true, "gi": "radiance_cascades", "gi.cascades": 3 },
  "tune": { "hero.jump": 4.2, "lamp.color": "#f9b83a", "lamp.on": true }
}
```

- `settings` holds the engine's own settings, by the names listed below. A value is a number, `true` or `false`, a colour as `"#RRGGBB"`, or for a choice such as `gi` or `default_filter` one of its words. A number outside its range is clamped and reported.
- `tune` holds the values your game asked for with `ctx.tune`. A number, `true` or `false`, or `"#RRGGBB"`.
- Both sections are optional. Other top-level keys are kept when the panel saves.
- Open the panel with F3 (or Select and Start on a pad). Its Save row writes the changed values back to the file and leaves each value equal to its default out.

At run time a name nothing claims, or a value of the wrong kind, is shown on screen and skipped, and the rest applies.

## Check it: `voidlith check`

`voidlith check` validates every tuning file: the JSON, the shape of `settings` and `tune`, and that each `settings` name is one the engine claims. A misspelt name is an error with a suggestion:

```text
ERROR [tuning] assets/tuning/game.json: settings.lightnig: no setting is named 'lightnig'; did you mean 'lighting'?
```

`check` cannot know which `tune` names your code asks for, so it does not judge those. A `cycleN.` name is accepted for any N from 0 to 7, because how many colour cycles a game has is in its code.

## Engine `settings` names

```text
lighting ambient ambient_gradient ambient_bottom sky_top sky_bottom emissive_scale
light_bands penetration ramp_lighting specular_strength specular_shininess rim_strength
wet_gloss ao_strength ao_radius ao_bias.x ao_bias.y reduce_flashes
gi gi.cascades gi.interval gi.strength gi.bounce
bloom bloom_threshold trail_ticks
dither dither_bias dither_hold dither_pattern dither_anchor
gust gust_length gust_speed
fluid fluid.half fluid.iterations fluid.buoyancy fluid.keep_dye fluid.keep_velocity fluid.wind fluid.liquid_push
fluid.look.thin fluid.look.thick fluid.look.warm fluid.look.hot fluid.look.opacity
fluid.look.glow fluid.look.lit fluid.look.gi_emit fluid.look.smoke_occlude
volumetrics.enabled volumetrics.steps volumetrics.density volumetrics.dust_strength
volumetrics.dust_scale volumetrics.dust_speed volumetrics.bands volumetrics.sun volumetrics.moon
screen_filters.crt_scanlines screen_filters.crt_mask screen_filters.crt_curvature
screen_filters.chromatic_aberration screen_filters.vignette screen_filters.affect_ui
feedback.decay feedback.zoom feedback.center.x feedback.center.y feedback.offset.x
feedback.offset.y feedback.threshold feedback.tint feedback.world_locked feedback.blend
pixel_snap default_filter clean_rotation
fog.enabled fog.unexplored_color fog.explored_tint fog.explored_desaturate
fog.penetration fog.soft_edge liquid_waves
cycle0.ramp cycle0.speed cycle0.reverse cycle0.blend   (and cycle1 to cycle7)
```

`gi`, `fluid` and `ambient_gradient` switch a part on. Its other names, such as `gi.cascades`, apply once it is on. The visuals skill (`voidlith-visuals`) says what each setting does.
