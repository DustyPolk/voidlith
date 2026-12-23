# Particles, **Meadow**s, weather, **Water Volume**s, and **Fluid**

## GPU particles, **Particle Ramp**s, and **Particle Burst**s

Particles simulate and collide against the scene SDF in a GPU compute pass across up to `MAX_KINDS = 64` kinds (`ctx.gfx.particles.set_kind(id, ParticleKind { .. })`):

- `ParticleKind` fields: `gravity`, `drag`, `bounce`, `friction`, `emissive`, `fade_ticks`, `collide`, `layer`, `wind`, `streak` (line length behind velocity; uses `GfxConfig::max_streaks` ring—set `streak` before spawning), `hit_life` (caps remaining ticks on solid hit, e.g. rain splash), `fluid` (coupling to **Fluid** velocity), `flutter` (lateral snow sway), `ramp`, and `additive` (renders additively in Pass 9 instead of opaque Pass 4).
- **Particle Ramp**: attach `ParticleRamp::two` / `ParticleRamp::three` / `ParticleRamp::four` / `ParticleRamp::from_stops` (`MAX_RAMP_STOPS = 4`) of `ParticleRampStop::new(color, t).emissive(e)` to `ParticleKind::ramp`. Evaluated over normalized lifetime `age / (age + life)`, multiplying the spawned colour and overriding `ParticleKind::emissive`.
- **Particle Burst**: emit hundreds or thousands of randomized particles in one GPU command with zero per-particle CPU loops (`MAX_BURSTS = 32` per frame) via `Frame::burst` or `Renderer::burst`:

```rust
frame.burst(
    Burst::new(pos, 120)
        .kind(SPARK_KIND)
        .shape(BurstShape::Cone { angle: -1.57, spread: 0.8 })
        .speed(1.2, 3.5)
        .life(15.0, 40.0)
        .color(Color::srgb(1.0, 0.75, 0.25))
        .seed(seed)
        .fluid_push(1.5)
        .distortion(3.0),
);
```

- Available `BurstShape` variants: `Point`, `Circle { radius }`, `Ring { radius }`, `Cone { angle, spread }`, `Box { half }`.
- **Sprite shatter & assemble**: break a sprite into one particle per opaque texel with `Renderer::shatter(Shatter::sprite(sprite, pos).impulse(Impulse::Explode { .. } | Impulse::Slice { .. } | Impulse::Crumble { .. } | Impulse::BlowAway { .. }))`, or reverse it with `Renderer::assemble(shatter, ticks)` using the same `seed` (`MAX_SHATTERS = 16` per frame).

## **Meadow**s, **Tuft**s, **Treader**s, **Footprint**s, and **Foot Cut**

A **Meadow** is the tall grass of one map, baked once on CPU from its ground pixels into 12-byte **Tuft**s sorted by base row, uploaded once, and drawn in a single instanced draw call:

1. **Bake once** with `sim::Meadow::bake(&MeadowPlan::new(map_seed, origin, size).spacing(UVec2::new(5, 4)).density(0.9).variants(n).green_lead(16).footing(2), |x, y| ground_rgba(x, y))` (up to `MAX_TUFT_VARIANTS = 8`, `MAX_MEADOW_ROWS = 65_536`).
2. **Upload once** with `ctx.gfx.add_meadow(&meadow, layer, &tuft_sprites)` → `MeadowId` (up to `MAX_MEADOWS = 8`; remove with `Renderer::remove_meadow`).
3. **Track **Footprint**s in `Game::update`**: keep a `sim::Footsteps` (`MAX_TRACKS = 8` characters × `STEPS_PER_TRACK = 12` **Footprint**s) on your `Game` struct so it rewinds with game state. Call `self.footsteps.walk(who, prev_pos, pos)` while grounded (skip while airborne) and `self.footsteps.tick(&ctx.time)` once per tick.
4. **Draw in `Game::draw`**:
   - Mark grounded bodies as **Treader**s with `frame.sprite(hero, pos).layer(layer).treads(width)` (draw the player first; up to `MAX_TREADERS = 8` per meadow, `MAX_TREAD_MARKS = 64` per frame). The sprite's rendered base row defines its **Foot Cut**: **Tuft**s based on or above the **Foot Cut** sort behind the body, and **Tuft**s below sort in front and squash.
   - Pass `frame.footsteps(&self.footsteps)` and `frame.grass(meadow_id, GrassLook::default())`.
   - Tune `GrassLook` live (`sway`, `variation`, `bend_radius`, `push`, `spring: GrassSpring { damping, frequency }`, `squash`, `bands`, `debug` to visualize **Foot Cut**s and culling bands). Inspect performance via `Renderer::grass_stats()`.

