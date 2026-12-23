//! The Sheet Editor's operations (SPEC 18.8, ADR 0010): edits of a loaded PNG sheet's grid,
//! tags, frame durations and pivot, each written to the sheet's Aseprite JSON sidecar and
//! applied by loading the sheet again at once. The text is made by
//! `voidlith_sim::assets::edit_sidecar`; every edit kind delegates its write-through
//! transaction and undo protocol to `Edits` (`crates/voidlith-internal/src/edits.rs`).

use crate::assets::{AnimDirection, Assets, Grid, SheetEdit, SheetId, SheetOrigin, edit_sidecar, sidecar_path};
use crate::edits::{Target, UndoCheck};
use crate::engine::Ctx;
use crate::gfx::Renderer;
use crate::sim_state::ActorsSlot;
use std::path::Path;

impl Ctx<'_> {
    /// Cuts the PNG of the sheet `sheet` by `grid` (frame size, margin, spacing), as
    /// `LoadOpts::grid` does: the cells are its frames, fully clear ones dropped. The grid's
    /// own tags (`row<n>`) are made again for the new cells, a row still there keeping its
    /// direction, repeat count and data; other tags are kept, cut to the frames there are.
    /// Written to the sheet's sidecar and loaded again at once, as every edit of the Sheet
    /// Editor is.
    ///
    /// Every edit reads the sidecar from disk first, so a change saved there since is kept,
    /// writes the whole file in Aseprite's array layout with `meta.app` `voidlith`, and
    /// writes nothing when it changes nothing. A bare PNG (a grid or one frame) gains a new
    /// sidecar on its first edit. The sheet is loaded again also with hot reload off, and
    /// animations that play it find their tag again by name before another tick runs.
    ///
    /// Refused, with why and with nothing changed, for a sheet not loaded from a PNG by
    /// `Assets::load_sheet_with` (an `.aseprite` file, or one the game made), a sidecar
    /// another app exported (`meta.app` is not `voidlith`), a file there that is not the
    /// PNG's sidecar, a grid that gives no frame, and an edit the sheet would not load from
    /// (the new sidecar is read and the sheet built from it before it is written, side files
    /// included); the reason is also kept for `Assets::take_errors` (rule R10). An edit
    /// written whose reload fails anyway stays on the undo stack, and the error says the file
    /// was written but did not load.
    pub fn set_sheet_grid(&mut self, sheet: SheetId, grid: Grid) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::Grid(grid))
    }

    /// Adds the tag `name` of the sheet `sheet`, frames `from` to `to`, forward and looping,
    /// after its other tags; written and loaded again as `set_sheet_grid` is. Refused, with
    /// why, as that is, and for a name that is empty, has spaces round it or is taken, and a
    /// range outside the sheet's frames.
    pub fn add_tag(&mut self, sheet: SheetId, name: &str, from: usize, to: usize) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::AddTag { name: name.to_string(), from, to })
    }

    /// Renames the tag `name` of the sheet `sheet` to `to`; what plays it goes on playing it.
    /// Refused, with why, as `add_tag` is, and for a tag the sheet does not have.
    pub fn rename_tag(&mut self, sheet: SheetId, name: &str, to: &str) -> Result<(), String> {
        self.write_sheet_edit(
            sheet,
            SheetEdit::RenameTag {
                name: name.to_string(),
                to: to.to_string(),
            },
        )
    }

    /// Deletes the tag `name` of the sheet `sheet`; what played it plays the first tag, which
    /// is reported. Refused, with why, for a tag the sheet does not have, as `set_sheet_grid`
    /// is.
    pub fn delete_tag(&mut self, sheet: SheetId, name: &str) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::DeleteTag { name: name.to_string() })
    }

    /// Gives the tag `name` of the sheet `sheet` the frames `from` to `to`, both included.
    /// Refused, with why, as `add_tag` is.
    pub fn set_tag_range(&mut self, sheet: SheetId, name: &str, from: usize, to: usize) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::TagRange { name: name.to_string(), from, to })
    }

    /// Sets the order the tag `name` of the sheet `sheet` plays its frames in.
    pub fn set_tag_direction(&mut self, sheet: SheetId, name: &str, direction: AnimDirection) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::TagDirection { name: name.to_string(), direction })
    }

    /// Sets how many passes the tag `name` of the sheet `sheet` plays before it stops on its
    /// last frame; 0 plays it forever.
    pub fn set_tag_repeat(&mut self, sheet: SheetId, name: &str, repeat: u16) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::TagRepeat { name: name.to_string(), repeat })
    }

    /// Sets how long frame `frame` of the sheet `sheet` shows, in milliseconds (1 to
    /// `MOST_MS`), its `duration` in the sidecar; written and loaded again as
    /// `set_sheet_grid` is, so what plays it is timed by it at once. Refused, with why, as that
    /// is, and for a frame the sheet does not have or a time out of range.
    pub fn set_frame_duration(&mut self, sheet: SheetId, frame: usize, ms: u32) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::FrameDuration { frame, ms })
    }

    /// Sets how long every frame of the tag `name` of the sheet `sheet` shows, in
    /// milliseconds, as `set_frame_duration` does for one. Refused, with why, as that is, and
    /// for a tag the sheet does not have.
    pub fn set_tag_duration(&mut self, sheet: SheetId, name: &str, ms: u32) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::TagDuration { name: name.to_string(), ms })
    }

    /// Sets the point of every frame of the sheet `sheet` that lands on the position it is
    /// drawn at, from the untrimmed frame's top-left (0 to its width and height, both
    /// included), as the sidecar's `pivot` slice: one key whose bounds are the whole frame.
    /// It replaces the `Pivot` the sheet was loaded with. Written and loaded again as
    /// `set_sheet_grid` is; refused, with why, as that is, and for a point off the frame.
    pub fn set_pivot(&mut self, sheet: SheetId, at: (i32, i32)) -> Result<(), String> {
        self.write_sheet_edit(sheet, SheetEdit::Pivot { at })
    }

    /// The write path of every sheet edit: delegates read → transform → no-op elision → write
    /// → undo-stack push → reload to `Edits::commit_edit`, then updates tag bindings on reload.
    pub(crate) fn write_sheet_edit(&mut self, sheet: SheetId, edit: SheetEdit) -> Result<(), String> {
        self.try_write_sheet_edit(sheet, &edit).map_err(|e| self.refuse(e))
    }

    fn try_write_sheet_edit(&mut self, sheet: SheetId, edit: &SheetEdit) -> Result<(), String> {
        let name = self.assets.name_of(sheet).unwrap_or("?").to_string();
        let (png, opts) = match (self.assets.sheet_file(sheet), self.assets.sheet_origin(sheet)) {
            (Some((path, _)), Some(SheetOrigin::Aseprite)) => {
                return Err(format!(
                    "{}: an .aseprite file is edited in Aseprite; the Sheet Editor writes only sidecars beside PNGs",
                    path.display()
                ));
            }
            (Some((path, opts)), _) => (path.to_path_buf(), opts),
            (None, _) => return Err(format!("sheet `{name}` was not loaded from a file (Assets::load_sheet), so the Sheet Editor has nothing to write")),
        };
        let json = sidecar_path(&png);
        let edits = &mut *self.edits;
        let assets = &mut *self.assets;
        let gfx = &mut *self.gfx;
        let actors = &mut self.sim.actors;
        edits
            .commit_edit(
                Target::Sheet(sheet),
                json.clone(),
                false,
                |before| edit_sidecar(&png, opts, before, edit).map_err(|e| prefix_path(&json, e)),
                |_, _| Ok(()),
                || {
                    assets.reload_sheet(gfx, sheet)?;
                    if let SheetEdit::RenameTag { name, to } = edit {
                        assets.renamed_tag(sheet, name, to);
                    }
                    assets.refind_tags(actors);
                    Ok(())
                },
            )
            .map(drop)
    }
}

