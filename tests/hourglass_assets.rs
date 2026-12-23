//! Hourglass's art and audio: every file of the asset contract
//! under `assets/hourglass/` loads through the engine's own loaders, and every image uses
//! only the 32 colours of the approved style sheet.
//!
//! The colours below are the style sheet's. They
//! are written out here, not read from `palette.hex`, so a changed palette file fails.

use voidlith::assets::{AnimDirection, Assets, Decoded, Tag, decode_aseprite, decode_image};
use voidlith::prelude::*;
use voidlith::gfx::font::FontGrid;
use std::collections::BTreeSet;

const DIR: &str = "assets/hourglass";

/// The 32 colours of the approved style sheet, in file order.
const COLOURS: [&str; 32] = [
    "0a0a12", "151627", "2b2733", "443c45", "665248", "8a7a72", "a3804f", "d4b27a", "1c3a5a", "2a6080", "4a96b0", "8cd0dc", "7a1c12", "c8401a", "f08a24", "ffd166",
    "1a3d3a", "2e8c74", "6fe0b0", "2a3324", "4a5530", "7a7a3c", "6a2a30", "a8443a", "c07858", "ecb48c", "232540", "34385a", "50597a", "8a94ad", "6e4a6a", "eef0e8",
];

fn palette_set() -> BTreeSet<[u8; 3]> {
    COLOURS.iter().map(|h| [0, 2, 4].map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap())).collect()
}

/// Every pixel of an RGBA image is fully transparent, or opaque and one of the 32 colours.
fn assert_on_palette(what: &str, rgba: &[u8]) {
    let ok = palette_set();
    let mut bad = BTreeSet::new();
    for p in rgba.chunks_exact(4) {
        if p[3] == 0 {
            continue;
        }
        if p[3] != 255 || !ok.contains(&[p[0], p[1], p[2]]) {
            bad.insert(format!("{:02x}{:02x}{:02x}/{}", p[0], p[1], p[2], p[3]));
        }
    }
    assert!(bad.is_empty(), "{what} has pixels off the palette: {:?}", bad.iter().take(8).collect::<Vec<_>>());
}

#[test]
fn the_palette_file_holds_the_32_colours_and_a_ramp_per_material() {
    let palette = Palette::load(format!("{DIR}/palette.hex")).unwrap();
    let loaded: BTreeSet<[u8; 3]> = palette.colors.iter().map(|c| c.to_rgb8()).collect();
    assert_eq!(palette.colors.len(), 32);
    assert_eq!(loaded, palette_set());
    // rock, sand, water, lava, fungus glow, foliage, cloth, skin, night sky, dawn sky.
    assert_eq!(palette.ramps().len(), 10);
    // Water and lava own their colours, so colour cycling moves only the liquid.
    let water: BTreeSet<u8> = palette.ramps()[2].iter().copied().collect();
    let lava: BTreeSet<u8> = palette.ramps()[3].iter().copied().collect();
    for (i, ramp) in palette.ramps().iter().enumerate().filter(|(i, _)| *i != 2 && *i != 3) {
        assert!(ramp.iter().all(|c| !water.contains(c) && !lava.contains(c)), "ramp {i} shares a liquid colour");
    }
}

/// Every frame of an Aseprite file uses only the palette (data layers are not colour).
fn assert_aseprite_on_palette(path: &str) -> Decoded {
    let decoded = decode_aseprite(std::path::Path::new(path), Pivot::BottomCenter).unwrap();
    for (i, image) in decoded.images.iter().enumerate() {
        assert_on_palette(&format!("{path} image {i}"), &image.rgba);
    }
    decoded
}

fn tag<'a>(decoded: &'a Decoded, name: &str) -> &'a Tag {
    decoded.tags.iter().find(|t| t.name == name).unwrap_or_else(|| panic!("no tag {name}: {:?}", decoded.tags.iter().map(|t| &t.name).collect::<Vec<_>>()))
}

