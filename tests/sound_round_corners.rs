#![cfg(all(feature = "audio", feature = "sim-world"))]

use voidlith::audio::{Audio, AudioOutput, Heard, Hearing, VoiceId};
use voidlith::headless::HeadlessGame;
use voidlith::prelude::*;
use voidlith::world::tilemap::{LayerDesc, encode_cell};
use voidlith::world::walk::WalkKind;

#[derive(Clone)]
struct Empty;

impl Empty {
    fn init(_: &mut Ctx) -> Self {
        Empty
    }
}

impl Game for Empty {
    fn update(&mut self, _: &mut Ctx) {}
    fn draw(&self, _: &mut Frame) {}
}

const RATE: u32 = 48_000;
const TICK: usize = 800;

fn game() -> (HeadlessGame<Empty>, AudioOutput) {
    let mut cfg = Config::new("test");
    cfg.gfx = GfxConfig { virtual_size: (64, 36), guard: 8, max_sprites: 256, max_particles: 1024, ..Default::default() };
    let (audio, output) = Audio::offline(RATE);
    (HeadlessGame::with_audio(&cfg, 1, audio, Empty::init).unwrap(), output)
}

fn hiss() -> Sound {
    let mut seed = 0x2545_f491u32;
    let samples: Vec<f32> = (0..RATE)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            ((seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.5
        })
        .collect();
    Sound::from_samples(RATE, 1, samples).unwrap()
}

fn render(output: &mut AudioOutput, frames: usize) -> Vec<f32> {
    let mut out = vec![9.0; frames * 2];
    output.render(&mut out);
    out.iter().step_by(2).copied().collect()
}

