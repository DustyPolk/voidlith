// Run by make.mjs: saves each map as Tiled's JSON.
const dir = FileInfo.path(__filename);
for (const name of ["cave", "hall_a", "hall_b"]) {
  const map = tiled.mapFormat("tmx").read(dir + "/" + name + ".tmx");
  tiled.mapFormat("json").write(map, dir + "/" + name + ".tmj");
}
