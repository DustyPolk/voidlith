// Saves source.tmx again as classes.tmx and classes.tmj with Tiled itself, the engine's project
// loaded, so that tests/tiled_project.rs reads what Tiled writes. make.mjs runs it.
const dir = FileInfo.path(__filename);
const map = tiled.mapFormat("tmx").read(dir + "/source.tmx");
tiled.mapFormat("tmx").write(map, dir + "/classes.tmx");
tiled.mapFormat("json").write(map, dir + "/classes.tmj");