fn loudness(samples: &[f32]) -> f32 {
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

fn brightness(samples: &[f32]) -> f32 {
    loudness(&samples.windows(2).map(|w| w[1] - w[0]).collect::<Vec<f32>>()) / loudness(samples)
}

fn ticks(h: &mut HeadlessGame<Empty>, output: &mut AudioOutput, n: usize) {
    for _ in 0..n {
        h.step();
        render(output, TICK);
    }
}

fn walk(h: &mut HeadlessGame<Empty>) {
    h.engine.world.enable_walk_map(&[WalkKind::new(4.0, 4.0)]);
}

fn corridor(h: &mut HeadlessGame<Empty>, door_row: i32) -> usize {
    let block = encode_cell(Some(Sprite::WHITE), 0, true);
    let cells = (0..14 * 5).map(|i| if i / 14 == 0 || i / 14 == 4 || i % 14 == 7 { block } else { 0 }).collect();
    let map = h.engine.world.add_tilemap(Vec2::ZERO, (14, 5), (16, 16), vec![LayerDesc { name: "walls".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    h.engine.world.tilemaps[map].set_cell(0, 7, door_row, block);
    map
}

fn set_door(h: &mut HeadlessGame<Empty>, map: usize, row: i32, closed: bool) {
    h.engine.world.tilemaps[map].set_cell(0, 7, row, if closed { encode_cell(Some(Sprite::WHITE), 0, true) } else { 0 });
}

fn wall_with_air_above(h: &mut HeadlessGame<Empty>) {
    let rock = |x: u32, y: u32| (y >= 60 || ((120..136).contains(&x) && y >= 30)).then_some([120, 90, 60, 255]);
    h.engine.world.create_terrain(256, 72, Vec2::ZERO, 10).generate(rock);
}

fn round() -> Hearing {
    Hearing { around: Some(0), ..Hearing::default() }
}

fn volume(h: &HeadlessGame<Empty>, id: VoiceId) -> Heard {
    h.engine.audio.heard_of(id).unwrap()
}

fn close(got: f32, want: f32) {
    assert!((got - want).abs() < 1e-3 * want.abs().max(1.0), "{got} against {want}");
}

#[test]
fn opening_a_door_raises_the_gain_and_the_cutoff() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let map = corridor(&mut h, 2);
    walk(&mut h);
    h.engine.audio.hearing = round();
    let (source, listener) = (Vec2::new(60.0, 40.0), Vec2::new(180.0, 40.0));
    h.engine.audio.set_listener(listener);
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
    ticks(&mut h, &mut output, 12);
    let closed = volume(&h, voice);
    let reach = (420.0 - 120.0) / (420.0 - 48.0);
    close(closed.volume, reach * 0.3);
    close(closed.cutoff, 500.0);
    assert_eq!(h.engine.world.paths().unwrap().counts().1, 1, "one field, made once, and kept while the listener stands still");

    set_door(&mut h, map, 2, false);
    ticks(&mut h, &mut output, 12);
    let open = volume(&h, voice);
    assert!(open.volume > 2.5 * closed.volume, "{open:?} against {closed:?}");
    assert_eq!(open.cutoff, f32::INFINITY);
    close(open.volume, reach);
}

#[test]
fn a_bend_in_open_air_is_louder_than_the_rock_the_line_crosses() {
    let (mut h, mut output) = game();
    let sound = hiss();
    wall_with_air_above(&mut h);
    walk(&mut h);
    let (source, listener) = (Vec2::new(100.0, 52.0), Vec2::new(156.0, 52.0));
    h.engine.audio.set_listener(listener);

    let heard = |h: &mut HeadlessGame<Empty>, output: &mut AudioOutput, around: Option<usize>| {
        h.engine.audio.hearing = Hearing { around, ..Hearing::default() };
        let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(h, output, 1);
        let first = render(output, TICK);
        ticks(h, output, 12);
        let settled = volume(h, voice);
        h.engine.audio.stop(voice);
        ticks(h, output, 2);
        (settled, loudness(&first), brightness(&first))
    };
    let (through, through_loud, through_bright) = heard(&mut h, &mut output, None);
    let (round, round_loud, round_bright) = heard(&mut h, &mut output, Some(0));
    let open = h.engine.audio.hearing.heard(listener, source, 0.0);
    assert!(round.volume > 1.5 * through.volume, "{round:?} against {through:?}");
    assert!(round.volume < open.volume && round.cutoff < f32::INFINITY, "{round:?} against {open:?}");
    assert!(round.cutoff > 2.0 * through.cutoff, "{round:?} against {through:?}");
    assert!(round_loud > through_loud && round_bright > through_bright, "{round_loud} {round_bright} against {through_loud} {through_bright}");
    assert_eq!(round.pan, through.pan, "the pan stays the straight offset");
}

#[test]
fn a_long_way_round_is_no_louder_than_the_wall() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let rock = |x: u32, y: u32| ((120..136).contains(&x) && !(300..320).contains(&y)).then_some([120, 90, 60, 255]);
    h.engine.world.create_terrain(256, 480, Vec2::ZERO, 10).generate(rock);
    walk(&mut h);
    let (source, listener) = (Vec2::new(40.0, 100.0), Vec2::new(200.0, 100.0));
    h.engine.audio.set_listener(listener);
    let heard = |h: &mut HeadlessGame<Empty>, output: &mut AudioOutput, around: Option<usize>| {
        h.engine.audio.hearing = Hearing { around, ..Hearing::default() };
        let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(h, output, 12);
        let settled = volume(h, voice);
        h.engine.audio.stop(voice);
        ticks(h, output, 2);
        settled
    };
    let through = heard(&mut h, &mut output, None);
    let round = heard(&mut h, &mut output, Some(0));
    assert_eq!(round, through);
    assert!(through.volume > 0.0);
}

#[test]
fn with_around_off_nothing_changes() {
    let (mut h, mut output) = game();
    let sound = hiss();
    wall_with_air_above(&mut h);
    walk(&mut h);
    assert_eq!(Hearing::default().around, None);
    let (source, listener) = (Vec2::new(100.0, 52.0), Vec2::new(156.0, 52.0));
    h.engine.audio.set_listener(listener);
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
    ticks(&mut h, &mut output, 12);
    let through = h.engine.audio.hearing.heard(listener, source, 1.0);
    assert_eq!(volume(&h, voice), through);
    assert_eq!(h.engine.world.paths().unwrap().counts(), (0, 0), "no field was made");
}

#[test]
fn with_the_walk_map_off_the_diagnostics_say_so() {
    let (mut h, mut output) = game();
    let sound = hiss();
    wall_with_air_above(&mut h);
    let (source, listener) = (Vec2::new(100.0, 52.0), Vec2::new(156.0, 52.0));
    h.engine.audio.set_listener(listener);
    let line = "hearing.around names walk kind 0, but the walk map is off; sound goes through walls only";
    assert!(h.engine.diagnostics().audio_errors.is_empty());
    h.engine.audio.hearing = round();
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
    ticks(&mut h, &mut output, 12);
    assert_eq!(volume(&h, voice), h.engine.audio.hearing.heard(listener, source, 1.0));
    let report = h.engine.diagnostics();
    assert_eq!(report.audio_errors, vec![line.to_string()]);
    assert_eq!(report.all_errors().iter().filter(|e| e.contains(line)).count(), 1);
    walk(&mut h);
    assert!(h.engine.diagnostics().audio_errors.is_empty());
}

#[test]
fn a_door_off_the_line_is_heard_by_the_way_round_and_opens_and_closes_without_a_jump() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let map = corridor(&mut h, 1);
    walk(&mut h);
    h.engine.audio.hearing = round();
    let (source, listener) = (Vec2::new(60.0, 56.0), Vec2::new(180.0, 56.0));
    h.engine.audio.set_listener(listener);
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
    ticks(&mut h, &mut output, 12);
    let shut = volume(&h, voice);
    close(shut.volume, 0.3 * (420.0 - 120.0) / (420.0 - 48.0));

    set_door(&mut h, map, 1, false);
    let mut last = shut;
    let mut biggest = 0.0f32;
    for _ in 0..30 {
        ticks(&mut h, &mut output, 1);
        let now = volume(&h, voice);
        biggest = biggest.max((now.volume - last.volume).abs());
        last = now;
    }
    assert!(last.volume > 1.5 * shut.volume && last.cutoff > 2.0 * shut.cutoff && last.cutoff.is_finite(), "{last:?} against {shut:?}");
    assert!(biggest < 0.12 * shut.volume.max(last.volume), "no step bigger than a tenth of the muffling: {biggest}");

    let open = last;
    set_door(&mut h, map, 1, true);
    ticks(&mut h, &mut output, 30);
    assert_eq!(volume(&h, voice), shut);
    assert!(open.volume > shut.volume);
}

#[test]
fn a_sound_already_playing_when_a_way_round_opens_ends_as_a_new_one_would() {
    for bend in [160.0, f32::INFINITY] {
        let (mut h, mut output) = game();
        let sound = hiss();
        let map = corridor(&mut h, 1);
        walk(&mut h);
        h.engine.audio.hearing = Hearing { around: Some(0), bend, ..Hearing::default() };
        let source = Vec2::new(60.0, 56.0);
        h.engine.audio.set_listener(Vec2::new(180.0, 56.0));
        let playing = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(&mut h, &mut output, 12);
        set_door(&mut h, map, 1, false);
        ticks(&mut h, &mut output, 30);
        let new = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(&mut h, &mut output, 30);
        assert_eq!(volume(&h, playing), volume(&h, new), "bend {bend}");
    }
}

fn corridor_and_rooms(x: u32, y: u32) -> bool {
    let rooms = [140u32, 280, 420];
    let corridor = (40..600).contains(&x) && (20..44).contains(&y);
    let room = rooms.iter().any(|&r| (r..r + 80).contains(&x) && (60..120).contains(&y));
    let door = rooms.iter().any(|&r| (r..r + 16).contains(&x) && (44..60).contains(&y));
    !(corridor || room || door)
}

#[test]
fn a_listener_walking_past_a_doorway_hears_no_step_where_the_field_moves() {
    let (mut h, mut output) = game();
    let sound = hiss();
    h.engine.world.create_terrain(640, 140, Vec2::ZERO, 10).generate(|x, y| corridor_and_rooms(x, y).then_some([120, 90, 60, 255]));
    walk(&mut h);
    let hearing = round();
    h.engine.audio.hearing = hearing;
    let sources = [180.0, 320.0, 460.0].map(|x| Vec2::new(x, 100.0));
    let voices = sources.map(|at| h.engine.audio.play_at(Play::new(&sound).looped(true), at));
    let mut at = Vec2::new(100.0, 32.0);
    h.engine.audio.set_listener(at);
    ticks(&mut h, &mut output, 12);
    let (stride, muffling_step) = (2.0, 0.1);
    let bound = stride / (hearing.far - hearing.near) + muffling_step * (1.0 - hearing.wall_volume) + 1e-5;
    let mut last = voices.map(|v| volume(&h, v).volume);
    let (mut biggest, mut heard_round) = (0.0f32, false);
    for _ in 0..200 {
        at.x += stride;
        h.engine.audio.set_listener(at);
        ticks(&mut h, &mut output, 1);
        for ((v, source), before) in voices.iter().zip(sources).zip(&mut last) {
            let now = volume(&h, *v);
            biggest = biggest.max((now.volume - *before).abs());
            heard_round |= h.engine.world.solid_between(at, source) >= hearing.wall && now.cutoff > 2.0 * hearing.wall_cutoff;
            *before = now.volume;
        }
    }
    assert!(biggest <= bound, "a step of {biggest} in volume, against {bound}");
    assert!(heard_round, "a sound behind the rock was heard by the way round");
}

#[test]
fn a_door_off_the_line_that_opens_never_overshoots_and_one_that_shuts_never_swells() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let (cols, rows) = (20, 10);
    let block = encode_cell(Some(Sprite::WHITE), 0, true);
    let cells = (0..cols * rows).map(|i| if i / cols == 0 || i / cols == rows - 1 || i % cols == 0 || i % cols == 7 || i % cols == cols - 1 { block } else { 0 }).collect();
    let map = h.engine.world.add_tilemap(Vec2::ZERO, (cols, rows), (16, 16), vec![LayerDesc { name: "walls".into(), layer: 12, cells, ..Default::default() }], Vec::new());
    walk(&mut h);
    h.engine.audio.hearing = round();
    h.engine.audio.set_listener(Vec2::new(180.0, 115.0));
    let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), Vec2::new(60.0, 115.0));
    ticks(&mut h, &mut output, 15);
    let mut follow = |h: &mut HeadlessGame<Empty>, closed: bool| {
        set_door(h, map, 1, closed);
        let mut seen = vec![volume(h, voice).volume];
        for _ in 0..20 {
            ticks(h, &mut output, 1);
            seen.push(volume(h, voice).volume);
        }
        seen
    };
    let opening = follow(&mut h, false);
    let shutting = follow(&mut h, true);
    assert!(opening[20] > opening[0], "{opening:?}");
    assert!(opening.windows(2).all(|w| w[1] >= w[0]), "opening only rises: {opening:?}");
    assert!(shutting.windows(2).all(|w| w[1] <= w[0]), "shutting only falls: {shutting:?}");
}

