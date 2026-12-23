#![cfg(feature = "lua")]

use voidlith::assets::Assets;
use voidlith::audio::Audio;
use voidlith::engine::tuning::Tuning;
use voidlith::engine::world_ctx::WorldCtx;
use voidlith::prelude::*;
use voidlith::script::Scripts;
use voidlith::sim::SimState;
use voidlith_sim::files::{self, Pack};

const WALKER: &str = "return { update = function(self) self.pos = self.pos + vec2(2, 0) end }";

#[test]
fn scripts_load_from_a_mounted_asset_pack() {
    let path = "packed-only/scripts/walker.luau";
    assert!(!std::path::Path::new(path).exists(), "the script must come from the pack, not the disk");
    let mut pack = Pack::new();
    pack.insert(path, WALKER.as_bytes().to_vec());
    files::mount(pack).unwrap();

    let mut sim = SimState::new(60, 7, 8);
    let mut scripts = Scripts::new(8).expect("Lua host");
    let (mut input, assets, mut audio, mut tuning) = (Input::default(), Assets::default(), Audio::silent(), Tuning::default());

    scripts.load_file("walker", path).expect("a script in the pack loads by its path");
    let missing = scripts.load_file("ghost", "packed-only/scripts/ghost.luau").unwrap_err();
    assert!(missing.contains("packed-only/scripts/ghost.luau"), "a script in neither place is refused by name: {missing}");

    let id = sim.actors.spawn(Actor { gravity: 0.0, collides: false, ..Actor::at(Vec2::new(5.0, 10.0)) }).unwrap();
    let mut ctx = WorldCtx { sim: &mut sim, gfx: None, assets: &assets, input: &mut input, audio: &mut audio, tuning: &mut tuning };
    scripts.attach(&mut ctx, id, "walker");
    for _ in 0..3 {
        scripts.tick(&mut ctx);
        ctx.sim.time.tick += 1;
        scripts.reload_now();
    }

    assert_eq!(scripts.take_errors(), Vec::<String>::new(), "a reload check on a packed script reports nothing");
    assert_eq!(sim.actors.get(id).unwrap().pos, Vec2::new(11.0, 10.0), "the packed script ran for three ticks");
}
