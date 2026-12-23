//! Loading sprites from PNG and Aseprite files, and reloading them when the files change.
//!
//! Aseprite conventions (SPEC.md section 17.1):
//! - Layers named `normal`, `emissive` and `occluder` are data, not colour. They are left out of
//!   the image and stored per pixel next to it, whether or not they are visible in the editor.
//!   `normal` is a painted normal map (red = right, green = up, (128, 128) = flat); `emissive` makes
//!   pixels glow by the layer's brightness; `occluder` marks pixels that block light.
//! - A slice named `pivot` sets the pixel that lands on the draw position. Every slice is kept,
//!   keyed per frame, relative to that pivot (`SpriteSheet::slices`); `hitbox` and `hurtbox`
//!   are the usual names. A slice with nine-slice data also makes a `Panel`.
//!
//! A plain PNG `name.png` takes the same data from side files beside it, `name_n.png`,
//! `name_e.png` and `name_o.png`, read by the same rules as the data layers (`image_aux`).

pub use voidlith_sim::assets::{
    Anim, AnimDirection, Decoded, FrameImage, LoadOpts, NO_TAG, Normals, PackFrame, PackOpts, PackedSheet, Pivot, Rect, SheetId, SheetLayout, Slice, SliceKey, SpriteSheet, Tag, anim, decode,
    decode_image, decode_png, decode_png_bytes, encode_png, load_palette_colors, pack_aux_alpha, pack_png_strip, pack_sheet, parse_palette_gpl, parse_palette_hex, parse_palette_png, quantize_png,
    quantize_png_with_palette_file, quantize_rgba, side_files, write_png,
};
#[cfg(feature = "save")]
pub use voidlith_sim::assets::{AnimDirectionSave, AnimSave};
#[cfg(feature = "aseprite")]
pub use voidlith_sim::assets::{
    DecodedSheet, MOST_MS, SIDECAR_APP, SheetEdit, SheetOrigin, SidecarBuilder, SidecarSlice, SidecarSliceKey, decode_aseprite, decode_aseprite_bytes, decode_aseprite_bytes_with,
    decode_aseprite_with, decode_grid, decode_sheet_with, edit_sidecar, parse_palette_aseprite, sidecar_path,
};
pub use voidlith_sim::assets::Grid;
pub use voidlith_gfx::SpriteSheetUnload;
use voidlith_sim::assets::{decode_lit_png_with, locate};

use crate::error_sink::{ErrorSink, Overflow};
use crate::gfx::Renderer;
use crate::gfx::atlas::{Sprite, TextureFilter};
use crate::gfx::font::{self, FontGrid, FontId, FontLease};
use crate::hot_reload::{Stamp, refresh_stamps, watch_files};
use crate::sim_state::WorldSlot;
#[cfg(feature = "tiled")]
use crate::world::World;
#[cfg(feature = "tiled")]
use glam::Vec2;
use std::path::{Path, PathBuf};

/// Reads a BMFont file and its pages and cuts its glyphs; also returns every file it read.
pub(crate) fn read_bmfont(path: &Path) -> Result<(font::BmFont, Vec<font::GlyphImage>, Vec<PathBuf>), String> {
    let bytes = voidlith_sim::files::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let bm = font::parse_bmfont(&bytes).map_err(|e| locate(path, e))?;
    let dir = path.parent().unwrap_or(Path::new(""));
    let mut files = vec![path.to_path_buf()];
    let mut pages = Vec::with_capacity(bm.pages.len());
    for name in &bm.pages {
        let page = dir.join(name);
        pages.push(decode_image(&page)?);
        files.push(page);
    }
    let glyphs = font::cut_bmfont(&bm, &pages).map_err(|e| locate(path, e))?;
    Ok((bm, glyphs, files))
}

/// What a watched file produced, with everything needed to load it again in place.
enum Source {
    /// `ids` is every sprite the sheet has ever owned, in frame order. A reload that has fewer
    /// frames leaves the extra ones alive so ids held elsewhere stay valid. `from` is
    /// what its last load read it from: a reload may change it (a sidecar saved beside a PNG).
    /// `layout` is where its frames were in that file's image, for the Sheet Editor.
    #[cfg(feature = "aseprite")]
    Sheet { slot: usize, opts: LoadOpts, ids: Vec<Sprite>, from: SheetOrigin, layout: SheetLayout },
    Png { sprite: Sprite, opts: LoadOpts },
    /// `sprites` is every sprite a glyph has ever had, by its place in the grid.
    Font { lease: FontLease, grid: FontGrid, sprites: Vec<Option<Sprite>> },
    /// `sprites` is every sprite a character has ever had.
    BmFont { lease: FontLease, sprites: Vec<(char, Sprite)> },
    #[cfg(feature = "tiled")]
    Map(crate::tiled::MapSource),
    /// The palette last set from the file: a reload replaces the renderer's palette only
    /// while it is still this one.
    Palette(crate::gfx::palette::Palette),
}

struct Watched {
    /// The file itself, a PNG's side files, and for maps its tilesets, their images and lighting files.
    files: Vec<(PathBuf, Stamp)>,
    source: Source,
}

