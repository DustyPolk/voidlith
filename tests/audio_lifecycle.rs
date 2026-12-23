//! Pure-CPU `Audio` lifecycle, controller, and `step_world` tests.
//!
//! Every test here runs directly over `Audio::offline` / `AudioOutput::render` with zero GPU
//! initialization and zero OS audio hardware (`cpal`).

use glam::Vec2;
use voidlith::audio::{Audio, AudioOutput, Bus, MAX_VOICES, Play, Sound};
use voidlith::sim::SimState;
use voidlith::sim::bubbles::{BubbleShape, Bubbles};

const RATE: u32 = 48_000;
const TICK: usize = 800;

fn steady(level: f32, frames: usize) -> Sound {
    Sound::from_samples(RATE, 1, vec![level; frames]).unwrap()
}

fn render_frames(out: &mut AudioOutput, frames: usize) -> Vec<f32> {
    let mut buf = vec![0.0; frames * 2];
    out.render(&mut buf);
    buf
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().map(|s| s.abs()).fold(0.0f32, f32::max)
}

#[test]
fn play_at_then_stop_all_in_same_tick_never_reaches_mixer() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let tone = steady(0.5, RATE as usize);
    audio.set_listener(Vec2::ZERO);
    let sim = SimState::new(60, 1, 16);

    let id = audio.play_at(Play::new(&tone).looped(true), Vec2::new(10.0, 0.0));
    audio.stop_all();
    audio.hear(&sim.world, &Bubbles::default());

    let samples = render_frames(&mut out, TICK * 2);
    assert_eq!(out.mixer().active(), 0, "stopped unsent play_at must never start in mixer");
    assert!(!out.mixer().is_playing(id));
    assert_eq!(peak(&samples), 0.0, "stopped unsent play_at must produce silence");
    assert_eq!(audio.placed(), 0, "unsent play_at must be removed from spatial tracking");
}

#[test]
fn play_at_then_stop_bus_in_same_tick_discards_only_matching_bus() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let tone = steady(0.4, RATE as usize);
    audio.set_listener(Vec2::ZERO);
    let sim = SimState::new(60, 1, 16);

    let fx = audio.play_at(Play::new(&tone).looped(true).bus(Bus::Effects), Vec2::new(10.0, 0.0));
    let ui = audio.play_at(Play::new(&tone).looped(true).bus(Bus::Interface), Vec2::new(10.0, 0.0));
    audio.stop_bus(Bus::Effects);
    audio.hear(&sim.world, &Bubbles::default());

    let samples = render_frames(&mut out, TICK);
    assert!(!out.mixer().is_playing(fx), "unsent Effects play_at must be discarded by stop_bus(Effects)");
    assert!(out.mixer().is_playing(ui), "unsent Interface play_at must survive stop_bus(Effects)");
    assert!(peak(&samples) > 0.3, "surviving Interface sound must still be heard");
    assert_eq!(audio.placed(), 1);
}

