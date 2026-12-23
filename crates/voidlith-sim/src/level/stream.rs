//! Streaming a `.world`'s maps in and out around a focus point (SPEC 8.8).

use crate::tiled::{TiledMap, TiledWorld, WorldMap, property};
use crate::world::tilemap::Prop;
use glam::Vec2;
use std::path::{Path, PathBuf};

/// The least margin, in pixels, around the focus within which a streamed level loads maps.
pub const STREAM_MARGIN: f32 = 64.0;

const UNLOAD_SLACK: f32 = 1.25;

/// The most maps a streamed world may place.
pub const MAX_STREAMED_MAPS: usize = u16::MAX as usize;

/// A map's place in the `.world`'s table: also the tile map slot it always loads into.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StreamId(u16);

impl StreamId {
    pub fn new(index: usize) -> StreamId {
        StreamId(index as u16)
    }

    pub fn slot(self) -> usize {
        self.0 as usize
    }
}

/// A rectangle in world pixels: `min` inside, `max` outside.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub fn holds(&self, p: Vec2) -> bool {
        p.x >= self.min.x && p.x < self.max.x && p.y >= self.min.y && p.y < self.max.y
    }

    /// Whether two rectangles share a point, an edge or a corner included.
    pub fn touches(&self, o: &Rect) -> bool {
        self.min.x <= o.max.x && o.min.x <= self.max.x && self.min.y <= o.max.y && o.min.y <= self.max.y
    }

    pub fn grown(&self, by: f32) -> Rect {
        Rect { min: self.min - Vec2::splat(by), max: self.max + Vec2::splat(by) }
    }

    /// How far `p` is from the rectangle; 0 inside.
    pub fn distance(&self, p: Vec2) -> f32 {
        (self.min - p).max(p - self.max).max(Vec2::ZERO).length()
    }

    pub fn size(&self) -> Vec2 {
        self.max - self.min
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct StreamMap {
    pub path: PathBuf,
    /// Where the map's cell (0, 0) lies in the world.
    pub origin: Vec2,
    pub rect: Rect,
}

/// An entry point of any map of the world, loaded or not.
#[derive(Clone, Debug, PartialEq)]
pub struct EntryPoint {
    pub name: String,
    pub feet: Vec2,
    pub map: StreamId,
}

const WANTED: u8 = 1;
const RING: u8 = 2;
const LOADED: u8 = 4;

/// The ledger of a streamed level. Built once at entry, which sizes every buffer; a tick
/// writes only into them.
#[derive(Debug, PartialEq)]
pub struct Stream {
    maps: Vec<StreamMap>,
    first: Vec<u32>,
    touch: Vec<StreamId>,
    entries: Vec<EntryPoint>,
    focus: Vec2,
    current: Option<StreamId>,
    margin: f32,
    flags: Vec<u8>,
    loaded: Vec<StreamId>,
    wanted: Vec<StreamId>,
    load: Vec<StreamId>,
    unload: Vec<StreamId>,
    prefetch: Vec<StreamId>,
}

clone_in_place!(Stream { maps, first, touch, entries, focus, current, margin, flags, loaded, wanted, load, unload, prefetch });

/// What the end of a tick loads and unloads.
#[derive(Debug)]
pub struct Decision<'a> {
    /// Ascending.
    pub load: &'a [StreamId],
    pub unload: &'a [StreamId],
    /// Maps that touch a wanted map and are neither wanted nor loaded, ascending.
    pub prefetch: &'a [StreamId],
    /// The current map changed.
    pub moved: bool,
    /// The table the ids index.
    pub maps: &'a [StreamMap],
}

impl Decision<'_> {
    pub fn is_empty(&self) -> bool {
        self.load.is_empty() && self.unload.is_empty()
    }
}

/// What a snapshot keeps of a stream.
#[derive(Copy, Clone, Debug, Default, PartialEq)]
pub struct StreamMark {
    pub focus: Vec2,
    pub current: Option<StreamId>,
}

impl Stream {
    pub fn new(maps: Vec<StreamMap>, entries: Vec<EntryPoint>, focus: Vec2, margin: f32) -> Stream {
        let n = maps.len();
        let mut first = Vec::with_capacity(n + 1);
        let mut touch = Vec::new();
        for (i, a) in maps.iter().enumerate() {
            first.push(touch.len() as u32);
            touch.extend((0..n).filter(|&j| j != i && a.rect.touches(&maps[j].rect)).map(StreamId::new));
        }
        first.push(touch.len() as u32);
        let buffer = || Vec::with_capacity(n);
        let mut stream = Stream {
            flags: vec![0; n],
            loaded: buffer(),
            wanted: buffer(),
            load: buffer(),
            unload: buffer(),
            prefetch: buffer(),
            maps,
            first,
            touch,
            entries,
            focus,
            current: None,
            margin,
        };
        stream.current = stream.holding(focus);
        stream
    }

