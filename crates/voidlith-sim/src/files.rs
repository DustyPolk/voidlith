//! The files the engine reads assets from. On a desktop they are the disk. A browser has no
//! disk, so a web build mounts a [`Pack`] of the game's files (`voidlith web` writes
//! `assets.pack`, and the engine fetches it before the game boots); a mounted file is read
//! from the pack on every target (a debug build's embedded pack, `mount_beneath_disk`, reads
//! the disk first), and on the web a file not in it is not found.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::io::{self, BufRead, Cursor, Read, Seek};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

const MAGIC: &[u8; 8] = b"VLPACK1\0";

static MOUNTED: OnceLock<Mounted> = OnceLock::new();

struct Mounted {
    pack: Pack,
    disk_first: bool,
}

/// Files by their path relative to the game's folder, with `/` between the parts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pack {
    files: BTreeMap<String, Cow<'static, [u8]>>,
}

impl Pack {
    pub fn new() -> Pack {
        Pack::default()
    }

    /// Adds `bytes` as the file at `path`, read as [`read`] reads paths: `./a/../b.png` is
    /// `b.png`.
    pub fn insert(&mut self, path: impl AsRef<Path>, bytes: Vec<u8>) {
        self.files.insert(pack_key(path.as_ref()), Cow::Owned(bytes));
    }

    pub fn get(&self, path: impl AsRef<Path>) -> Option<&[u8]> {
        self.files.get(&pack_key(path.as_ref())).map(|b| &**b)
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// The paths in the pack, in sorted order.
    pub fn paths(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// The pack as one file: `VLPACK1\0`, a little-endian `u32` count, then for each file in
    /// path order a `u32` path length, the UTF-8 path, a `u32` length and the bytes.
    pub fn to_bytes(&self) -> Result<Vec<u8>, String> {
        let len = |n: usize, what: &str| u32::try_from(n).map_err(|_| format!("{what} is too large for a pack (a count, a path or a file is limited to 4,294,967,295)"));
        let mut out = Vec::with_capacity(16 + self.files.iter().map(|(p, b)| 8 + p.len() + b.len()).sum::<usize>());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&len(self.files.len(), "the number of files")?.to_le_bytes());
        for (path, bytes) in &self.files {
            out.extend_from_slice(&len(path.len(), path)?.to_le_bytes());
            out.extend_from_slice(path.as_bytes());
            out.extend_from_slice(&len(bytes.len(), path)?.to_le_bytes());
            out.extend_from_slice(bytes);
        }
        Ok(out)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Pack, String> {
        Pack::parse(bytes, |b| Cow::Owned(b.to_vec()))
    }

    /// A pack read from bytes that live as long as the program, such as a pack embedded in
    /// the executable: its files are not copied.
    pub fn from_static(bytes: &'static [u8]) -> Result<Pack, String> {
        Pack::parse(bytes, Cow::Borrowed)
    }

    fn parse<'a>(bytes: &'a [u8], keep: impl Fn(&'a [u8]) -> Cow<'static, [u8]>) -> Result<Pack, String> {
        let mut rest = bytes.strip_prefix(MAGIC.as_slice()).ok_or("not a voidlith asset pack")?;
        fn take<'a>(rest: &mut &'a [u8], n: usize) -> Result<&'a [u8], String> {
            if rest.len() < n {
                return Err("the asset pack ends early".into());
            }
            let (head, tail) = rest.split_at(n);
            *rest = tail;
            Ok(head)
        }
        fn len(rest: &mut &[u8]) -> Result<usize, String> {
            Ok(u32::from_le_bytes(take(rest, 4)?.try_into().expect("4 bytes")) as usize)
        }
        let mut pack = Pack::new();
        for _ in 0..len(&mut rest)? {
            let path_len = len(&mut rest)?;
            let path = std::str::from_utf8(take(&mut rest, path_len)?).map_err(|_| "the asset pack has a path that is not UTF-8")?.to_string();
            let file_len = len(&mut rest)?;
            pack.files.insert(path, keep(take(&mut rest, file_len)?));
        }
        if !rest.is_empty() {
            return Err("the asset pack has bytes after its last file".into());
        }
        Ok(pack)
    }
}