#[test]
fn music_handle_clears_on_stop_bus_stop_all_stop_id_and_eviction() {
    let tone = steady(0.25, RATE as usize);

    // stop(music_id)
    {
        let (mut audio, mut out) = Audio::offline(RATE);
        let id = audio.play_music(&tone, 0.0);
        assert_eq!(audio.music(), Some(id));
        audio.stop(id);
        assert_eq!(audio.music(), None, "stop(music_id) must clear music handle");
        render_frames(&mut out, TICK);
        audio.update();
        assert_eq!(audio.music(), None);
    }

    // fade_out(music_id, ...)
    {
        let (mut audio, _out) = Audio::offline(RATE);
        let id = audio.play_music(&tone, 0.0);
        audio.fade_out(id, 0.05);
        assert_eq!(audio.music(), None, "fade_out(music_id) must clear music handle");
    }

    // stop_bus(Bus::Music) clears music; stop_bus(Bus::Effects) does not
    {
        let (mut audio, _out) = Audio::offline(RATE);
        let id = audio.play_music(&tone, 0.0);
        audio.stop_bus(Bus::Effects);
        assert_eq!(audio.music(), Some(id), "stop_bus(Effects) must leave music handle intact");
        audio.stop_bus(Bus::Music);
        assert_eq!(audio.music(), None, "stop_bus(Music) must clear music handle");
    }

    // stop_all()
    {
        let (mut audio, _out) = Audio::offline(RATE);
        let _id = audio.play_music(&tone, 0.0);
        audio.stop_all();
        assert_eq!(audio.music(), None, "stop_all must clear music handle");
    }

    // 64-voice mixer eviction + Retired via audio.update()
    {
        let (mut audio, mut out) = Audio::offline(RATE);
        let id = audio.play_music(&tone, 0.0);
        render_frames(&mut out, 16);
        assert!(out.mixer().is_playing(id));
        // Fill all MAX_VOICES slots with looped sounds to evict the oldest (music).
        for _ in 0..MAX_VOICES {
            audio.play(Play::new(&tone).looped(true));
        }
        render_frames(&mut out, 16);
        assert!(!out.mixer().is_playing(id), "music voice should have been evicted by 64 newer loops");
        audio.update();
        assert_eq!(audio.music(), None, "Retired from mixer eviction must clear music handle");
    }
}

#[test]
fn spatial_time_bubble_pauses_and_scales_pitch_without_gpu() {
    let (mut audio, mut out) = Audio::offline(RATE);
    let tone = steady(0.5, RATE as usize * 4);
    audio.set_listener(Vec2::ZERO);
    let sim = SimState::new(60, 1, 16);
    let pos = Vec2::new(20.0, 0.0);
    let id = audio.play_at(Play::new(&tone).looped(true), pos);

    // Normal tick: starts playing at full volume.
    audio.hear(&sim.world, &Bubbles::default());
    let open = render_frames(&mut out, TICK);
    assert!(out.mixer().is_playing(id));
    assert!(!out.mixer().is_paused(id));
    assert!(peak(&open) > 0.45);

    // Enter a frozen bubble: mixer pauses the voice and holds position.
    let mut frozen = Bubbles::default();
    assert!(frozen.set(1, BubbleShape::circle(pos, 50.0), 0.0));
    audio.hear(&sim.world, &frozen);
    render_frames(&mut out, TICK);
    assert!(out.mixer().is_paused(id), "frozen time bubble must hold placed voice");
    let held = out.mixer().position(id).unwrap();
    render_frames(&mut out, TICK);
    assert_eq!(out.mixer().position(id), Some(held), "held voice must not advance");

    // Game also pauses while frozen; popping the bubble leaves it paused until resume.
    audio.pause(id);
    audio.hear(&sim.world, &Bubbles::default());
    render_frames(&mut out, TICK);
    assert!(out.mixer().is_paused(id), "game pause must persist after bubble ends");

    audio.resume(id);
    let resumed = render_frames(&mut out, TICK);
    assert!(!out.mixer().is_paused(id));
    assert!(peak(&resumed) > 0.45);
}

#[cfg(feature = "sim-weather")]
mod weather_lifecycle {
    use super::*;
    use voidlith::audio::WeatherSounds;
    use voidlith::sim::weather::Readings;

    fn rain_readings() -> Readings {
        Readings { cover: 1.0, rain: 0.9, ..Default::default() }
    }

    fn setup_raining_audio() -> (Audio, AudioOutput) {
        let (mut audio, mut out) = Audio::offline(RATE);
        audio.weather = WeatherSounds {
            rain_light: Some(steady(0.4, RATE as usize)),
            rain_heavy: Some(steady(0.4, RATE as usize)),
            wind: None,
            thunder: None,
            ..WeatherSounds::default()
        };
        let sim = SimState::new(60, 1, 16);
        audio.hear_weather(Some(&rain_readings()), Vec2::ZERO, 0.0, &[], &sim.world);
        let heard = render_frames(&mut out, TICK);
        assert!(out.mixer().active() >= 1 && peak(&heard) > 0.1, "rain loop should start");
        (audio, out)
    }

