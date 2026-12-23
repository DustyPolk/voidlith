# Input, `Camera`, and `Audio`

## `Input`

Input is sampled once per fixed tick inside `Game::update`. Bind named actions and axes in the boot closure so gameplay stays decoupled from raw keys and automatically supports keyboard, mouse, and gamepads (`gamepad` feature).

### Action and axis bindings

```rust
ctx.input.bind("jump", [Key::Space, Key::W]);
ctx.input.bind("jump", [PadButton::South]);
ctx.input.bind_axis("move_x", Key::A, Key::D);
ctx.input.bind_axis("move_x", PadButton::DPadLeft, PadButton::DPadRight);
ctx.input.bind_pad_axis("move_x", PadAxis::LeftX);
```

- `Input::down("jump")`, `Input::pressed("jump")`, `Input::released("jump")` query digital actions.
- `Input::value("move_x")` returns an analog axis in `-1.0..=1.0` (stick axes are right-positive and **down-positive**, matching y-down screen coordinates; triggers run `0.0..=1.0`).
- Raw queries remain available when needed: `Input::key_down`, `Input::key_pressed`, `Input::key_released`, `Input::mouse_down`, `Input::mouse_pressed`, `Input::mouse_released`, `Input::pad_down`, `Input::pad_pressed`, `Input::pad_axis`, and `Input::axis`.
- Convert window cursor coordinates to world space with `Renderer::window_to_world` or read `InputFrame::mouse_world`.

### Device-aware UI prompts

The engine tracks the most recently used device (`Input::device` → `InputDevice::Keyboard` or `InputDevice::Gamepad`, filtering worn stick drift below `0.5`):

- `Input::label("jump")` returns `Option<Label>` formatted for the active device (e.g. `SPACE` vs `A`, `A/D` vs `LS`).
- `Input::hint("PRESS {jump} TO JUMP")` substitutes `{action}` placeholders automatically for the active device (`Input::hint_on` targets a specific `InputDevice`).

### Input history and replays

- `Input::keep_history(ticks)` retains per-tick `InputFrame`s for echo recordings (`Input::track(from, to)` produces an `InputTrack`).
- `Engine::record_input` / `Engine::stop_recording` / `Engine::play_input` and `Config::replay_input` record and replay full deterministic `InputLog` sessions.

## `Camera`

`Camera` is plain `Copy` state stored on your `Game` struct (so it snapshots, rewinds, and serializes with your game). By default (`Camera::pixel_snap` is `false`, `Camera::zoom` is `1.0`), it tracks the target's continuous sub-pixel position for smooth HD motion and supports floating-point zoom (`Camera::zoom`, `Camera::set_zoom`, `Camera::zoom_toward`, `Camera::zoom_at` → `Frame::camera_zoom`). Pass `.pixel_snap(true)` for pixel-art games so it tracks the target's **snapped** whole-pixel position and keeps a followed sprite pixel-locked without 1 px jitter.

```rust
// Boot (pixel-art example; omit `.pixel_snap(true)` for smooth HD tracking)
let mut cam = Camera::new(Vec2::new(320.0, 180.0), start_pos)
    .pixel_snap(true)
    .dead_zone(Vec2::new(16.0, 12.0))
    .lead(0.2, 32.0)
    .ease(0.1)
    .bounds(min_world, max_world);
cam.cut(start_pos, None);

// In Game::update (once per tick)
self.cam.follow(player_pos, Some(aim_world_pos));

// In Game::draw
frame.camera(self.cam.at(frame.alpha()));
frame.camera_zoom(self.cam.zoom_at(frame.alpha()));
```

- Call `Camera::follow(target, look)` once per tick in `update`; use `Camera::cut(target, look)` on room transitions or respawns to snap without easing; call `Camera::hold()` on ticks with no target.
- When the target moves further than `Camera::jump` (default 32 px) in one tick, the camera eases across the teleport instead of hard-cutting.
- `Camera::view_rect()` returns `(top_left, bottom_right)` in world pixels for culling.
- Add screen shake via `ctx.fx.shake(strength, ticks)` (drawn automatically) or directly via `Frame::shake(offset)`.

## `Audio`

Audio runs a 64-voice (`MAX_VOICES`), allocation-free mixer on the audio device thread over a lock-free queue (`audio` feature; silent no-op in headless runs or when `Config::audio = false`).

### Loading and playing sounds

