// Saves source.tmx again as .tmx and .tmj, its templates pointed at the .tj forms in the
// .tmj, and props.tsx as props.tsj, so that tests/tiled_groups.rs reads files written by
// Tiled itself. Tiled's scripting has no template format, so crate.tj and spawn.tj are
// written by hand in Tiled's template JSON; this script checks that Tiled reads them.
// Run from anywhere: QT_QPA_PLATFORM=offscreen tiled -e tests/assets/tiled/groups/make.js
const dir = FileInfo.path(__filename);
const set = tiled.tilesetFormat("tsx").read(dir + "/props.tsx");
tiled.tilesetFormat("json").write(set, dir + "/props.tsj");
const map = tiled.mapFormat("tmx").read(dir + "/source.tmx");
map.layerDataFormat = TileMap.Base64Zlib;
tiled.mapFormat("tmx").write(map, dir + "/groups.tmx");
tiled.mapFormat("json").write(map, dir + "/groups.tmj");
// In the .tmj, the templates are the JSON ones.
const text = new TextFile(dir + "/groups.tmj", TextFile.ReadOnly);
const json = text.readAll().replace(/crate\.tx"/g, 'crate.tj"').replace(/spawn\.tx"/g, 'spawn.tj"').replace(/props\.tsx"/g, 'props.tsj"');
text.close();
const out = new TextFile(dir + "/groups.tmj", TextFile.WriteOnly);
out.write(json);
out.commit();
// Tiled reads the hand-written .tj templates as the .tx ones.
const back = tiled.mapFormat("json").read(dir + "/groups.tmj");
const things = back.layers[1].layers[1];
const crate = things.objects[0];
// (An object's own property() leaves out its template's; resolvedProperties() has both.)
const cp = crate.resolvedProperties();
if (cp.kind !== "wood" || cp.hp !== 5 || crate.name !== "crate" || crate.tile === null || crate.tile.id !== 0)
  throw new Error("Tiled did not read crate.tj as crate.tx: " + JSON.stringify(cp) + " " + crate.name);
const spawn = things.objects[1];
const sp = spawn.resolvedProperties();
if (sp.team !== "red" || spawn.width !== 8 || spawn.height !== 4 || spawn.name !== "spawn")
  throw new Error("Tiled did not read spawn.tj: " + JSON.stringify(sp) + " " + spawn.width);
tiled.log("templates read back: crate " + JSON.stringify(cp) + ", spawn " + JSON.stringify(sp));