#[test]
fn a_listener_that_walks_makes_a_field_once_in_sixteen_pixels() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let rock = |x: u32, y: u32| (y >= 60 || ((120..136).contains(&x) && y >= 30)).then_some([120, 90, 60, 255]);
    h.engine.world.create_terrain(1024, 72, Vec2::ZERO, 10).generate(rock);
    walk(&mut h);
    h.engine.audio.hearing = round();
    let voices: Vec<_> = [Vec2::new(100.0, 52.0), Vec2::new(110.0, 40.0), Vec2::new(90.0, 56.0)].iter().map(|&at| h.engine.audio.play_at(Play::new(&sound).looped(true), at)).collect();
    let mut at = Vec2::new(140.0, 52.0);
    h.engine.audio.set_listener(at);
    ticks(&mut h, &mut output, 2);
    let start = h.engine.world.paths().unwrap().counts().1;
    for _ in 0..200 {
        at.x += 2.0;
        h.engine.audio.set_listener(at);
        ticks(&mut h, &mut output, 1);
    }
    let made = h.engine.world.paths().unwrap().counts().1 - start;
    assert!(made <= 400 / 16 + 1, "{made} fields for 400 pixels");
    assert!(voices.iter().all(|&v| volume(&h, v).volume.is_finite()));
}

