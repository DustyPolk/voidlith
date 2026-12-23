// Saves source.tmx again in every layer format Tiled has, as .tmx and .tmj, and set.tsx as
// set.tsj, so that tests/tiled_formats.rs reads files written by Tiled itself.
// Run from anywhere: QT_QPA_PLATFORM=offscreen tiled -e "$PWD/tests/assets/tiled/make.js"
// (an absolute path, or tileset paths resolve against the cwd). In batch mode tiled.open()
// fails: read with tiled.mapFormat("tmx").read(path), write with tiled.mapFormat(fmt).write.
const dir = FileInfo.path(__filename);
const map = tiled.mapFormat("tmx").read(dir + "/source.tmx");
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
  // Tiled's JSON has no XML form.
  if (name !== "xml") tiled.mapFormat("json").write(map, dir + "/map_" + name + ".tmj");
}
const set = tiled.tilesetFormat("tsx").read(dir + "/set.tsx");
tiled.tilesetFormat("json").write(set, dir + "/set.tsj");
