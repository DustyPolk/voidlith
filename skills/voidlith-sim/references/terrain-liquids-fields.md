# Destructible `Terrain`, **Fragment**s, **Terrain Liquid**s, **Wave Field**, and **Push Field**

## Destructible `Terrain` (feature `sim-world`)

Create pixel-grid terrain via `ctx.world.create_terrain(w, h, origin, layer)` (or automatically from Tiled tile layers marked `terrain` in `Ctx::enter_level`):

- Populate pixels with `Terrain::generate(|x, y| ...)` (default `Material::Rock`), `Terrain::generate_materials(|x, y| Some((rgba, mat)))`, and decorative back wall with `Terrain::generate_back(|x, y| ...)`.
- Built-in `Material` constants include `Rock`, `Sand`, `Water`, `Wood`, `Fire`, `Bedrock`, `Smoke`, `Steam`, `Grass`, `BurningGrass`, `Ice`, `Glass`, `Lava`, `Metal`, `Dirt`, `Mud`, `Oil`, `BurningOil` (plus custom rows via `Terrain::define_material(MaterialDef)` and reactions via `Terrain::add_reaction(Reaction)`, up to `MAX_REACTIONS = 16`).
- Every `MaterialDef` has a `Phase`: `Phase::Static` (solid), `Phase::Powder` (falls & slides), `Phase::Liquid` (**Terrain Liquid**, flows & pools), or `Phase::Gas` (rises/sinks & fades), plus `density`, `drag`, `hardness` (`255` = undiggable), `heat_flow`, `ignite_at`, `burn_heat`, `hot_at`/`hot_to`, `cold_at`/`cold_to`, and `anchor`.
- World mutations:
  - `Ctx::carve(center, radius, debris_particle_kind)` — digs a circle, emits a **Wave Impulse** if a **Terrain Liquid** surface is nearby, and optionally bursts removed pixels as GPU debris particles.
  - `Terrain::carve_circle`, `Terrain::paint_circle`, `Terrain::paint_material`, `Terrain::loosen_circle` (turns rock into sand), `Terrain::explode(center, radius, heat, cb)`, `Terrain::heat_circle`, `Terrain::scorch_circle`, `Terrain::ignite_circle`, `Terrain::discharge(pos, strength)` (electric arc propagation across conductors/water, `Field::Charge`).
- Spatial queries: `Terrain::solid`, `Terrain::liquid`, `Terrain::overlaps`, `Terrain::raycast`, `Terrain::material_at`, `Terrain::contact(min, max)` → `Contact`.

## **Anchor**s and **Fragment**s

When carving cuts a chunk of solid terrain free from every **Anchor** (the terrain's border, a solid tile, or any material with `MaterialDef::anchor == true`, such as `Material::Bedrock`), the engine can detach it into a falling **Fragment**—a **Moving Solid** that keeps its exact pixels and shape while falling, crushes/pushes actors, splashes into liquids, and stamps back into `Terrain` where it lands:

```rust
if let Some(terrain) = ctx.world.terrain.as_mut() {
    terrain.set_fragments(Some(FragmentSettings {
        search_pixels: 16_000, // max detached piece size (64..=65_536)
        min_pixels: 8,         // smaller free islands crumble to sand
        gravity: 0.15,         // downward px/tick² (0.0 hovers as a Moving Solid)
        ..FragmentSettings::default()
    }));
}
```

Pass `None` to `Terrain::set_fragments` to leave cut terrain floating statically with zero connectivity search cost.

## **Terrain Liquid**s, **Buoyancy**, **Depth**, **Splash**, and **Wave Field**

### **Buoyancy**, **Depth**, and **Splash**

Every actor with `Actor::ignores_liquid == false` (the default) automatically experiences **Buoyancy** and liquid drag in **Terrain Liquid**s:

- **Buoyancy** compares the displaced liquid density (`Contact::displaced_density`; `Material::Water` = 100, `Material::Oil` = 80) against `Actor::density` (default `60.0`, so an actor floats with 60% of its box submerged in water). Raise `Actor::density` above `100.0` to sink; lower it to bob higher.
- **Depth** (`Actor::contact.depth`, capped at `Contact::MAX_DEPTH = 64` px) measures how many liquid pixels extend upward above the actor's feet along the center column—so `depth > actor.height as u8` means the actor's head is underwater.
- **Splash** reports live in `ctx.actors.splashes()` (`MAX_SPLASHES = 64`, `Splash` with `SplashKind`): the engine reports where, how fast, and in which liquid an actor crossed the surface; your game spawns particles, sounds, or ripples in response.

### **Wave Field** and **Wave Impulse**s

`ctx.world.waves` (`WaveField`, `MAX_WAVES = 64`) layers decaying travelling **Wave Impulse**s over **Terrain Liquid** surfaces so pools ripple visually without moving settled terrain pixels:

- The engine emits **Wave Impulse**s automatically on `Ctx::carve`, `Ctx::impact`, actor motion/splashes (`World::emit_actor_waves`), and falling **Fragment** impacts.
- Emit custom ripples directly via `ctx.world.wave(pos, strength, radius)` or `ctx.world.waves.push(WaveImpulse::new(pos, amplitude, radius))`.
- Scale or disable procedural liquid surface waves globally with `Settings::liquid_waves` (`1.0` default, `0.0` mirror-still).

## **Push Field** and `Rope`

`sim::PushField` (`Copy`, fixed inline capacity `MAX_PUSHES = 32`) holds deterministic, decaying world-space velocity impulses shared by `sim::Rope` physics and `.sway()` foliage sprites with zero GPU readback:

```rust
// Stored on your Game struct (rewinds and hashes cleanly)
self.pushes.wake(player.pos, player.vel, 18.0, 20.0); // damped spring-back wake
self.pushes.blast(bomb_pos, 4.0, 40.0, 30.0);         // radial outward blast
self.pushes.gust(vent_pos, Vec2::new(2.0, 0.0), 32.0, 45.0); // directional gust
self.pushes.tick(ctx.time.bubbles());

// Drive Verlet ropes (MAX_ROPE_NODES = 64) from the same Push Field
self.rope.tick_with_pushes(
    Some(&ctx.sim.world),
    ctx.time.bubbles(),
    ctx.sim.wind,
    ctx.gfx.settings.gust,
    ctx.gfx.settings.gust_length,
    ctx.gfx.settings.gust_speed,
    ctx.time.world_ticks(),
    &self.pushes,
);

// Upload in Game::draw for .sway() sprites and draw the rope
frame.push_field(&self.pushes);
```

- Sample the field directly in Rust gameplay code with `PushField::sample(pos)` and include it in custom hashes via `PushField::hash_into`.
- Use `Rope::hanging(start, count, seg_len)` or `Rope::between(a, b, count)` with `Rope::pin`, `Rope::unpin`, `Rope::apply_impulse`, and `RopeDraw` to draw ropes onto `Frame`.