#[test]
fn a_still_listener_keeps_its_field_while_the_pixels_change_and_the_cells_do_not() {
    let (mut h, mut output) = game();
    let sound = hiss();
    wall_with_air_above(&mut h);
    walk(&mut h);
    h.engine.audio.hearing = round();
    h.engine.audio.set_listener(Vec2::new(156.0, 52.0));
    h.engine.audio.play_at(Play::new(&sound).looped(true), Vec2::new(100.0, 52.0));
    ticks(&mut h, &mut output, 12);
    let read = |h: &HeadlessGame<Empty>| (h.engine.world.walk_map().unwrap().regions_rebuilt(), h.engine.world.paths().unwrap().counts().1);
    let (rebuilt, fields) = read(&h);
    assert_eq!(fields, 1);
    for _ in 0..20 {
        h.engine.world.terrain.as_mut().unwrap().scorch_circle(Vec2::new(128.0, 50.0), 4.0, 0.05);
        ticks(&mut h, &mut output, 1);
    }
    let (rebuilt_after, fields_after) = read(&h);
    assert!(rebuilt_after >= rebuilt + 20, "the scorched region was worked out again each tick: {rebuilt} then {rebuilt_after}");
    assert_eq!(fields_after, 1, "and the field was kept");
}

#[test]
fn a_sound_past_the_reach_of_the_field_goes_through_the_wall_only() {
    let (mut h, mut output) = game();
    let sound = hiss();
    let rock = |x: u32, y: u32| (y >= 60 || ((120..136).contains(&x) && y >= 30)).then_some([120, 90, 60, 255]);
    h.engine.world.create_terrain(1024, 72, Vec2::ZERO, 10).generate(rock);
    walk(&mut h);
    let (source, listener) = (Vec2::new(100.0, 52.0), Vec2::new(400.0, 52.0));
    h.engine.audio.set_listener(listener);
    let mut heard = |h: &mut HeadlessGame<Empty>, around: Option<usize>| {
        h.engine.audio.hearing = Hearing { around, near: 48.0, far: 600.0, ..Hearing::default() };
        let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(h, &mut output, 12);
        let settled = volume(h, voice);
        h.engine.audio.stop(voice);
        ticks(h, &mut output, 2);
        settled
    };
    let through = heard(&mut h, None);
    assert!(through.volume > 0.0);
    assert_eq!(heard(&mut h, Some(0)), through);
    assert_eq!(h.engine.world.paths().unwrap().counts().1, 1);
}