/// Makes `pack`'s files readable through this module for the rest of the run, in place of
/// the disk's files of the same paths. Once only.
pub fn mount(pack: Pack) -> Result<(), String> {
    MOUNTED.set(Mounted { pack, disk_first: false }).map_err(|_| "an asset pack is already mounted".to_string())
}

/// Like [`mount`], but a file the disk has is read from the disk: the pack only fills in
/// what the disk lacks.
pub fn mount_beneath_disk(pack: Pack) -> Result<(), String> {
    MOUNTED.set(Mounted { pack, disk_first: true }).map_err(|_| "an asset pack is already mounted".to_string())
}

pub enum File {
    Disk(io::BufReader<std::fs::File>),
    Pack(Cursor<&'static [u8]>),
}

impl Read for File {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            File::Disk(f) => f.read(buf),
            File::Pack(c) => c.read(buf),
        }
    }
}

impl BufRead for File {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match self {
            File::Disk(f) => f.fill_buf(),
            File::Pack(c) => c.fill_buf(),
        }
    }
    fn consume(&mut self, amount: usize) {
        match self {
            File::Disk(f) => f.consume(amount),
            File::Pack(c) => c.consume(amount),
        }
    }
}

impl Seek for File {
    fn seek(&mut self, pos: io::SeekFrom) -> io::Result<u64> {
        match self {
            File::Disk(f) => f.seek(pos),
            File::Pack(c) => c.seek(pos),
        }
    }
}

pub fn open(path: impl AsRef<Path>) -> io::Result<File> {
    let path = path.as_ref();
    if let Some(bytes) = packed(path) {
        return Ok(File::Pack(Cursor::new(bytes)));
    }
    if !HAS_DISK {
        return Err(not_in_pack());
    }
    Ok(File::Disk(io::BufReader::new(std::fs::File::open(path)?)))
}

pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    if let Some(bytes) = packed(path) {
        return Ok(bytes.to_vec());
    }
    if !HAS_DISK {
        return Err(not_in_pack());
    }
    std::fs::read(path)
}

pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

pub fn is_file(path: impl AsRef<Path>) -> bool {
    let path = path.as_ref();
    packed(path).is_some() || (HAS_DISK && path.is_file())
}

/// The names of the files in `dir`, sorted and with none twice: the loose files of the disk
/// folder and the mounted pack's paths directly under it. A web build lists the pack only.
/// An empty `dir`, the folder of a bare file name, is the current folder.
pub fn list_dir(dir: impl AsRef<Path>) -> Vec<String> {
    let dir = dir.as_ref();
    let mut names = std::collections::BTreeSet::new();
    if HAS_DISK && let Ok(entries) = std::fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }) {
        for entry in entries.flatten() {
            if entry.path().is_file() && let Ok(name) = entry.file_name().into_string() {
                names.insert(name);
            }
        }
    }
    if let Some(pack) = MOUNTED.get() {
        let prefix = match pack_key(dir) {
            key if key.is_empty() => key,
            key => key + "/",
        };
        names.extend(pack.pack.paths().filter_map(|p| p.strip_prefix(prefix.as_str())).filter(|rest| !rest.contains('/')).map(str::to_string));
    }
    names.into_iter().collect()
}

/// The path that names the same file wherever it was reached from: the disk's canonical
/// path, or for a packed file (or one the disk does not have) the path with `.` and `..`
/// taken out.
pub fn canonical(path: impl AsRef<Path>) -> PathBuf {
    let path = path.as_ref();
    if packed(path).is_none()
        && HAS_DISK
        && let Ok(real) = path.canonicalize()
    {
        return real;
    }
    PathBuf::from(pack_key(path))
}

fn packed(path: &Path) -> Option<&'static [u8]> {
    MOUNTED.get()?.lookup(path)
}

impl Mounted {
    fn lookup(&self, path: &Path) -> Option<&[u8]> {
        if self.disk_first && HAS_DISK && path.is_file() {
            return None;
        }
        self.pack.get(path)
    }
}

const HAS_DISK: bool = !cfg!(target_arch = "wasm32");

