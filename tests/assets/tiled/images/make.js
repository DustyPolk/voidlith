// Saves images.tmx again as images.tmj with Tiled itself, so that tests/tiled_images.rs reads
// Tiled's JSON as well as its XML. make.mjs runs it; alone:
// QT_QPA_PLATFORM=offscreen tiled -e tests/assets/tiled/images/make.js
const dir = FileInfo.path(__filename);
const map = tiled.mapFormat("tmx").read(dir + "/images.tmx");
tiled.mapFormat("json").write(map, dir + "/images.tmj");