#[test]
fn the_hero_has_every_verb_and_the_pick_hits_on_one_frame() {
    let hero = assert_aseprite_on_palette(&format!("{DIR}/hero.aseprite"));
    assert_eq!(hero.size, (16, 24), "the hero is 16x24, as on the style sheet");
    for name in ["idle", "run", "jump", "fall", "dig", "throw", "hold_glass", "hurt"] {
        let t = tag(&hero, name);
        assert!(t.from <= t.to && t.to < hero.frame_count, "{name} covers frames {}..={}", t.from, t.to);
    }
    let dig = tag(&hero, "dig");
    let hits: Vec<usize> = hero.events.iter().filter(|(_, e)| e == "hit").map(|(f, _)| *f).collect();
    assert_eq!(hits.len(), 1, "one hit event: {:?}", hero.events);
    assert!((dig.from..=dig.to).contains(&hits[0]), "the hit is on a dig frame");
    assert!(hits[0] > dig.from, "the pick swings before it hits");
    // Loops play forever; one-shots stop on their last frame.
    for name in ["idle", "run", "fall", "hold_glass"] {
        assert_eq!(tag(&hero, name).repeat, 0, "{name} loops");
    }
    for name in ["dig", "throw", "hurt"] {
        assert_eq!(tag(&hero, name).repeat, 1, "{name} plays once");
    }
}

/// The frames of a tag in the order they play once through.
fn play_order(t: &Tag) -> Vec<usize> {
    match t.direction {
        AnimDirection::Reverse | AnimDirection::PingPongReverse => (t.from..=t.to).rev().collect(),
        _ => (t.from..=t.to).collect(),
    }
}

/// Sand-coloured pixels (the sand ramp's two lightest) in the top half of a frame.
fn sand_on_top(image: &voidlith::assets::FrameImage) -> usize {
    let sand = [[0xd4, 0xb2, 0x7a], [0xa3, 0x80, 0x4f]];
    let top = &image.rgba[..(image.w * (image.h / 2) * 4) as usize];
    top.chunks_exact(4).filter(|p| p[3] == 255 && sand.contains(&[p[0], p[1], p[2]])).count()
}

#[test]
fn the_hourglass_pours_its_sand_down_and_back_up() {
    let glass = assert_aseprite_on_palette(&format!("{DIR}/hourglass.aseprite"));
    let frames: Vec<usize> = (0..glass.frame_count).collect();
    assert!(glass.images[..frames.len()].windows(2).all(|w| (w[0].w, w[0].h) == (w[1].w, w[1].h)), "every frame is the same size, so halves compare");
    let fall = play_order(tag(&glass, "fall"));
    let rise = play_order(tag(&glass, "rise"));
    let top = |f: usize| sand_on_top(&glass.images[f]);
    assert!(top(fall[0]) > top(*fall.last().unwrap()), "falling sand leaves the top bulb");
    assert!(top(rise[0]) < top(*rise.last().unwrap()), "rising sand fills the top bulb");
}

const PIECES: [&str; 4] = ["clifftop", "shaft", "caverns", "forge"];

/// The object layers every set piece's map has, for the piece to fill.
const OBJECT_LAYERS: [&str; 5] = ["markers", "props", "creatures", "lights", "sounds"];

fn renderer() -> voidlith::headless::Headless {
    let cfg = GfxConfig { virtual_size: (320, 180), guard: 8, max_sprites: 4096, max_particles: 64, ..Default::default() };
    voidlith::headless::Headless::new(cfg, 1).unwrap()
}

fn exists(path: &str) -> bool {
    std::path::Path::new(path).exists()
}

