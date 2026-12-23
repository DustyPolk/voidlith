# voidlith

A Rust library for pixel-art games with real-time GPU lighting, simulation, and palette quantization.

## Language

### Rendering

**Optional Pass**:
A render pass that a Cargo feature compiles in or that is built on its first use; it costs nothing until it runs, and with its feature off it is an empty stand-in.
_Avoid_: Plugin pass, lazy pass, adapter (the role at the seam, not the domain word)

**Virtual Frame**:
The pixel-exact virtual-resolution image produced before window upscaling (`Renderer::read_final`, `VOIDLITH_SCREENSHOT`, clips); it excludes the HUD (`ui_text`, `ui_sprite`) and debug layer.
_Avoid_: Final frame, raw screenshot, backbuffer

**Player Output**:
The upscaled image as the player sees it (`Headless::read_output`, `HeadlessGame::read_output`, `VOIDLITH_OUTPUT_SCREENSHOT`), with HUD overlays and any active debug layer composited on top of the **Virtual Frame**.
_Avoid_: Window buffer, full screenshot, composited frame

### Grounding & Lighting

**Cavity AO**:
Automatic crevice darkening on non-occluder surfaces within a short distance of solid occluders, derived from the scene signed distance field.
_Avoid_: SSAO, contact shadow, bounce shadow

**Contact Shadow**:
A grounded darkening footprint placed beneath a character or prop to anchor it visually onto a floor or wall.
_Avoid_: Drop shadow, cast shadow, cavity AO

**Light Cookie**:
A sprite from the engine's sprite atlas projected through a point, spot, or directional light—and its volumetric god rays—to modulate projected colour and intensity.
_Avoid_: Gobo, light mask, projection decal

### Sprites & Transforms

**Clean Rotation**:
Exact-texel slope-reconstructing sampling for rotated sprites that preserves crisp pixel-art diagonals without introducing blended off-palette colours.
_Avoid_: Bilinear rotation, supersampling, anti-aliased rotation

### Art

**Sidecar**:
The Aseprite JSON file beside a sheet's PNG that gives its frames, their durations, its **Tag**s and its slices.
_Avoid_: Manifest, atlas file, metadata file

**Tag**:
A named run of a sheet's frames, played as one animation with a direction and a repeat count, as in Aseprite.
_Avoid_: Clip (a recording of the last seconds of play), animation (the playback of a tag), strip (a sheet laid out in one row)

**Sheet Editor**:
The in-game development tool that sets a sheet's grid, **Tag**s, frame durations and pivot, and writes them to its **Sidecar**.
_Avoid_: Animation editor, sprite editor (art is drawn in Aseprite or pixl)

### Particles & Reactivity

**Particle Ramp**:
Up to four colour-and-emissive stops evaluated over a particle's normalized lifetime (`age / (age + life)`), multiplying its spawned colour.
_Avoid_: Colour gradient, LUT curve

**Particle Burst**:
A compact GPU-expanded emission command that spawns randomized particles across a shape (`Point`, `Circle`, `Ring`, `Cone`, `Box`) in a compute pass with zero per-particle CPU work.
_Avoid_: CPU emitter loop, spray

**Push Field**:
A deterministic, fixed-capacity CPU collection of decaying world-space velocity impulses (`Wake`, `Blast`, `Gust`) shared by `sim::Rope` and `.sway()` foliage sprites.
_Avoid_: Wind grid, fluid readback

**Meadow**:
The tall grass of one map, baked once from its ground pixels and its number (`sim::Meadow`, `Renderer::add_meadow`) and drawn by `Frame::grass` in one instanced draw. Nothing in it changes while the game runs except how it looks and moves (`GrassLook`).
_Avoid_: Grass layer, foliage map, tilemap of grass

**Tuft**:
One quad of a **Meadow**: a base column and base row, a sprite variant, a mirror bit and how easily it gives. It is 12 bytes, and the base row alone sets its depth.
_Avoid_: Blade, grass sprite, particle

**Treader**:
A sprite marked with `SpriteBuilder::treads`: a body that stands in a **Meadow** at its sprite's base row as drawn. Grass parts round it and the tufts in front of it squash. Up to 8 for each meadow in a frame.
_Avoid_: Walker, grass pusher, collider