/// Checks whether `sheet` is still loaded from the PNG beside sidecar `path` before undoing.
/// If not, the entry is dropped from the undo stack so the next undo continues below it.
pub(crate) fn check_undo_target(assets: &Assets, sheet: SheetId, path: &Path) -> UndoCheck {
    if assets.sheet_file(sheet).map(|(png, _)| sidecar_path(png)).as_deref() != Some(path) {
        UndoCheck::DropAndRefuse(format!("not undone: {}: its sheet is no longer loaded from that PNG; it was dropped from undo", path.display()))
    } else {
        UndoCheck::Ok
    }
}

/// Reloads `sheet` after its sidecar was written back or removed by `Edits::undo_last`,
/// preserving actor animations across undone tag renames.
pub(crate) fn reload_undone_sheet(assets: &mut Assets, gfx: &mut Renderer, actors: &mut ActorsSlot, sheet: SheetId) -> Result<(), String> {
    let old: Vec<String> = assets.sheet(sheet).tags.iter().map(|t| t.name.clone()).collect();
    assets.reload_sheet(gfx, sheet)?;
    if let Some((from, to)) = renamed(&old, assets.sheet(sheet).tags.iter().map(|t| t.name.as_str())) {
        assets.renamed_tag(sheet, &from, &to);
    }
    assets.refind_tags(actors);
    Ok(())
}

/// The one tag renamed in place between the names `old` and `new`, as a rename (or its undo)
/// leaves them: as many tags, all named as before but one.
fn renamed<'a>(old: &[String], new: impl ExactSizeIterator<Item = &'a str>) -> Option<(String, String)> {
    if new.len() != old.len() {
        return None;
    }
    let mut changed = old.iter().zip(new).filter(|(o, n)| o.as_str() != *n);
    let (from, to) = changed.next()?;
    (changed.next().is_none() && !old.iter().any(|o| o == to)).then(|| (from.clone(), to.to_string()))
}

/// `e` prefixed with the file it is about.
fn prefix_path(path: &Path, e: String) -> String {
    format!("{}: {e}", path.display())
}