#[test]
fn each_set_piece_has_a_lit_tileset_and_a_map_that_loads() {
    let mut h = renderer();
    let mut assets = Assets::default();
    for piece in PIECES {
        let (w, h_, rgba) = decode_image(std::path::Path::new(&format!("{DIR}/{piece}.png"))).unwrap();
        assert_eq!((w % 16, h_ % 16), (0, 0), "{piece}.png is cut into 16 px tiles");
        assert_on_palette(&format!("{piece}.png"), &rgba);
        // Lighting data beside the image: normals and occluders everywhere, glow where things glow.
        assert!(exists(&format!("{DIR}/{piece}_n.png")), "{piece} has a normal map");
        assert!(exists(&format!("{DIR}/{piece}_o.png")), "{piece} has an occluder map");
        if piece == "caverns" || piece == "forge" {
            assert!(exists(&format!("{DIR}/{piece}_e.png")), "{piece}'s fungus or lava glows");
        }

        // The loader checks the side files against the image, so this also proves their size.
        let index = assets.load_tiled(&mut h.renderer, &mut h.world, format!("{DIR}/{piece}.tmj"), Vec2::ZERO, 10).unwrap_or_else(|e| panic!("{piece}: {e}"));
        let map = &h.world.tilemaps[index];
        assert_eq!(map.tile, (16, 16), "{piece} uses 16 px tiles");
        // The ground is terrain layers, which the engine does not draw: it makes terrain of them.
        let names: Vec<&str> = map.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, ["back", "decor"], "{piece}'s drawn tile layers");
        let (cw, ch) = map.size;
        let data = voidlith::tiled::TiledMap::read(format!("{DIR}/{piece}.tmj")).unwrap();
        let terrain: Vec<&voidlith::tiled::TileLayer> = data.layers.iter().filter(|l| l.properties.iter().any(|(k, _)| k == "terrain")).collect();
        assert!(terrain.iter().any(|l| l.name == "ground"), "{piece} has a terrain layer `ground`");
        let ground = (0..ch as i32).flat_map(|y| (0..cw as i32).map(move |x| (x, y))).filter(|&(x, y)| terrain.iter().any(|l| l.cell(x, y).id() != 0)).count();
        assert!(ground > (cw * ch / 8) as usize, "{piece} has ground to stand on ({ground} cells of terrain)");

        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/{piece}.tmj")).unwrap()).unwrap();
        let groups: Vec<&serde_json::Value> = json["layers"].as_array().unwrap().iter().filter(|l| l["type"] == "objectgroup").collect();
        let group_names: Vec<&str> = groups.iter().map(|l| l["name"].as_str().unwrap()).collect();
        assert_eq!(group_names, OBJECT_LAYERS, "{piece}'s object layers");
        let markers: Vec<&str> = groups[0]["objects"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap()).collect();
        assert!(markers.contains(&"start") && markers.contains(&"exit"), "{piece} marks where the hero starts and leaves: {markers:?}");
    }
}

/// Props and creatures, named for their set piece, with the tags the set pieces play.
const PROPS: [(&str, &[&str]); 9] = [
    ("clifftop_tree", &["stand", "split", "burnt"]),
    ("caverns_fungus", &["glow", "drowned"]),
    ("caverns_dam", &["whole", "cracked"]),
    ("forge_lever", &["up", "pull", "down"]),
    ("forge_furnace", &["burn"]),
    ("forge_anvil", &["idle"]),
    ("shaft_beetle", &["walk", "flee"]),
    ("caverns_bat", &["fly", "flee"]),
    ("forge_rat", &["run", "burn"]),
];

#[test]
fn every_prop_and_creature_loads_with_its_tags() {
    for (name, tags) in PROPS {
        let sheet = assert_aseprite_on_palette(&format!("{DIR}/{name}.aseprite"));
        for t in tags {
            tag(&sheet, t);
        }
    }
}

