// Makes an infinite map, whose tiles lie at negative coordinates as well as positive ones,
// and saves it in every layer format Tiled has, as .tmx and .tmj, so that
// tests/tiled_chunks.rs reads files written by Tiled itself.
// Run from anywhere: QT_QPA_PLATFORM=offscreen tiled -e tests/assets/tiled/infinite/make.js
const dir = FileInfo.path(__filename);
const set = tiled.tilesetFormat("tsx").read(dir + "/../set.tsx");
const map = new TileMap();
map.infinite = true;
map.tileWidth = 4;
map.tileHeight = 4;
map.width = 10;
map.height = 10;
map.addTileset(set);

const ground = new TileLayer("ground");
map.addLayer(ground);
const edit = ground.edit();
// A floor of solid tiles (tile 1) from x = -40 to 39 on row 3, far into negative x.
for (let x = -40; x < 40; x++) edit.setTile(x, 3, set.tile(1));
// Marks at negative coordinates: tile 0 at (-5, -3), tile 2 flipped at (-33, -20).
edit.setTile(-5, -3, set.tile(0));
edit.setTile(-33, -20, set.tile(2), Tile.FlippedHorizontally);
// And one far to the right and down.
edit.setTile(50, 37, set.tile(0));
edit.apply();

const deco = new TileLayer("deco");
deco.offset = Qt.point(2, -1);
map.addLayer(deco);
const e2 = deco.edit();
e2.setTile(-1, -1, set.tile(3));
e2.apply();

const things = new ObjectGroup("things");
map.addLayer(things);
const hero = new MapObject("hero");
hero.className = "player";
hero.x = -20;
hero.y = -8;
hero.width = 4;
hero.height = 4;
things.addObject(hero);

const formats = {
  csv: TileMap.CSV,
  base64: TileMap.Base64,
  zlib: TileMap.Base64Zlib,
  gzip: TileMap.Base64Gzip,
  zstd: TileMap.Base64Zstandard,
  xml: TileMap.XML,
};
for (const name in formats) {
  map.layerDataFormat = formats[name];
  tiled.mapFormat("tmx").write(map, dir + "/map_" + name + ".tmx");
  if (name !== "xml") tiled.mapFormat("json").write(map, dir + "/map_" + name + ".tmj");
}

// A sparse map whose chunks span 8,192 by 8,192 tiles: a tile in each far corner, and a
// floor across the border between two of the renderer's 256-tile chunks near the middle.
const huge = new TileMap();
huge.infinite = true;
huge.tileWidth = 4;
huge.tileHeight = 4;
huge.addTileset(set);
const land = new TileLayer("land");
huge.addLayer(land);
const e3 = land.edit();
e3.setTile(-4096, -4096, set.tile(0));
e3.setTile(4095, 4095, set.tile(0));
for (let x = 240; x < 272; x++) e3.setTile(x, 20, set.tile(1));
e3.setTile(255, 19, set.tile(2));
e3.setTile(256, 19, set.tile(0));
e3.apply();
huge.layerDataFormat = TileMap.Base64Zstandard;
tiled.mapFormat("json").write(huge, dir + "/huge.tmj");