/// The asset store: sprite sheets by name, so actors and scripts can refer to them, and the list
/// of files to reload when they change on disk.
pub struct Assets {
    sheets: Vec<SpriteSheet>,
    names: Vec<String>,
    /// Slots emptied by `unload_sheet`, reused by the next new name.
    free_slots: Vec<usize>,
    watched: Vec<Watched>,
    errors: ErrorSink,
    /// Maps rebuilt by disk hot-reload or Object Editor writes since the engine last delivered
    /// `Game::map_reloaded`, deduplicated, stored as `(tilemap_index, tilemap_serial)`. Single
    /// recycled queue shared by every map-reload producer and consumer.
    #[cfg(feature = "tiled")]
    reloaded_maps: Vec<(usize, u64)>,
    /// Sheets that reloaded since the engine last found its actors' tags again, by slot, each
    /// once with its tag names before the first of those reloads (`replace_sheet`):
    /// `refind_tags` drains it.
    #[cfg(feature = "aseprite")]
    reloaded_sheets: Vec<(usize, Vec<String>)>,
}

impl Default for Assets {
    fn default() -> Self {
        Assets {
            sheets: Vec::new(),
            names: Vec::new(),
            free_slots: Vec::new(),
            watched: Vec::new(),
            errors: ErrorSink::new(64, Overflow::DropNew),
            #[cfg(feature = "tiled")]
            reloaded_maps: Vec::new(),
            #[cfg(feature = "aseprite")]
            reloaded_sheets: Vec::new(),
        }
    }
}

impl Assets {
    fn slot_for(&mut self, name: &str) -> usize {
        if let Some(i) = self.names.iter().position(|n| n == name) {
            return i;
        }
        match self.free_slots.pop() {
            Some(i) => {
                self.names[i] = name.to_string();
                i
            }
            None => {
                self.sheets.push(SpriteSheet::default());
                self.names.push(name.to_string());
                self.sheets.len() - 1
            }
        }
    }

    fn unwatch_sheet(&mut self, slot: usize) -> Option<Vec<Sprite>> {
        #[cfg(feature = "aseprite")]
        {
            // A sheet replaced by another is not a reload: its actors' tags are not found again.
            self.reloaded_sheets.retain(|(s, _)| *s != slot);
            let i = self.watched.iter().position(|w| matches!(w.source, Source::Sheet { slot: s, .. } if s == slot))?;
            match self.watched.swap_remove(i).source {
                Source::Sheet { ids, .. } => Some(ids),
                _ => None,
            }
        }
        #[cfg(not(feature = "aseprite"))]
        {
            let _ = slot;
            None
        }
    }

    /// Registers a sheet under a name. A second sheet with the same name replaces the first;
    /// the first one's sprites are not freed, because the caller may still be drawing them.
    pub fn add_sheet(&mut self, name: &str, sheet: SpriteSheet) -> SheetId {
        let slot = self.slot_for(name);
        self.unwatch_sheet(slot);
        self.sheets[slot] = sheet;
        SheetId(slot as u16)
    }

    /// Loads a sprite sheet and registers it under `name`: an `.aseprite` file, or a PNG with
    /// its Aseprite JSON sidecar, or a PNG cut by `LoadOpts::grid`, or else a PNG as one frame
    /// (`decode_sheet_with` says how each is read). Its files are watched, for a PNG also its sidecar and side files that do not
    /// exist yet: see `reload_changed`. Loading a name again replaces the sheet; if the old
    /// one was also loaded by the store, its sprites are freed.
    #[cfg(feature = "aseprite")]
    pub fn load_sheet(&mut self, gfx: &mut Renderer, name: &str, path: impl AsRef<Path>, pivot: Pivot) -> Result<SheetId, String> {
        self.load_sheet_with(gfx, name, path, LoadOpts::new(pivot))
    }

    /// Loads a sprite sheet with explicit `LoadOpts` (including automatic normal generation) and
    /// registers it under `name`, as `load_sheet`. Reloads preserve `opts`. A `.png` without a
    /// sidecar is cut by `opts.grid` (`decode_grid`: a tag `row<n>` per row, 100 ms a frame) or,
    /// without one, is one still frame.
    #[cfg(feature = "aseprite")]
    pub fn load_sheet_with(&mut self, gfx: &mut Renderer, name: &str, path: impl AsRef<Path>, opts: LoadOpts) -> Result<SheetId, String> {
        let path = path.as_ref();
        let DecodedSheet { mut decoded, origin: from, files } = decode_sheet_with(path, opts)?;
        let layout = std::mem::take(&mut decoded.layout);
        let sheet = upload_sheet(gfx, path, decoded)?;
        let slot = self.slot_for(name);
        for s in self.unwatch_sheet(slot).unwrap_or_default() {
            gfx.free_sprite(s);
        }
        self.watched.push(Watched { files: watch_files(files), source: Source::Sheet { slot, opts, ids: sheet.sprites().collect(), from, layout } });
        self.sheets[slot] = sheet;
        Ok(SheetId(slot as u16))
    }

    /// Loads a PNG as one sprite, with the lighting data of its side files (`load_png`). The
    /// file and its side files are watched, also those that do not exist yet: see
    /// `reload_changed`.
    pub fn load_png(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>, pivot: Pivot) -> Result<Sprite, String> {
        self.load_png_with(gfx, path, LoadOpts::new(pivot))
    }

    /// Loads a PNG with explicit `LoadOpts` (including automatic normal generation) and watches
    /// the image plus all five side files (`_n`, `_e`, `_o`, `_h`, `_g`).
    pub fn load_png_with(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>, opts: LoadOpts) -> Result<Sprite, String> {
        let path = path.as_ref();
        let sprite = load_png_with(gfx, path, opts)?;
        let files = std::iter::once(path.to_path_buf()).chain(side_files(path));
        self.watched.push(Watched { files: watch_files(files), source: Source::Png { sprite, opts } });
        Ok(sprite)
    }