    fn holding(&self, p: Vec2) -> Option<StreamId> {
        let at = self.maps.iter().position(|m| m.rect.holds(p)).or_else(|| self.maps.iter().position(|m| m.rect.distance(p) == 0.0));
        at.map(StreamId::new)
    }

    fn hold(&self, id: StreamId) -> f32 {
        let size = self.maps[id.slot()].rect.size();
        self.margin.min(size.x.min(size.y) * 0.25)
    }

    fn locate(&mut self) -> bool {
        if let Some(c) = self.current
            && self.maps[c.slot()].rect.grown(self.hold(c)).holds(self.focus)
        {
            return false;
        }
        match self.holding(self.focus) {
            Some(found) if Some(found) != self.current => {
                self.current = Some(found);
                true
            }
            _ => false,
        }
    }

    /// What this tick loads and unloads, from the focus and the maps already `loaded`. Wanted
    /// are the current map, the maps that touch it and the maps within the margin of the
    /// focus. A loaded map that is not wanted unloads once it is farther than the margin times
    /// `UNLOAD_SLACK` from the focus. Asked again with the result applied in part, it decides
    /// the rest.
    pub fn wanted(&mut self, loaded: impl IntoIterator<Item = StreamId>) -> Decision<'_> {
        let moved = self.locate();
        self.loaded.clear();
        self.wanted.clear();
        self.load.clear();
        self.unload.clear();
        self.prefetch.clear();
        self.loaded.extend(loaded);
        self.loaded.sort_unstable();
        for &id in &self.loaded {
            self.flags[id.slot()] |= LOADED;
        }
        if let Some(current) = self.current {
            self.wanted.push(current);
            for k in self.first[current.slot()]..self.first[current.slot() + 1] {
                self.wanted.push(self.touch[k as usize]);
            }
            for i in 0..self.maps.len() {
                let id = StreamId::new(i);
                if self.maps[i].rect.distance(self.focus) <= self.margin && !self.wanted.contains(&id) {
                    self.wanted.push(id);
                }
            }
            self.wanted.sort_unstable();
            for &id in &self.wanted {
                self.flags[id.slot()] |= WANTED;
                if self.flags[id.slot()] & LOADED == 0 {
                    self.load.push(id);
                }
            }
            for w in 0..self.wanted.len() {
                let id = self.wanted[w];
                for k in self.first[id.slot()]..self.first[id.slot() + 1] {
                    let n = self.touch[k as usize];
                    if self.flags[n.slot()] & (WANTED | RING) == 0 {
                        self.flags[n.slot()] |= RING;
                        if self.flags[n.slot()] & LOADED == 0 {
                            self.prefetch.push(n);
                        }
                    }
                }
            }
            self.prefetch.sort_unstable();
        }
        for &id in &self.loaded {
            if self.flags[id.slot()] & WANTED == 0 && self.maps[id.slot()].rect.distance(self.focus) > self.margin * UNLOAD_SLACK {
                self.unload.push(id);
            }
        }
        for &id in self.loaded.iter().chain(&self.wanted) {
            self.flags[id.slot()] = 0;
        }
        for &id in &self.prefetch {
            self.flags[id.slot()] = 0;
        }
        Decision { load: &self.load, unload: &self.unload, prefetch: &self.prefetch, moved, maps: &self.maps }
    }

    pub fn focus(&self) -> Vec2 {
        self.focus
    }

    pub fn set_focus(&mut self, p: Vec2) {
        self.focus = p;
    }

    pub fn current(&self) -> Option<StreamId> {
        self.current
    }

    pub fn maps(&self) -> &[StreamMap] {
        &self.maps
    }

    pub fn entries(&self) -> &[EntryPoint] {
        &self.entries
    }

    pub fn id_of(&self, path: &Path) -> Option<StreamId> {
        self.maps.iter().position(|m| m.path == path).map(StreamId::new)
    }

    pub fn entry(&self, name: &str) -> Option<&EntryPoint> {
        self.entries.iter().find(|e| e.name == name)
    }

    /// The rectangle that holds every map of the world.
    pub fn bounds(&self) -> Option<Rect> {
        self.maps.iter().map(|m| m.rect).reduce(|a, b| Rect { min: a.min.min(b.min), max: a.max.max(b.max) })
    }

    pub fn mark(&self) -> StreamMark {
        StreamMark { focus: self.focus, current: self.current }
    }

    pub fn restore(&mut self, mark: StreamMark) {
        self.focus = mark.focus;
        self.current = mark.current;
    }

    /// Puts the focus and current map a World Save kept back.
    pub fn resume(&mut self, focus: Vec2, current: Option<u16>) {
        self.focus = focus;
        self.current = current.filter(|&c| (c as usize) < self.maps.len()).map(StreamId);
    }
}