## Weather presentation (`sim-weather`)

Configure deterministic weather on `ctx.weather` (`WeatherSim`: `WeatherSim::set_climate(Climate::temperate() | Climate::wintry() | Climate::stormy() | Climate::dry())`, `WeatherSim::force(WeatherState::Storm, blend_ticks)`, `WeatherSim::set_focus(cam_pos)`):

- Visual presentation reads `WeatherLook` (`RainLook`, `RainLook::snow()`, sky tinting via `Renderer::effective_sky()` / `Renderer::effective_ambient()`, rain/snow streaks, lightning bolts, and ground splash effects).
- Accessibility: set `Settings::reduce_flashes = true` to soften lightning flashes to a gentle, low-brightness pulse.
- Weather automatically drives `Settings::wind`; when weather is off, set `ctx.sim.wind` or `ctx.gfx.settings.wind` plus `gust`, `gust_length`, and `gust_speed` directly.

## **Water Volume**s (`gfx-water`)

For rectangular reflective water bodies with caustics, refraction, and shoreline foam (`MAX_WATER_VOLUMES = 16` per frame):

1. Store a deterministic `sim::WaterSurface::new(min_x, max_x, surface_y, cols)` (`MAX_WATER_COLS = 128`) on your `Game` struct, tuning `.tension()`, `.damping()`, `.spread()`, `.wind_ripple()`, `.idle_wave()`.
2. Tick it in `Game::update` with `surface.tick(ctx.time.bubbles(), wind.x, gust, gust_len, gust_speed, ctx.time.world_ticks())` and disturb it with `surface.splash(world_x, velocity, radius)`.
3. Draw it in `Game::draw`:

```rust
frame.water(Vec2::new(min_x, surface_y), Vec2::new(width, depth))
    .surface(&self.water)
    .shallow(Color::linear(0.06, 0.34, 0.48))
    .deep(Color::linear(0.015, 0.07, 0.18))
    .opacity(0.6)
    .reflection(0.45)
    .refraction(2.0)
    .caustics(0.35)
    .foam(3.0, Color::linear(0.85, 0.95, 1.0))
    .layer(layer);
```

## **Fluid** (`gfx-fluid`)

**Fluid** is the GPU Eulerian velocity and dye solver for smoke, fire plumes, poison gas, and mist (never settled water pools).

- Enable with `ctx.gfx.settings.fluid = Some(FluidSettings { look: FluidLook::smoke(), ..Default::default() })` (presets: `FluidLook::smoke()`, `FluidLook::fire()`, `FluidLook::poison()`, `FluidLook::magic()`). Setting `None` skips the pass at zero cost.
- Inject motion and dye via `Frame::fluid_impulse(pos, vel, radius)`, `Frame::fluid_emit(pos, dye_rgba, radius)`, or `Renderer::fluid_burst(pos, speed, radius)` (`MAX_FLUID_SPLATS = 32` per frame).
- Couple particles to **Fluid** velocity via `ParticleKind::fluid`, and feed glowing **Fluid** dye into `Gi::RadianceCascades` automatically when GI is on.
- Burning terrain feeds the **Fluid** by itself: each flame with air above it adds `Fire::fluid_smoke` (0.08) and `Fire::fluid_heat` (0.06) to the dye every tick, however wide the fire. Set both to 0 on `terrain.fire` to turn that off.
- `Settings::wind` carries the **Fluid**: `FluidSettings::wind` (0.02) is the share of the way to the wind's speed that the flow moves each step, and 0 leaves the fluid out of the wind. Set the wind; do not push the fluid with impulses to make a breeze.
