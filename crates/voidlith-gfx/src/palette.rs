//! Palettes: the colours the quantizer snaps to, and the ramps that ramp-aware lighting follows.

use std::collections::BTreeMap;
use std::path::Path;

use voidlith_sim::color::Color;

/// Most entries all ramps may hold together (a colour shared by two ramps counts twice).
const MAX_RAMP_ITEMS: usize = 512;

/// Two palettes are equal when they hold the same colours in the same order and the same ramps.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette {
    pub colors: Vec<Color>,
    /// Each ramp lists indices into `colors` from dark to light. Every colour's first ramp is its home.
    ramps: Vec<Vec<u8>>,
}

impl Palette {
    /// The index of the colour nearest `c`, as the eye sees it (OKLab).
    pub fn nearest(&self, c: Color) -> usize {
        let want = c.oklab();
        let far = |p: &Color| {
            let l = p.oklab();
            (0..3).map(|i| (l[i] - want[i]).powi(2)).sum::<f32>()
        };
        (0..self.colors.len()).min_by(|&a, &b| far(&self.colors[a]).total_cmp(&far(&self.colors[b]))).unwrap_or(0)
    }

    /// The four colours an impact frame of lightning is drawn in (SPEC 15.5): `named`, each
    /// snapped to its nearest palette colour, or by default the darkest colour, the lightest,
    /// and the two nearest a cold blue.
    pub fn flash_colours(&self, named: Option<[Color; 4]>) -> [u8; 4] {
        if let Some(c) = named {
            return c.map(|c| self.nearest(c) as u8);
        }
        let light = |i: usize| self.colors[i].oklab()[0];
        let n = self.colors.len();
        let darkest = (0..n).min_by(|&a, &b| light(a).total_cmp(&light(b))).unwrap_or(0);
        let lightest = (0..n).max_by(|&a, &b| light(a).total_cmp(&light(b))).unwrap_or(0);
        let blue = Color::linear(0.2, 0.35, 1.0).oklab();
        let far = |i: usize| {
            let l = self.colors[i].oklab();
            (0..3).map(|k| (l[k] - blue[k]).powi(2)).sum::<f32>()
        };
        let mut rest: Vec<usize> = (0..n).filter(|&i| i != darkest && i != lightest).collect();
        rest.sort_by(|&a, &b| far(a).total_cmp(&far(b)));
        let pick = |k: usize| rest.get(k).copied().unwrap_or(lightest) as u8;
        [darkest as u8, lightest as u8, pick(0), pick(1)]
    }

    /// From `0xRRGGBB` values. At most 256 colours. Ramps are guessed from the colours; see `ramps`.
    pub fn from_hex(hex: &[u32]) -> Palette {
        assert!(!hex.is_empty() && hex.len() <= 256, "a palette needs 1 to 256 colours");
        let colors: Vec<Color> = hex.iter().map(|&h| Color::hex(h)).collect();
        let ramps = derive_ramps(&colors);
        Palette { colors, ramps }
    }

    /// Builds a deterministic palette from opaque sRGB colour counts (`([r, g, b], count)`),
    /// clamping `max_colors` to `1..=256`.
    ///
    /// - Zero-weight entries are ignored; returns `Err` if no opaque colours remain.
    /// - When unique colours are at most `max_colors`, every unique colour is preserved
    ///   bit-identically in sorted RGB order so original sprites pass through quantization
    ///   untouched.
    /// - When unique colours exceed `max_colors`, deterministic frequency-weighted median-cut
    ///   clustering reduces them to at most `max_colors` representative colours.
    /// - Lighting ramps are derived automatically (as in `from_hex`).
    pub fn from_colors(rgb_counts: impl IntoIterator<Item = ([u8; 3], u64)>, max_colors: usize) -> Result<Palette, String> {
        let mut counts: BTreeMap<[u8; 3], u64> = BTreeMap::new();
        for (rgb, count) in rgb_counts {
            if count > 0 {
                let entry = counts.entry(rgb).or_insert(0);
                *entry = entry.saturating_add(count);
            }
        }
        if counts.is_empty() {
            return Err("cannot build a palette from zero opaque colours".into());
        }
        let max_colors = max_colors.clamp(1, 256);
        let hex: Vec<u32> = if counts.len() <= max_colors {
            counts.into_keys().map(rgb_to_hex).collect()
        } else {
            median_cut(counts.into_iter().collect(), max_colors)
        };
        Ok(Palette::from_hex(&hex))
    }