    #[test]
    fn weather_loop_restarts_after_stop_all() {
        let (mut audio, mut out) = setup_raining_audio();
        let sim = SimState::new(60, 1, 16);

        audio.stop_all();
        render_frames(&mut out, TICK);
        audio.update();
        assert_eq!(out.mixer().active(), 0, "stop_all must stop active weather loops");

        audio.hear_weather(Some(&rain_readings()), Vec2::ZERO, 0.0, &[], &sim.world);
        let restarted = render_frames(&mut out, TICK);
        assert!(out.mixer().active() >= 1, "weather loop must restart after stop_all");
        assert!(peak(&restarted) > 0.1, "restarted weather loop must be audible");
    }

    #[test]
    fn weather_loop_restarts_after_stop_bus_effects() {
        let (mut audio, mut out) = setup_raining_audio();
        let sim = SimState::new(60, 1, 16);

        audio.stop_bus(Bus::Effects);
        render_frames(&mut out, TICK);
        audio.update();
        assert_eq!(out.mixer().active(), 0);

        audio.hear_weather(Some(&rain_readings()), Vec2::ZERO, 0.0, &[], &sim.world);
        let restarted = render_frames(&mut out, TICK);
        assert!(out.mixer().active() >= 1, "weather loop must restart after stop_bus(Effects)");
        assert!(peak(&restarted) > 0.1);
    }

    #[test]
    fn weather_loop_restarts_after_mixer_eviction() {
        let (mut audio, mut out) = setup_raining_audio();
        let sim = SimState::new(60, 1, 16);
        let filler = steady(0.0, RATE as usize);

        // Evict the weather loop by starting MAX_VOICES newer loops, then stop those fillers.
        let mut fillers = Vec::new();
        for _ in 0..MAX_VOICES {
            fillers.push(audio.play(Play::new(&filler).looped(true).bus(Bus::Interface)));
        }
        render_frames(&mut out, 32);
        // Drain Retired notifications from eviction!
        audio.update();
        for id in fillers {
            audio.stop(id);
        }
        render_frames(&mut out, TICK);
        audio.update();
        assert_eq!(out.mixer().active(), 0, "all filler voices stopped and weather loop was evicted");

        // Next weather tick must notice the eviction and restart the rain loop cleanly.
        audio.hear_weather(Some(&rain_readings()), Vec2::ZERO, 0.0, &[], &sim.world);
        let restarted = render_frames(&mut out, TICK);
        assert!(out.mixer().active() >= 1, "weather loop must restart after 64-voice eviction");
        assert!(peak(&restarted) > 0.1, "restarted weather loop after eviction must be audible");
    }
}

#[cfg(feature = "sim-world")]
mod material_lifecycle {
    use super::*;
    use voidlith::audio::{MATERIAL_VOICES, MaterialSounds};
    use voidlith::world::World;
    use voidlith::world::events::MaterialEvent;
    use voidlith::world::materials::Material;

    #[test]
    fn unsent_material_sound_discarded_by_stop_all_does_not_leak_budget() {
        let (mut audio, mut out) = Audio::offline(RATE);
        audio.set_listener(Vec2::new(32.0, 32.0));
        let mut ms = MaterialSounds::default();
        ms.set(MaterialEvent::Burning, steady(0.3, RATE as usize));
        audio.materials = ms;

        let mut world = World::new();
        let terrain = world.create_terrain(64, 64, Vec2::ZERO, 10);
        terrain.generate_materials(|x, y| ((20..40).contains(&x) && (20..30).contains(&y)).then_some(([120, 80, 40, 255], Material::Wood)));
        terrain.ignite_circle(Vec2::new(30.0, 25.0), 4.0);
        world.simulate_materials(1, 0.0, &Bubbles::default());

        audio.hear_materials(
            world.terrain.as_ref().map(|t| t.events()),
            #[cfg(feature = "sim-actors")]
            &[],
        );
        assert!(audio.material_voices() >= 1, "burning terrain should reserve a material voice");

        // Stop everything BEFORE `hear()` sends the buffered `play_at` to the mixer.
        audio.stop_all();
        audio.hear(&world, &Bubbles::default());
        render_frames(&mut out, TICK);
        audio.update();

        assert_eq!(out.mixer().active(), 0);
        assert_eq!(audio.material_voices(), 0, "discarded unsent material voice must free its budget slot");
        assert!(audio.material_voices() <= MATERIAL_VOICES);
    }