**Footprint**:
A place where a character trod, kept with its age in ticks in `sim::Footsteps` (12 for each of 8 characters). Grass springs back from it, so it is game state and rewinds.
_Avoid_: Trail, footstep (the action), wake (a **Push Field** impulse)

**Foot Cut**:
The base row of a **Treader**. A tuft based on it or above it is behind the body, and one based below it is in front. The debug view draws it.
_Avoid_: Split line, cut plane

### Temporal Effects

**Frame History**:
The camera-aligned previous frame's HDR `lit` image carried across consecutive frames for multi-frame feedback loops and `Buf::History` custom passes, distinct from flagged sprite `.trail()` history.
_Avoid_: Trail buffer, backbuffer

**Feedback**:
The built-in HDR temporal pass blending **Frame History** into the current `lit` image (`echo`, `bright_trails`, `zoom`, `smear`) prior to palette quantization.
_Avoid_: Motion blur pass, post trails

### Time

**Foresight**:
A view of how the frozen world would play out if a given action happened at that moment. It covers only what the engine's world does by itself, never the choices game code makes, and the world it looks ahead from is left unchanged.
_Avoid_: Forecast (reads as weather), prediction, preview, ghost (an echo replaying a recorded route), simulation (the world itself moving)

### UI, Visibility & Materials

**Rich Text**:
Zero-allocation inline-markup text layout supporting colour tinting, per-glyph wave/shake motion, inline sprite icons, and full-text-wrapped typewriter character reveal.
_Avoid_: HTML text, formatted label

**UI Clip**:
A hardware scissor rectangle on Pass 13 (`overlay`) that restricts overlay sprites and text to pixel-exact virtual screen bounds without shader overhead.
_Avoid_: UI mask, stencil box

**Menu Kit**:
The engine's immediate-mode game-menu controls (buttons, toggles, sliders, choices, key capture, and single-line text input) with keyboard, gamepad, and mouse focus navigation, drawn over existing 9-slice panels and **Rich Text** without a layout engine or retained widget tree.
_Avoid_: GUI framework, widget tree, HUD layout engine, form system

**Fog of War**:
Two-part 2D visibility shading combining deterministic CPU explored memory (`sim::FogMap`) with GPU SDF-marched live line-of-sight (`FogPass`) prior to bloom and quantization.
_Avoid_: Shroud, visibility shader

**Material Uniform**:
A preallocated 256-byte `Params` uniform buffer bound at `@group(3) @binding(0)` for a custom `MaterialId`, shared across frame sprites, tile layers, and `StaticBatch` chunks.
_Avoid_: Material constant, shader prop

### Liquids & Actors

**Fluid**:
The GPU Eulerian velocity and dye solver used for smoke, fire plumes, and atmospheric mist, never for settled water pools.
_Avoid_: Liquid, water, terrain water

**Terrain Liquid**:
A `Phase::Liquid` pixel-grid material in destructible terrain (such as water, lava, oil, or acid) that falls, spreads, reacts, and settles into pools.
_Avoid_: Fluid, water volume

**Water Volume**:
A dedicated rectangular 2D water region driven by a 1D spring-wave `WaterSurface` and rendered in its own HDR pass with reflections, refraction, caustics, and shoreline foam.
_Avoid_: Fluid, terrain liquid, pixel water