    /// Loads a PNG as one sprite with an explicit [`TextureFilter`] (`Linear` or `Nearest`),
    /// watching the image and its side files.
    pub fn load_png_with_filter(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>, pivot: Pivot, filter: TextureFilter) -> Result<Sprite, String> {
        let sprite = self.load_png(gfx, path, pivot)?;
        gfx.set_sprite_filter(sprite, filter);
        Ok(sprite)
    }

    /// Reads a palette file (`Palette::load`: `.hex`, `.gpl`, a PNG strip, or an Aseprite
    /// file's own palette) and sets it on the renderer. The file is watched: when it is saved,
    /// the palette is read again and set, unless the game has set another palette since.
    /// Loading a palette again stops watching the one before.
    pub fn load_palette(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let palette = crate::gfx::palette::Palette::load(path)?;
        self.watched.retain(|w| !matches!(w.source, Source::Palette(_)));
        self.watched.push(Watched { files: watch_files([path.to_path_buf()]), source: Source::Palette(palette.clone()) });
        gfx.set_palette(Some(palette));
        Ok(())
    }

    /// Loads a font from a PNG or Aseprite file (its first frame), laid out as `grid` says, and
    /// keeps it in the renderer for `frame.text_in`. The file is watched: see `reload_changed`.
    /// A reload keeps the `FontId` and every glyph's sprite id, and measures the glyphs again.
    pub fn load_font(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>, grid: FontGrid) -> Result<FontId, String> {
        let path = path.as_ref();
        let (w, h, rgba) = decode_image(path)?;
        let glyphs = font::cut_grid(w, h, &rgba, &grid).map_err(|e| locate(path, e))?;
        let mut sprites = Vec::new();
        let drawn = gfx.upload_glyphs(&glyphs, &mut sprites).map_err(|e| locate(path, e))?;
        let lease = gfx.add_font_leased(font::Font::assemble(&glyphs, &drawn, grid.line(), &grid.kerning));
        let id = lease.id();
        self.watched.push(Watched { files: watch_files([path.to_path_buf()]), source: Source::Font { lease, grid, sprites } });
        Ok(id)
    }

    /// Loads a BMFont `.fnt` file (text, XML or binary form, from disk or a mounted pack), its
    /// page images (PNG or Aseprite, named in the file, relative to it) and its kerning pairs,
    /// and keeps the font in the renderer for `frame.text_in`. A character whose `chnl` names
    /// one colour channel is cut from that channel alone, as a packed font has it. The file and its pages are watched: see `reload_changed`. A reload
    /// keeps the `FontId`, and each character keeps its sprite id.
    pub fn load_bmfont(&mut self, gfx: &mut Renderer, path: impl AsRef<Path>) -> Result<FontId, String> {
        let path = path.as_ref();
        let (bm, glyphs, files) = read_bmfont(path)?;
        let drawn = gfx.upload_glyphs(&glyphs, &mut Vec::new()).map_err(|e| locate(path, e))?;
        let lease = gfx.add_font_leased(font::Font::assemble(&glyphs, &drawn, bm.line_height, &bm.kerning));
        let id = lease.id();
        let sprites = glyphs.iter().zip(&drawn).filter_map(|(g, s)| s.map(|s| (g.ch, s))).collect();
        self.watched.push(Watched { files: watch_files(files), source: Source::BmFont { lease, sprites } });
        Ok(id)
    }

    /// Unloads a font this store loaded (`load_font` or `load_bmfont`): stops watching its
    /// files, frees every glyph sprite it ever had, and removes it from the renderer, so its
    /// atlas space and its `FontId` are free for the next font. Text drawn in `id` after that
    /// is drawn in the built-in font. Returns false, and does nothing, for `FontId::BUILTIN`,
    /// the font `Renderer::small_font` made, and a font this store did not load.
    pub fn unload_font(&mut self, gfx: &mut Renderer, id: FontId) -> bool {
        let Some(at) = self.watched.iter().position(|w| matches!(&w.source, Source::Font { lease, .. } | Source::BmFont { lease, .. } if lease.id() == id)) else { return false };
        let (lease, sprites): (FontLease, Vec<Sprite>) = match self.watched.remove(at).source {
            Source::Font { lease, sprites, .. } => (lease, sprites.into_iter().flatten().collect()),
            Source::BmFont { lease, sprites } => (lease, sprites.into_iter().map(|(_, s)| s).collect()),
            _ => unreachable!("position matched a font source"),
        };
        gfx.remove_font(lease);
        for s in sprites {
            gfx.free_sprite(s);
        }
        true
    }

    /// Loads a Tiled map and adds it to `world`, uploading its tile sprites to `gfx`; returns
    /// its index in `World::tilemaps`. `origin` is where Tiled's cell (0, 0) lies in the world,
    /// as for `load_tiled`. The map, its tilesets and their images are watched: see `reload_changed`.
    #[cfg(feature = "tiled")]
    pub fn load_tiled(&mut self, gfx: &mut Renderer, world: &mut World, path: impl AsRef<Path>, origin: Vec2, base_layer: u8) -> Result<usize, String> {
        let path = path.as_ref();
        let (source, files, notes) = crate::tiled::load_parsed(gfx, world, path, crate::tiled::parse(path)?, origin, base_layer)?;
        let index = source.index;
        self.watch_map(source, files, notes);
        Ok(index)
    }