    /// Builds a deterministic palette from the opaque sRGB pixels of all user-owned sprites
    /// currently loaded in `renderer`'s atlas (`Palette::FromAssets`), clamping `max_colors` to
    /// `1..=256`. Delegates to `Renderer::palette_from_assets`.
    pub fn from_assets(renderer: &super::Renderer, max_colors: usize) -> Result<Palette, String> {
        renderer.palette_from_assets(max_colors)
    }

    /// Declares the ramps instead of guessing them: each is a list of `0xRRGGBB` colours of this
    /// palette, the way a pixel artist would shade one material from shadow to highlight.
    /// A colour may be in several ramps; its first one is the ramp it moves along when lit.
    /// Colours in no ramp do not shift. Panics if a colour is not in the palette.
    pub fn with_ramps(mut self, ramps: &[&[u32]]) -> Palette {
        let ramps: Vec<Vec<Color>> = ramps.iter().map(|r| r.iter().map(|&h| Color::hex(h)).collect()).collect();
        self.set_ramps(&ramps).unwrap_or_else(|e| panic!("{e}"));
        self
    }

    fn set_ramps(&mut self, ramps: &[Vec<Color>]) -> Result<(), String> {
        let mut out: Vec<Vec<u8>> = Vec::new();
        for ramp in ramps {
            let mut ids = Vec::with_capacity(ramp.len());
            for c in ramp {
                let [r, g, b] = c.to_rgb8();
                let i = self.colors.iter().position(|p| p.to_rgb8() == [r, g, b]);
                ids.push(i.ok_or_else(|| format!("ramp colour {r:02x}{g:02x}{b:02x} is not in the palette"))? as u8);
            }
            // Lighting moves along a ramp by lightness, so that is the order it is kept in.
            ids.sort_by(|&a, &b| self.lightness(a).total_cmp(&self.lightness(b)));
            ids.dedup();
            if ids.len() > 1 && out.iter().map(Vec::len).sum::<usize>() + ids.len() <= MAX_RAMP_ITEMS {
                out.push(ids);
            }
        }
        self.ramps = out;
        Ok(())
    }

    fn lightness(&self, i: u8) -> f32 {
        self.colors[i as usize].oklab()[0]
    }

    /// The ramps, each a list of indices into `colors` from dark to light. Declared with
    /// `with_ramps` or `ramp` lines in a palette file; otherwise guessed by linking every colour to
    /// the nearest darker colour of similar hue and saturation.
    pub fn ramps(&self) -> &[Vec<u8>] {
        &self.ramps
    }

