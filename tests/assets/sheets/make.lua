-- Makes the PNG sheets and Aseprite JSON sidecars in this folder from the `.aseprite`
-- fixtures one folder up, exported by Aseprite's own sprite sheet exporter. Run it with the
-- Aseprite MCP's `run_lua_script` (there is no `aseprite` binary on the PATH):
--   ROOT = "/abs/path/to/repo/"; dofile(ROOT .. "tests/assets/sheets/make.lua")
-- The pixl fixture `walk_cycle_sheet.json` is pixl's own `tests/fixtures/aseprite-sidecar-strip.json`;
-- this script draws the PNG it names.

local root = ROOT or error("set ROOT to the repository path, ending in /")
local src = root .. "tests/assets/"
local out = src .. "sheets/"

local function export(spr, name, args)
  local opts = {
    ui = false,
    askOverwrite = false,
    type = args.type or SpriteSheetType.HORIZONTAL,
    textureFilename = out .. name .. ".png",
    dataFormat = args.hash and SpriteSheetDataFormat.JSON_HASH or SpriteSheetDataFormat.JSON_ARRAY,
    listTags = true,
    listSlices = true,
    listLayers = false,
    trim = args.trim or false,
    shapePadding = args.padding or 0,
    borderPadding = args.padding or 0,
  }
  if not args.no_data then
    opts.dataFilename = out .. (args.data or name) .. ".json"
  end
  app.command.ExportSpriteSheet(opts)
end

local function open(name)
  return Sprite { fromFile = src .. name .. ".aseprite" }
end

-- Tags with every direction, repeat counts and a tag event; untrimmed strip, array layout.
local spr = open("directions")
export(spr, "directions_array", {})
-- The same packed, trimmed, in the hash layout.
export(spr, "directions_hash", { hash = true, trim = true, type = SpriteSheetType.PACKED, padding = 1 })
spr:close()

-- Slices keyed per frame and a nine-slice panel, trimmed and packed (array), and untrimmed in rows (hash).
spr = open("slices")
export(spr, "slices_trimmed", { trim = true, type = SpriteSheetType.PACKED, padding = 1 })
export(spr, "slices_hash", { hash = true, type = SpriteSheetType.ROWS })
spr:close()

-- Data layers become side files cut with the same rectangles: colour first, then each data layer alone.
spr = open("data_layers")
local layers = {}
for _, l in ipairs(spr.layers) do layers[l.name] = l end
local function only(names)
  for n, l in pairs(layers) do l.isVisible = names[n] or false end
end
only { ["Layer 1"] = true }
export(spr, "data_layers", {})
-- Trimmed to the block at (4, 4), so every frame lands at an offset; no side files.
export(spr, "data_layers_trimmed", { trim = true, type = SpriteSheetType.PACKED, padding = 1 })
for name, suffix in pairs { normal = "_n", emissive = "_e", occluder = "_o" } do
  only { [name] = true }
  export(spr, "data_layers" .. suffix, { no_data = true })
end
spr:close()

-- pixl's strip: two 16x16 frames, each a different colour.
spr = Sprite(32, 16, ColorMode.RGB)
local img = spr.cels[1].image
for y = 2, 13 do
  for x = 2, 13 do
    img:drawPixel(x, y, Color { r = 200, g = 40, b = 40 })
    img:drawPixel(x + 16, y, Color { r = 40, g = 40, b = 200 })
  end
end
spr:saveCopyAs(out .. "walk_cycle_sheet.png")
spr:close()
print("made sheets in " .. out)