    /// Registers a mounted Tiled map's files for hot reload and reports any non-fatal load notes.
    #[cfg(feature = "tiled")]
    pub(crate) fn watch_map(&mut self, source: crate::tiled::MapSource, files: Vec<PathBuf>, notes: Vec<String>) {
        notes.into_iter().for_each(|n| self.report(n));
        self.watched.push(Watched { files: watch_files(files), source: Source::Map(source) });
    }

    /// Stops watching the map mounted in `World::tilemaps` slot `index`.
    #[cfg(feature = "tiled")]
    pub(crate) fn unwatch_map(&mut self, index: usize) {
        self.watched.retain(|w| !matches!(&w.source, Source::Map(m) if m.index == index));
    }

    /// Unloads a map loaded with `load_tiled` (`Renderer::unload_tilemap`: its layers and
    /// tiles are freed, and its index is free for the next map) and stops watching its files.
    /// Returns false for an index that holds no map.
    #[cfg(feature = "tiled")]
    pub fn unload_tiled(&mut self, gfx: &mut Renderer, world: &mut World, index: usize) -> bool {
        self.unwatch_map(index);
        gfx.unload_tilemap(world, index)
    }

    /// Stops watching all loaded Tiled map files (called when leaving a level after
    /// `SimState::leave_level` unloads every map).
    #[cfg(feature = "tiled")]
    pub(crate) fn unwatch_all_maps(&mut self) {
        self.watched.retain(|w| !matches!(&w.source, Source::Map(_)));
    }

    /// Frees a sheet's sprites and forgets it. Its `SheetId` and its sprite ids may be handed out
    /// again by later loads, so drop every copy of them first.
    pub fn unload_sheet(&mut self, gfx: &mut Renderer, id: SheetId) {
        let slot = id.0 as usize;
        if slot >= self.sheets.len() || self.free_slots.contains(&slot) {
            return;
        }
        let sheet = std::mem::take(&mut self.sheets[slot]);
        for s in self.unwatch_sheet(slot).unwrap_or_else(|| sheet.sprites().collect()) {
            gfx.free_sprite(s);
        }
        self.names[slot].clear();
        self.free_slots.push(slot);
    }

    /// Frees a sprite loaded with `Assets::load_png` and stops watching its file.
    pub fn unload_sprite(&mut self, gfx: &mut Renderer, sprite: Sprite) {
        self.watched.retain(|w| !matches!(w.source, Source::Png { sprite: s, .. } if s == sprite));
        gfx.free_sprite(sprite);
    }

    pub fn find(&self, name: &str) -> Option<SheetId> {
        if name.is_empty() {
            return None;
        }
        self.names.iter().position(|n| n == name).map(|i| SheetId(i as u16))
    }

    /// The name a sprite sheet was registered under, or `None` if `id` is unloaded or out of range.
    pub fn name_of(&self, id: SheetId) -> Option<&str> {
        let name = self.names.get(id.0 as usize)?;
        (!name.is_empty()).then_some(name.as_str())
    }

    pub fn sheet(&self, id: SheetId) -> &SpriteSheet {
        &self.sheets[id.0 as usize]
    }

    /// What the sheet was last read from, when `load_sheet_with` loaded it; `None` for a sheet
    /// given by `add_sheet`, unloaded, or out of range. A reload may change it (a sidecar
    /// saved beside a PNG).
    #[cfg(feature = "aseprite")]
    pub fn sheet_origin(&self, id: SheetId) -> Option<&SheetOrigin> {
        match &self.watched[self.sheet_source(id)?].source {
            Source::Sheet { from, .. } => Some(from),
            _ => None,
        }
    }

    /// Where the sheet's frames were in the image it was read from, as of its last load
    /// (`SheetLayout`); `None` when `sheet_origin` is.
    #[cfg(feature = "aseprite")]
    pub fn sheet_layout(&self, id: SheetId) -> Option<&SheetLayout> {
        match &self.watched[self.sheet_source(id)?].source {
            Source::Sheet { layout, .. } => Some(layout),
            _ => None,
        }
    }

    /// Where in `watched` the files of the sheet `id` are, when `load_sheet_with` loaded it:
    /// the one lookup of a sheet's source.
    #[cfg(feature = "aseprite")]
    fn sheet_source(&self, id: SheetId) -> Option<usize> {
        self.watched.iter().position(|w| matches!(w.source, Source::Sheet { slot, .. } if slot == id.0 as usize))
    }

    pub fn sheets(&self) -> &[SpriteSheet] {
        &self.sheets
    }