#[test]
fn the_fungus_glows_until_it_drowns() {
    let fungus = decode_aseprite(std::path::Path::new(&format!("{DIR}/caverns_fungus.aseprite")), Pivot::BottomCenter).unwrap();
    let glows = |f: usize| fungus.images[f].aux.as_ref().is_some_and(|aux| aux.chunks_exact(4).any(|p| p[2] > 0));
    let (glow, drowned) = (tag(&fungus, "glow"), tag(&fungus, "drowned"));
    assert!((glow.from..=glow.to).all(glows), "every glow frame glows");
    assert!(!(drowned.from..=drowned.to).any(glows), "a drowned fungus is dark");
}

#[test]
fn the_title_font_sets_the_demos_name_on_a_title_card() {
    let path = format!("{DIR}/font_title.png");
    let (_, _, rgba) = decode_image(std::path::Path::new(&path)).unwrap();
    assert_on_palette("font_title.png", &rgba);
    let mut h = renderer();
    let mut assets = Assets::default();
    let id = assets.load_font(&mut h.renderer, &path, FontGrid::ascii(18, 18)).unwrap();
    let font = h.renderer.font(id);
    let width = font.width("HOURGLASS");
    assert!((90.0..=300.0).contains(&width), "the name fits a 320 px card with room to spare: {width}");
    assert!(font.width("Hourglass") > font.width("H"), "lower case is there too");
    assert!(font.width("0123456789") > 50.0, "and digits");
}

/// One theme, then a variation for each set piece (Dawn included), each a whole loop.
const MUSIC: [&str; 6] = ["theme", "clifftop", "shaft", "caverns", "forge", "dawn"];
const SFX: [&str; 4] = ["pick", "bomb", "thunder", "whoosh_reverse"];

/// The samples of an Ogg file, interleaved, as lewton (the engine's decoder) gives them.
#[cfg(feature = "ogg")]
fn ogg_samples(path: &str) -> (usize, Vec<f32>) {
    let mut reader = lewton::inside_ogg::OggStreamReader::new(std::fs::File::open(path).unwrap()).unwrap();
    let channels = reader.ident_hdr.audio_channels as usize;
    let mut out = Vec::new();
    while let Some(packet) = reader.read_dec_packet_itl().unwrap() {
        out.extend(packet.iter().map(|&s| s as f32 / 32768.0));
    }
    (channels, out)
}

#[cfg(feature = "ogg")]
#[test]
fn the_music_is_a_theme_and_five_variations_that_loop_without_a_click() {
    for name in MUSIC {
        let path = format!("{DIR}/music/{name}.ogg");
        let sound = Sound::load_ogg(&path).unwrap_or_else(|e| panic!("{e}"));
        let seconds = sound.frames() as f32 / sound.rate() as f32;
        assert!((20.0..=90.0).contains(&seconds), "{name} is a loop of {seconds} s");

        // Back from the last frame to the first is no bigger a step than the music takes
        // from one frame to the next anyway: no click where it loops.
        let (ch, s) = ogg_samples(&path);
        let frames = s.len() / ch;
        assert_eq!(frames, sound.frames());
        let step = |a: usize, b: usize| (0..ch).map(|c| (s[a * ch + c] - s[b * ch + c]).abs()).fold(0.0f32, f32::max);
        let mut steps: Vec<f32> = (1..frames).map(|i| step(i, i - 1)).collect();
        steps.sort_by(|a, b| a.total_cmp(b));
        let p999 = steps[steps.len() * 999 / 1000];
        let seam = step(0, frames - 1);
        assert!(seam <= p999.max(0.01), "{name} clicks where it loops: {seam} against {p999}");
        let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((0.3..=1.0).contains(&peak), "{name} is audible and does not clip: peak {peak}");
    }
}

#[cfg(feature = "ogg")]
#[test]
fn the_sound_effects_load_and_are_short() {
    for name in SFX {
        let sound = Sound::load_ogg(format!("{DIR}/sfx/{name}.ogg")).unwrap_or_else(|e| panic!("{e}"));
        let seconds = sound.frames() as f32 / sound.rate() as f32;
        assert!((0.1..=6.0).contains(&seconds), "{name} lasts {seconds} s");
    }
}
