// Saves the starter tileset and the side-view room with Tiled itself, the engine's project
// loaded, as starter.tsj, side_room.tmj and top_room.tmj. make.mjs writes the XML sources and runs it.
const dir = FileInfo.path(__filename);
const tileset = tiled.tilesetFormat("tsx").read(dir + "/starter_source.tsx");
tiled.tilesetFormat("json").write(tileset, dir + "/starter.tsj");
const map = tiled.mapFormat("tmx").read(dir + "/side_room_source.tmx");
tiled.mapFormat("json").write(map, dir + "/side_room.tmj");
const top = tiled.mapFormat("tmx").read(dir + "/top_room_source.tmx");
tiled.mapFormat("json").write(top, dir + "/top_room.tmj");