fn both_ways(size: (u32, u32), rock: impl Fn(u32, u32) -> bool, source: Vec2, listener: Vec2) -> (Heard, Heard) {
    let (mut h, mut output) = game();
    let sound = hiss();
    h.engine.world.create_terrain(size.0, size.1, Vec2::ZERO, 10).generate(|x, y| rock(x, y).then_some([120, 90, 60, 255]));
    walk(&mut h);
    h.engine.audio.set_listener(listener);
    let mut heard = |h: &mut HeadlessGame<Empty>, around: Option<usize>| {
        h.engine.audio.hearing = Hearing { around, ..Hearing::default() };
        let voice = h.engine.audio.play_at(Play::new(&sound).looped(true), source);
        ticks(h, &mut output, 12);
        let settled = volume(h, voice);
        h.engine.audio.stop(voice);
        ticks(h, &mut output, 2);
        settled
    };
    (heard(&mut h, None), heard(&mut h, Some(0)))
}

#[test]
fn a_floor_the_walker_does_not_fit_in_is_not_a_way_across() {
    let (through, round) = both_ways((256, 96), |_, y| (44..48).contains(&y), Vec2::new(60.0, 20.0), Vec2::new(118.0, 50.0));
    assert_eq!(round, through);
}

#[test]
fn a_slit_the_walker_cannot_use_is_not_a_way_through() {
    let (through, round) = both_ways((256, 96), |x, y| (113..118).contains(&x) && y != 48, Vec2::new(60.0, 10.0), Vec2::new(119.5, 48.0));
    assert_eq!(round, through);
}