    /// Reloads every watched file that was saved since it was last loaded, and returns how many
    /// reloads succeeded. Sprite ids, sheet ids and tile map indices do not change: only what they
    /// show. A file that fails to load keeps its previous version; the reason is printed and kept
    /// for `take_errors` (rule R10). `HotReload` calls this every 30 displayed frames while
    /// `HotReload::enabled` is on.
    ///
    /// The renderer's custom passes and materials are compiled again the same way when their
    /// `.wgsl` file, or a file it includes, is saved, and the engine's own pipelines when a
    /// file of the engine's `shaders/` folder is (`Renderer::reload_shaders`); what does not
    /// compile keeps its old pipelines, and its message is kept here as well.
    pub fn reload_changed(&mut self, gfx: &mut Renderer, world: &mut WorldSlot) -> usize {
        let shaders = gfx.reload_shaders();
        for name in &shaders.reloaded {
            eprintln!("voidlith: reloaded {name}");
        }
        for msg in shaders.errors {
            self.errors.push(msg);
        }
        let mut reloaded = shaders.reloaded.len();
        #[cfg(not(feature = "tiled"))]
        let _ = world;
        // A map taken away with `Renderer::unload_tilemap` is no longer watched.
        #[cfg(feature = "tiled")]
        self.watched.retain(|w| !matches!(&w.source, Source::Map(m) if !crate::tiled::is_present(world, m)));
        for i in 0..self.watched.len() {
            let w = &mut self.watched[i];
            if !refresh_stamps(&mut w.files) {
                continue;
            }
            let path = w.files[0].0.clone();
            let result = match &mut w.source {
                Source::Png { sprite, opts } => decode_lit_png_with(&path, opts.normals, &mut Vec::new())
                    .and_then(|(pw, ph, rgba, aux)| gfx.replace_sprite(*sprite, pw, ph, &rgba, aux.as_deref(), opts.pivot.resolve(pw, ph))),
                #[cfg(feature = "aseprite")]
                Source::Sheet { .. } => reload_sheet_source(gfx, &mut self.sheets, &mut self.reloaded_sheets, w),
                #[cfg(feature = "tiled")]
                Source::Map(map) => reload_map_source(gfx, world, &path, map, &mut w.files, &mut self.reloaded_maps, &mut self.errors),
                Source::Palette(last) => crate::gfx::palette::Palette::load(&path).map(|p| {
                    if gfx.palette() == Some(&*last) {
                        gfx.set_palette(Some(p.clone()));
                    }
                    *last = p;
                }),
                Source::BmFont { lease, sprites } => read_bmfont(&path).and_then(|(bm, glyphs, files)| {
                    let mut by_place: Vec<Option<Sprite>> = glyphs.iter().map(|g| sprites.iter().find(|s| s.0 == g.ch).map(|s| s.1)).collect();
                    let drawn = gfx.upload_glyphs(&glyphs, &mut by_place)?;
                    for (g, s) in glyphs.iter().zip(&by_place) {
                        if let Some(s) = *s
                            && !sprites.iter().any(|k| k.0 == g.ch)
                        {
                            sprites.push((g.ch, s));
                        }
                    }
                    gfx.set_font(lease.id(), font::Font::assemble(&glyphs, &drawn, bm.line_height, &bm.kerning));
                    w.files = watch_files(files);
                    Ok(())
                }),
                Source::Font { lease, grid, sprites } => decode_image(&path).and_then(|(iw, ih, rgba)| {
                    let glyphs = font::cut_grid(iw, ih, &rgba, grid)?;
                    let drawn = gfx.upload_glyphs(&glyphs, sprites)?;
                    gfx.set_font(lease.id(), font::Font::assemble(&glyphs, &drawn, grid.line(), &grid.kerning));
                    Ok(())
                }),
            };
            match result {
                Ok(()) => {
                    reloaded += 1;
                    eprintln!("voidlith: reloaded {}", path.display());
                }
                Err(e) => {
                    let msg = format!("reload failed, keeping the old version: {}", locate(&path, e));
                    eprintln!("voidlith: {msg}");
                    self.errors.push(msg);
                }
            }
        }
        reloaded
    }

    /// Loads the map in `World::tilemaps` index `index` again from its files now, as a save of
    /// its file does once `HotReload` sees it, also with `HotReload::enabled` off: its tiles
    /// and objects change at once, and the next tick that runs `update` respawns what the
    /// level spawned from it and calls `Game::map_reloaded`. Its files are stamped again, so
    /// the poll does not load it a second time. Refused for a map not loaded with
    /// `load_tiled` or by entering a level; a map that fails to load keeps its old version.
    #[cfg(feature = "tiled")]
    pub(crate) fn reload_map(&mut self, gfx: &mut Renderer, world: &mut World, index: usize) -> Result<(), String> {
        let found = self.watched.iter_mut().find(|w| matches!(&w.source, Source::Map(m) if m.index == index && crate::tiled::is_present(world, m)));
        let Some(Watched { files, source: Source::Map(map) }) = found else { return Err(format!("map {index} is not a map loaded from a file")) };
        let path = files[0].0.clone();
        reload_map_source(gfx, world, &path, map, files, &mut self.reloaded_maps, &mut self.errors).map_err(|e| format!("reload failed, keeping the old version: {}", locate(&path, e)))?;
        eprintln!("voidlith: reloaded {}", path.display());
        Ok(())
    }

    /// Loads the sheet `id` again from its files now, as a save of one of them does once
    /// `HotReload` sees it, also with `HotReload::enabled` off: it goes through `replace_sheet`,
    /// so `refind_tags` finds the actors' tags again, and its files are stamped again, so the
    /// poll does not load it a second time. Refused for a sheet `load_sheet_with` did not
    /// load; a sheet that fails to load keeps its old version.
    #[cfg(feature = "aseprite")]
    pub(crate) fn reload_sheet(&mut self, gfx: &mut Renderer, id: SheetId) -> Result<(), String> {
        let Some(i) = self.sheet_source(id) else { return Err(format!("sheet {} is not a sheet loaded from a file", id.0)) };
        let w = &mut self.watched[i];
        let path = w.files[0].0.clone();
        reload_sheet_source(gfx, &mut self.sheets, &mut self.reloaded_sheets, w).map_err(|e| format!("reload failed, keeping the old version: {}", locate(&path, e)))?;
        eprintln!("voidlith: reloaded {}", path.display());
        Ok(())
    }

