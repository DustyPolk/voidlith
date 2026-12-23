-- Builds .aseprite files from the manifests the Python scripts write (sprites.py).
-- Run by Aseprite in batch mode with MANIFESTS set to a list of manifest paths:
--   MANIFESTS = { "/abs/target/hourglass/build/hero.lua" }; dofile("/abs/.../build_aseprite.lua")
-- A manifest returns { out, w, h, palette, data, layers, frames, tags }:
--   layers = { { name, visible } ... }, first is the bottom layer;
--   frames = { { ms, cels = { [layer name] = png path }, event = "hit" or nil } ... };
--   tags   = { { name, from, to, dir = "forward"|"reverse"|"pingpong", rep = 0 } ... }, 1-based.
local dirs = { forward = AniDir.FORWARD, reverse = AniDir.REVERSE, pingpong = AniDir.PING_PONG }

local function hex(h)
  return Color { r = tonumber(h:sub(1, 2), 16), g = tonumber(h:sub(3, 4), 16), b = tonumber(h:sub(5, 6), 16), a = 255 }
end

for _, path in ipairs(MANIFESTS) do
  local m = dofile(path)
  local spr = Sprite(m.w, m.h, ColorMode.RGB)
  local pal = Palette(#m.palette)
  for i, h in ipairs(m.palette) do pal:setColor(i - 1, hex(h)) end
  spr:setPalette(pal)
  if m.data then spr.data = m.data end
  local layers = {}
  for i, l in ipairs(m.layers) do
    local layer = (i == 1) and spr.layers[1] or spr:newLayer()
    layer.name = l.name
    layer.isVisible = l.visible
    layers[l.name] = layer
  end
  for i, f in ipairs(m.frames) do
    if i > 1 then spr:newEmptyFrame() end
    spr.frames[i].duration = f.ms / 1000
    for name, png in pairs(f.cels) do
      local cel = spr:newCel(layers[name], i, Image { fromFile = png }, Point(0, 0))
      if f.event and name == m.layers[1].name then cel.data = f.event end
    end
  end
  for _, t in ipairs(m.tags) do
    local tag = spr:newTag(t.from, t.to)
    tag.name = t.name
    tag.aniDir = dirs[t.dir or "forward"]
    tag.repeats = t.rep or 0
    if t.event then tag.data = t.event end
  end
  spr:saveAs(m.out)
  print("saved " .. m.out .. " frames " .. #spr.frames .. " tags " .. #spr.tags)
  spr:close()
end