    /// Reads a `.hex` palette file: one `RRGGBB` per line. A line `ramp RRGGBB RRGGBB ...`
    /// declares a ramp, dark to light; its colours join the palette if they are not in it yet.
    /// With no `ramp` line the ramps are guessed, as in `from_hex`.
    pub fn from_hex_file(text: &str) -> Result<Palette, String> {
        let (mut hex, mut ramps) = (Vec::new(), Vec::new());
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            match ramp_line(line) {
                Some(ramp) => {
                    let ramp = ramp?;
                    hex.extend(&ramp);
                    ramps.push(ramp);
                }
                None => hex.push(hex_colour(line)?),
            }
        }
        assemble(hex, ramps)
    }

    /// Reads a GIMP palette, `.gpl`, as Lospec, Aseprite and GIMP save it: the line `GIMP
    /// Palette`, header lines such as `Name:` and `Columns:`, then one colour per line, `R G B`
    /// and a name. With `Channels: RGBA` (Aseprite's) a fourth number is the alpha, and a fully
    /// transparent colour is left out. Ramps are declared in comments, which other programs
    /// ignore on reading: `# ramp RRGGBB RRGGBB ...`, as in a `.hex` file.
    pub fn from_gpl(text: &str) -> Result<Palette, String> {
        let mut lines = text.lines().map(str::trim);
        if lines.next().map(|l| l.trim_start_matches('\u{feff}')) != Some("GIMP Palette") {
            return Err("not a GIMP palette: the first line is not `GIMP Palette`".into());
        }
        let (mut hex, mut ramps, mut alpha) = (Vec::new(), Vec::new(), false);
        for line in lines.filter(|l| !l.is_empty()) {
            if let Some(comment) = line.strip_prefix('#') {
                if let Some(ramp) = ramp_line(comment) {
                    ramps.push(ramp?);
                }
            } else if let Some(channels) = line.strip_prefix("Channels:") {
                alpha = channels.trim().eq_ignore_ascii_case("rgba");
            } else if !line.starts_with(|c: char| c.is_ascii_alphabetic()) {
                let want = if alpha { 4 } else { 3 };
                let v: Vec<u32> = line.split_whitespace().take(want).map_while(|w| w.parse::<u8>().ok()).map(u32::from).collect();
                if v.len() < want {
                    return Err(format!("not a colour: {line}"));
                }
                if !alpha || v[3] > 0 {
                    hex.push(v[0] << 16 | v[1] << 8 | v[2]);
                }
            }
        }
        assemble(hex, ramps)
    }

    /// Reads a palette from a PNG strip: square cells of colour, of any size (a 1x strip, or
    /// Lospec's 8x and 32x), left to right and top to bottom. A pixel less than half opaque is
    /// no colour. When the cells make several rows and columns, each row is a ramp; a row may be
    /// ended early by transparent cells. One row (or one column) only lists colours, and the
    /// ramps are guessed.
    pub fn from_png(bytes: &[u8]) -> Result<Palette, String> {
        let (w, h, rgba) = voidlith_sim::assets::decode_png_bytes(bytes)?;
        let px = |x: u32, y: u32| {
            let p = &rgba[((y * w + x) * 4) as usize..][..4];
            (p[3] >= 128).then(|| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2]))
        };
        // The cell is the largest size every run of one colour, across and down, is a multiple of.
        let mut cell = 0;
        for down in [false, true] {
            let (lines, along) = if down { (w, h) } else { (h, w) };
            let get = |i: u32, j: u32| if down { px(i, j) } else { px(j, i) };
            for i in 0..lines {
                let mut run = 1;
                for j in 1..along {
                    if get(i, j) == get(i, j - 1) {
                        run += 1;
                    } else {
                        cell = gcd(cell, run);
                        run = 1;
                    }
                }
                cell = gcd(cell, run);
            }
        }
        let cell = cell.max(1);
        let mut rows: Vec<Vec<u32>> = (0..h / cell).map(|r| (0..w / cell).filter_map(|c| px(c * cell, r * cell)).collect()).filter(|row: &Vec<u32>| !row.is_empty()).collect();
        rows.dedup();
        let hex = rows.concat();
        let ramps = if rows.len() > 1 && w / cell > 1 { rows } else { Vec::new() };
        assemble(hex, ramps)
    }

    /// Reads the palette of an Aseprite file (`.aseprite` or `.ase`), in its order; a fully
    /// transparent entry is left out. Ramps are declared in the sprite's user data text
    /// (Aseprite's *Sprite Properties*), with `ramp RRGGBB RRGGBB ...` lines as in a `.hex`
    /// file; other lines there are ignored. Without the `aseprite` feature this is an error
    /// that says so.
    pub fn from_aseprite(bytes: &[u8]) -> Result<Palette, String> {
        #[cfg(feature = "aseprite")]
        {
            let (ase, extras) = voidlith_sim::assets::parse_aseprite(bytes.to_vec())?;
            let pal = ase.palette().ok_or("the file has no palette")?;
            let hex = (0..pal.num_colors()).filter_map(|i| pal.color(i)).filter(|c| c.alpha() > 0).map(|c| u32::from(c.red()) << 16 | u32::from(c.green()) << 8 | u32::from(c.blue())).collect();
            let text = extras.sprite_text.unwrap_or_default();
            let ramps = text.lines().filter_map(ramp_line).collect::<Result<_, _>>()?;
            assemble(hex, ramps)
        }
        #[cfg(not(feature = "aseprite"))]
        {
            let _ = bytes;
            Err("Aseprite files cannot be read: the engine was built without its `aseprite` feature".into())
        }
    }

    /// Reads a palette file, by its extension: `.hex` (`from_hex_file`), `.gpl` (`from_gpl`),
    /// `.png` (`from_png`), or `.aseprite` and `.ase` (`from_aseprite`). Errors name the file.
    /// `Assets::load_palette` also sets it and reloads it when it is saved.
    pub fn load(path: impl AsRef<Path>) -> Result<Palette, String> {
        let path = path.as_ref();
        let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        let read = || voidlith_sim::files::read(path).map_err(|e| e.to_string());
        let text = || read().and_then(|b| String::from_utf8(b).map_err(|_| "not UTF-8 text".to_string()));
        match ext.as_str() {
            "hex" => text().and_then(|t| Palette::from_hex_file(&t)),
            "gpl" => text().and_then(|t| Palette::from_gpl(&t)),
            "png" => read().and_then(|b| Palette::from_png(&b)),
            "aseprite" | "ase" => read().and_then(|b| Palette::from_aseprite(&b)),
            _ => Err("a palette file is .hex, .gpl, .png, .aseprite or .ase".into()),
        }
        .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// sRGB bytes, 256 x 1, for the palette texture.
    pub fn texels(&self) -> Vec<u8> {
        let mut out = vec![0u8; 256 * 4];
        for (i, c) in self.colors.iter().enumerate() {
            let [r, g, b] = c.to_rgb8();
            out[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, 255]);
        }
        out
    }

    /// OKLab coordinates of every colour, for the quantizer's search: a count followed by 256 entries.
    pub fn lab_uniform(&self) -> Vec<u8> {
        let mut out = vec![0u8; 16 + 256 * 16];
        out[..4].copy_from_slice(&(self.colors.len() as u32).to_le_bytes());
        for (i, c) in self.colors.iter().enumerate() {
            let lab = c.oklab();
            for (k, v) in lab.iter().enumerate() {
                out[16 + i * 16 + k * 4..][..4].copy_from_slice(&v.to_le_bytes());
            }
        }
        out
    }

    /// Size of `ramp_uniform`: the lab table, a home entry per colour, and the ramp items.
    pub const RAMP_UNIFORM_SIZE: usize = 16 + 256 * 16 + 256 * 16 + MAX_RAMP_ITEMS * 4;

    /// What the composite needs for ramp-aware lighting (`composite.wgsl`): the lab table again,
    /// then for every colour where its home ramp starts in the item list, how long it is and
    /// where the colour sits in it, then the item list of palette indices.
    pub fn ramp_uniform(&self) -> Vec<u8> {
        let mut out = vec![0u8; Self::RAMP_UNIFORM_SIZE];
        let lab = self.lab_uniform();
        out[..lab.len()].copy_from_slice(&lab);
        let (home_at, items_at) = (lab.len(), lab.len() + 256 * 16);
        let mut put = |at: usize, v: u32| out[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let mut homed = [false; 256];
        let mut offset = 0;
        for ramp in &self.ramps {
            for (pos, &c) in ramp.iter().enumerate() {
                put(items_at + (offset + pos) * 4, c as u32);
                if !std::mem::replace(&mut homed[c as usize], true) {
                    let at = home_at + c as usize * 16;
                    put(at, offset as u32);
                    put(at + 4, ramp.len() as u32);
                    put(at + 8, pos as u32);
                }
            }
            offset += ramp.len();
        }
        out
    }
}

