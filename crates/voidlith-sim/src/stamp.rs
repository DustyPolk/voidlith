//! Uniform `(mtime, len)` file modification stamps shared by hot reload, shaders, and tuning.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

thread_local! {
    static NOTED_FOLDERS: RefCell<Option<Vec<PathBuf>>> = const { RefCell::new(None) };
}

/// A file's modification time and byte length; a change in either means the file was saved,
/// created, or removed.
pub type Stamp = Option<(SystemTime, u64)>;

/// Reads a file's `(mtime, len)` stamp, or `None` if it cannot be stated.
pub fn stamp(path: &Path) -> Stamp {
    note_folder(path);
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Builds a `(path, stamp)` watch list for a set of files.
pub fn watch_files(paths: impl IntoIterator<Item = PathBuf>) -> Vec<(PathBuf, Stamp)> {
    paths
        .into_iter()
        .map(|p| {
            let seen = stamp(&p);
            (p, seen)
        })
        .collect()
}

/// Refreshes every `(path, stamp)` entry in `files` and returns `true` if any changed.
/// Allocates nothing.
pub fn refresh_stamps(files: &mut [(PathBuf, Stamp)]) -> bool {
    let mut changed = false;
    for (path, seen) in files {
        let now = stamp(path);
        if now != *seen {
            changed = true;
            *seen = now;
        }
    }
    changed
}

/// Runs `f` and adds to `folders` the folder of each file stamped on this thread during it, once
/// each.
pub fn note_folders<T>(folders: &mut Vec<PathBuf>, f: impl FnOnce() -> T) -> T {
    struct Collect<'a>(&'a mut Vec<PathBuf>);
    impl Drop for Collect<'_> {
        fn drop(&mut self) {
            *self.0 = NOTED_FOLDERS.take().unwrap_or_default();
        }
    }
    NOTED_FOLDERS.set(Some(std::mem::take(folders)));
    let _collect = Collect(folders);
    f()
}

fn note_folder(path: &Path) {
    NOTED_FOLDERS.with_borrow_mut(|noted| {
        let Some(folders) = noted else { return };
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        if !folders.iter().any(|f| f == folder) {
            folders.push(folder.to_path_buf());
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_folders_collects_each_stamped_folder_once_and_only_inside_the_call() {
        stamp(Path::new("before/a.png"));
        let mut folders = vec![PathBuf::from("known")];
        let n = note_folders(&mut folders, || {
            stamp(Path::new("known/a.png"));
            stamp(Path::new("art/b.png"));
            stamp(Path::new("art/c.png"));
            stamp(Path::new("d.luau"));
            7
        });
        stamp(Path::new("after/e.png"));
        assert_eq!(n, 7);
        assert_eq!(folders, ["known", "art", "."].map(PathBuf::from));
    }
}
