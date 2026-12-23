-- Makes the tag edits of directions.aseprite that tests/anim_directions.rs reloads (SPEC 17.1:
-- a reload finds each playing tag again by name). Run with the Aseprite MCP's run_lua_script,
-- with DIR set to this folder's absolute path:
--   directions_reordered.aseprite: the same tags in reverse order.
--   directions_added.aseprite: a new tag `intro` (frames 0 to 5) before the others.
--   directions_removed.aseprite: `pingpong` taken away.
local DIR = DIR or "tests/assets"

local function variant(out, edit)
  local spr = app.open(DIR .. "/directions.aseprite")
  local tags = {}
  for _, t in ipairs(spr.tags) do
    tags[#tags + 1] = { name = t.name, from = t.fromFrame.frameNumber, to = t.toFrame.frameNumber, dir = t.aniDir, repeats = t.repeats, data = t.data, color = t.color }
  end
  for i = #spr.tags, 1, -1 do
    spr:deleteTag(spr.tags[i])
  end
  for _, t in ipairs(edit(tags)) do
    local n = spr:newTag(t.from, t.to)
    n.name, n.aniDir, n.repeats, n.data, n.color = t.name, t.dir, t.repeats, t.data, t.color
  end
  spr:saveAs(DIR .. "/" .. out)
  local names = {}
  for _, t in ipairs(spr.tags) do
    names[#names + 1] = t.name
  end
  print(out .. ": " .. table.concat(names, " "))
  spr:close()
end

variant("directions_reordered.aseprite", function(tags)
  local r = {}
  for i = #tags, 1, -1 do
    r[#r + 1] = tags[i]
  end
  return r
end)

variant("directions_added.aseprite", function(tags)
  local r = { { name = "intro", from = 1, to = 6, dir = AniDir.FORWARD, repeats = 0, data = "", color = Color { r = 0, g = 0, b = 0 } } }
  for _, t in ipairs(tags) do
    r[#r + 1] = t
  end
  return r
end)

variant("directions_removed.aseprite", function(tags)
  local r = {}
  for _, t in ipairs(tags) do
    if t.name ~= "pingpong" then
      r[#r + 1] = t
    end
  end
  return r
end)