    /// The file a sheet was loaded from and its load options, when `load_sheet_with` loaded it.
    #[cfg(feature = "aseprite")]
    pub(crate) fn sheet_file(&self, id: SheetId) -> Option<(&Path, LoadOpts)> {
        let w = &self.watched[self.sheet_source(id)?];
        match &w.source {
            Source::Sheet { opts, .. } => Some((w.files[0].0.as_path(), *opts)),
            _ => None,
        }
    }

    /// Notes that the tag `from` of the sheet `id` is now named `to`, so that `refind_tags`
    /// keeps what played it on it: call it after the reload that renamed it.
    #[cfg(feature = "aseprite")]
    pub(crate) fn renamed_tag(&mut self, id: SheetId, from: &str, to: &str) {
        for (_, names) in self.reloaded_sheets.iter_mut().filter(|(s, _)| *s == id.0 as usize) {
            for n in names.iter_mut().filter(|n| *n == from) {
                *n = to.to_string();
            }
        }
    }

    /// Finds the tag of every live actor again by name on each sheet that reloaded since the
    /// last call (`Actors::refind_tags`), and reports each tag name that is gone and that an
    /// actor played. The engine calls it after every hot-reload poll; a direct reload of a
    /// sheet calls it at once, before another tick runs.
    #[cfg(feature = "aseprite")]
    pub(crate) fn refind_tags(&mut self, actors: &mut crate::sim_state::ActorsSlot) {
        if self.reloaded_sheets.is_empty() {
            return;
        }
        #[cfg(not(feature = "sim-actors"))]
        let _ = actors;
        for (slot, old) in std::mem::take(&mut self.reloaded_sheets) {
            #[cfg(feature = "sim-actors")]
            for name in actors.refind_tags(SheetId(slot as u16), &old, &self.sheets[slot]) {
                let now = self.sheets[slot].tags.first().map_or("frame 0".to_string(), |t| format!("tag `{}`", t.name));
                let msg = format!("sheet `{}` has no tag `{name}` since it reloaded; what played it plays {now}", self.names[slot]);
                eprintln!("voidlith: {msg}");
                self.errors.push(msg);
            }
            #[cfg(not(feature = "sim-actors"))]
            let _ = (slot, old);
        }
    }

    /// Whether any Tiled map has reloaded since the engine last delivered `Game::map_reloaded`.
    #[cfg(feature = "tiled")]
    pub(crate) fn has_reloaded_maps(&self) -> bool {
        !self.reloaded_maps.is_empty()
    }

    /// Takes the deduplicated list of reloaded `(tilemap_index, serial)` pairs for delivery.
    #[cfg(feature = "tiled")]
    pub(crate) fn take_reloaded_maps(&mut self) -> Vec<(usize, u64)> {
        std::mem::take(&mut self.reloaded_maps)
    }

    /// Recycles the cleared buffer back into the single map-reload queue to avoid steady-state
    /// allocations (rule R4).
    #[cfg(feature = "tiled")]
    pub(crate) fn recycle_reloaded_maps(&mut self, mut buf: Vec<(usize, u64)>) {
        buf.clear();
        if self.reloaded_maps.is_empty() {
            self.reloaded_maps = buf;
        }
    }

    /// Keeps a message for `take_errors` (up to 64 wait) and prints it (rule R10).
    #[cfg(any(feature = "tiled", feature = "aseprite"))]
    pub(crate) fn report(&mut self, msg: String) {
        eprintln!("voidlith: {msg}");
        self.errors.push(msg);
    }

    /// Reload errors reported since the last `take_errors`, and those of `Ctx::spawn_object`,
    /// without clearing them.
    pub fn errors(&self) -> &[String] {
        self.errors.messages()
    }

    /// The sink behind `errors`, for the debug layer's error panel to keep a mark in.
    #[doc(hidden)]
    pub fn error_sink(&self) -> &ErrorSink {
        &self.errors
    }

    /// Reload errors reported since the last call, and those of `Ctx::spawn_object`.
    pub fn take_errors(&mut self) -> Vec<String> {
        self.errors.take()
    }
}

/// Puts a reloaded sheet in its slot and queues its old tag names for `Assets::refind_tags`,
/// once per slot until that drains the queue, so a playing animation finds its tag by the
/// name it had when it last ticked. Every reload of a sheet goes through here.
#[cfg(feature = "aseprite")]
fn replace_sheet(sheets: &mut [SpriteSheet], reloaded: &mut Vec<(usize, Vec<String>)>, slot: usize, sheet: SpriteSheet) {
    if !reloaded.iter().any(|(s, _)| *s == slot) {
        reloaded.push((slot, sheets[slot].tags.iter().map(|t| t.name.clone()).collect()));
    }
    sheets[slot] = sheet;
}

