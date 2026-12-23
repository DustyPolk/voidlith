//! Encapsulated write-through file-edit transaction & undo module shared by the Object Editor
//! (SPEC 18.7, ADR 0009) and the Sheet Editor (SPEC 18.8, ADR 0010).
//!
//! Every edit follows one protocol: read from disk → transform → no-op check → validate →
//! write → push onto private 64-edit undo history → reload. Every undo follows one protocol:
//! check target → verify file bytes on disk match the edit's written text (refusing without
//! touching disk and dropping the conflicted entry if changed externally) → validate → restore
//! previous bytes (or remove newly created file) → pop → reload. Emptied when entering a level.

use crate::engine::Ctx;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

/// How many edits `Ctx::undo_edit` can take back, the latest first.
pub(crate) const UNDO_EDITS: usize = 64;

/// What an edit wrote to: the level's map at an index in `World::tilemaps`, or a loaded sheet's
/// sidecar.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    #[cfg(feature = "tiled")]
    Map(usize),
    #[cfg(feature = "aseprite")]
    Sheet(crate::assets::SheetId),
}

/// Target validity outcome checked before touching disk during [`Edits::undo_last`].
pub(crate) enum UndoCheck {
    Ok,
    /// Refuses the undo and leaves the entry on the stack.
    #[cfg_attr(not(feature = "tiled"), allow(dead_code))]
    Refuse(String),
    /// Refuses the undo and drops the entry so the next undo reaches the edit below it.
    #[cfg_attr(not(feature = "aseprite"), allow(dead_code))]
    DropAndRefuse(String),
}

/// What one edit wrote: its target, the file, and the file's text before the edit and after
/// it. `before` is `None` when the edit made the file (a bare grid's first sidecar), so that
/// taking it back removes the file.
struct Written {
    target: Target,
    path: PathBuf,
    before: Option<String>,
    after: String,
}

/// Encapsulated write-through edit transaction log: the last `UNDO_EDITS` edits, the latest at
/// the back, and whether older ones were evicted so reaching the bottom can say so.
#[derive(Default)]
pub(crate) struct Edits {
    written: VecDeque<Written>,
    dropped: bool,
}

impl Edits {
    /// Runs one write-through edit transaction on `path`:
    /// read → transform → no-op elision → validate → write → push undo (capped at `UNDO_EDITS`)
    /// → reload.
    ///
    /// Returns `Ok(false)` without validating, writing, pushing, or reloading when `transform`
    /// returns `Ok(None)` or text identical to disk. A reload failure after writing keeps the
    /// edit on the undo stack (ADR 0009/0010).
    pub(crate) fn commit_edit(
        &mut self,
        target: Target,
        path: PathBuf,
        must_exist: bool,
        transform: impl FnOnce(Option<&str>) -> Result<Option<String>, String>,
        validate: impl FnOnce(&Path, &str) -> Result<(), String>,
        reload: impl FnOnce() -> Result<(), String>,
    ) -> Result<bool, String> {
        let before = if must_exist {
            Some(std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?)
        } else {
            read_if_there(&path)?
        };
        let Some(after) = transform(before.as_deref())? else {
            return Ok(false);
        };
        if before.as_deref() == Some(after.as_str()) {
            return Ok(false);
        }
        validate(&path, &after)?;
        std::fs::write(&path, &after).map_err(|e| format!("{}: not written: {e}", path.display()))?;
        self.push(Written { target, path: path.clone(), before, after });
        reload().map_err(|e| format!("{} was written but did not load: {e}", path.display()))?;
        Ok(true)
    }