/// A colour as `RRGGBB`, with or without a leading `#`.
fn hex_colour(word: &str) -> Result<u32, String> {
    u32::from_str_radix(word.trim_start_matches('#'), 16).ok().filter(|&v| v <= 0xffffff).ok_or_else(|| format!("not a hex colour: {word}"))
}

/// The colours of a line `ramp RRGGBB RRGGBB ...`, or `None` when the line is not one.
fn ramp_line(line: &str) -> Option<Result<Vec<u32>, String>> {
    let mut words = line.split_whitespace();
    (words.next() == Some("ramp")).then(|| words.map(hex_colour).collect())
}

/// A palette of `hex` in order, then any colour of `ramps` not in it yet, each once; the ramps
/// declared, or guessed when there are none.
fn assemble(hex: Vec<u32>, ramps: Vec<Vec<u32>>) -> Result<Palette, String> {
    let mut colours: Vec<u32> = Vec::with_capacity(hex.len());
    for v in hex.into_iter().chain(ramps.iter().flatten().copied()) {
        if !colours.contains(&v) {
            colours.push(v);
        }
    }
    if colours.is_empty() || colours.len() > 256 {
        return Err(format!("a palette needs 1 to 256 colours, found {}", colours.len()));
    }
    let mut palette = Palette::from_hex(&colours);
    if !ramps.is_empty() {
        let ramps: Vec<Vec<Color>> = ramps.iter().map(|r| r.iter().map(|&h| Color::hex(h)).collect()).collect();
        palette.set_ramps(&ramps)?;
    }
    Ok(palette)
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a } else { gcd(b, a % b) }
}