/// Decodes a watched sheet again, uploads it into its sprites, puts it in its slot through
/// `replace_sheet` and stamps its files anew.
#[cfg(feature = "aseprite")]
fn reload_sheet_source(gfx: &mut Renderer, sheets: &mut [SpriteSheet], reloaded: &mut Vec<(usize, Vec<String>)>, w: &mut Watched) -> Result<(), String> {
    let Source::Sheet { slot, opts, ids, from, layout } = &mut w.source else { unreachable!("called on a sheet") };
    let mut d = decode_sheet_with(&w.files[0].0, *opts)?;
    upload_frames(gfx, &d.decoded.images, ids)?;
    *layout = std::mem::take(&mut d.decoded.layout);
    replace_sheet(sheets, reloaded, *slot, d.decoded.sheet(ids));
    *from = d.origin;
    w.files = watch_files(d.files);
    Ok(())
}

/// Loads a watched map again in place, stamps its files anew and notes it for `Game::map_reloaded`.
#[cfg(feature = "tiled")]
fn reload_map_source(gfx: &mut Renderer, world: &mut World, path: &Path, map: &mut crate::tiled::MapSource, files: &mut Vec<(PathBuf, Stamp)>, reloaded: &mut Vec<(usize, u64)>, errors: &mut ErrorSink) -> Result<(), String> {
    let (watch, notes) = crate::tiled::reload(gfx, world, path, map)?;
    *files = watch_files(watch);
    for note in notes {
        eprintln!("voidlith: {note}");
        errors.push(note);
    }
    queue_reloaded_map(reloaded, map.index, map.serial);
    Ok(())
}

#[cfg(feature = "tiled")]
fn queue_reloaded_map(reloaded: &mut Vec<(usize, u64)>, index: usize, serial: u64) {
    if !reloaded.contains(&(index, serial)) {
        reloaded.push((index, serial));
    }
}

/// Loads a PNG as one sprite, with the lighting data of its side files (`name_n.png`,
/// `name_e.png`, `name_o.png`, `name_h.png`, `name_g.png`) when it has any. Not watched for
/// changes; `Assets::load_png` is.
pub fn load_png(gfx: &mut Renderer, path: impl AsRef<Path>, pivot: Pivot) -> Result<Sprite, String> {
    load_png_with(gfx, path, LoadOpts::new(pivot))
}

/// Loads a PNG as one sprite with explicit `LoadOpts` (including automatic normal generation).
/// Not watched for changes; `Assets::load_png_with` is.
pub fn load_png_with(gfx: &mut Renderer, path: impl AsRef<Path>, opts: LoadOpts) -> Result<Sprite, String> {
    let path = path.as_ref();
    let (w, h, rgba, aux) = decode_lit_png_with(path, opts.normals, &mut Vec::new())?;
    gfx.add_sprite(w, h, &rgba, aux.as_deref(), opts.pivot.resolve(w, h)).map_err(|e| locate(path, e))
}

/// Puts frames in the atlas. Frame `i` rewrites `ids[i]` in place when it exists; further frames are
/// added and pushed onto `ids`.
#[cfg(feature = "aseprite")]
fn upload_frames(gfx: &mut Renderer, frames: &[FrameImage], ids: &mut Vec<Sprite>) -> Result<(), String> {
    for (i, f) in frames.iter().enumerate() {
        match ids.get(i) {
            Some(&s) => gfx.replace_sprite(s, f.w, f.h, &f.rgba, f.aux.as_deref(), f.pivot)?,
            None => ids.push(gfx.add_sprite(f.w, f.h, &f.rgba, f.aux.as_deref(), f.pivot)?),
        }
    }
    Ok(())
}

/// Loads every frame of an Aseprite file. Transparent borders are trimmed to save atlas space;
/// the pivot still refers to the full canvas. Not watched for changes; `Assets::load_sheet` is.
#[cfg(feature = "aseprite")]
pub fn load_aseprite(gfx: &mut Renderer, path: impl AsRef<Path>, pivot: Pivot) -> Result<SpriteSheet, String> {
    load_aseprite_with(gfx, path, LoadOpts::new(pivot))
}

/// Loads every frame of an Aseprite file with explicit `LoadOpts` (including automatic normal
/// generation). Not watched for changes; `Assets::load_sheet_with` is.
#[cfg(feature = "aseprite")]
pub fn load_aseprite_with(gfx: &mut Renderer, path: impl AsRef<Path>, opts: LoadOpts) -> Result<SpriteSheet, String> {
    let path = path.as_ref();
    upload_sheet(gfx, path, decode_aseprite_with(path, opts)?)
}

/// Puts a decoded sheet's images in the atlas, or none of them when they do not all fit.
#[cfg(feature = "aseprite")]
fn upload_sheet(gfx: &mut Renderer, path: &Path, decoded: Decoded) -> Result<SpriteSheet, String> {
    let mut ids = Vec::with_capacity(decoded.images.len());
    if let Err(e) = upload_frames(gfx, &decoded.images, &mut ids) {
        // Leave nothing behind from a sheet that did not fit.
        for s in ids {
            gfx.free_sprite(s);
        }
        return Err(locate(path, e));
    }
    Ok(decoded.sheet(&ids))
}

/// Quantizes straight-alpha RGBA pixels onto `palette` using perceptual OKLab nearest-color
/// matching while preserving transparency (`a == 0` stays unchanged).
pub fn quantize_rgba_palette(rgba: &[u8], palette: &crate::gfx::Palette) -> Result<Vec<u8>, String> {
    let colors: Vec<[u8; 3]> = palette.colors.iter().map(|c| c.to_rgb8()).collect();
    quantize_rgba(rgba, &colors)
}

