// Saves objects.tmx and pillars.tmx again as .tmj, and props.tsx as props.tsj, with Tiled
// itself, so that tests/tiled_objects.rs reads Tiled's JSON as well as its XML. make.mjs runs
// it; alone: QT_QPA_PLATFORM=offscreen tiled -e tests/assets/tiled/objects/make.js
const dir = FileInfo.path(__filename);
for (const name of ["objects", "pillars"]) {
  const map = tiled.mapFormat("tmx").read(dir + "/" + name + ".tmx");
  tiled.mapFormat("json").write(map, dir + "/" + name + ".tmj");
}
tiled.tilesetFormat("json").write(tiled.tilesetFormat("tsx").read(dir + "/props.tsx"), dir + "/props.tsj");