- Load WAV or Ogg Vorbis (`ogg` feature) with `Sound::load(path)`, `Sound::load_wav`, `Sound::load_ogg`, `Sound::from_bytes`, or register by name on `ctx.audio` with `Audio::load(name, path)` / `Audio::add(name, sound)`.
- Stream music and other long Ogg Vorbis files with `Sound::load_stream(path)`, `Sound::stream_ogg(bytes)` or `Audio::load_stream(name, path)`. A streamed sound holds the file's bytes, not its samples, and is decoded while it plays. Play it with the same calls as any sound. Keep short effects decoded (`Sound::load`): each play of a streamed sound has its own decoder and half a second of buffer. `Sound::streamed()` and `Sound::memory()` tell the two kinds apart, and `Audio::streams()` counts the streams that are playing.
- Make chip sounds with no file: `Sound::tone(Tone::pulse(0.25))`, `Tone::triangle()`, `Tone::noise(hertz)`, `Tone::short_noise(hertz)` (`voidlith::audio::{Tone, Wave, Envelope}`). A pulse or a triangle is made at middle C; set its frequency with `.hertz(h)` or `.note(n)` (69 is the A at 440 Hz), or play it at a note with `Play::note(n)`. A tone plays like any sound. Unlooped, it sounds for a quarter of a second unless `Play::hold(secs)` says how long; looped, until it is stopped.
- Configure playback with `Play::new(&sound)`:
  - `.volume(f32)`, `.pan(-1.0..=1.0)`, `.pitch(f32)`, `.note(f32)`, `.looped(bool)`, `.loop_from(frame)`, `.loop_between(start, end)`, `.fade_in(secs)`, `.lowpass(hz)`, `.bus(Bus::Music | Bus::Effects | Bus::Interface)`.
  - `.envelope(Envelope { attack, decay, sustain, release })` shapes the loudness of a tone or a recorded sound over its note (seconds, and a level from 0 to 1 for `sustain`), and `.hold(secs)` lets the note go by itself after that long at the sustain level. `Audio::stop` on a voice with an envelope lets it fall over its release; `Audio::fade_out(id, 0.0)` cuts it.
- Trigger voices via `Audio::play(play)` → `VoiceId`, and update live voices with `Audio::set_volume`, `Audio::set_pan`, `Audio::set_pitch`, `Audio::set_lowpass`, `Audio::fade_out`, `Audio::stop`, `Audio::pause`, `Audio::resume`.
- Play a tracker song with `Song::load("tunes/caves.tune", &ctx.audio)?` and `ctx.audio.play_song(&song)` (`voidlith::audio::Song`). It plays in place of the music, on the music bus, and stays on the tick: a rewind, a scrub or a replay moves it to the tick's place, so it plays what it played the first time. A `tune 1` file starts with `tune 1` and `speed <ticks a row>`, names its voices (`voice lead pulse duty 0.25 decay 0.2 sustain 0.5 volume 0.2`; waves `pulse`, `triangle`, `noise`, `noise-short`, `sample <sound name>`), then patterns of rows with one `|`-separated cell for each voice (`C-4 v12`, `... a37`, `---`, `===`), then `order <patterns>` and `loop <index>`. Effects: `v` volume 0 to 15, `a` arpeggio, `u` and `d` slides in hundredths of a semitone a tick, `b` vibrato; `@voice` changes a channel's voice. An error names its line and column. SPEC 16.2 has the whole format. Load a `sample` voice's sound into `ctx.audio` before reading the song.
- Manage music crossfades with `Audio::play_music(play, fade_secs)` (linear: for two copies of one sound in step) and `Audio::cross_fade(play, secs)` (equal power: for unlike pieces), and stop with `Audio::stop_music(fade_secs)`. `Play::fade_curve(Fade::EqualPower)` shapes any fade in; `Command::FadeOut` carries a `curve`.
- Control mixer buses with `Audio::set_master_volume`, `Audio::set_bus_volume`, `Audio::pause_bus`, `Audio::resume_bus`, `Audio::stop_bus`, `Audio::set_reverb(amount, seconds)`, and `Audio::set_bus_reverb(bus, send)`. A sound has a send of its own on top of its bus's, from -1 to 1: `Play::reverb(send)` or `Audio::set_reverb_send(id, send)`, `reverb = 1` in Lua `audio.play`.

### Material sounds

`ctx.audio.materials` is a `MaterialSounds`: `MaterialSounds::made()` gives the engine's own sounds for fire, water, lava, acid, landing, boiling, freezing, blasts and splashes. `set(MaterialEvent::Flowed, sound)` is for a kind, and with `remove` and `get_mut` of a kind it replaces the made sound of each material under it (lava's); `set((MaterialEvent::Flowed, Material::Lava), sound)` is for a kind on one material (a group plays the sound of the material most of its pixels were, else the kind's), and `set_splash_in(Material::Lava, sound)` for splashes in one liquid. `set_made(false)` takes the engine's sounds away and leaves a game's own, and a sound changed through `get_mut` or `splash_mut` counts as the game's own. Lua: `audio.materials(on)`, `audio.material_sound(kind, name, { material = "lava" })` (a `nil` name removes it) and `audio.play_material(kind, pos, { material = "sand" })`; kinds are `caught_fire`, `burning`, `flowed`, `landed`, `boiled`, `froze`, `dissolved`, `blast` and `splash`.

### Spatial audio

Call `Audio::set_listener(pos)` each tick (typically player or camera center) and play world-positioned sounds with `Audio::play_at(play, world_pos)` (updating moving emitters with `Audio::set_position(id, pos)`). The engine automatically computes stereo panning, distance attenuation, solid-wall muffling, room reverb, and time-bubble pitch shifts. With the walk map on, `audio.hearing.around = Some(kind)` also lets a muffled sound be heard by the way round through the walk map (0 to 256 pixels from the listener), louder when that is louder than the wall; off by default.