    /// Takes back the most recent edit on the stack:
    /// target check → external-modification check (refusing without touching disk and dropping
    /// the entry on conflict) → pre-write validation → restore bytes (or remove created file)
    /// → pop → reload.
    pub(crate) fn undo_last<C>(
        &mut self,
        ctx: &mut C,
        check_target: impl FnOnce(&C, Target, &Path) -> UndoCheck,
        validate: impl FnOnce(Target, &Path, &str) -> Result<(), String>,
        reload: impl FnOnce(&mut C, Target) -> Result<(), String>,
    ) -> Result<(), String> {
        let Some(last) = self.written.back() else {
            return Err(if self.dropped {
                format!("nothing more to undo: the Object Editor and the Sheet Editor keep only the last {UNDO_EDITS} edits")
            } else {
                "nothing to undo: no edit of the Object Editor or the Sheet Editor since the level was entered".to_string()
            });
        };
        let target = last.target;
        let path = last.path.clone();
        match check_target(ctx, target, &path) {
            UndoCheck::Ok => {}
            UndoCheck::Refuse(why) => return Err(why),
            UndoCheck::DropAndRefuse(why) => {
                self.written.pop_back();
                return Err(why);
            }
        }
        let now = read_if_there(&path)?;
        if now.as_deref() != Some(self.written.back().expect("checked non-empty").after.as_str()) {
            self.written.pop_back();
            return Err(format!("not undone: {} changed on disk since that edit; it was dropped from undo", path.display()));
        }
        if let Some(before) = self.written.back().expect("checked non-empty").before.as_deref() {
            validate(target, &path, before)?;
        }
        match self.written.back().expect("checked non-empty").before.as_deref() {
            Some(before) => std::fs::write(&path, before).map_err(|e| format!("{}: not written: {e}", path.display()))?,
            None => std::fs::remove_file(&path).map_err(|e| format!("{}: not removed: {e}", path.display()))?,
        }
        self.written.pop_back();
        reload(ctx, target).map_err(|e| format!("{} was written back but did not load: {e}", path.display()))?;
        Ok(())
    }

    fn push(&mut self, written: Written) {
        if self.written.len() == UNDO_EDITS {
            self.written.pop_front();
            self.dropped = true;
        }
        self.written.push_back(written);
    }

    #[cfg_attr(not(feature = "tiled"), allow(dead_code))]
    pub(crate) fn clear(&mut self) {
        self.written.clear();
        self.dropped = false;
    }
}

