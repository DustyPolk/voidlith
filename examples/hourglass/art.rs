//! Every asset the Tech Demo uses, by role, in one table: the asset contract.
//! Each role points at the asset set's file under `assets/hourglass/` (its README lists every tag,
//! event, tile and object name), or at `None` for something made in code here. No other
//! file names an asset.

use voidlith::prelude::*;
use voidlith::assets::{AnimDirection, SpriteSheet};
use voidlith::gfx::font::{FontGrid, FontId};

/// The hero's sheet, with the tags `idle`, `run`, `jump`, `fall`, `dig`, `throw`,
/// `hold_glass` and `hurt`, and the frame event `hit` on the pick's hit frame.
pub const HERO: &str = "assets/hourglass/hero.aseprite";

/// The tag of `HERO` to play for one of the hero's tag names: the name itself.
pub fn hero_tag(tag: &'static str) -> &'static str {
    tag
}

/// The hourglass the hero holds up: its tags `fall` and `rise` pour the sand down and up.
pub const HOURGLASS: &str = "assets/hourglass/hourglass.aseprite";
/// How many frames `HOURGLASS`'s `rise` tag has, and how many ticks each shows.
pub const HOURGLASS_FRAMES: usize = 8;
pub const HOURGLASS_TICKS: u64 = 7;

/// The 32-colour palette, with its ramps (water and lava own theirs, for colour cycling).
pub const PALETTE: &str = "assets/hourglass/palette.hex";

/// The title font: an image of ASCII glyphs in a grid of cells this many pixels.
pub const TITLE_FONT: &str = "assets/hourglass/font_title.png";
pub const TITLE_FONT_CELL: (u32, u32) = (18, 18);

/// One set piece's Tiled map, which names its tileset, and its variation of the theme.
#[derive(Copy, Clone, Debug)]
pub struct PieceArt {
    pub map: &'static str,
    /// The entry point of the map (class `entry`) the piece's level is entered at.
    pub entry: &'static str,
    /// `None` makes a placeholder tune in code.
    pub music: Option<&'static str>,
}

/// Set pieces 1 and 5 share the clifftop's map; Dawn has its own variation of the theme.
pub const CLIFFTOP: PieceArt = PieceArt {
    map: "assets/hourglass/clifftop.tmj",
    entry: "start",
    music: Some("assets/hourglass/music/clifftop.ogg"),
};
pub const SHAFT: PieceArt = PieceArt {
    map: "assets/hourglass/shaft.tmj",
    entry: "start",
    music: Some("assets/hourglass/music/shaft.ogg"),
};
/// The Shaft's beetles: the tags `walk` and `flee`.
pub const SHAFT_BEETLE: &str = "assets/hourglass/shaft_beetle.aseprite";
pub const CAVERNS: PieceArt = PieceArt {
    map: "assets/hourglass/caverns.tmj",
    entry: "start",
    music: Some("assets/hourglass/music/caverns.ogg"),
};
/// The Caverns' props and creatures, with the tags the asset set's README lists. The piece
/// reads its tileset's glow file (`_e.png` beside the picture) for the moss.
pub const CAVERNS_DAM: &str = "assets/hourglass/caverns_dam.aseprite";
pub const CAVERNS_FUNGUS: &str = "assets/hourglass/caverns_fungus.aseprite";
pub const CAVERNS_BAT: &str = "assets/hourglass/caverns_bat.aseprite";
pub const FORGE: PieceArt = PieceArt {
    map: "assets/hourglass/forge.tmj",
    entry: "start",
    music: Some("assets/hourglass/music/forge.ogg"),
};
/// The Forge's props: the pressure plate (`up`, `down`), the gate it raises (`shut`), the
/// lever beside the gate (`up`, `pull`, `down`), the furnace (`burn`), the anvil and the rat
/// (`run`, `burn`).
pub const FORGE_PLATE: &str = "assets/hourglass/forge_plate.aseprite";
pub const FORGE_GATE: &str = "assets/hourglass/forge_gate.aseprite";
pub const FORGE_LEVER: &str = "assets/hourglass/forge_lever.aseprite";
pub const FORGE_FURNACE: &str = "assets/hourglass/forge_furnace.aseprite";
pub const FORGE_ANVIL: &str = "assets/hourglass/forge_anvil.aseprite";
pub const FORGE_RAT: &str = "assets/hourglass/forge_rat.aseprite";
pub const DAWN: PieceArt = PieceArt {
    entry: "dawn",
    music: Some("assets/hourglass/music/dawn.ogg"),
    ..CLIFFTOP
};
/// The theme itself, under the title cards.
pub const THEME: Option<&str> = Some("assets/hourglass/music/theme.ogg");

/// One-shot sounds: `None` makes a placeholder in code. Each is added to `ctx.audio` under
/// its name, and played by that name.
pub const SFX_PICK: Option<&str> = Some("assets/hourglass/sfx/pick.ogg");
pub const SFX_BOMB: Option<&str> = Some("assets/hourglass/sfx/bomb.ogg");
pub const SFX_THUNDER: Option<&str> = Some("assets/hourglass/sfx/thunder.ogg");
/// The hourglass's reverse whoosh, looped while time goes back.
pub const SFX_WHOOSH: Option<&str> = Some("assets/hourglass/sfx/whoosh_reverse.ogg");
pub const SFX_PICK_NAME: &str = "pick";
pub const SFX_BOMB_NAME: &str = "bomb";
pub const SFX_THUNDER_NAME: &str = "thunder";
pub const SFX_WHOOSH_NAME: &str = "whoosh";
pub const SFX_HURT_NAME: &str = "hurt";

/// What `load` made: handles to the loaded art, cheap to copy into every snapshot.
#[derive(Copy, Clone, Debug)]
pub struct Art {
    pub hero: SheetId,
    pub bomb: SheetId,
    /// The frames of `HOURGLASS`'s `rise` tag, in the order it plays them: sand pouring up.
    pub hourglass: [Sprite; HOURGLASS_FRAMES],
    pub title_font: FontId,
    pub small_font: FontId,
    pub caverns: super::caverns::CavernsArt,
}

/// The music sound's name for a set piece, or for the title cards (`"theme"`).
pub fn music_name(piece: &str) -> String {
    format!("music_{piece}")
}

impl Art {
    /// Loads every role, or makes its placeholder, and adds the sounds to `ctx.audio`.
    pub fn load(ctx: &mut Ctx, pieces: &[(&'static str, PieceArt)]) -> Art {
        let gfx = &mut *ctx.gfx;
        ctx.assets.load_palette(gfx, PALETTE).expect("palette");
        let hero = ctx.assets.load_sheet(gfx, "hero", HERO, Pivot::BottomCenter).expect("hero sheet");
        let glass = ctx.assets.load_sheet(gfx, "hourglass", HOURGLASS, Pivot::BottomCenter).expect("hourglass");
        let sheet = ctx.assets.sheet(glass);
        let rise = sheet.tags.iter().find(|t| t.name == "rise").expect("the hourglass's rise tag");
        assert_eq!(rise.to + 1 - rise.from, HOURGLASS_FRAMES, "{HOURGLASS}: frames in its rise tag");
        let reverse = matches!(rise.direction, AnimDirection::Reverse);
        let hourglass = std::array::from_fn(|k| sheet.frames[if reverse { rise.to - k } else { rise.from + k }]);
        // The bomb, in the palette's night-sky ramp.
        let ball = gfx.sprite_from_rows(&[".kk.", "kddk", "kddk", ".kk."], &[('k', 0x151627), ('d', 0x50597a)], (2, 4));
        let bomb = ctx.assets.add_sheet(
            "bomb",
            SpriteSheet {
                frames: vec![ball],
                durations_ms: vec![1000],
                size: (4, 4),
                ..Default::default()
            },
        );
        let (w, h) = TITLE_FONT_CELL;
        let title_font = ctx.assets.load_font(gfx, TITLE_FONT, FontGrid::ascii(w, h)).expect("title font");
        let small_font = gfx.small_font();

        let sound = |path: Option<&str>, made: fn() -> Sound| path.map_or_else(made, |p| Sound::load(p).expect("sound"));
        ctx.audio.add(SFX_PICK_NAME, sound(SFX_PICK, || blip(170.0, 60.0, 0.14, 0.75)));
        ctx.audio.add(SFX_BOMB_NAME, sound(SFX_BOMB, || blip(110.0, 30.0, 0.5, 0.9)));
        ctx.audio.add(SFX_THUNDER_NAME, sound(SFX_THUNDER, || blip(70.0, 25.0, 1.2, 0.95)));
        ctx.audio.add(SFX_WHOOSH_NAME, sound(SFX_WHOOSH, reverse_whoosh));
        ctx.audio.add(SFX_HURT_NAME, blip(240.0, 80.0, 0.25, 0.2));
        let music = |path: Option<&str>, made: Sound| path.map_or(made, |p| Sound::load_stream(p).expect("music"));
        ctx.audio.add(&music_name("theme"), music(THEME, tune(&[110.0, 164.81, 220.0, 196.0])));
        for (k, (name, art)) in pieces.iter().enumerate() {
            // A placeholder tune for each piece: the theme's notes, moved up a step a piece.
            let up = 1.122_f32.powi(k as i32 + 1);
            let made = tune(&[110.0 * up, 164.81 * up, 220.0 * up, 196.0 * up]);
            ctx.audio.add(&music_name(name), music(art.music, made));
        }
        let caverns = super::caverns::CavernsArt::load(ctx);
        Art {
            hero,
            bomb,
            hourglass,
            title_font,
            small_font,
            caverns,
        }
    }
}

const RATE: u32 = 22_050;

/// A short sound that slides from one pitch to another and dies away, with some noise.
fn blip(from_hz: f32, to_hz: f32, seconds: f32, hiss: f32) -> Sound {
    let n = (seconds * RATE as f32) as usize;
    let mut phase = 0.0f32;
    let mut seed = 0x2545_f491_u32;
    let samples = (0..n)
        .map(|i| {
            let t = i as f32 / n as f32;
            phase += (from_hz + (to_hz - from_hz) * t) / RATE as f32;
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let noise = seed as f32 / u32::MAX as f32 * 2.0 - 1.0;
            ((phase * std::f32::consts::TAU).sin() * (1.0 - hiss) + noise * hiss) * (1.0 - t) * 0.5
        })
        .collect();
    Sound::from_samples(RATE, 1, samples).expect("blip")
}

/// The placeholder whoosh: noise that swells, played backwards, so that it rushes in.
fn reverse_whoosh() -> Sound {
    let n = RATE as usize;
    let mut seed = 0x9e37_79b9_u32;
    let mut samples: Vec<f32> = (0..n)
        .map(|i| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let t = i as f32 / n as f32;
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * (-t * 4.0).exp() * 0.3
        })
        .collect();
    samples.reverse();
    Sound::from_samples(RATE, 1, samples).expect("whoosh")
}

/// A soft looped tune of four notes, a third of a second each.
fn tune(notes: &[f32]) -> Sound {
    let step = (RATE as f32 / 3.0) as usize;
    let samples = notes
        .iter()
        .flat_map(|&hz| {
            (0..step).map(move |i| {
                let t = i as f32 / RATE as f32;
                (t * hz * std::f32::consts::TAU).sin() * (1.0 - i as f32 / step as f32).powi(2) * 0.15
            })
        })
        .collect();
    Sound::from_samples(RATE, 1, samples).expect("tune")
}