    #[test]
    fn material_voice_budget_caps_at_material_voices_without_gpu() {
        let (mut audio, mut out) = Audio::offline(RATE);
        audio.set_listener(Vec2::new(64.0, 32.0));
        let mut ms = MaterialSounds::default();
        // Zero gap + long sound so every tick queues new brief sounds until the budget fills.
        ms.set(MaterialEvent::Landed, steady(0.2, RATE as usize * 2));
        ms.get_mut(MaterialEvent::Landed).unwrap().gap = 0;
        audio.materials = ms;

        let mut world = World::new();
        let terrain = world.create_terrain(128, 64, Vec2::ZERO, 10);
        terrain.generate_materials(|_x, y| (y >= 56).then_some(([90, 80, 70, 255], Material::Rock)));

        let mut max_voices = 0usize;
        for tick in 0..80u64 {
            // Pour sand across several spread-out columns so multiple groups land every tick.
            for col in 0..4 {
                let x = 20.5 + col as f32 * 28.0;
                world.terrain.as_mut().unwrap().paint_material(Vec2::new(x, 48.0), 1.5, [220, 190, 110, 255], Material::Sand);
            }
            world.simulate_materials(tick, 0.0, &Bubbles::default());
            audio.hear_materials(
                world.terrain.as_ref().map(|t| t.events()),
                #[cfg(feature = "sim-actors")]
                &[],
            );
            audio.hear(&world, &Bubbles::default());
            max_voices = max_voices.max(audio.material_voices());
            assert!(audio.material_voices() <= MATERIAL_VOICES, "material voices exceeded cap: {}", audio.material_voices());
            render_frames(&mut out, TICK);
            audio.update();
        }
        assert_eq!(max_voices, MATERIAL_VOICES, "test should saturate MATERIAL_VOICES budget directly on Audio");
    }

    #[test]
    fn spatial_attenuation_and_room_reverb_update_without_gpu() {
        let (mut audio, mut out) = Audio::offline(RATE);
        audio.hearing.reverb = true;
        audio.hearing.room = 60.0;

        let mut world = World::new();
        // Enclosed room around (64, 64) with 16px rock walls vs open space beyond.
        world.create_terrain(256, 128, Vec2::ZERO, 10).generate_materials(|x, y| {
            let wall = (((24..40).contains(&x) || (88..104).contains(&x)) && (24..104).contains(&y))
                || (((24..40).contains(&y) || (88..104).contains(&y)) && (24..104).contains(&x));
            wall.then_some(([100, 90, 80, 255], Material::Rock))
        });

        let tone = steady(0.5, RATE as usize);
        audio.set_listener(Vec2::new(64.0, 64.0));
        let voice = audio.play_at(Play::new(&tone).looped(true), Vec2::new(164.0, 64.0));
        audio.hear(&world, &Bubbles::default());
        render_frames(&mut out, TICK);

        let (cave_amount, cave_seconds) = audio.room_reverb();
        assert!(cave_amount > 0.05 && cave_seconds > 0.3, "enclosed room should activate reverb: ({cave_amount}, {cave_seconds})");
        let heard = audio.heard_of(voice).expect("placed voice should report heard_of after hear()");
        assert!(heard.pan > 0.3, "source to the right should pan right: {heard:?}");
        assert!(heard.volume < 0.5 && heard.cutoff < 1000.0, "source 100px away behind a 16px wall should attenuate and muffle: {heard:?}");

        // Turning reverb off zeroes room_reverb on the next hear().
        audio.hearing.reverb = false;
        audio.hear(&world, &Bubbles::default());
        assert_eq!(audio.room_reverb().0, 0.0);
    }
}