**Buoyancy**:
The upward push a terrain liquid gives an actor, set by the actor's density against the density of the liquid its box displaces. It is not the smoke simulation's setting of the same name, which is hot smoke rising.
_Avoid_: Swimming (the game's control, not the push), floating force, lift

**Depth**:
How far the liquid surface is above an actor's feet.
_Avoid_: Submersion, water level, head-under

**Splash**:
The report that an actor crossed a liquid surface: where, how fast, and in which liquid. The game chooses what is seen; the engine only reports it.
_Avoid_: Ripple, entered-liquid (the actor's own state change, a separate report)

**Wave Field**:
A deterministic, fixed-capacity collection of decaying **Wave Impulses** layered over **Terrain Liquids** so pools ripple visually in response to motion, weather, and blasts without moving settled terrain pixels.
_Avoid_: Liquid grid, splash buffer, water surface

**Wave Impulse**:
A single decaying travelling disturbance in a **Wave Field**, emitted where an actor, **Fragment**, **Moving Solid**, raindrop, or blast meets a **Terrain Liquid** surface.
_Avoid_: Splash (an actor event report), wake (a **Push Field** impulse)

### Solids & Levels

**View**:
How a world is looked at: from the side, where `+y` is down and things fall that way, or from above (top-down), where `+y` is south and the floor is under everything. A game chooses it once at start-up (`Config::view`) and the world keeps it. It is a setting, not state: no snapshot or state hash holds it.
_Avoid_: Mode, perspective, camera (where the picture looks, not how the world works), orientation

**Facing**:
One of eight directions an actor looks in, named by the compass with north up the screen. Seen from above an actor faces the way it last moved. It is kept beside the actor, not in it; in a side view the actor's `flip` says which way it looks.
_Avoid_: Direction (an animation tag's playback direction), heading, angle, flip (the side view's two-way facing)

**Moving Solid**:
A rigid shape that blocks movement and moves in whole pixels without turning. It carries an actor that stands on it and pushes an actor in its way. Seen from above (**View**) it only pushes.
_Avoid_: Rigid body, physics body, platform (one use of it), chunk (a block of tile-map cells)

**Fragment**:
A **Moving Solid** made of terrain pixels that lost their **Anchor**. It keeps its pixels and its shape while it falls, and becomes terrain again where it lands.
_Avoid_: Debris (weather particles), chunk, piece, island, loosened rock (rock turned to sand)

**Anchor**:
What holds terrain up: the terrain's edge, a solid tile, or a material marked as one. Terrain with no connection to an anchor is cut free.
_Avoid_: Support, static pixel, bedrock (one anchoring material)

**Crush**:
The report that a **Moving Solid** pushed an actor into something solid. The game chooses what it means; the engine only reports it.
_Avoid_: Squish, kill, stuck (an actor that solid ground came to rest in)

**Level**:
One unit of world content that the engine enters and leaves as a whole: its tile maps, terrain, actors, moving solids, lights, particles, fluid and paint. Exactly one is entered at a time. It is not a **Set Piece**, which is a stretch of the **Tech Demo**.
_Avoid_: Scene, room (one map of a level), stage, world (the container a level fills)

**Object Editor**:
The in-game development tool that moves, adds, deletes and changes the objects of a **Level**'s maps, and writes each change to the map's Tiled file. It paints no tiles and no terrain.
_Avoid_: Level editor (it paints no tiles or terrain), scene editor, placer

### Persistence & Diagnostics

**Player Prefs**:
A player's local choices persisted across sessions—audio bus volumes, rebound controls, window mode, vsync, language, and comfort overrides—stored outside **World Save** so loading a save never overwrites a player's preferences or alters simulation determinism.
_Avoid_: Settings (the game author's renderer and look knobs), config, options file

**World Save**:
A self-contained snapshot of all CPU and visuals-only GPU engine state (plus optional serialized game state) that can restore a freshly initialized process across restarts, distinct from transient in-session `Snapshot`s backed by edit-log marks.
_Avoid_: Checkpoint file, raw dump

**Bug Report**:
A single compressed `.vlbug` file bundling a recent **World Save** checkpoint, the trailing `InputLog` to the trigger tick, and diagnostic metadata (adapter info and recent `ErrorSink` messages) for exact deterministic replay.
_Avoid_: Crash log, trace dump

### Demos

**Showcase**:
The exhaustive tour of the engine for game authors: one room per feature, each with a sign that names what it shows and the keys to try.
_Avoid_: Tech demo, feature demo

**Tech Demo**:
A short, curated, playable piece that exists to impress developers who might adopt the engine; it shows the strongest features working together and is made to look good recorded, rather than to explain each feature.
_Avoid_: Showcase, sample, reference game

**Set Piece**:
One stretch of the **Tech Demo**'s continuous journey, built around one or two star features and leading to a single striking moment.
_Avoid_: Exhibit, level, room

**Autopilot**:
The **Tech Demo** playing itself: a scripted player that reacts to the world and presses the same keys a person would, giving an identical run on every play, so the same footage can be captured again after any change.
_Avoid_: Attract mode, demo mode, bot
