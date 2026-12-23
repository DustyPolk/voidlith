// Run by make.mjs: saves each map as Tiled's JSON, and makes flips.tmx and flips.tmj of the
// tall-tile fixture's map with both of its layers terrain layers.
const dir = FileInfo.path(__filename);
const read = (path) => tiled.mapFormat("tmx").read(path);
const save = (map, name) => {
  tiled.mapFormat("tmx").write(map, dir + "/" + name + ".tmx");
  tiled.mapFormat("json").write(map, dir + "/" + name + ".tmj");
};
for (const name of ["ground", "pair_a", "pair_b", "cells16"]) save(read(dir + "/" + name + ".tmx"), name);
const flips = read(dir + "/../tall/tall.tmx");
for (const layer of flips.layers) layer.setProperty("terrain", true);
save(flips, "flips");

// infinite.tmx: ground.tmx as an infinite map, with a sand tile left of column 0 and a plain
// one above row 0, so that its chunks reach negative coordinates.
const infinite = read(dir + "/ground.tmx");
infinite.infinite = true;
const ground = infinite.layers[1];
const edit = ground.edit();
edit.setTile(-3, 1, infinite.tilesets[0].tile(0));
edit.setTile(2, -2, infinite.tilesets[0].tile(2));
edit.apply();
save(infinite, "infinite");