fn rgb_to_hex([r, g, b]: [u8; 3]) -> u32 {
    u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)
}

/// Counts opaque texels (`alpha >= 128`) and their sRGB RGB frequencies in deterministic sorted order.
pub(crate) fn count_opaque_rgba(rgba: &[u8]) -> (u32, Vec<([u8; 3], u32)>) {
    let mut opaque = 0u32;
    let mut counts: BTreeMap<[u8; 3], u32> = BTreeMap::new();
    for px in rgba.as_chunks::<4>().0 {
        if px[3] >= 128 {
            opaque += 1;
            *counts.entry([px[0], px[1], px[2]]).or_insert(0) += 1;
        }
    }
    (opaque, counts.into_iter().collect())
}

struct ColorBox {
    entries: Vec<([u8; 3], u64)>,
    min: [u8; 3],
    max: [u8; 3],
    total_weight: u128,
}

impl ColorBox {
    fn new(entries: Vec<([u8; 3], u64)>) -> Self {
        let mut min = [255u8; 3];
        let mut max = [0u8; 3];
        let mut total_weight = 0u128;
        for &(rgb, count) in &entries {
            for c in 0..3 {
                min[c] = min[c].min(rgb[c]);
                max[c] = max[c].max(rgb[c]);
            }
            total_weight += u128::from(count);
        }
        Self { entries, min, max, total_weight }
    }

    /// Widest RGB channel and its span; ties break deterministically R < G < B.
    fn widest_channel(&self) -> (usize, u8) {
        let mut best_axis = 0;
        let mut best_range = self.max[0] - self.min[0];
        for c in 1..3 {
            let range = self.max[c] - self.min[c];
            if range > best_range {
                best_axis = c;
                best_range = range;
            }
        }
        (best_axis, best_range)
    }

    /// Deterministic split priority: widest channel span, then total pixel weight, then RGB bounds.
    fn split_priority(&self) -> (u8, u128, [u8; 3], [u8; 3]) {
        (self.widest_channel().1, self.total_weight, self.min, self.max)
    }

    fn split(mut self) -> (Self, Self) {
        let (axis, _) = self.widest_channel();
        self.entries.sort_unstable_by_key(|&(rgb, _)| (rgb[axis], rgb));
        let len = self.entries.len();
        let total = self.total_weight;
        let mut acc = 0u128;
        let mut split = 1;
        for (i, &(_, count)) in self.entries.iter().enumerate() {
            let prev = acc;
            acc += u128::from(count);
            if acc * 2 >= total {
                split = if i == 0 {
                    1
                } else if i + 1 == len {
                    len - 1
                } else if total.abs_diff(acc * 2) < total.abs_diff(prev * 2) {
                    i + 1
                } else {
                    i
                };
                break;
            }
        }
        let right = self.entries.split_off(split);
        (Self::new(self.entries), Self::new(right))
    }