/// The text of the file at `path`, or `None` when there is no file there.
fn read_if_there(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

impl Ctx<'_> {
    /// Takes back the last edit of the Object Editor or the Sheet Editor that is not taken
    /// back yet, of whichever file it was: writes back the text the file had before it (or
    /// removes a sheet's sidecar the edit made) and loads the map or the sheet again at once,
    /// as the edit itself did. The last `UNDO_EDITS` edits of both editors can be taken back,
    /// the latest first; entering a level empties the stack.
    ///
    /// Refused, with why and nothing changed, when there is no edit left to take back (and
    /// when older ones were let go, it says so), when the map is no longer one of the level's,
    /// and when a map's text from before would no longer load. When the file is not as that
    /// edit left it, say saved from Tiled or exported again since, which an undo would
    /// overwrite, or a sheet is no longer loaded from the PNG beside that sidecar, that edit is
    /// dropped from the stack and nothing else changes, so that the next undo goes on to the
    /// edit below it. Each reason is also kept for
    /// `Assets::take_errors` (rule R10).
    pub fn undo_edit(&mut self) -> Result<(), String> {
        self.try_undo_edit().map_err(|e| self.refuse(e))
    }

    /// Reports a refusal of either editor (rule R10) and gives it back.
    pub(crate) fn refuse(&mut self, e: String) -> String {
        self.assets.report(e.clone());
        e
    }

    fn try_undo_edit(&mut self) -> Result<(), String> {
        let edits = &mut *self.edits;
        let mut env = (&mut *self.assets, &mut *self.gfx, &mut *self.sim);
        edits.undo_last(
            &mut env,
            |(assets, _, sim), target, path| match target {
                #[cfg(feature = "tiled")]
                Target::Map(map) => {
                    let _ = assets;
                    crate::object_editor::check_undo_target(&sim.world, map, path)
                }
                #[cfg(feature = "aseprite")]
                Target::Sheet(sheet) => {
                    let _ = sim;
                    crate::sheet_editor::check_undo_target(assets, sheet, path)
                }
            },
            |target, path, before| match target {
                #[cfg(feature = "tiled")]
                Target::Map(_) => crate::object_editor::validate_map_text(path, before),
                #[cfg(feature = "aseprite")]
                Target::Sheet(_) => {
                    let _ = (path, before);
                    Ok(())
                }
            },
            |(assets, gfx, sim), target| match target {
                #[cfg(feature = "tiled")]
                Target::Map(map) => assets.reload_map(gfx, &mut sim.world, map),
                #[cfg(feature = "aseprite")]
                Target::Sheet(sheet) => crate::sheet_editor::reload_undone_sheet(assets, gfx, &mut sim.actors, sheet),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("voidlith-edits-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn target_a() -> Target {
        #[cfg(feature = "tiled")]
        {
            Target::Map(0)
        }
        #[cfg(all(not(feature = "tiled"), feature = "aseprite"))]
        {
            Target::Sheet(crate::assets::SheetId(0))
        }
    }

    fn target_b() -> Target {
        #[cfg(feature = "tiled")]
        {
            Target::Map(1)
        }
        #[cfg(all(not(feature = "tiled"), feature = "aseprite"))]
        {
            Target::Sheet(crate::assets::SheetId(1))
        }
    }

    #[test]
    fn commit_edit_writes_reloads_and_elides_noops_and_failed_validations() {
        let dir = TempDir::new("commit");
        let file = dir.path().join("map.tmj");
        std::fs::write(&file, "v0").unwrap();

        let mut edits = Edits::default();
        let mut reloads = Vec::new();

        // Clean write + reload.
        let wrote = edits
            .commit_edit(
                target_a(),
                file.clone(),
                true,
                |before| {
                    assert_eq!(before, Some("v0"));
                    Ok(Some("v1".into()))
                },
                |_, _| Ok(()),
                || {
                    reloads.push("a:v1");
                    Ok(())
                },
            )
            .unwrap();
        assert!(wrote);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v1");
        assert_eq!(reloads, vec!["a:v1"]);

        // No-op returning identical text elides validate, write, push, and reload.
        let mut validated = false;
        let wrote_same = edits
            .commit_edit(
                target_a(),
                file.clone(),
                true,
                |before| Ok(Some(before.unwrap().to_string())),
                |_, _| {
                    validated = true;
                    Ok(())
                },
                || {
                    reloads.push("unexpected");
                    Ok(())
                },
            )
            .unwrap();
        assert!(!wrote_same);
        assert!(!validated, "no-op must not run validation");
        assert_eq!(reloads, vec!["a:v1"]);

        // No-op returning Ok(None) also elides write & reload.
        let wrote_none = edits
            .commit_edit(
                target_a(),
                file.clone(),
                true,
                |_| Ok(None),
                |_, _| Ok(()),
                || {
                    reloads.push("unexpected");
                    Ok(())
                },
            )
            .unwrap();
        assert!(!wrote_none);
        assert_eq!(reloads, vec!["a:v1"]);

        // Pre-write validation refusal leaves file and undo stack untouched.
        let err = edits
            .commit_edit(
                target_a(),
                file.clone(),
                true,
                |_| Ok(Some("bad".into())),
                |p, _| Err(format!("{}: not written, invalid", p.display())),
                || {
                    reloads.push("unexpected");
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(err.contains("not written"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v1");
        assert_eq!(reloads, vec!["a:v1"]);

        // Reload failure after write reports error AND keeps edit on undo stack.
        let err = edits
            .commit_edit(
                target_a(),
                file.clone(),
                true,
                |_| Ok(Some("v2".into())),
                |_, _| Ok(()),
                || Err("atlas full".into()),
            )
            .unwrap_err();
        assert!(err.contains("was written") && err.contains("did not load") && err.contains("atlas full"), "{err}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v2");

        // Undoing after reload failure restores v1, then v0.
        edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v1");
        edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "v0");
    }

    #[test]
    fn undo_last_refuses_external_modification_without_touching_file_and_drops_conflicted_entry() {
        let dir = TempDir::new("conflict");
        let file_a = dir.path().join("a.tmj");
        let file_b = dir.path().join("b.tmj");
        std::fs::write(&file_a, "a0").unwrap();
        std::fs::write(&file_b, "b0").unwrap();

        let mut edits = Edits::default();
        edits.commit_edit(target_a(), file_a.clone(), true, |_| Ok(Some("a1".into())), |_, _| Ok(()), || Ok(())).unwrap();
        edits.commit_edit(target_b(), file_b.clone(), true, |_| Ok(Some("b1".into())), |_, _| Ok(()), || Ok(())).unwrap();

        // External tool edits b.tmj on disk.
        std::fs::write(&file_b, "b_external").unwrap();

        let mut reloaded = Vec::new();
        let err = edits
            .undo_last(
                &mut reloaded,
                |_, _, _| UndoCheck::Ok,
                |_, _, _| Ok(()),
                |log, t| {
                    log.push(t);
                    Ok(())
                },
            )
            .unwrap_err();
        assert!(err.contains("not undone") && err.contains("changed on disk") && err.contains("dropped from undo"), "{err}");
        assert_eq!(std::fs::read_to_string(&file_b).unwrap(), "b_external", "external save must remain untouched");
        assert!(reloaded.is_empty());

        // Next undo skips dropped b edit and undoes a edit below it.
        edits
            .undo_last(
                &mut reloaded,
                |_, _, _| UndoCheck::Ok,
                |_, _, _| Ok(()),
                |log, t| {
                    log.push(t);
                    Ok(())
                },
            )
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file_a).unwrap(), "a0");
        assert_eq!(std::fs::read_to_string(&file_b).unwrap(), "b_external");
        assert_eq!(reloaded, vec![target_a()]);

        let empty = edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert!(empty.contains("nothing to undo"), "{empty}");
    }

    #[test]
    fn undo_last_removes_created_files_and_respects_refuse_vs_drop_checks() {
        let dir = TempDir::new("create_and_checks");
        let file_a = dir.path().join("a.json");
        let file_b = dir.path().join("b.json");
        let mut edits = Edits::default();

        // First edit creates file_a (before == None); second creates file_b.
        edits.commit_edit(target_a(), file_a.clone(), false, |b| {
            assert_eq!(b, None);
            Ok(Some("{\"a\":1}".into()))
        }, |_, _| Ok(()), || Ok(())).unwrap();
        edits.commit_edit(target_b(), file_b.clone(), false, |_| Ok(Some("{\"b\":1}".into())), |_, _| Ok(()), || Ok(())).unwrap();
        assert!(file_a.exists() && file_b.exists());

        // Refuse keeps entry on stack and touches nothing.
        let err = edits.undo_last(&mut (), |_, _, _| UndoCheck::Refuse("still pinned".into()), |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert_eq!(err, "still pinned");
        assert!(file_b.exists());

        // DropAndRefuse pops entry b without touching file_b, so next undo reaches file_a.
        let err = edits.undo_last(&mut (), |_, _, _| UndoCheck::DropAndRefuse("sheet unloaded".into()), |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert_eq!(err, "sheet unloaded");
        assert!(file_b.exists());

        // Next undo removes file_a since its before was None.
        let mut reloaded = Vec::new();
        edits.undo_last(&mut reloaded, |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |log, t| {
            log.push(t);
            Ok(())
        }).unwrap();
        assert!(!file_a.exists(), "undoing creation removes the file");
        assert_eq!(reloaded, vec![target_a()]);
    }

    #[test]
    fn undo_history_caps_at_64_edits_and_level_entry_clear_resets_history() {
        let dir = TempDir::new("cap_and_clear");
        let file = dir.path().join("cap.tmj");
        std::fs::write(&file, "0").unwrap();

        let mut edits = Edits::default();
        for i in 1..=65 {
            edits.commit_edit(target_a(), file.clone(), true, |_| Ok(Some(i.to_string())), |_, _| Ok(()), || Ok(())).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "65");

        for _ in 0..UNDO_EDITS {
            edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "1", "oldest edit (0 -> 1) was evicted at 64-edit cap");

        let capped = edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert!(capped.contains("last 64 edits"), "{capped}");

        // Clear (as on level entry) resets both stack and dropped flag without touching disk.
        edits.commit_edit(target_a(), file.clone(), true, |_| Ok(Some("99".into())), |_, _| Ok(()), || Ok(())).unwrap();
        edits.clear();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "99", "clear leaves disk untouched");
        let empty = edits.undo_last(&mut (), |_, _, _| UndoCheck::Ok, |_, _, _| Ok(()), |_, _| Ok(())).unwrap_err();
        assert!(empty.contains("nothing to undo"), "clear resets dropped flag: {empty}");
    }
}