/// Reads the table of a streamed world: each map's rectangle, from the world's `width` and
/// `height` or the pattern's `mapWidth` and `mapHeight`, else from the map's own header (an
/// infinite map's chunks), and each map's `entry` objects. Reads no picture. A map the world
/// sizes may be unreadable: loading it reports why. Refuses a terrain layer.
pub fn read_table(world: &TiledWorld) -> Result<(Vec<StreamMap>, Vec<EntryPoint>), String> {
    if world.maps.len() > MAX_STREAMED_MAPS {
        return Err(format!("{}: a streamed world places {} maps, and the most is {MAX_STREAMED_MAPS}", world.path.display(), world.maps.len()));
    }
    let mut maps = Vec::with_capacity(world.maps.len());
    let mut entries = Vec::new();
    for (i, WorldMap { path, pos, size }) in world.maps.iter().enumerate() {
        let header = TiledMap::read(path);
        let rect = match (&header, size) {
            (_, Some(size)) => Rect { min: *pos, max: *pos + *size },
            (Ok(map), None) => {
                let corner = *pos + Vec2::new(map.start.0 as f32 * map.tile.0 as f32, map.start.1 as f32 * map.tile.1 as f32);
                Rect { min: corner, max: corner + Vec2::new((map.size.0 * map.tile.0) as f32, (map.size.1 * map.tile.1) as f32) }
            }
            (Err(e), None) => return Err(e.clone()),
        };
        if let Ok(map) = &header {
            if let Some(layer) = map.layers.iter().find(|l| matches!(property(&l.properties, "terrain"), Some(Prop::Bool(true)))) {
                return Err(format!(
                    "{}: a streamed world (onlyShowAdjacentMaps) cannot have terrain layers, and '{}' has '{}'; its terrain is made once for the whole level",
                    world.path.display(),
                    path.display(),
                    layer.name
                ));
            }
            for o in map.objects.iter().filter(|o| o.class == crate::level::ENTRY_CLASS) {
                entries.push(EntryPoint { name: o.name.clone(), feet: *pos + o.pos + Vec2::new(o.size.x * 0.5, o.size.y), map: StreamId::new(i) });
            }
        }
        maps.push(StreamMap { path: path.clone(), origin: *pos, rect });
    }
    Ok((maps, entries))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize, rows: usize, focus: Vec2) -> Stream {
        let maps = (0..rows * cols)
            .map(|i| {
                let min = Vec2::new((i % cols) as f32 * 160.0, (i / cols) as f32 * 120.0);
                StreamMap { path: PathBuf::from(format!("m{i}.tmj")), origin: min, rect: Rect { min, max: min + Vec2::new(160.0, 120.0) } }
            })
            .collect();
        Stream::new(maps, Vec::new(), focus, STREAM_MARGIN)
    }

    fn ids(v: &[StreamId]) -> Vec<usize> {
        v.iter().map(|i| i.slot()).collect()
    }

    fn decide(s: &mut Stream, loaded: &[usize]) -> (Vec<usize>, Vec<usize>, Vec<usize>) {
        let d = s.wanted(loaded.iter().map(|&i| StreamId::new(i)));
        (ids(d.load), ids(d.unload), ids(d.prefetch))
    }

    #[test]
    fn the_middle_of_a_map_wants_it_and_its_eight_neighbours() {
        let mut s = grid(4, 4, Vec2::new(240.0, 180.0));
        let (load, unload, prefetch) = decide(&mut s, &[]);
        assert_eq!(load, vec![0, 1, 2, 4, 5, 6, 8, 9, 10]);
        assert!(unload.is_empty());
        assert_eq!(prefetch, vec![3, 7, 11, 12, 13, 14, 15]);
        assert_eq!(s.current(), Some(StreamId::new(5)));
    }

    #[test]
    fn an_edge_map_wants_only_the_maps_that_exist() {
        let mut s = grid(4, 4, Vec2::new(80.0, 60.0));
        let (load, ..) = decide(&mut s, &[]);
        assert_eq!(load, vec![0, 1, 4, 5]);
    }

    #[test]
    fn a_corner_map_wants_three_neighbours() {
        let mut s = grid(4, 4, Vec2::new(620.0, 460.0));
        let (load, ..) = decide(&mut s, &[]);
        assert_eq!(load, vec![10, 11, 14, 15]);
    }

    #[test]
    fn a_loaded_map_stays_until_it_is_past_the_margin() {
        let strip: Vec<StreamMap> = (0..6)
            .map(|i| {
                let min = Vec2::new(i as f32 * 20.0, 0.0);
                StreamMap { path: PathBuf::from(format!("s{i}.tmj")), origin: min, rect: Rect { min, max: min + Vec2::new(20.0, 20.0) } }
            })
            .collect();
        let mut s = Stream::new(strip, Vec::new(), Vec2::new(10.0, 10.0), STREAM_MARGIN);
        let (load, unload, _) = decide(&mut s, &[0, 1, 2, 3, 4, 5]);
        assert!(load.is_empty());
        assert_eq!(unload, vec![5], "map 4 is 70 px from the focus, inside the margin and its slack; map 5 is 90");
    }

    #[test]
    fn a_map_within_the_margin_is_wanted_though_it_touches_nothing_wanted() {
        let gap: Vec<StreamMap> = [0.0, 50.0]
            .iter()
            .enumerate()
            .map(|(i, &x)| StreamMap { path: PathBuf::from(format!("g{i}.tmj")), origin: Vec2::new(x, 0.0), rect: Rect { min: Vec2::new(x, 0.0), max: Vec2::new(x + 20.0, 20.0) } })
            .collect();
        let mut s = Stream::new(gap, Vec::new(), Vec2::new(10.0, 10.0), STREAM_MARGIN);
        assert_eq!(decide(&mut s, &[]).0, vec![0, 1], "30 px of gap is inside the margin");
    }

    #[test]
    fn the_far_edge_of_the_last_map_is_in_it() {
        let mut s = grid(2, 2, Vec2::new(0.0, 0.0));
        let far = s.bounds().unwrap().max;
        s.set_focus(far);
        decide(&mut s, &[]);
        assert!(s.current().is_some());
    }

    #[test]
    fn stepping_over_a_border_and_back_decides_nothing() {
        let mut s = grid(4, 4, Vec2::new(152.0, 180.0));
        decide(&mut s, &[]);
        let loaded: Vec<usize> = vec![0, 1, 4, 5, 8, 9];
        for step in 0..20 {
            s.set_focus(Vec2::new(if step % 2 == 0 { 168.0 } else { 152.0 }, 180.0));
            let (load, unload, _) = decide(&mut s, &loaded);
            assert!(load.is_empty() && unload.is_empty(), "step {step}");
        }
    }

    #[test]
    fn a_map_is_wanted_before_the_focus_reaches_it() {
        let mut s = grid(4, 4, Vec2::new(10.0, 60.0));
        decide(&mut s, &[]);
        let mut loaded = vec![0, 1, 4, 5];
        let mut at = 10.0;
        let mut ticks_to_c = None;
        while at < 320.0 {
            at += 2.0;
            s.set_focus(Vec2::new(at, 60.0));
            let (load, ..) = decide(&mut s, &loaded);
            loaded.extend(load.iter().copied());
            if loaded.contains(&2) && ticks_to_c.is_none() {
                ticks_to_c = Some(((320.0 - at) / 2.0) as i32);
            }
        }
        assert!(ticks_to_c.unwrap() >= 30, "map 2 loaded {ticks_to_c:?} ticks before the focus reached map 2's start");
    }

    #[test]
    fn a_focus_that_no_map_holds_keeps_the_current_map() {
        let mut s = grid(2, 2, Vec2::new(80.0, 60.0));
        decide(&mut s, &[]);
        s.set_focus(Vec2::new(-500.0, -500.0));
        decide(&mut s, &[0, 1, 2, 3]);
        assert_eq!(s.current(), Some(StreamId::new(0)));
    }

    #[test]
    fn a_teleport_loads_the_far_maps_and_unloads_the_old_ones() {
        let mut s = grid(4, 4, Vec2::new(80.0, 60.0));
        decide(&mut s, &[]);
        s.set_focus(Vec2::new(560.0, 420.0));
        let (load, unload, _) = decide(&mut s, &[0, 1, 4, 5]);
        assert_eq!(load, vec![10, 11, 14, 15]);
        assert_eq!(unload, vec![0, 1, 4, 5]);
    }
}