    /// Frequency-weighted representative sRGB colour, rounded half-up in integer arithmetic.
    fn representative_rgb(&self) -> [u8; 3] {
        let mut sum = [0u128; 3];
        for &(rgb, count) in &self.entries {
            let w = u128::from(count);
            for c in 0..3 {
                sum[c] += u128::from(rgb[c]) * w;
            }
        }
        let half = self.total_weight / 2;
        [
            ((sum[0] + half) / self.total_weight) as u8,
            ((sum[1] + half) / self.total_weight) as u8,
            ((sum[2] + half) / self.total_weight) as u8,
        ]
    }
}

/// Deterministic frequency-weighted median cut reducing `entries` (unique RGBs, count > 0)
/// to at most `max_colors` sorted unique `0xRRGGBB` colours.
fn median_cut(entries: Vec<([u8; 3], u64)>, max_colors: usize) -> Vec<u32> {
    let mut boxes = Vec::with_capacity(max_colors);
    boxes.push(ColorBox::new(entries));
    while boxes.len() < max_colors {
        let Some(best_idx) = boxes.iter().enumerate().filter(|(_, b)| b.entries.len() >= 2).max_by_key(|(_, b)| b.split_priority()).map(|(i, _)| i) else {
            break;
        };
        let target = boxes.swap_remove(best_idx);
        let (left, right) = target.split();
        boxes.push(left);
        boxes.push(right);
    }
    let mut hex: Vec<u32> = boxes.iter().map(|b| rgb_to_hex(b.representative_rgb())).collect();
    hex.sort_unstable();
    hex.dedup();
    hex
}

