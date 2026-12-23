//! The engine's Tiled project, `assets/tiled/voidlith.tiled-project`: its classes, the
//! typed values a map made with it loads with, the members Tiled leaves out, and the lights
//! of `light` objects (SPEC.md section 8.8). The map is made by
//! `tests/assets/tiled/project/make.mjs`, and saved by Tiled itself.

use voidlith::world::tilemap::{MapObject, Prop};
use voidlith::headless::{Headless, save_png};
use voidlith::prelude::*;
use serde_json::Value;
use std::path::Path;

const DIR: &str = "tests/assets/tiled/project";

fn renderer() -> Headless {
    Headless::new(GfxConfig { virtual_size: (128, 96), guard: 8, max_sprites: 256, max_particles: 64, ..Default::default() }, 1).unwrap()
}

fn object<'a>(objects: &'a [MapObject], name: &str) -> &'a MapObject {
    objects.iter().find(|o| o.name == name).unwrap_or_else(|| panic!("no object '{name}'"))
}

#[test]
fn the_project_lists_the_engine_classes() {
    let doc: Value = serde_json::from_str(&std::fs::read_to_string("assets/tiled/voidlith.tiled-project").unwrap()).unwrap();
    let types = doc["propertyTypes"].as_array().unwrap();
    let class = |name: &str| types.iter().find(|t| t["name"] == name).unwrap_or_else(|| panic!("no type '{name}'"));
    let use_as = |name: &str| class(name)["useAs"].as_array().unwrap().iter().map(|u| u.as_str().unwrap().to_string()).collect::<Vec<_>>();
    let members = |name: &str| class(name)["members"].as_array().unwrap().iter().map(|m| m["name"].as_str().unwrap().to_string()).collect::<Vec<_>>();
    for name in ["player", "spawn", "light", "sound", "door", "bubble"] {
        assert!(use_as(name).contains(&"object".to_string()), "{name} is an object class");
    }
    assert_eq!(use_as("tile"), ["tile", "tileset"]);
    assert_eq!(members("tile"), ["aseprite", "emissive", "material", "normals", "passable", "solid"]);
    assert_eq!(members("tile_layer"), ["layer", "material", "passable", "solid", "terrain"]);
    assert_eq!(members("object_layer"), ["draw", "layer", "ysort"]);
    assert_eq!(members("spawn"), ["behaviour", "sheet", "tags"]);
    assert_eq!(members("light"), ["angle", "color", "direction", "height", "intensity", "kind", "radius", "shadow", "softness"]);
    assert_eq!(members("door"), ["map", "to"]);
    assert_eq!(class("light_kind")["values"], serde_json::json!(["point", "spot"]));
    assert_eq!(class("light_shadow")["values"], serde_json::json!(["none", "hard", "soft"]));
}

/// Every class's object, with what it sets and what the project gives it.
fn check_typed_values(file: &str) {
    let mut h = renderer();
    let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/{file}"), Vec2::ZERO, 10).unwrap();
    let map = &h.world.tilemaps[index];
    let dir = Path::new(DIR);
    let o = &map.objects;
    assert_eq!(o.iter().map(|o| (o.id, o.class.as_str())).collect::<Vec<_>>(), [(1, "player"), (2, "spawn"), (3, "light"), (4, "light"), (5, "sound"), (6, "door"), (7, "bubble")], "{file}");

    let hero = object(o, "hero");
    assert_eq!((hero.text("tags"), hero.text("sheet"), hero.text("behaviour")), (Some("player,hero"), Some("player"), Some("player")), "{file}: the player's sheet and behaviour are the project's");
    let slime = object(o, "slime");
    assert_eq!((slime.text("sheet"), slime.text("behaviour"), slime.text("tags")), (Some("slime"), Some("slime"), Some("enemy")));
    assert_eq!(slime.object("follows"), Some(1), "{file}: an object property");
    assert_eq!(map.object(1).map(|o| o.name.as_str()), Some("hero"));
    let cry = slime.members("cry").expect("a class property");
    let member = |k: &str| cry.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    assert_eq!(member("file"), Some(Prop::File(dir.join("cry.wav"))), "{file}: a class's file member, joined to the map's folder");
    assert_eq!((member("volume"), member("pitch")), (Some(Prop::Number(1.0)), Some(Prop::Number(1.0))), "{file}: a class's members left out take the project's values");

    let beam = object(o, "beam");
    assert_eq!(beam.prop("color"), Some(&Prop::Color([0x40, 0xc0, 0xff, 0xff])));
    assert_eq!(beam.color("color", Color::BLACK), Color::rgb8(0x40, 0xc0, 0xff));
    assert_eq!((beam.text("kind"), beam.text("shadow"), beam.number("radius", 0.0), beam.number("height", 0.0)), (Some("spot"), Some("none"), 40.0, 12.0));
    let lamp = object(o, "lamp");
    assert_eq!((lamp.text("kind"), lamp.number("radius", 0.0), lamp.color("color", Color::BLACK), lamp.pos), (Some("point"), 64.0, Color::WHITE, Vec2::new(32.0, 48.0)));
    assert!(lamp.drawn && beam.drawn, "the engine lights the light objects of a visible layer");

    let hum = object(o, "hum");
    assert_eq!((hum.file("file"), hum.number("volume", 0.0), hum.number("pitch", 0.0)), (Some(dir.join("hum.wav").as_path()), 0.5, 1.0));
    let exit = object(o, "exit");
    assert_eq!((exit.file("map"), exit.text("to")), (Some(dir.join("other.tmx").as_path()), Some("entry")));
    assert_eq!(object(o, "slow").number("rate", 0.0), 0.25);

    // The layers' classes: `layer` left at the project's -1 stacks them in file order.
    assert_eq!(map.layers[0].layer, 10);
    assert_eq!(hero.layer, 11);
}