fn not_in_pack() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "not in the game's asset pack")
}

fn pack_key(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut root = String::new();
    for c in path.components() {
        match c {
            Component::Prefix(p) => root = p.as_os_str().to_string_lossy().replace('\\', "/"),
            Component::RootDir => root.push('/'),
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.last().is_some_and(|p| p != "..") {
                    parts.pop();
                } else if root.is_empty() {
                    parts.push("..".into());
                }
            }
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
        }
    }
    root + &parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_round_trips_through_its_bytes_and_refuses_damaged_ones() {
        let mut pack = Pack::new();
        pack.insert("assets/maps/../art/tiles.png", vec![1, 2, 3]);
        pack.insert("./assets/hero.json", b"{}".to_vec());
        pack.insert("assets/empty.txt", Vec::new());
        let bytes = pack.to_bytes().unwrap();
        assert_eq!(Pack::from_bytes(&bytes).unwrap(), pack);
        assert_eq!(pack.paths().collect::<Vec<_>>(), ["assets/art/tiles.png", "assets/empty.txt", "assets/hero.json"]);
        assert_eq!(pack.get("assets/maps/../art/tiles.png"), Some(&[1, 2, 3][..]));
        assert_eq!(pack.get("assets/missing.png"), None);

        assert_eq!(Pack::from_bytes(b"not a pack").unwrap_err(), "not a voidlith asset pack");
        assert_eq!(Pack::from_bytes(&bytes[..bytes.len() - 1]).unwrap_err(), "the asset pack ends early");
        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(Pack::from_bytes(&long).unwrap_err(), "the asset pack has bytes after its last file");
    }

    #[test]
    fn a_static_pack_borrows_its_bytes_and_a_pack_beneath_the_disk_yields_to_it() {
        let mut pack = Pack::new();
        pack.insert("Cargo.toml", b"packed".to_vec());
        pack.insert("packed/only.txt", b"only in the pack".to_vec());
        let bytes: &'static [u8] = Box::leak(pack.to_bytes().unwrap().into_boxed_slice());
        let borrowed = Pack::from_static(bytes).unwrap();
        assert_eq!(borrowed, pack);
        assert!(borrowed.files.values().all(|b| matches!(b, Cow::Borrowed(_))));

        let over = Mounted { pack: borrowed.clone(), disk_first: false };
        assert_eq!(over.lookup(Path::new("Cargo.toml")), Some(&b"packed"[..]));
        let beneath = Mounted { pack: borrowed, disk_first: true };
        assert_eq!(beneath.lookup(Path::new("Cargo.toml")), None, "the loose file wins");
        assert_eq!(beneath.lookup(Path::new("packed/only.txt")), Some(&b"only in the pack"[..]));
    }

    #[test]
    fn paths_lose_their_dots_but_keep_what_they_cannot_resolve() {
        assert_eq!(pack_key(Path::new("./a/b/../c.png")), "a/c.png");
        assert_eq!(pack_key(Path::new("../shared/x.png")), "../shared/x.png");
        assert_eq!(pack_key(Path::new("a/../../x.png")), "../x.png");
        assert_eq!(pack_key(Path::new("/srv/game/./a.png")), "/srv/game/a.png");
        assert_eq!(pack_key(Path::new("/../a.png")), "/a.png");
    }

    #[test]
    fn a_folder_lists_its_files_sorted_and_no_deeper() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/assets/tiled/patterns");
        let names = list_dir(&dir);
        assert_eq!(names.iter().filter(|n| n.starts_with("map_")).collect::<Vec<_>>(), ["map_-1_0.tmj", "map_0_0.tmj", "map_0_1.tmj", "map_1_0.tmj", "map_1_1.tmj"]);
        assert!(names.windows(2).all(|w| w[0] < w[1]) && names.contains(&"grid.world".to_string()));
        assert!(list_dir(dir.join("none")).is_empty(), "a folder that is not there lists nothing");
        let up = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/assets/tiled");
        assert!(!list_dir(&up).contains(&"patterns".to_string()), "a folder is not a file");
        assert!(list_dir("").contains(&"Cargo.toml".to_string()), "an empty folder name is the current folder");
    }
}