/// Decodes `src`, quantizes its RGBA pixels onto `palette`, and writes the result to `dst`.
/// Refuses invalid inputs without creating or modifying `dst`.
pub fn quantize_png_palette(src: &Path, dst: &Path, palette: &crate::gfx::Palette) -> Result<(u32, u32), String> {
    let colors: Vec<[u8; 3]> = palette.colors.iter().map(|c| c.to_rgb8()).collect();
    quantize_png(src, dst, &colors)
}

#[cfg(test)]
mod bmfont_tests {
    use super::*;

    fn encode_png(w: u32, h: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(color);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(data).unwrap();
        }
        out
    }

    #[test]
    fn read_bmfont_parses_fnt_cuts_glyphs_and_measures_without_gpu() {
        let dir = std::env::temp_dir().join("voidlith_decode_tests").join("bmfont");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut page = vec![0u8; 8 * 4 * 4];
        for y in 0..4 {
            for x in [0, 1, 2, 4, 5] {
                let i = (y * 8 + x) * 4;
                page[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        std::fs::write(dir.join("page0.png"), encode_png(8, 4, png::ColorType::Rgba, &page)).unwrap();
        let fnt = "\
info face=\"test\" size=4
common lineHeight=6 base=4 scaleW=8 scaleH=4 pages=1
page id=0 file=\"page0.png\"
chars count=3
char id=32 x=0 y=0 width=0 height=0 xoffset=0 yoffset=0 xadvance=3 page=0 chnl=15
char id=65 x=0 y=0 width=3 height=4 xoffset=0 yoffset=1 xadvance=4 page=0 chnl=15
char id=66 x=4 y=0 width=2 height=4 xoffset=1 yoffset=1 xadvance=3 page=0 chnl=15
kernings count=1
kerning first=65 second=66 amount=-1
";
        let fnt_path = dir.join("test.fnt");
        std::fs::write(&fnt_path, fnt).unwrap();

        let (bm, glyphs, files) = read_bmfont(&fnt_path).unwrap();
        assert_eq!(bm.line_height, 6);
        assert_eq!(bm.kerning, vec![('A', 'B', -1)]);
        assert_eq!(files, vec![fnt_path.clone(), dir.join("page0.png")]);
        assert_eq!(glyphs.len(), 3);

        let drawn: Vec<Option<Sprite>> = glyphs.iter().enumerate().map(|(i, g)| (g.w > 0).then_some(Sprite(i as u16))).collect();
        let font = font::Font::assemble(&glyphs, &drawn, bm.line_height, &bm.kerning);
        assert_eq!(font.line_height(), 6.0);
        assert_eq!(font.width("AB"), 6.0);
        assert_eq!(font.width("A B"), 4.0 + 3.0 + 3.0);

        let bad_fnt = dir.join("missing_page.fnt");
        std::fs::write(
            &bad_fnt,
            "info face=\"test\" size=4\ncommon lineHeight=6 base=4 scaleW=8 scaleH=4 pages=1\npage id=0 file=\"nope.png\"\nchars count=0\n",
        )
        .unwrap();
        let err = read_bmfont(&bad_fnt).err().expect("missing page should fail");
        assert!(err.contains("nope.png"), "{err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cut_grid_measures_proportional_small_font_without_gpu() {
        let font_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts/small.png");
        let (w, h, rgba) = decode_png(&font_path).unwrap();
        let grid = font::FontGrid::ascii(6, 7);
        let glyphs = font::cut_grid(w, h, &rgba, &grid).unwrap();
        let drawn: Vec<Option<Sprite>> = glyphs.iter().enumerate().map(|(i, g)| (g.w > 0).then_some(Sprite(i as u16))).collect();
        let f = font::Font::assemble(&glyphs, &drawn, grid.line(), &grid.kerning);
        assert_eq!(f.width("Hello"), 18.0);
        assert_eq!(f.width("l"), 1.0);
        assert_eq!(f.width("M"), 5.0);
        assert_eq!(f.line_height(), 8.0);
    }
}

#[cfg(all(test, feature = "tiled"))]
mod reload_queue_tests {
    use super::*;

    #[test]
    fn single_map_reload_queue_deduplicates_and_reuses_capacity() {
        let mut assets = Assets::default();
        queue_reloaded_map(&mut assets.reloaded_maps, 0, 10);
        queue_reloaded_map(&mut assets.reloaded_maps, 0, 10);
        queue_reloaded_map(&mut assets.reloaded_maps, 1, 20);
        assert!(assets.has_reloaded_maps());

        let taken = assets.take_reloaded_maps();
        assert_eq!(taken, vec![(0, 10), (1, 20)]);
        assert!(!assets.has_reloaded_maps());
        let cap = taken.capacity();
        assets.recycle_reloaded_maps(taken);

        // Warm enqueue + drain + recycle must not allocate.
        let before = crate::test_alloc::alloc_count();
        queue_reloaded_map(&mut assets.reloaded_maps, 2, 30);
        let taken2 = assets.take_reloaded_maps();
        let ok = taken2.as_slice() == [(2, 30)] && taken2.capacity() >= cap;
        assets.recycle_reloaded_maps(taken2);
        let after = crate::test_alloc::alloc_count();
        assert!(ok);
        assert_eq!(after - before, 0, "warm map reload queue cycle must not allocate");
    }
}