/// Guesses ramps from the colours alone. Every colour is linked to its darker shade: the
/// nearest darker palette colour of similar hue and saturation. A ramp is then the chain of
/// links from each colour that nothing links to, down to the darkest. Greys link to greys.
///
/// Looking at saturation as well as hue is what keeps materials apart: a brown darkens to a
/// darker brown, not to a dark red of the same hue. A guess cannot know which hue shifts a
/// painter intended; declare the ramps for that.
fn derive_ramps(colors: &[Color]) -> Vec<Vec<u8>> {
    /// A colour only counts as darker if it is at least this much darker in OKLab lightness.
    const STEP: f32 = 0.02;
    /// Below this OKLab chroma a colour is a grey and has no hue to speak of.
    const GREY: f32 = 0.03;
    /// These three count the same against a candidate: this many degrees of hue, a doubling or
    /// halving of saturation, and this much lightness.
    const HUE: f32 = 30.0;
    const LIGHTNESS: f32 = 0.15;
    /// No link beyond this many degrees of hue or this factor of saturation.
    const MAX_HUE: f32 = 45.0;
    const MAX_SATURATION: f32 = 3.0;

    let lab: Vec<[f32; 3]> = colors.iter().map(|c| c.oklab()).collect();
    let chroma = |c: usize| lab[c][1].hypot(lab[c][2]);
    let hue = |c: usize| lab[c][2].atan2(lab[c][1]).to_degrees();
    // Saturation: how colourful for its lightness. Plain darkening leaves it unchanged.
    let saturation = |c: usize| chroma(c) / lab[c][0].max(0.0001);
    let down: Vec<Option<usize>> = (0..lab.len())
        .map(|c| {
            let grey = chroma(c) < GREY;
            (0..lab.len())
                .filter(|&d| lab[d][0] < lab[c][0] - STEP && (chroma(d) < GREY) == grey)
                .filter_map(|d| {
                    let step = ((lab[c][0] - lab[d][0]) / LIGHTNESS).powi(2);
                    if grey {
                        return Some((step, d));
                    }
                    let turn = (hue(d) - hue(c) + 180.0).rem_euclid(360.0) - 180.0;
                    let ratio = saturation(d) / saturation(c);
                    (turn.abs() <= MAX_HUE && (1.0 / MAX_SATURATION..=MAX_SATURATION).contains(&ratio))
                        .then(|| ((turn / HUE).powi(2) + ratio.log2().powi(2) + step, d))
                })
                .min_by(|x, y| x.0.total_cmp(&y.0))
                .map(|(_, d)| d)
        })
        .collect();

    // Lightest tops first, so that a shared dark colour's home is the longest, brightest ramp it is in.
    let mut tops: Vec<usize> = (0..lab.len()).filter(|c| !down.contains(&Some(*c))).collect();
    tops.sort_by(|&x, &y| lab[y][0].total_cmp(&lab[x][0]));
    let mut ramps = Vec::new();
    let mut items = 0;
    for top in tops {
        let mut ramp = vec![top as u8];
        let mut at = top;
        while let Some(d) = down[at] {
            ramp.push(d as u8);
            at = d;
        }
        ramp.reverse();
        if ramp.len() > 1 && items + ramp.len() <= MAX_RAMP_ITEMS {
            items += ramp.len();
            ramps.push(ramp);
        }
    }
    ramps
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette_rgbs(p: &Palette) -> Vec<[u8; 3]> {
        p.colors.iter().map(|c| c.to_rgb8()).collect()
    }

    #[test]
    fn from_colors_errors_when_empty_or_all_zero_weight() {
        assert!(Palette::from_colors(std::iter::empty(), 16).is_err());
        assert!(Palette::from_colors([([255, 0, 0], 0), ([0, 255, 0], 0)], 16).is_err());
    }

    #[test]
    fn from_colors_preserves_unique_colors_bit_identically_in_sorted_order() {
        let forward = [([240, 240, 224], 5), ([26, 15, 20], 12), ([90, 140, 192], 3), ([26, 15, 20], 7)];
        let reversed = [([90, 140, 192], 3), ([26, 15, 20], 19), ([240, 240, 224], 5)];

        let p1 = Palette::from_colors(forward, 16).unwrap();
        let p2 = Palette::from_colors(reversed, 16).unwrap();

        assert_eq!(p1, p2);
        assert_eq!(palette_rgbs(&p1), vec![[26, 15, 20], [90, 140, 192], [240, 240, 224]]);
    }

    #[test]
    fn from_colors_preserves_all_256_unique_colors_and_clamps_max_colors() {
        let colors: Vec<([u8; 3], u64)> = (0u16..256).map(|i| ([i as u8, (i * 3) as u8, (255 - i) as u8], 1 + (i % 7) as u64)).collect();
        let p = Palette::from_colors(colors.clone(), 512).unwrap();
        assert_eq!(p.colors.len(), 256);
        let mut expected: Vec<[u8; 3]> = colors.iter().map(|&(rgb, _)| rgb).collect();
        expected.sort_unstable();
        assert_eq!(palette_rgbs(&p), expected);

        // max_colors == 0 clamps to 1
        let single = Palette::from_colors([([20, 40, 60], 10), ([200, 180, 160], 10)], 0).unwrap();
        assert_eq!(single.colors.len(), 1);
        assert_eq!(palette_rgbs(&single), vec![[110, 110, 110]]);
    }

    #[test]
    fn from_colors_median_cut_is_deterministic_independent_of_input_order() {
        // 512 distinct colors across a 8x8x8 RGB cube with non-uniform weights.
        let mut forward: Vec<([u8; 3], u64)> = Vec::with_capacity(512);
        for r in 0..8u8 {
            for g in 0..8u8 {
                for b in 0..8u8 {
                    let w = 1 + ((r as u64 * 17 + g as u64 * 31 + b as u64 * 13) % 23);
                    forward.push(([r * 36, g * 36, b * 36], w));
                }
            }
        }
        let mut reversed = forward.clone();
        reversed.reverse();
        // Deterministic permutation via simple stride.
        let permuted: Vec<_> = (0..forward.len()).map(|i| forward[(i * 137 + 29) % forward.len()]).collect();

        let p_fwd = Palette::from_colors(forward.clone(), 32).unwrap();
        let p_rev = Palette::from_colors(reversed, 32).unwrap();
        let p_perm = Palette::from_colors(permuted, 32).unwrap();

        assert_eq!(p_fwd, p_rev);
        assert_eq!(p_fwd, p_perm);
        assert_eq!(p_fwd.colors.len(), 32);

        // Exceeding 256 caps cleanly at 256.
        let p_cap = Palette::from_colors(forward, 300).unwrap();
        assert_eq!(p_cap.colors.len(), 256);
    }

    #[test]
    fn from_colors_median_cut_respects_frequency_weights_and_clusters() {
        // Two well-separated clusters (warm reds and cool blues), reduced to 2 colors.
        // Inside reds, [240, 20, 20] dominates weight 1000 vs [180, 20, 20] weight 1.
        // Inside blues, [20, 40, 240] dominates weight 1000 vs [20, 40, 180] weight 1.
        let input = [([240, 20, 20], 1000), ([180, 20, 20], 1), ([20, 40, 240], 1000), ([20, 40, 180], 1)];
        let p = Palette::from_colors(input, 2).unwrap();
        let rgbs = palette_rgbs(&p);
        assert_eq!(rgbs.len(), 2);
        // Weighted average pulls each cluster right onto its dominant color.
        assert_eq!(rgbs[0], [20, 40, 240]);
        assert_eq!(rgbs[1], [240, 20, 20]);
    }

    #[test]
    fn from_colors_derives_lighting_ramps_automatically() {
        // A clean dark-to-light warm ramp + grey ramp should produce automatic ramps.
        let input = [
            ([26, 15, 20], 10),
            ([92, 42, 42], 10),
            ([168, 80, 58], 10),
            ([232, 154, 92], 10),
            ([32, 32, 32], 10),
            ([128, 128, 128], 10),
            ([224, 224, 224], 10),
        ];
        let p = Palette::from_colors(input, 16).unwrap();
        assert!(!p.ramps().is_empty(), "expected derived ramps from shaded colors");
        // Verify ramps match Palette::from_hex on the exact same sorted colors.
        let expected = Palette::from_hex(&[0x1a0f14, 0x202020, 0x5c2a2a, 0x808080, 0xa8503a, 0xe0e0e0, 0xe89a5c]);
        assert_eq!(p, expected);
    }

    #[test]
    fn opaque_rgba_counts_excludes_transparent_pixels_below_128() {
        let rgba = [
            10, 20, 30, 0, // fully transparent -> excluded
            40, 50, 60, 127, // below half alpha -> excluded
            70, 80, 90, 128, // half alpha -> included
            100, 110, 120, 255, // fully opaque -> included
            70, 80, 90, 200, // opaque duplicate -> count 2
        ];
        let (opaque, counts) = count_opaque_rgba(&rgba);
        assert_eq!(opaque, 3);
        assert_eq!(counts, vec![([70, 80, 90], 2), ([100, 110, 120], 1)]);

        let p = Palette::from_colors(counts.into_iter().map(|(rgb, n)| (rgb, u64::from(n))), 16).unwrap();
        assert_eq!(palette_rgbs(&p), vec![[70, 80, 90], [100, 110, 120]]);

        let (zero, empty) = count_opaque_rgba(&[255, 0, 255, 0, 12, 34, 56, 127]);
        assert_eq!(zero, 0);
        assert!(empty.is_empty());
        assert!(Palette::from_colors(empty.into_iter().map(|(rgb, n)| (rgb, u64::from(n))), 16).is_err());
    }

    #[cfg(not(feature = "aseprite"))]
    #[test]
    fn from_aseprite_reports_missing_feature_while_png_palettes_still_work() {
        let err = Palette::from_aseprite(&[]).unwrap_err();
        assert!(err.contains("aseprite"), "expected feature error, got: {err}");
        let load_err = Palette::load("missing.aseprite").unwrap_err();
        assert!(load_err.contains("missing.aseprite"), "load error should still name the file: {load_err}");
        let png = Palette::from_png(crate::font::SMALL_PNG).expect("PNG palette decoding works without aseprite");
        assert!(!png.colors.is_empty());
    }
}