#[cfg(all(feature = "sim-world", feature = "sim-weather"))]
#[test]
fn step_world_drives_weather_materials_and_spatial_together() {
    use voidlith::audio::{MaterialSounds, WeatherSounds};
    use voidlith::sim::weather::Readings;
    use voidlith::world::events::MaterialEvent;
    use voidlith::world::materials::Material;

    let (mut audio, mut out) = Audio::offline(RATE);
    let mut sim = SimState::new(60, 1, 16);
    sim.weather.set(Readings { cover: 1.0, rain: 0.8, ..Default::default() });
    let terrain = sim.world.create_terrain(64, 64, Vec2::ZERO, 10);
    terrain.generate_materials(|x, y| ((20..40).contains(&x) && (20..30).contains(&y)).then_some(([120, 80, 40, 255], Material::Wood)));
    terrain.ignite_circle(Vec2::new(30.0, 25.0), 4.0);
    sim.world.simulate_materials(1, 0.0, sim.time.bubbles());

    audio.set_listener(Vec2::new(32.0, 32.0));
    audio.weather = WeatherSounds {
        rain_heavy: Some(steady(0.3, RATE as usize)),
        ..WeatherSounds::default()
    };
    let mut ms = MaterialSounds::default();
    ms.set(MaterialEvent::Burning, steady(0.3, RATE as usize));
    audio.materials = ms;
    let placed = audio.play_at(Play::new(&steady(0.2, RATE as usize)).looped(true), Vec2::new(40.0, 32.0));

    audio.step_world(&sim);
    let samples = render_frames(&mut out, TICK);

    assert!(out.mixer().is_playing(placed), "step_world must flush placed sounds");
    assert!(audio.material_voices() >= 1, "step_world must drive material audio");
    assert!(out.mixer().active() >= 3, "step_world must start weather, material, and placed voices (active={})", out.mixer().active());
    assert!(peak(&samples) > 0.2);
}

#[cfg(feature = "ogg")]
#[test]
fn ogg_streaming_works_on_pure_cpu_audio_without_cpal() {
    use voidlith::audio::{Command, Feeder, Mixer, VoiceId};

    let bytes = include_bytes!("assets/sides.ogg");
    let decoded = Sound::from_ogg(bytes).unwrap();
    let streamed = Sound::stream_ogg(bytes).unwrap();
    assert!(streamed.streamed(), "stream_ogg must stream-decode whenever feature = \"ogg\" is on (even without cpal)");

    // Type-safe transport contract: Command::play rejects streamed sounds; Feeder::play pairs StreamEnd.
    assert!(Command::play(VoiceId(1), Play::new(&streamed)).is_err());
    let mut feeder = Feeder::new();
    let cmd = feeder.play(VoiceId(1), Play::new(&streamed));
    assert!(matches!(&cmd, Command::Play { play, .. } if play.is_streamed()));
    let mut mixer = Mixer::new(RATE);
    mixer.apply(cmd);
    assert!(mixer.is_playing(VoiceId(1)));

    // End-to-end pure-CPU Audio::offline streaming matches decoded bit-for-bit.
    let render_all = |sound: &Sound| {
        let (mut audio, mut out) = Audio::offline(RATE);
        audio.play(sound);
        let mut all = Vec::new();
        for _ in 0..15 {
            audio.update();
            all.extend(render_frames(&mut out, TICK));
        }
        all
    };
    let got = render_all(&streamed);
    let want = render_all(&decoded);
    assert!(peak(&want) > 0.01);
    assert_eq!(got.len(), want.len());
    assert!(got.iter().zip(&want).all(|(a, b)| a.to_bits() == b.to_bits()), "streamed offline render must match decoded bit-for-bit without cpal");
}