#[test]
fn a_map_made_with_the_project_loads_with_typed_values() {
    check_typed_values("classes.tmj");
    check_typed_values("classes.tmx");
}

/// What the engine fills in for the members a map leaves out is what Tiled itself writes
/// when told to resolve them.
#[test]
fn members_left_out_are_what_tiled_resolves() {
    let mut h = renderer();
    let ours = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/classes.tmj"), Vec2::ZERO, 10).unwrap();
    let tiled = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/classes_resolved.tmj"), Vec2::ZERO, 10).unwrap();
    let sorted = |o: &MapObject| {
        let mut p = o.props.clone();
        p.sort_by(|a, b| a.0.cmp(&b.0));
        // Tiled writes the file of a class member it resolves as an absolute path.
        for (_, v) in &mut p {
            if let Prop::Class(m) = v {
                m.sort_by(|a, b| a.0.cmp(&b.0));
                for (_, f) in m {
                    if let Prop::File(f) = f {
                        *f = f.canonicalize().unwrap_or(f.clone());
                    }
                }
            }
        }
        p
    };
    let (a, b) = (&h.world.tilemaps[ours].objects, &h.world.tilemaps[tiled].objects);
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(sorted(x), sorted(y), "object '{}'", x.name);
    }
}

/// The light the engine draws for a `light` object with nothing set is the one a game gets
/// from `MapObject::light` without the project: the code's defaults are the project's.
#[test]
fn the_code_defaults_of_a_light_are_the_projects() {
    let mut h = renderer();
    let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/classes.tmj"), Vec2::ZERO, 10).unwrap();
    let lamp = object(&h.world.tilemaps[index].objects, "lamp");
    let bare = MapObject { class: "light".into(), pos: lamp.pos, ..Default::default() };
    let (a, b) = (lamp.light().unwrap(), bare.light().unwrap());
    assert_eq!((a.pos, a.radius, a.color, a.intensity, a.height, a.shadow), (b.pos, b.radius, b.color, b.intensity, b.height, b.shadow));
    assert!(MapObject { class: "torch".into(), ..Default::default() }.light().is_none());
}

fn brightness(img: &(u32, u32, Vec<u8>), x: u32, y: u32) -> [u32; 3] {
    let i = ((y * img.0 + x) * 4) as usize;
    [img.2[i] as u32, img.2[i + 1] as u32, img.2[i + 2] as u32]
}

#[test]
fn light_objects_light_the_map() {
    let mut h = renderer();
    h.renderer.settings.lighting = true;
    h.renderer.settings.ambient = Color::linear(0.02, 0.02, 0.02);
    let index = voidlith::tiled::load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/classes.tmj"), Vec2::ZERO, 10).unwrap();
    let shot = |h: &mut Headless| {
        let mut f = h.renderer.begin_frame();
        f.camera(Vec2::new(64.0, 48.0));
        h.render();
        h.renderer.read_final()
    };
    let lit = shot(&mut h);
    for o in &mut h.world.tilemaps[index].objects {
        o.drawn = false;
    }
    let dark = shot(&mut h);
    std::fs::create_dir_all("target/shots/73c").unwrap();
    save_png("target/shots/73c/lights.png", lit.0, lit.1, &lit.2).unwrap();
    save_png("target/shots/73c/lights_off.png", dark.0, dark.1, &dark.2).unwrap();

    let sum = |c: [u32; 3]| c.iter().sum::<u32>();
    // Under the white point light, the grey floor is lit; with the lights off it is not.
    let (under, off) = (brightness(&lit, 32, 50), brightness(&dark, 32, 50));
    assert!(sum(under) > sum(off) + 150, "the lamp lights its floor: {under:?} against {off:?}");
    // The blue spot shines left (180°): lit and blue to its left, dark to its right.
    let (left, right) = (brightness(&lit, 84, 48), brightness(&lit, 108, 48));
    assert!(left[2] > left[0] + 30 && sum(left) > sum(brightness(&dark, 84, 48)) + 100, "the spot lights the floor to its left in its colour: {left:?}");
    assert!(sum(right) < sum(left) / 3, "the spot leaves the floor to its right dark: {right:?} against {left:?}");
    assert_eq!(h.world.tilemaps[index].objects.iter().filter_map(MapObject::light).count(), 2);
}