#[test]
fn a_closet_beside_the_listener_does_not_hide_the_way_round() {
    let wall = |x: u32, y: u32| (150..166).contains(&x) && !(70..90).contains(&y);
    let closet = |x: u32, y: u32| (188..200).contains(&x) && (40..56).contains(&y) && !((190..198).contains(&x) && (42..54).contains(&y)) && !((188..190).contains(&x) && y == 48);
    let (source, listener) = (Vec2::new(100.0, 48.0), Vec2::new(185.0, 48.0));
    let (_, without) = both_ways((256, 120), wall, source, listener);
    let (through, with) = both_ways((256, 120), |x, y| wall(x, y) || closet(x, y), source, listener);
    assert!(without.volume > 2.0 * through.volume, "{without:?} against {through:?}");
    assert!((with.volume - without.volume).abs() < 0.05 * without.volume, "{with:?} against {without:?}");
}

#[test]
fn a_way_round_is_never_louder_than_the_open_air() {
    let rock = |x: u32, y: u32| y >= 60 || ((120..136).contains(&x) && y >= 30);
    for (source, listener) in [(Vec2::new(71.0, 53.0), Vec2::new(133.0, 53.0)), (Vec2::new(114.0, 28.0), Vec2::new(43.0, 30.0)), (Vec2::new(141.0, 67.0), Vec2::new(181.0, 27.0))] {
        let (_, round) = both_ways((256, 72), rock, source, listener);
        let open = Hearing::default().heard(listener, source, 0.0);
        assert!(round.volume <= open.volume + 1e-6, "{source} to {listener}: {round:?} against {open:?}");
    }
}

#[test]
fn a_kind_the_walk_map_does_not_have_is_reported() {
    let (mut h, _output) = game();
    walk(&mut h);
    h.engine.audio.hearing = Hearing { around: Some(3), ..Hearing::default() };
    assert_eq!(h.engine.diagnostics().audio_errors, vec!["hearing.around names walk kind 3, but the walk map has 1 kinds; sound goes through walls only".to_string()]);
    h.engine.audio.hearing.around = Some(0);
    assert!(h.engine.diagnostics().audio_errors.is_empty());
}

#[test]
#[ignore]
fn cost() {
    let rock = |x: u32, y: u32| (y >= 60 || ((100..116).contains(&x) && y >= 30) || ((180..196).contains(&x) && y >= 30)).then_some([120, 90, 60, 255]);
    let measure = |around: Option<usize>, walking: bool| {
        let (mut h, mut output) = game();
        h.engine.world.create_terrain(512, 72, Vec2::ZERO, 10).generate(rock);
        walk(&mut h);
        h.engine.audio.hearing = Hearing { around, ..Hearing::default() };
        let sound = hiss();
        for i in 0..16 {
            h.engine.audio.play_at(Play::new(&sound).looped(true), Vec2::new(250.0 - 14.0 * i as f32, 50.0));
        }
        let mut at = Vec2::new(270.0, 52.0);
        h.engine.audio.set_listener(at);
        ticks(&mut h, &mut output, 3);
        let mut batch = |n: usize| {
            let start = std::time::Instant::now();
            for _ in 0..n {
                if walking {
                    at.x = if at.x > 400.0 { 270.0 } else { at.x + 2.0 };
                    h.engine.audio.set_listener(at);
                }
                let e = &mut h.engine;
                e.audio.hear(&e.sim.world, e.sim.time.bubbles());
            }
            start.elapsed().as_secs_f64() * 1e6 / n as f64
        };
        batch(2000);
        let mut runs: Vec<f64> = (0..5).map(|_| batch(2000)).collect();
        runs.sort_by(f64::total_cmp);
        let fields = h.engine.world.paths().map_or(0, |p| p.counts().1);
        (runs[2], fields)
    };
    let (unset, _) = measure(None, false);
    let (still, still_fields) = measure(Some(0), false);
    let (walking, walking_fields) = measure(Some(0), true);
    println!("hear, 16 sounds: around unset {unset:.2} us, around set and still {still:.2} us ({still_fields} fields), walking {walking:.2} us ({walking_fields} fields)");
}

#[cfg(feature = "save")]
#[test]
fn a_report_saved_before_audio_errors_existed_still_reads() {
    let old = r#"{"asset_errors":[],"script_errors":[],"tuning_errors":[],"shader_errors":[],"foresight_error":null}"#;
    let report: voidlith::engine::DiagnosticReport = serde_json::from_str(old).unwrap();
    assert!(report.audio_errors.is_empty());
}
