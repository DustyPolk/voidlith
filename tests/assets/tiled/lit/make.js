// Saves the hand-written stone.tsx, stone_ase.tsx, lit.tmx and lit_ase.tmx again as Tiled
// writes them, and the maps also as .tmj, for tests/tiled_lighting.rs. stone.tsx
// is lit by its image's side file stone_n.png; stone_ase.tsx, the same image, by the hidden
// `normal` layer of stone.aseprite, named by its `aseprite` property. stone.png,
// stone_n.png and stone.aseprite were made by an Aseprite script.
// Run with an absolute path: QT_QPA_PLATFORM=offscreen tiled -e "$PWD/tests/assets/tiled/lit/make.js"
const dir = FileInfo.path(__filename);
for (const name of ["stone", "stone_ase"]) {
  const set = tiled.tilesetFormat("tsx").read(dir + "/" + name + ".tsx");
  tiled.tilesetFormat("tsx").write(set, dir + "/" + name + ".tsx");
}
for (const name of ["lit", "lit_ase"]) {
  const map = tiled.mapFormat("tmx").read(dir + "/" + name + ".tmx");
  map.layerDataFormat = TileMap.CSV;
  tiled.mapFormat("tmx").write(map, dir + "/" + name + ".tmx");
  tiled.mapFormat("json").write(map, dir + "/" + name + ".tmj");
}
