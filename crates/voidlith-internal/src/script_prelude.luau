-- Runs once when the script host starts, before sandboxing.
--   host:   engine functions written in Rust (used for rare operations only)
--   buf:    a buffer holding one row per actor slot. Lua reads and writes actor fields here
--           directly; the engine copies rows in before scripts run and copies changed rows out
--           afterwards. Layout comes from `layout.row` (`script/mirror.rs`, derived from `Row`).
--   vbuf:   a buffer that every actor's `vars` are packed into when the engine takes a snapshot,
--           and read back from when it restores one. Layout comes from `layout.vars`.
--   wbuf:   the weather's readings and tuning version, copied in before scripts run. Layout
--           comes from `layout.weather`.
--   ibuf:   what `api.inspect` found of one actor, for the tuning panel's inspector. Layout
--           comes from `layout.inspect`.
--   layout: authoritative byte offsets and bitflags seeded once at startup from `script/mirror.rs`.
local host, buf, vbuf, wbuf, ibuf, layout = ...

-- A chunk a script loads keeps Luau's name for it: the step budget lets the prelude's
-- functions run on, and knows them by this chunk's name.
local load_chunk = loadstring
function loadstring(source)
    return load_chunk(source)
end

-- Every name passed to the engine (a tag, key, sound, bus...) goes as its number, which the
-- engine gives it the first time and which reads its text without copying it: names[name].
local names = setmetatable({}, {
    __index = function(names, name)
        local at = host.name(name)
        names[name] = at
        return at
    end,
})

local L_ROW = layout.row
local ROW, FREE = L_ROW.size, L_ROW.free
local GEN, FLAGS, POS_X, POS_Y, VEL_X, VEL_Y = L_ROW.gen, L_ROW.flags, L_ROW.pos_x, L_ROW.pos_y, L_ROW.vel_x, L_ROW.vel_y
local HALF_WIDTH, HEIGHT, DIRTY, BURNED = L_ROW.half_width, L_ROW.height, L_ROW.dirty, L_ROW.burned
local ECHO, STEPS_SHIFT, STEPS_BITS, TIMED = L_ROW.echo, L_ROW.steps_shift, L_ROW.steps_bits, L_ROW.timed
local MOVED, MOVED_CAP = buffer.len(buf) - L_ROW.moved_bytes, L_ROW.moved_cap
local NO_GRID, NONE_LISTED = L_ROW.moved_no_grid, L_ROW.moved_none_listed

local function list_move(o, header)
    local listed = header - NONE_LISTED
    if listed < MOVED_CAP then buffer.writeu32(buf, MOVED + 4 + 4 * listed, o) end
    if listed <= MOVED_CAP then buffer.writeu32(buf, MOVED, header + 1) end
end

-- `vbuf` starts with a 16-byte header: +0 counts behaviours attached so far, +4 is set once
-- anything was written. Then one 272-byte block per actor slot: a 16-byte header, kept up to
-- date as behaviours are attached, and 16 values of 16 bytes, filled in by `api.pack`.
--   block header: +0 generation of the actor the block belongs to, +4 behaviour number
--                 (0: none), +8 place in the run order, +12 set when a hook failed
--   value:        +0 type (u32); a number at +8 (f64), a boolean at +4 (u32), a vector at
--                 +4 (3 x f32), an actor's id at +8 (f64). Bytes a value does not use are
--                 zero, so that equal vars always pack to equal bytes.
local L_VARS = layout.vars
local VHEAD, VBLOCK, VSLOT, MAX_VARS = L_VARS.head, L_VARS.block, L_VARS.slot, L_VARS.max_vars
local V_HEAD_ORDER, V_HEAD_IN_USE = L_VARS.head_order, L_VARS.head_in_use
local V_GEN, V_BEHAVIOUR, V_ORDER, V_BROKEN, V_VALUES = L_VARS.block_gen, L_VARS.block_behaviour, L_VARS.block_order, L_VARS.block_broken, L_VARS.block_values
local T_NUMBER, T_BOOLEAN, T_VECTOR, T_ACTOR = L_VARS.tag_number, L_VARS.tag_boolean, L_VARS.tag_vector, L_VARS.tag_actor
local V_VAL_TAG, V_VAL_BOOL, V_VAL_VEC_X, V_VAL_VEC_Y, V_VAL_VEC_Z, V_VAL_NUMBER, V_VAL_ACTOR =
    L_VARS.val_tag, L_VARS.val_bool, L_VARS.val_vec_x, L_VARS.val_vec_y, L_VARS.val_vec_z, L_VARS.val_number, L_VARS.val_actor

local behaviours = {} -- name -> table of hooks returned by a behaviour script
local behaviour_numbers = {} -- name -> number, as stored in a vars block
local behaviour_names = {}   -- number -> name
-- Where each var of a behaviour is packed: behaviour name -> (var name -> offset in the
-- block). The tables only ever grow, so an offset stays right through hot reloads and rewinds.
local var_names = {}
local var_counts = {} -- names table -> how many names it holds
local var_guards = {} -- names table -> the metatable of the `vars` that go by those names
local rust_names = {}
local vars_owner = setmetatable({}, { __mode = "k" })
local actors = {}     -- id -> proxy
local order = {}      -- scripted actors, in spawn order
local scripted_solids = {} -- in attach order
-- Bumped whenever `order` or the hooks of an actor in it change, so that the lists of
-- actors listening for each broadcast hook are rebuilt only then.
local order_version = 0
local listener_lists = {}    -- hook name -> actors whose behaviour defines it, in run order
local listener_versions = {} -- hook name -> the `order_version` its list was built at
local current_tick = 0
local epoch = 0       -- stamped into a row's dirty word on every write
local cursor = 0      -- index in `order` of the actor whose hook is running
local hook_name = ""
local any_dead = false

-- What the `weather` table holds: the readings, copied from `wbuf` into a plain table on
-- entry into Lua whenever the engine has copied new ones in, so that a read is a plain
-- field read. The two questions are added where `weather` is made.
local WEATHER_STATES = { [0] = "clear", "cloudy", "rain", "storm" }
local weather_data = { rain = 0, cover = 0, storm = 0, wetness = 0, gust = 0, cold = 0, temperature = 0, wind = vector.create(0, 0), state = "clear" }
local weather_copy = -1 -- the engine's copy that `weather_data` holds

-- What `tune`, `tune_bool` and `tune_color` returned, by name, kept until a tuned value
-- changes: a call is then one table read. One table per kind, so that a name asked for as
-- another kind still reaches the engine, which reports it. Each kind also keeps, for good,
-- every name's place in the engine's table, which reads it again without passing the name.
local tuned_numbers, tuned_switches, tuned_colors = {}, {}, {}
local places = { [tuned_numbers] = {}, [tuned_switches] = {}, [tuned_colors] = {} }
local tuned_version = -1

local function ask_tuned(cache, ask, name, default, lo, hi)
    local at = places[cache][name]
    local v
    if at ~= nil then
        v = host.tuned(at)
    else
        v, at = ask(names[name], default, lo, hi)
        places[cache][name] = at
    end
    cache[name] = v
    return v
end

-- Reads what the engine copied into `wbuf`. Called on every entry into Lua.
local refresh_weather
do
    local L_W = layout.weather
    local W_RAIN, W_COVER, W_STORM, W_WETNESS, W_GUST = L_W.rain, L_W.cover, L_W.storm, L_W.wetness, L_W.gust
    local W_WIND_X, W_WIND_Y, W_STATE, W_COPY, W_TIME_OF_DAY = L_W.wind_x, L_W.wind_y, L_W.state, L_W.copy, L_W.time_of_day
    local W_TUNING_VERSION, W_COLD, W_TEMPERATURE = L_W.tuning_version, L_W.cold, L_W.temperature
    function refresh_weather()
        local version = buffer.readu32(wbuf, W_TUNING_VERSION)
        if version ~= tuned_version then
            tuned_version = version
            table.clear(tuned_numbers)
            table.clear(tuned_switches)
            table.clear(tuned_colors)
        end
        local copy = buffer.readu32(wbuf, W_COPY)
        if copy == weather_copy then
            return
        end
        weather_copy = copy
        local w = weather_data
        w.rain = buffer.readf32(wbuf, W_RAIN)
        w.cover = buffer.readf32(wbuf, W_COVER)
        w.storm = buffer.readf32(wbuf, W_STORM)
        w.wetness = buffer.readf32(wbuf, W_WETNESS)
        w.gust = buffer.readf32(wbuf, W_GUST)
        w.cold = buffer.readf32(wbuf, W_COLD)
        w.temperature = buffer.readf32(wbuf, W_TEMPERATURE)
        w.wind = vector.create(buffer.readf32(wbuf, W_WIND_X), buffer.readf32(wbuf, W_WIND_Y))
        w.state = WEATHER_STATES[buffer.readu8(wbuf, W_STATE)]
        local t = buffer.readf32(wbuf, W_TIME_OF_DAY)
        w.time_of_day = if t >= 0 then t else nil
    end
end

local function length(v)
    return math.sqrt(v.x * v.x + v.y * v.y)
end

-- Field accessors. Each reads or writes the actor's row; writes stamp the row dirty.
local getters = {
    center = function(a)
        local o = a._o
        return vector.create(buffer.readf32(buf, o + POS_X), buffer.readf32(buf, o + POS_Y) - buffer.readf32(buf, o + HEIGHT) * 0.5, 0)
    end,
}
local setters = {}

local function number_field(name, offset, moves)
    getters[name] = function(a)
        return buffer.readf32(buf, a._o + offset)
    end
    setters[name] = function(a, v)
        if type(v) ~= "number" then error(`'{name}' must be a number`, 3) end
        local o = a._o
        buffer.writef32(buf, o + offset, v)
        buffer.writeu32(buf, o + DIRTY, epoch)
        if moves then
            local header = buffer.readu32(buf, MOVED)
            if header ~= NO_GRID then list_move(o, header) end
        end
    end
end

local function flag_field(name, bit, writable)
    getters[name] = function(a)
        return bit32.band(buffer.readu32(buf, a._o + FLAGS), bit) ~= 0
    end
    if writable then
        setters[name] = function(a, v)
            if type(v) ~= "boolean" then error(`'{name}' must be true or false`, 3) end
            local o = a._o
            local f = buffer.readu32(buf, o + FLAGS)
            buffer.writeu32(buf, o + FLAGS, if v then bit32.bor(f, bit) else bit32.band(f, bit32.bnot(bit)))
            buffer.writeu32(buf, o + DIRTY, epoch)
        end
    end
end

number_field("half_width", HALF_WIDTH)
number_field("height", HEIGHT, true)
number_field("gravity", L_ROW.gravity)
number_field("flash", L_ROW.flash)
number_field("layer", L_ROW.layer)
number_field("density", L_ROW.density)
number_field("health", L_ROW.health)
flag_field("flip", L_ROW.flip, true)
flag_field("visible", L_ROW.visible, true)
flag_field("collides", L_ROW.collides, true)
flag_field("on_ground", L_ROW.on_ground, false)
flag_field("hit_wall", L_ROW.hit_wall, false)
flag_field("senses", L_ROW.senses, true)
flag_field("ignores_liquid", L_ROW.ignores_liquid, true)
-- Fire (SPEC 15.4): how readily it catches, whether it burns and for how many ticks so far.
number_field("flammability", L_ROW.flammability)
flag_field("burning", L_ROW.burning, false)
flag_field("echo", ECHO, false)
-- Frame events (SPEC 17.1): whether it reports them to frame_event(self, name), and whether
-- its animation has played every pass its tag repeats.
flag_field("frame_events", L_ROW.frame_events, true)
flag_field("anim_finished", L_ROW.anim_finished, false)
-- Levels (SPEC 8.8): whether it survives a level change and is put at the entry point.
flag_field("survives_level", L_ROW.survives_level, true)
getters.burned = function(a)
    return buffer.readu32(buf, a._o + BURNED)
end
-- The way it faces (SPEC 15.4): "east", "south_east" and so on round to "north_east". Read
-- only: in a world seen from above it is the way the actor last moved.
local FACING_SHIFT, FACING_BITS, FACING_NAMES = L_ROW.facing_shift, L_ROW.facing_bits, L_ROW.facing_names
getters.facing = function(a)
    return FACING_NAMES[bit32.extract(buffer.readu32(buf, a._o + FLAGS), FACING_SHIFT, FACING_BITS) + 1]
end
-- Hearing (SPEC 15.4): the faintest noise it hears, 0 for none. Not in the shared rows: it
-- is read and set in Rust.
getters.hearing = function(a)
    return host.hearing(a.id)
end
setters.hearing = function(a, v)
    if type(v) ~= "number" then error("'hearing' must be a number", 3) end
    host.set_hearing(a.id, v)
end

getters.material = function(a)
    return host.material_of(a.id)
end
setters.material = function(a, v)
    if v ~= nil and type(v) ~= "number" then error("'material' must be a slot from material.load or material.wgsl, or nil", 3) end
    host.set_material(a.id, v)
end

-- An actor proxy. Its own keys (id, vars, and the underscore ones) are plain table
-- fields; everything else goes through the accessors above.
local methods = {}
local Actor = {}
Actor.__index = function(self, key)
    local o = self._o
    if buffer.readu32(buf, o + GEN) ~= self._gen then
        if methods[key] ~= nil then
            return methods[key] -- methods such as alive() still work on a dead actor
        end
        error("this actor no longer exists", 2)
    end
    -- The two fields nearly every behaviour touches are handled here, without a
    -- table lookup and a second call.
    if key == "pos" then
        return vector.create(buffer.readf32(buf, o + POS_X), buffer.readf32(buf, o + POS_Y), 0)
    elseif key == "vel" then
        return vector.create(buffer.readf32(buf, o + VEL_X), buffer.readf32(buf, o + VEL_Y), 0)
    end
    local get = getters[key]
    if get then
        return get(self)
    end
    local method = methods[key]
    if method ~= nil then
        return method
    end
    error(`actors have no field '{key}'`, 2)
end
Actor.__newindex = function(self, key, value)
    local o = self._o
    if buffer.readu32(buf, o + GEN) ~= self._gen then error("this actor no longer exists", 2) end
    if key == "vel" then
        if type(value) ~= "vector" then error("'vel' must be a vector; use vec2(x, y)", 2) end
        buffer.writef32(buf, o + VEL_X, value.x)
        buffer.writef32(buf, o + VEL_Y, value.y)
        buffer.writeu32(buf, o + DIRTY, epoch)
        return
    elseif key == "pos" then
        if type(value) ~= "vector" then error("'pos' must be a vector; use vec2(x, y)", 2) end
        buffer.writef32(buf, o + POS_X, value.x)
        buffer.writef32(buf, o + POS_Y, value.y)
        buffer.writeu32(buf, o + DIRTY, epoch)
        local header = buffer.readu32(buf, MOVED)
        if header ~= NO_GRID then list_move(o, header) end
        return
    end
    local set = setters[key]
    if not set then error(`actor field '{key}' cannot be set`, 2) end
    set(self, value)
end

local function is_alive(a)
    return buffer.readu32(buf, a._o + GEN) == a._gen
end

-- `actor.vars`: up to 16 named values: numbers, booleans, vectors and actors. While scripts
-- run it is an ordinary table, so reading and writing a var costs what a table access costs.
-- Only the first write of a name goes through `__newindex`, which gives the name its place in
-- the block and checks the value. `api.pack` copies the values into `vbuf` when the engine
-- takes a snapshot.
local function is_var(value)
    local t = type(value)
    return t == "number" or t == "vector" or t == "boolean" or (t == "table" and getmetatable(value) == Actor)
end

local function new_names()
    local names = {}
    var_counts[names] = 0
    var_guards[names] = {
        __newindex = function(v, key, value)
            if names[key] == nil then
                if value == nil then
                    return
                end
                if type(key) ~= "string" then error("vars are named with strings", 2) end
                if not is_var(value) then
                    error(`vars hold numbers, booleans, vectors and actors; '{key}' was given a {type(value)}`, 2)
                end
                local count = var_counts[names]
                if count >= MAX_VARS then error(`an actor keeps at most {MAX_VARS} vars; '{key}' is one too many`, 2) end
                var_counts[names] = count + 1
                names[key] = V_VALUES + count * VSLOT
            end
            rawset(v, key, value)
        end,
    }
    return names
end
local loose_names = new_names() -- for actors without a behaviour

-- Writes one value at offset `o` of buffer `b` (`vbuf` or `ibuf`), all 16 bytes of it. False,
-- with the place left empty, if the value is of a kind vars cannot hold.
local function pack_var(b, o, value)
    local t = type(value)
    if t == "number" then
        buffer.writef64(b, o, 0)
        buffer.writeu8(b, o + V_VAL_TAG, T_NUMBER)
        buffer.writef64(b, o + V_VAL_NUMBER, value)
    elseif t == "vector" then
        buffer.writeu32(b, o + V_VAL_TAG, T_VECTOR)
        buffer.writef32(b, o + V_VAL_VEC_X, value.x)
        buffer.writef32(b, o + V_VAL_VEC_Y, value.y)
        buffer.writef32(b, o + V_VAL_VEC_Z, value.z)
    elseif t == "boolean" then
        buffer.writeu32(b, o + V_VAL_TAG, T_BOOLEAN)
        buffer.writeu32(b, o + V_VAL_BOOL, if value then 1 else 0)
        buffer.writef64(b, o + V_VAL_NUMBER, 0)
    elseif t == "table" and getmetatable(value) == Actor then
        buffer.writef64(b, o, 0)
        buffer.writeu8(b, o + V_VAL_TAG, T_ACTOR)
        buffer.writef64(b, o + V_VAL_ACTOR, value.id)
    else
        buffer.writef64(b, o, 0)
        buffer.writef64(b, o + V_VAL_NUMBER, 0)
        return value == nil
    end
    return true
end

local function wrap(id)
    if id == nil then
        return nil
    end
    local a = actors[id]
    if a == nil then
        local index = id % 1048576
        local gen = (id - index) / 1048576
        local vars = setmetatable({}, var_guards[loose_names])
        vars_owner[vars] = id
        a = setmetatable({
            id = id,
            vars = vars,
            _o = index * ROW,
            _gen = gen,
            _name = "",
            _hooks = false,
            _update = false, -- the behaviour's update and run hooks, cached for the tick loop
            _run = false,
            _broken = false,
            _co = false,
            _wait = 0, -- what is left of the coroutine's `wait`, and the tick it was last counted at
            _seen = 0,
        }, Actor)
        actors[id] = a
    end
    return a
end

do
    local guard = var_guards[loose_names]
    local lua_write = guard.__newindex
    guard.__index = function(v, key)
        local id = next(rust_names) and type(key) == "string" and vars_owner[v]
        if id then
            local kind, x, y, z = host.rust_var(id, names[key])
            if kind == T_NUMBER then
                return x
            elseif kind == T_BOOLEAN then
                return x ~= 0
            elseif kind == T_VECTOR then
                return vector.create(x, y, z)
            elseif kind == T_ACTOR then
                return wrap(x)
            end
        end
        return nil
    end
    guard.__newindex = function(v, key, value)
        local id = next(rust_names) and type(key) == "string" and vars_owner[v]
        if id then
            local t = type(value)
            local kind, x, y, z = 0, 0, 0, 0
            if t == "number" then
                kind, x = T_NUMBER, value
            elseif t == "boolean" then
                kind, x = T_BOOLEAN, if value then 1 else 0
            elseif t == "vector" then
                kind, x, y, z = T_VECTOR, value.x, value.y, value.z
            elseif t == "table" and getmetatable(value) == Actor then
                kind, x = T_ACTOR, value.id
            elseif value ~= nil then
                error(`vars hold numbers, booleans, vectors and actors; '{key}' was given a {t}`, 2)
            end
            local rust, refused = host.rust_set_var(id, names[key], kind, x, y, z)
            if refused then
                error(refused, 2)
            elseif rust then
                return
            end
        end
        lua_write(v, key, value)
    end
end

-- Where an actor's block is in `vbuf`, and where each of its vars goes in the block.
local function block_of(a)
    return VHEAD + a._o / ROW * VBLOCK
end
local function names_of(a)
    return var_names[a._name] or loose_names
end

-- Stops or restarts an actor's hooks. The mark is kept in its block, so a rewind restores it.
local function set_broken(a, broken)
    a._broken = broken
    local o = block_of(a)
    if buffer.readu32(vbuf, o + V_GEN) == a._gen then
        buffer.writeu32(vbuf, o + V_BROKEN, if broken then 1 else 0)
    end
end

-- Gives an actor a behaviour's hooks. Its `run` coroutine starts from the top.
local function bind(a, name)
    local hooks = behaviours[name]
    a._name = name
    a._hooks = hooks
    a._update = hooks.update or false
    a._run = hooks.run or false
    a._co = false
    setmetatable(a.vars, var_guards[var_names[name]])
end

-- Takes an actor's behaviour away, with its vars.
local function unbind(a)
    a._name = ""
    a._hooks = false
    a._update = false
    a._run = false
    a._broken = false
    a._co = false
    table.clear(a.vars)
    setmetatable(a.vars, var_guards[loose_names])
end

-- The value at offset `o` of `vbuf`, as a script sees it.
local function unpack_var(o)
    local t = buffer.readu8(vbuf, o + V_VAL_TAG)
    if t == T_NUMBER then
        return buffer.readf64(vbuf, o + V_VAL_NUMBER)
    elseif t == T_VECTOR then
        return vector.create(buffer.readf32(vbuf, o + V_VAL_VEC_X), buffer.readf32(vbuf, o + V_VAL_VEC_Y), buffer.readf32(vbuf, o + V_VAL_VEC_Z))
    elseif t == T_BOOLEAN then
        return buffer.readu32(vbuf, o + V_VAL_BOOL) ~= 0
    elseif t == T_ACTOR then
        return wrap(buffer.readf64(vbuf, o + V_VAL_ACTOR))
    end
    return nil
end

-- Reports a hook that failed. The budget is armed before `err` is written out, which may run
-- the script's own `__tostring`.
local function report_failed(who, hook, err)
    host.arm()
    host.report(`{who._name}.{hook}: {err}`)
end

-- Runs one hook under its own error handler. Used for hooks outside the per-tick loop.
local function call(actor, hook, ...)
    local hooks = actor._hooks
    local f = hooks and hooks[hook]
    if not f or actor._broken or not is_alive(actor) then
        return
    end
    local ok, err = pcall(f, actor, ...)
    if not ok then
        report_failed(actor, hook, err)
        set_broken(actor, true)
    end
end

-- How a broadcast argument crosses between Lua and Rust: a kind (0 none, 1 number,
-- 2 vector, 3 actor) and two numbers.
local function encode(v)
    if v == nil then
        return 0, 0, 0
    end
    local t = typeof(v)
    if t == "number" then
        return 1, v, 0
    elseif t == "vector" then
        return 2, v.x, v.y
    elseif t == "table" and getmetatable(v) == Actor then
        return 3, v.id, 0
    end
    error("a broadcast argument must be a number, a vector or an actor", 3)
end

local function decode(k, x, y)
    if k == 1 then
        return x
    elseif k == 2 then
        return vector.create(x, y, 0)
    elseif k == 3 then
        return wrap(x)
    end
    return nil
end

function methods.despawn(self) host.despawn(self.id) end
function methods.alive(self) return is_alive(self) end
-- Plays a tag of the actor's sheet, in the tag's direction and as many times as it repeats.
-- The tag it plays already goes on, unless restart is true.
function methods.play(self, tag, restart) host.play(self.id, names[tag], restart == true) end
function methods.tag(self, name) host.tag(self.id, names[name]) end
function methods.has_tag(self, name) return host.has_tag(self.id, names[name]) end
function methods.light(self, radius, color, intensity) host.light(self.id, radius, color or 0xffffff, intensity or 1) end
-- Turns the carried light into a spot shining along `dir` (a vector), within `angle` radians
-- of it (the angle it has if left out, or 0.5). With no `dir` it is a point light again.
function methods.aim_light(self, dir, angle)
    if dir == nil then
        host.aim_light(self.id, 0, 0, 0)
    else
        host.aim_light(self.id, dir.x, dir.y, angle or -1)
    end
end
function methods.distance(self, other) return length(other.pos - self.pos) end

-- Breaks the actor's sprite, as it is drawn now, into its own pixels. Returns how many.
-- The actor itself stays: despawn it or hide it in the same tick.
-- opts: impulse ("explode", "slice", "crumble" or "blow"), from (explode: the point the pieces
-- fly away from), dir (slice: along the cut; blow: the wind), speed, row_delay (crumble),
-- kind (particle kind), life (ticks).
function methods.shatter(self, opts)
    opts = opts or {}
    local impulse = opts.impulse or "explode"
    local ax, ay = 0, 0
    if impulse == "explode" then
        local from = opts.from or self.center
        ax, ay = from.x, from.y
    elseif impulse == "crumble" then
        ax = opts.row_delay or 2
    else
        local dir = opts.dir or vector.create(1, 0, 0)
        ax, ay = dir.x, dir.y
    end
    local pos = self.pos
    return host.shatter(self.id, pos.x, pos.y, self.flip, names[impulse], ax, ay, opts.speed or 2, opts.kind or 0, opts.life or 90)
end

-- Do the two actors' boxes overlap?
function methods.overlaps(self, other)
    if other == nil or not is_alive(self) or not is_alive(other) then
        return false
    end
    local a, b = self._o, other._o
    local ax, ay, aw, ah = buffer.readf32(buf, a + POS_X), buffer.readf32(buf, a + POS_Y), buffer.readf32(buf, a + HALF_WIDTH), buffer.readf32(buf, a + HEIGHT)
    local bx, by, bw, bh = buffer.readf32(buf, b + POS_X), buffer.readf32(buf, b + POS_Y), buffer.readf32(buf, b + HALF_WIDTH), buffer.readf32(buf, b + HEIGHT)
    return ax - aw < bx + bw and bx - bw < ax + aw and ay - ah < by and by - bh < ay
end

-- Runs a hook on another actor, e.g. `enemy:send("hit", self)`.
function methods.send(self, hook, ...)
    call(self, hook, ...)
end

-- Moves in a straight line until the target is reached. For use inside `run`.
function methods.move_to(self, target, speed)
    while is_alive(self) do
        local d = target - self.pos
        local dist = length(d)
        if dist <= speed then
            self.pos = target
            self.vel = vector.create(0, 0, 0)
            return
        end
        self.vel = d / dist * speed
        coroutine.yield(1)
    end
end

-- Steers along a path from `world.path` at `speed` pixels a tick (1 if left out): call it
-- once a tick. It sets `vel` toward the next waypoint, landing on each, and returns true
-- once the actor stands on the last, with `vel` zero. The path keeps its place in `next`.
function methods.follow(self, path, speed)
    speed = speed or 1
    local pos = self.pos
    while true do
        local p = path[path.next]
        if p == nil then
            self.vel = vector.create(0, 0, 0)
            return true
        end
        local d = p - pos
        local dist = length(d)
        if dist > speed then
            self.vel = d / dist * speed
            return false
        end
        path.next += 1
        if dist > 1e-4 then
            self.vel = d
            return false
        end
    end
end

local api = {}

-- Installs or replaces a behaviour. Running `run` coroutines of that behaviour restart.
function api.define(name, hooks)
    order_version += 1
    behaviours[name] = hooks
    if behaviour_numbers[name] == nil then
        table.insert(behaviour_names, name)
        behaviour_numbers[name] = #behaviour_names
        var_names[name] = new_names()
    end
    for _, a in order do
        if a._name == name then
            bind(a, name)
            set_broken(a, false)
        end
    end
    for _, s in scripted_solids do
        if s._name == name then
            s._broken = false
        end
    end
end

-- Gives a behaviour written in Rust its number, in the order behaviours are defined, so that
-- an actor hashes the same whichever side runs its behaviour. Nothing here runs it.
function api.reserve(name)
    rust_names[name] = true
    if behaviour_numbers[name] == nil then
        table.insert(behaviour_names, name)
        behaviour_numbers[name] = #behaviour_names
        var_names[name] = new_names()
    end
    return behaviour_numbers[name]
end

-- `given` is the place in the run order of an actor that Rust ran, which it keeps when a Lua
-- behaviour is attached to it. 0 or nil takes a new place at the end.
function api.attach(id, name, e, given)
    epoch = e
    refresh_weather()
    if behaviours[name] == nil then
        if rust_names[name] then
            local a = actors[id]
            local place = given
            if a then
                local o = block_of(a)
                if a._hooks and buffer.readu32(vbuf, o + V_GEN) == a._gen then
                    place = buffer.readu32(vbuf, o + V_ORDER)
                end
                api.detach(id)
            end
            if host.attach_rust(id, names[name], place, e) then
                wrap(id)
            end
        else
            host.report(`there is no behaviour named '{name}'`)
        end
        return
    end
    local a = wrap(id)
    local o = block_of(a)
    -- An actor that changes behaviour keeps its place in the run order.
    local place = if a._hooks and buffer.readu32(vbuf, o + V_GEN) == a._gen then buffer.readu32(vbuf, o + V_ORDER) else (given or 0)
    if place == 0 then
        place = buffer.readu32(vbuf, V_HEAD_ORDER) + 1
        buffer.writeu32(vbuf, V_HEAD_ORDER, place)
        table.insert(order, a)
    elseif not a._hooks then
        local at = #order + 1
        while at > 1 and buffer.readu32(vbuf, block_of(order[at - 1]) + V_ORDER) > place do
            at -= 1
        end
        table.insert(order, at, a)
    end
    -- Its vars start empty.
    table.clear(a.vars)
    buffer.fill(vbuf, o, 0, VBLOCK)
    buffer.writeu32(vbuf, o + V_GEN, a._gen)
    buffer.writeu32(vbuf, o + V_BEHAVIOUR, behaviour_numbers[name])
    buffer.writeu32(vbuf, o + V_ORDER, place)
    buffer.writeu32(vbuf, V_HEAD_IN_USE, 1)
    bind(a, name)
    a._broken = false
    order_version += 1
    -- A behaviour with a hook for the elements makes its actor sense them.
    local hooks = a._hooks
    if hooks.shocked or hooks.touched_fire or hooks.entered_liquid or hooks.left_liquid then
        a.senses = true
    end
    -- A behaviour with a hook for frame events makes its actor report them.
    if hooks.frame_event then
        a.frame_events = true
    end
    -- A behaviour with a hook for noises makes an actor that hears nothing hear (0.25).
    if hooks.heard then
        host.listen(id)
    end
    call(a, "spawn")
end

-- Clears what this side keeps for an actor that Rust gives a behaviour: its vars, its block,
-- and, if it has a Lua behaviour, that behaviour and its entry in `order`.
function api.detach(id)
    local a = actors[id]
    if a == nil then
        return
    end
    if a._hooks then
        local at = table.find(order, a)
        if at then
            table.remove(order, at)
        end
        order_version += 1
    end
    unbind(a)
    local o = block_of(a)
    if buffer.readu32(vbuf, o + V_GEN) == a._gen then
        buffer.fill(vbuf, o, 0, VBLOCK)
    end
end

-- Runs what an actor sensed as a hook on it: shocked(self, strength), touched_fire(self),
-- entered_liquid(self, material), left_liquid(self), ignited(self),
-- extinguished(self, why), with why "time", "liquid", "rain" or "called", crackled(self),
-- frame_event(self, name), with the name of an event in its Aseprite file, or
-- heard(self, x, y, loudness), with where a noise was made and how loud it was here.
function api.sensed(tick, e, id, name, arg, why, y, loudness)
    current_tick = tick
    epoch = e
    refresh_weather()
    call(wrap(id), name, why or arg, y, loudness)
end

-- Runs a broadcast hook on every scripted actor whose behaviour defines it, in run order.
-- Actors spawned by these hooks do not get this broadcast.
function api.broadcast(tick, e, name, k1, x1, y1, k2, x2, y2, k3, x3, y3, k4, x4, y4)
    current_tick = tick
    epoch = e
    refresh_weather()
    local list = listener_lists[name]
    if list == nil then
        list = {}
        listener_lists[name] = list
    end
    if listener_versions[name] ~= order_version then
        table.clear(list)
        for _, a in order do
            local hooks = a._hooks
            if hooks and hooks[name] then
                table.insert(list, a)
            end
        end
        listener_versions[name] = order_version
    end
    local a1, a2, a3, a4 = decode(k1, x1, y1), decode(k2, x2, y2), decode(k3, x3, y3), decode(k4, x4, y4)
    -- A hook may spawn actors, which changes `order`; the list in hand stays as it was.
    if name == "lightning" then
        -- The engine's ground strike, `lightning(self, pos, distance)`: the distance is each
        -- actor's own, from where it stands to where the strike landed.
        for i = 1, #list do
            local a = list[i]
            call(a, name, a1, length(a1 - a.pos))
        end
        return
    end
    for i = 1, #list do
        call(list[i], name, a1, a2, a3, a4)
    end
end

-- Before the engine takes a snapshot or a state hash: copies every living actor's vars into
-- its block. A block that is not the actor's own yet is claimed only if there is something to
-- put in it, so actors that never had a var leave no trace.
function api.pack()
    for _, a in actors do
        if buffer.readu32(buf, a._o + GEN) == a._gen then
            local o = block_of(a)
            local v = a.vars
            local mine = buffer.readu32(vbuf, o + V_GEN) == a._gen
            if not mine and next(v) ~= nil then
                buffer.fill(vbuf, o, 0, VBLOCK)
                buffer.writeu32(vbuf, o + V_GEN, a._gen)
                buffer.writeu32(vbuf, V_HEAD_IN_USE, 1)
                mine = true
            end
            if mine then
                -- Every name the behaviour has used so far, set in this actor or not.
                for key, at in names_of(a) do
                    local held = rawget(v, key)
                    -- A name is checked when it is first written; a later value of the wrong
                    -- kind is found here, and is not saved.
                    if not pack_var(vbuf, o + at, held) then
                        host.report(`{a._name}: vars hold numbers, booleans, vectors and actors; '{key}' holds a {type(held)} and is not saved`)
                        rawset(v, key, nil)
                    end
                end
            end
        end
    end
end

-- After the engine put a snapshot back: the rows and the blocks are those of the snapshot,
-- and everything kept on this side has to follow. Which actors have a behaviour, in what
-- order they run and what their vars hold is read back from the blocks. What a `run`
-- coroutine was in the middle of cannot be saved: every one starts again from the top.
-- The place each scripted actor has in the run order, and the places in use: kept from one
-- restore to the next, so that time held going back, a restore every tick, makes no garbage.
local restore_at_place, restore_places = {}, {}

function api.restore(rows)
    for _, a in actors do
        unbind(a)
    end
    local at_place, places = restore_at_place, restore_places
    table.clear(at_place)
    table.clear(places)
    for index = 0, rows - 1 do
        local gen = buffer.readu32(buf, index * ROW + GEN)
        local o = VHEAD + index * VBLOCK
        if gen ~= FREE and buffer.readu32(vbuf, o + V_GEN) == gen then
            local a = wrap(gen * 1048576 + index)
            local name = behaviour_names[buffer.readu32(vbuf, o + V_BEHAVIOUR)]
            if name and behaviours[name] then
                bind(a, name)
                a._broken = buffer.readu32(vbuf, o + V_BROKEN) ~= 0
                local place = buffer.readu32(vbuf, o + V_ORDER)
                at_place[place] = a
                table.insert(places, place)
            end
            local v = a.vars
            for key, at in names_of(a) do
                rawset(v, key, unpack_var(o + at))
            end
        end
    end
    -- `order` is filled in place: the tick loop reads it as a constant.
    table.sort(places)
    table.clear(order)
    order_version += 1
    for i, place in places do
        order[i] = at_place[place]
    end
    cursor = 0
    any_dead = false
end

-- Runs hooks for actors from position `i` on. An error escapes to `api.tick`, which
-- knows from `cursor` and `hook_name` whose hook failed. One protected call covers
-- the whole loop, so a healthy actor pays nothing for error handling.
local function run_from(i, limit, frozen)
    local count = frozen or #order
    local tick = current_tick
    while i <= count do
        local a = order[i]
        if limit and buffer.readu32(vbuf, block_of(a) + V_ORDER) >= limit then
            return i
        end
        cursor = i
        local o = a._o
        local gen = a._gen
        if buffer.readu32(buf, o + GEN) ~= gen then
            any_dead = true
        elseif not a._broken then
            -- Its steps in this tick (SPEC 15.4): 1, or what the time bubbles round it give,
            -- none while its time gathers a whole step and up to 4 in the fastest.
            local flags = buffer.readu32(buf, o + FLAGS)
            local steps = bit32.extract(flags, STEPS_SHIFT, STEPS_BITS)
            -- An echo reads its track's frame for each step in place of the live input.
            local echo = bit32.btest(flags, ECHO)
            local timed = bit32.btest(flags, TIMED)
            for step = 0, steps - 1 do
                if echo then
                    host.echo_begin(a.id, step)
                end
                local stop = false
                local update = a._update
                if update then
                    hook_name = "update"
                    update(a)
                    if buffer.readu32(buf, o + GEN) ~= gen then
                        any_dead = true
                        stop = true
                    elseif a._broken then
                        stop = true
                    end
                end
                if not stop then
                    local run = a._run
                    if run then
                        -- `wait(n)` counts the world's ticks, held ones included, or in a
                        -- time bubble the actor's own steps.
                        local co = a._co
                        if not co then
                            co = coroutine.create(run)
                            a._co = co
                            a._wait = 0
                            a._seen = tick
                        end
                        a._wait -= if timed then 1 else tick - a._seen
                        a._seen = tick
                        if a._wait <= 0 and coroutine.status(co) == "suspended" then
                            hook_name = "run"
                            local ok, res = coroutine.resume(co, a)
                            if not ok then
                                error(res, 0)
                            end
                            a._wait = tonumber(res) or 1
                            if buffer.readu32(buf, o + GEN) ~= gen then
                                any_dead = true
                                stop = true
                            elseif a._broken then
                                stop = true
                            end
                        end
                    end
                end
                if echo then
                    host.echo_end()
                end
                if stop then
                    break
                end
            end
            -- Ticks spent in a bubble, steps or not, are counted there.
            if timed then
                a._seen = tick
            end
        end
        i += 1
    end
    return i
end

local function recover(err)
    local a = order[cursor]
    host.echo_end()
    report_failed(a, hook_name, err)
    set_broken(a, true)
    return cursor + 1
end

local function finish_tick(tick)
    if any_dead then
        any_dead = false
        order_version += 1
        local kept = 0
        for _, a in order do
            if a._hooks and is_alive(a) then
                kept += 1
                order[kept] = a
            elseif not is_alive(a) then
                actors[a.id] = nil
            end
        end
        for j = #order, kept + 1, -1 do
            order[j] = nil
        end
    end
    -- Now and then, forget proxies of unscripted actors that are gone.
    if tick % 256 == 0 then
        for id, a in actors do
            if not is_alive(a) then
                actors[id] = nil
            end
        end
    end
end

function api.tick(tick, e)
    current_tick = tick
    epoch = e
    refresh_weather()
    local i = 1
    while true do
        local ok, r = pcall(run_from, i)
        if ok then
            break
        end
        i = recover(r)
    end
    finish_tick(tick)
end

-- A tick that Rust behaviours share, in spans: `begin_tick`, then `run_until(limit)` for each
-- run of Lua actors that comes before a Rust actor, then `end_tick`. `run_until` runs the
-- actors, in order, whose place is below `limit`, and returns the place of the next one
-- (0xffffffff when none is left). Actors attached during the tick wait for the next.
local span_at, span_count = 1, 0
function api.begin_tick(tick, e)
    current_tick = tick
    epoch = e
    refresh_weather()
    span_at, span_count = 1, #order
end

function api.run_until(limit)
    while true do
        local ok, r = pcall(run_from, span_at, limit, span_count)
        if ok then
            span_at = r
            break
        end
        span_at = recover(r)
    end
    if span_at > span_count then
        return 0xffffffff
    end
    return buffer.readu32(vbuf, block_of(order[span_at]) + V_ORDER)
end

function api.end_tick(tick)
    finish_tick(tick)
end

-- A Moving Solid (SPEC 15.3): every field read calls Rust, since solids are few and Rust holds
-- the only copy. Once the solid is gone, every field but `id`, `props`, `alive` and `remove`
-- is an error.
local solid_methods = {}
local solid_getters = {}
local solid_setters = {}
local Solid = {}
local solid_proxies = setmetatable({}, { __mode = "v" })

local function gone()
    error("this Moving Solid no longer exists", 4)
end

local blockers = { "world", "solid", "actor" }

solid_getters.pos = function(s)
    local x, y = host.solid_pos(s.id)
    if x == nil then gone() end
    return vector.create(x, y, 0)
end
solid_getters.size = function(s)
    local x, y = host.solid_size(s.id)
    if x == nil then gone() end
    return vector.create(x, y, 0)
end
solid_getters.vel = function(s)
    local x, y = host.solid_vel(s.id)
    if x == nil then gone() end
    return vector.create(x, y, 0)
end
-- What stopped it along each axis in its last step: "world" (terrain, a solid tile or a tile
-- object), "solid" (another Moving Solid), "actor" (one it could not push), or nil.
solid_getters.blocked_x = function(s)
    local x = host.solid_blocked(s.id)
    if x == nil then gone() end
    return blockers[x]
end
solid_getters.blocked_y = function(s)
    local x, y = host.solid_blocked(s.id)
    if x == nil then gone() end
    return blockers[y]
end
solid_getters.blocked = function(s)
    local x, y = host.solid_blocked(s.id)
    if x == nil then gone() end
    return x ~= 0 or y ~= 0
end
solid_getters.pixels = function(s)
    local n = host.solid_pixels(s.id)
    if n == nil then gone() end
    return n
end
solid_getters.layer = function(s)
    local n = host.solid_layer(s.id)
    if n == nil then gone() end
    return n
end
solid_getters.color = function(s)
    local c = host.solid_color(s.id)
    if c == nil then gone() end
    return c
end

solid_setters.vel = function(s, value)
    if type(value) ~= "vector" then error("'vel' must be a vector; use vec2(x, y)", 3) end
    local set = host.solid_set_vel(s.id, value.x, value.y)
    if set == nil then gone() end
    if not set and not s._held then
        s._held = true
        host.report(`{s._name}: a path moves this Moving Solid, so 'vel' is not set`)
    end
end
solid_setters.layer = function(s, value)
    if type(value) ~= "number" then error("'layer' must be a number", 3) end
    if not host.solid_set_layer(s.id, value) then gone() end
end
solid_setters.color = function(s, value)
    if type(value) ~= "number" then error("'color' must be a number, 0xRRGGBB", 3) end
    if not host.solid_alive(s.id) then gone() end
    if not host.solid_set_color(s.id, value) then error("a Moving Solid made of pixels is drawn in its own colours", 3) end
end

function solid_methods.alive(self) return host.solid_alive(self.id) end
function solid_methods.remove(self) return host.solid_remove(self.id) end

Solid.__index = function(self, key)
    local method = solid_methods[key]
    if method ~= nil then
        return method
    end
    local get = solid_getters[key]
    if get == nil then
        error(`Moving Solids have no field '{key}'`, 2)
    end
    return get(self)
end
Solid.__newindex = function(self, key, value)
    local set = solid_setters[key]
    if set == nil then
        error(`Moving Solid field '{key}' cannot be set`, 2)
    end
    set(self, value)
end

local function solid_of(id)
    local s = solid_proxies[id]
    if s == nil then
        s = setmetatable({ id = id, props = {}, _name = "", _broken = false, _scripted = false, _held = false }, Solid)
        solid_proxies[id] = s
    end
    return s
end

-- Hooks are looked up by name at each call, so that a hot reload takes effect.
local function solid_call(s, hook, ...)
    local hooks = behaviours[s._name]
    local f = hooks and hooks[hook]
    if f == nil or s._broken then
        return
    end
    local ok, err = pcall(f, s, ...)
    if not ok then
        report_failed(s, hook, err)
        s._broken = true
    end
end

function api.attach_solid(id, name, props, e)
    epoch = e
    refresh_weather()
    if behaviours[name] == nil then
        host.report(`there is no behaviour named '{name}'`)
        return
    end
    host.solids_scripted()
    local s = solid_of(id)
    s._name = name
    s.props = props
    s._broken = false
    if not s._scripted then
        s._scripted = true
        table.insert(scripted_solids, s)
    end
    solid_call(s, "spawn")
end

-- `dir` is the way the solid moved; `against` is "world" or the Moving Solid the actor was pushed into.
function api.crush(tick, e, solid_id, actor_id, dx, dy, kind, against)
    current_tick = tick
    epoch = e
    refresh_weather()
    local a = wrap(actor_id)
    if not is_alive(a) then
        return
    end
    local s = solid_of(solid_id)
    local dir = vector.create(dx, dy, 0)
    local other = if kind == 1 then solid_of(against) else "world"
    solid_call(s, "crush", a, dir, other)
    call(a, "crushed", s, dir, other)
end

-- Gone solids stay in the list, up to KEPT_GONE: a rewind can bring one back, and its script
-- goes on.
local KEPT_GONE = 64

function api.solids_tick(tick, e)
    current_tick = tick
    epoch = e
    refresh_weather()
    local gone_count = 0
    for _, s in scripted_solids do
        local steps = host.solid_steps(s.id)
        if steps == nil then
            gone_count += 1
        elseif not s._broken then
            for _ = 1, steps do
                solid_call(s, "update")
                if s._broken or not host.solid_alive(s.id) then
                    break
                end
            end
        end
    end
    if gone_count > KEPT_GONE then
        local kept, drop = 0, gone_count - KEPT_GONE
        for _, s in scripted_solids do
            if drop > 0 and not host.solid_alive(s.id) then
                drop -= 1
                s._scripted = false
            else
                kept += 1
                scripted_solids[kept] = s
            end
        end
        for j = #scripted_solids, kept + 1, -1 do
            scripted_solids[j] = nil
        end
    end
end

function api.export_solids()
    return scripted_solids
end

-- A binding a level's entry already made for the saved behaviour is kept, without a second
-- `spawn`, so that the solid's script does not run twice a step.
function api.restore_solids(saved)
    local before = {}
    for _, s in scripted_solids do
        before[s.id] = s
    end
    table.clear(scripted_solids)
    for _, e in saved do
        local s = solid_of(e.id)
        if before[e.id] == s and s._name == e.name then
            before[e.id] = nil
        else
            s._name = e.name
            s.props = {}
        end
        for key, value in e.props do
            s.props[key] = value
        end
        s._broken = e.broken
        s._scripted = true
        table.insert(scripted_solids, s)
    end
    for _, s in before do
        s._name = ""
        s._broken = false
        s._scripted = false
    end
end

-- `ibuf` holds what `api.inspect` found of one actor, using offsets seeded in `layout.inspect`.
do
    local L_I = layout.inspect
    local IHEAD, IRECORD, INAME, IVALUE = L_I.head, L_I.record, L_I.max_name, L_I.value
    local I_COUNT, I_BEHAVIOUR, I_NAME_LEN, I_NAME_TEXT = L_I.count, L_I.behaviour, L_I.name_len, L_I.name_text

    local function write_name(o, name)
        buffer.writeu32(ibuf, o + I_NAME_LEN, #name)
        buffer.fill(ibuf, o + I_NAME_TEXT, 0, INAME)
        buffer.writestring(ibuf, o + I_NAME_TEXT, name, math.min(#name, INAME))
    end

    -- For the tuning panel's inspector (SPEC 18.4): the behaviour and vars of actor `id`.
    function api.inspect(id)
        local a = actors[id]
        if a == nil or not is_alive(a) then
            buffer.writeu32(ibuf, I_COUNT, 0)
            write_name(I_BEHAVIOUR, "")
            return
        end
        local names = names_of(a)
        buffer.writeu32(ibuf, I_COUNT, var_counts[names])
        write_name(I_BEHAVIOUR, a._name)
        for key, at in names do
            local o = IHEAD + ((at - V_VALUES) / VSLOT) * IRECORD
            write_name(o, key)
            pack_var(ibuf, o + IVALUE, a.vars[key])
        end
    end
end

-- Sets var `name` of actor `id` from the inspector, as a script would, so that `vars`' guard
-- checks a name the actor has not set. The value comes as a `vbuf` type and up to three numbers.
function api.set_var(id, name, kind, x, y, z)
    local a = actors[id]
    if a == nil or not is_alive(a) then
        return
    end
    local value
    if kind == T_NUMBER then
        value = x
    elseif kind == T_BOOLEAN then
        value = x ~= 0
    elseif kind == T_VECTOR then
        value = vector.create(x, y, z)
    else
        value = wrap(x)
    end
    a.vars[name] = value
end

-- How many living actors have a behaviour.
function api.count()
    local n = 0
    for _, a in order do
        if a._hooks and is_alive(a) then
            n += 1
        end
    end
    return n
end

-- Exports the behaviour name table (1-based) and per-behaviour ordered var slot names (plus ""
-- for loose vars) for `Engine::save_world`. Never called on the hot tick/snapshot path.
function api.export_schema()
    local layouts = {}
    local function list_of(names)
        local out = {}
        for key, at in names do
            out[(at - V_VALUES) / VSLOT + 1] = key
        end
        return out
    end
    layouts[""] = list_of(loose_names)
    for _, name in behaviour_names do
        layouts[name] = list_of(var_names[name])
    end
    return behaviour_names, layouts
end

-- Ensures every saved var name has a slot in `var_names[beh]` (or `loose_names` for ""), returning
-- `(behaviour_numbers, var_offsets)` so Rust can encode `vbuf` blocks before calling `api.restore`.
function api.import_var_layouts(layouts)
    local function ensure_list(names, keys)
        for _, key in keys do
            if names[key] == nil then
                local count = var_counts[names]
                if count >= MAX_VARS then
                    error(`an actor keeps at most {MAX_VARS} vars; '{key}' is one too many`, 2)
                end
                var_counts[names] = count + 1
                names[key] = V_VALUES + count * VSLOT
            end
        end
    end
    if layouts[""] ~= nil then
        ensure_list(loose_names, layouts[""])
    end
    for name, keys in layouts do
        if name ~= "" and var_names[name] ~= nil then
            ensure_list(var_names[name], keys)
        end
    end
    local offsets = { [""] = loose_names }
    for name, tbl in var_names do
        offsets[name] = tbl
    end
    return behaviour_numbers, offsets
end

-- Globals available to every behaviour script. `length` is a local of this file, so a plain
-- `length = length` would assign the local to itself and export nothing.
_G.length = length

-- vector.create accepts two numbers and leaves z at 0, so vec2 can be the built-in itself.
vec2 = vector.create
assert(vec2(3, 4).y == 4 and vec2(3, 4).z == 0, "this Luau needs three arguments for vector.create")

function wait(ticks)
    coroutine.yield(ticks or 1)
end

function wait_until(condition)
    while not condition() do
        coroutine.yield(1)
    end
end

-- What `world.light_at` returns: a linear colour with a brightness.
local light_reading = { __index = { luma = function(c) return 0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b end } }

-- What `world.lights` passes for a light at `pos` with `opts`.
local function light_args(pos, opts)
    opts = opts or {}
    local dir = opts.dir or vec2(1, 0)
    local angle = opts.dir and (opts.angle or 0.5) or 0
    return pos.x, pos.y, opts.radius or 48, opts.color or 0xffffff, opts.intensity or 1, opts.height or 12, dir.x, dir.y, angle
end

world = {
    -- Lights placed in the world (SPEC 9.4): kept in snapshots, so a rewind puts them back,
    -- and drawn every frame until removed. opts: radius (48), color (0xRRGGBB, white),
    -- intensity (1), height (12), and for a spot dir (a vector) and angle (its half angle,
    -- in radians, 0.5). `place` returns a handle, or nil when 256 are placed; `set`, `move`
    -- and `remove` return false for a light that was removed.
    lights = {
        place = function(pos, opts) return host.light_place(light_args(pos, opts)) end,
        set = function(id, pos, opts) return host.light_set(id, light_args(pos, opts)) end,
        move = function(id, pos) return host.light_move(id, pos.x, pos.y) end,
        remove = function(id) return host.light_remove(id) end,
    },
    -- Creates an actor running `behaviour`. `sheet` defaults to the behaviour's name.
    spawn = function(behaviour, pos, sheet)
        local id = host.spawn(names[sheet or behaviour], pos.x, pos.y)
        if id == nil then
            return nil
        end
        api.attach(id, behaviour, epoch)
        return actors[id]
    end,
    nearest = function(pos, tag, radius, exclude)
        return wrap(host.nearest(pos.x, pos.y, names[tag], radius or 1e9, exclude and exclude.id))
    end,
    find = function(tag)
        local out = host.find(names[tag])
        for i, id in out do
            out[i] = wrap(id)
        end
        return out
    end,
    solid = function(pos) return host.solid(pos.x, pos.y) end,
    -- Makes a noise at a point (a vector, or x and y) (SPEC 15.4): at the end of this tick
    -- every actor with hearing that it reaches louder than its hearing and the noise floor
    -- gets heard(self, x, y, loudness) in the next. A footstep is 1, heard 64 pixels away
    -- in the open. False when 64 noises are already waiting.
    noise = function(x, y, loudness)
        if type(x) ~= "number" then
            x, y, loudness = x.x, x.y, y
        end
        return host.noise(x, y, loudness)
    end,
    -- The light at a point (a vector, or x and y), read from the game's state, so a replay
    -- reads the same (SPEC 9.4): a table of its linear r, g and b, whose luma() is its
    -- brightness, 1 for white.
    light_at = function(x, y)
        if type(x) ~= "number" then
            x, y = x.x, x.y
        end
        local r, g, b = host.light_at(x, y)
        return setmetatable({ r = r, g = g, b = b }, light_reading)
    end,
    -- Paths over the walk map (SPEC 15.6), which the game turns on in Rust with
    -- ctx.world.enable_walk_map; `kind` is a kind's place in the list it gave, 0 for the first.
    -- A cheapest path for that kind from `from` to `to` (vectors): a list of waypoints
    -- (vectors, the start left out) with `complete` (false when it is longer than 64
    -- waypoints: follow it, then find the rest), `cost` and `next`, the waypoint to head for,
    -- which `self:follow(path)` moves on. Nil when there is no way, or the walk map is off.
    path = function(kind, from, to)
        local xy, complete, cost = host.path(kind, from.x, from.y, to.x, to.y)
        if xy == nil then
            return nil
        end
        local p = { complete = complete, cost = cost, next = 1 }
        for i = 1, #xy, 2 do
            p[(i + 1) // 2] = vec2(xy[i], xy[i + 1])
        end
        return p
    end,
    -- Where an actor of the kind at `pos` heads next on its way to `target`, by a flow field
    -- kept for that target and shared by every caller: the point of its next cell, or nil
    -- when the target is more than 256 pixels away or out of reach.
    toward = function(kind, target, pos)
        local x, y = host.toward(kind, target.x, target.y, pos.x, pos.y)
        if x == nil then
            return nil
        end
        return vec2(x, y)
    end,
    -- Echoes: drives `actor` by the input of the ticks played from `from` up to `to`
    -- (time.played(); kept if the game called Input::keep_history), from the next tick on,
    -- again from the start when it ends if `loop` is true. False when that cannot be done.
    set_input = function(actor, from, to, loop) return host.set_input(actor.id, from, to, loop) end,
    -- Gives an actor driven by a track back to the live input.
    clear_input = function(actor) return host.clear_input(actor.id) end,
    -- What an actor's box touches in the terrain: liquid (the share in a liquid, 0 to 1),
    -- liquid_material (its number, or nil), burning, heat, charge, struck (the charge a
    -- discharge just gave, or 0), gas (its number, or nil) and depth (the liquid pixels up from
    -- the feet along the centre column, as far as Contact::MAX_DEPTH, 0 out of liquid).
    contact = function(a)
        local p, hw, h = a.pos, a.half_width, a.height
        local liquid, liquid_material, burning, heat, charge, struck, gas, depth = host.contact(p.x - hw, p.y - h, p.x + hw, p.y)
        return { liquid = liquid, liquid_material = liquid_material, burning = burning, heat = heat, charge = charge, struck = struck, gas = gas, depth = depth }
    end,
    -- Digs a round hole in the destructible terrain and returns how many pixels it removed.
    -- With `debris` (a particle kind), each removed pixel flies off as a particle.
    carve = function(pos, radius, debris) return host.carve(pos.x, pos.y, radius, debris) end,
    -- Emits a decaying Wave Impulse into the Terrain Liquid Wave Field at a point (a vector,
    -- or x and y) with initial displacement `strength` (virtual pixels) and horizontal reach
    -- `radius` (24 if left out).
    wave = function(x, y, strength, radius)
        if type(x) ~= "number" then
            x, y, strength, radius = x.x, x.y, y, strength
        end
        host.wave(x, y, strength, radius or 24)
    end,
    -- Sets light to what burns in a disc of the destructible terrain (wood, grass, oil,
    -- powder) and returns how many pixels caught (0 if the game has no terrain).
    ignite = function(pos, radius) return host.ignite(pos.x, pos.y, radius or 3) end,
    -- Sets an actor alight for at least `ticks` ticks (240 if left out); false for one
    -- with flammability 0. And puts one out; false if it was not burning.
    ignite_actor = function(a, ticks) return host.ignite_actor(a.id, ticks or 240) end,
    extinguish_actor = function(a) return host.extinguish_actor(a.id) end,
    -- Runs `hook` on every actor whose behaviour defines it, with up to four arguments
    -- (numbers, vectors, actors), at the start of the next tick. Returns false when too
    -- many broadcasts are already waiting.
    broadcast = function(hook, ...)
        if select("#", ...) > 4 then
            error("a broadcast carries at most 4 arguments", 2)
        end
        local a, b, c, d = ...
        local k1, x1, y1 = encode(a)
        local k2, x2, y2 = encode(b)
        local k3, x3, y3 = encode(c)
        local k4, x4, y4 = encode(d)
        return host.broadcast(names[hook], k1, x1, y1, k2, x2, y2, k3, x3, y3, k4, x4, y4)
    end,
}

-- Moving Solids (SPEC 15.3). `add` makes a box and returns the solid, or nil and the reason
-- when there is no room. pos and size are vectors, in whole pixels (rounded). opts: `layer`,
-- `color` (0xRRGGBB), `vel` (a vector), `behaviour` (the name of a loaded script whose hooks
-- `spawn(self)`, `update(self)` once for each step it takes in a tick, `crush(self, actor,
-- dir, against)` run on it) and `props` (the table the script reads as `self.props`). `get`
-- gives the solid a number `solid.id` named, nil if it is gone.
solids = {
    add = function(pos, size, opts)
        local id, why = host.solid_add(pos.x, pos.y, size.x, size.y)
        if id == nil then
            return nil, why
        end
        local s = solid_of(id)
        if opts ~= nil then
            if opts.layer ~= nil then s.layer = opts.layer end
            if opts.color ~= nil then s.color = opts.color end
            if opts.vel ~= nil then s.vel = opts.vel end
            if opts.behaviour ~= nil then
                api.attach_solid(id, opts.behaviour, opts.props or {}, epoch)
            end
        end
        return s
    end,
    get = function(id)
        if type(id) ~= "number" or not host.solid_alive(id) then
            return nil
        end
        return solid_of(id)
    end,
}

-- The weather (SPEC.md 15.5), read only: its readings (`weather_data`), and two questions
-- about a point, which call into Rust. While the weather is off every number is 0 and the
-- state is "clear".
-- Whether a point is open to the sky: above the first solid pixel of its column.
weather_data.exposed = function(pos) return host.exposed(pos.x, pos.y) end
-- The wind with its gusts at a point, what wind-driven particles feel there.
weather_data.wind_at = function(pos)
    local x, y = host.wind_at(pos.x)
    return vec2(x, y)
end
weather = setmetatable({}, {
    __index = weather_data,
    __newindex = function() error("weather is read-only", 2) end,
    __metatable = false,
})

-- A name is an action the game bound (`ctx.input.bind` in Rust), or else a key.
input = {
    down = function(name) return host.key_down(names[name]) end,
    pressed = function(name) return host.key_pressed(names[name]) end,
    released = function(name) return host.key_released(names[name]) end,
    -- axis("move"): a bound axis, from -1 to 1. axis("a", "d"): -1, 0 or 1 from two keys or actions.
    axis = function(negative, positive)
        if positive == nil then
            return host.action_value(names[negative])
        end
        return (host.key_down(names[positive]) and 1 or 0) - (host.key_down(names[negative]) and 1 or 0)
    end,
}

fx = {
    -- The last argument of shockwave, flash, shake, ripple, haze and trail is an optional table:
    -- `{ after = n }` starts the effect n ticks from now.
    shockwave = function(pos, radius, strength, ticks, opts) host.shockwave(pos.x, pos.y, radius, strength or 5, ticks or 20, opts and opts.after or 0) end,
    flash = function(pos, radius, color, intensity, ticks, opts) host.flash(pos.x, pos.y, radius, color or 0xffffff, intensity or 3, ticks or 15, opts and opts.after or 0) end,
    shake = function(amplitude, ticks, opts) host.shake(amplitude, ticks or 12, opts and opts.after or 0) end,
    -- A ring that spreads from `pos` to `radius` pixels as its push dies away.
    ripple = function(pos, radius, strength, ticks, opts) host.ripple(pos.x, pos.y, radius, strength or 3, ticks or 30, opts and opts.after or 0) end,
    -- Heat haze inside the first frame of the sprite sheet `sheet`, drawn at `pos`, steady for `ticks`.
    haze = function(sheet, pos, strength, ticks, opts) host.haze(names[sheet], pos.x, pos.y, strength or 2, ticks or 60, opts and opts.after or 0) end,
    -- The first frame of the sprite sheet `sheet` moving from `from` to `to`, leaving a trail
    -- while `trail_ticks` is set. opts: amount (how solid the trail starts, 1), layer (0; the
    -- trail shows only over layers behind it), after.
    trail = function(sheet, from, to, ticks, opts)
        host.trail(names[sheet], from.x, from.y, to.x, to.y, ticks or 20, opts and opts.amount or 1, opts and opts.layer or 0, opts and opts.after or 0)
    end,
    hitstop = host.hitstop,
    -- One heavy hit: shockwave, flash, camera shake and hit-stop together.
    -- opts: radius, strength, color (0xRRGGBB), intensity, shake, hitstop, ticks, and
    -- shatter (an actor to break into pieces, away from `pos`; the other fields of
    -- actor:shatter can be given here too). Returns the number of pieces, or 0.
    impact = function(pos, opts)
        opts = opts or {}
        host.impact(pos.x, pos.y, opts.radius or 48, opts.strength or 5, opts.color or 0xfff0c8, opts.intensity or 4, opts.shake or 3, opts.hitstop or 3, opts.ticks or 24)
        local target = opts.shatter
        if target == nil then
            return 0
        end
        return target:shatter({ impulse = opts.impulse, from = opts.from or pos, dir = opts.dir, speed = opts.speed, row_delay = opts.row_delay, kind = opts.kind, life = opts.life })
    end,
    -- opts: count, speed, color (0xRRGGBB), kind (particle kind), life (ticks)
    burst = function(pos, opts)
        opts = opts or {}
        host.burst(pos.x, pos.y, opts.count or 20, opts.speed or 2, opts.color or 0xffffff, opts.kind or 0, opts.life or 60)
    end,
}

-- Tick-queued pixel-perfect world primitives: stored in `FxPool` on game time,
-- snapshotted and hashed with the simulation. Passing `nil` for `opts` avoids any table allocation.
local function draw_prim(kind, ax, ay, bx, by, opts)
    if opts == nil then
        return host.draw_prim(kind, ax, ay, bx, by, 1, 0xffffff, 128, 0, 0, 1, false, false, 1)
    end
    return host.draw_prim(
        kind,
        ax,
        ay,
        bx,
        by,
        opts.width or 1,
        opts.color or 0xffffff,
        opts.layer or 128,
        opts.emissive or 0,
        opts.gloss or 0,
        opts.opacity or 1,
        opts.unlit == true,
        opts.casts_shadow == true,
        opts.ticks or 1
    )
end

draw = {
    -- opts: color (0xffffff), width (1), layer (128), emissive (0), gloss (0), opacity (1),
    -- unlit (false), casts_shadow (false), ticks (1).
    line = function(a, b, opts) return draw_prim(0, a.x, a.y, b.x, b.y, opts) end,
    circle = function(pos, r, opts) return draw_prim(1, pos.x, pos.y, r, 0, opts) end,
    ring = function(pos, r, thick, opts) return draw_prim(2, pos.x, pos.y, r, thick, opts) end,
    rect = function(pos, size, opts) return draw_prim(3, pos.x, pos.y, size.x, size.y, opts) end,
}

material = {
    load = function(path) return host.material_load(names[path]) end,
    wgsl = function(name, source) return host.material_wgsl(names[name], names[source]) end,
    set = function(slot, offset, ...)
        local n = select("#", ...)
        if n <= 8 then
            return host.material_set(slot, offset, n, ...)
        end
        for i = 0, n - 1, 8 do
            host.material_test(slot, offset + i, math.min(8, n - i), select(i + 1, ...))
        end
        for i = 0, n - 1, 8 do
            host.material_set(slot, offset + i, math.min(8, n - i), select(i + 1, ...))
        end
    end,
}

-- The options of `audio.play` and `audio.music` as the host takes them. A sound loops if
-- `loop` is true or a loop point is given; loop points are in frames of the sound.
local function how(name, opts, looped, fade)
    local loops = looped or opts.loop or opts.loop_start ~= nil or opts.loop_end ~= nil
    return name, opts.volume or 1, opts.pan or 0, opts.pitch or 1, loops, opts.loop_start or 0, opts.loop_end or -1, fade
end

audio = {
    -- Plays a sound the game gave a name to (`ctx.audio.add` in Rust) and returns a handle.
    -- opts: volume (1), pan (-1 left to 1 right, 0), pitch (1), loop (false),
    -- loop_start and loop_end (the part that repeats, in frames), fade (seconds to fade in, 0),
    -- bus ("effects", "music" or "interface"), at (a place in the world: the sound is then
    -- quieter with distance, to the side it comes from, and muffled by walls),
    -- reverb (-1 to 1, 0: more or less of the sound goes into the reverb than its bus sends).
    play = function(name, opts)
        opts = opts or {}
        local name, volume, pan, pitch, loops, loop_start, loop_end, fade = how(name, opts, false, opts.fade or 0)
        local at = opts.at
        return host.play_sound(names[name], volume, pan, pitch, loops, loop_start, loop_end, fade, names[opts.bus or "effects"], at ~= nil, if at then at.x else 0, if at then at.y else 0, opts.reverb or 0)
    end,
    -- Moves a sound that was played at a place.
    move = function(handle, pos) host.move_sound(handle, pos.x, pos.y) end,
    -- The reverb, the sound of a room: how much of it is heard, from 0 to 1, and the
    -- seconds a sound takes to die away in it (1 if left out). 0 turns it off.
    reverb = host.set_reverb,
    -- Where the world is heard from: sounds with a place are heard from here.
    listener = function(pos) host.set_listener(pos.x, pos.y) end,
    -- Stops a sound by its handle: with a short fade, or over `fade` seconds if given.
    -- A sound that has ended is ignored.
    stop = host.stop_sound,
    -- Plays a named sound as music: looping, on the music bus, in place of the music that
    -- was playing. opts: fade (seconds over which the old piece fades out and the new one
    -- in, 0), volume, pitch, loop_start and loop_end. Returns a handle.
    music = function(name, opts)
        opts = opts or {}
        local name, volume, pan, pitch, loops, loop_start, loop_end = how(name, opts, true, 0)
        return host.play_music(names[name], volume, pan, pitch, loops, loop_start, loop_end, 0, opts.fade or 0)
    end,
    -- `audio.music` with an equal-power cross-fade over `seconds`: the old piece falls as a
    -- cosine and the new one rises as a sine, so two unlike pieces keep their loudness.
    -- Two copies of one sound in step swell by 3 dB; use `audio.music` for those. opts as for
    -- `audio.music`, without `fade`. Returns a handle.
    cross_fade = function(name, seconds, opts)
        if type(seconds) ~= "number" then error("audio.cross_fade(name, seconds) needs 'seconds', the length of the fade", 2) end
        opts = opts or {}
        local name, volume, pan, pitch, loops, loop_start, loop_end = how(name, opts, true, 0)
        return host.cross_fade_music(names[name], volume, pan, pitch, loops, loop_start, loop_end, 0, seconds)
    end,
    -- Stops the music, over `fade` seconds if given.
    stop_music = host.stop_music,
    -- The volume of a bus: "music", "effects", "interface", or "master" for everything.
    volume = function(bus, volume) host.sound_volume(names[bus], volume) end,
    -- The engine's made material sounds (fire, water, acid, lava, landing, a splash...): `true`
    -- gives every kind that has no sound the engine's, `false` takes those away and leaves
    -- the ones the game or a script set.
    materials = function(on) host.material_made(on ~= false) end,
    -- Sets the sound a kind of material event makes, by the name of a sound the game gave:
    -- "caught_fire", "burning", "flowed", "landed", "boiled", "froze", "dissolved", "blast" or
    -- "splash". opts: material (a name, as `Terrain::material_named` knows it: the sound is
    -- then only for groups that were mostly that material, and for "splash" only for that
    -- liquid), volume, full, least, gap (the engine's numbers for the kind if left out; for
    -- "splash" full and least are speeds). A nil name takes the sound away.
    material_sound = function(kind, name, opts)
        opts = opts or {}
        host.material_sound(names[kind], names[opts.material or ""], name ~= nil, names[name or ""], opts.volume or -1, opts.full or -1, opts.least or -1, opts.gap or -1)
    end,
    -- Plays once, at a place, the sound a kind (and opts.material) has, at opts.volume (1)
    -- times its own. Returns a handle, or nil when the kind has no sound, no voice is free or
    -- no sound device is open.
    play_material = function(kind, pos, opts)
        opts = opts or {}
        return host.play_material(names[kind], names[opts.material or ""], pos.x, pos.y, opts.volume or 1)
    end,
    -- Pauses a sound by its handle, or a bus by its name ("music", "effects", "interface",
    -- or "master" for everything). It fades out in a few milliseconds and holds its place;
    -- `resume` fades it back in from there. A sound played on a paused bus waits.
    pause = function(what)
        if type(what) == "string" then host.pause_bus(names[what], true) else host.pause_sound(what, true) end
    end,
    resume = function(what)
        if type(what) == "string" then host.pause_bus(names[what], false) else host.pause_sound(what, false) end
    end,
}

-- The game's tuned values (SPEC 18.4): the first call registers `name` with its default
-- (and for a number its range, lo to hi); after that it returns the value set in the tuning
-- panel. A colour is 0xRRGGBB.
function tune(name, default, lo, hi)
    local v = tuned_numbers[name]
    if v == nil then
        v = ask_tuned(tuned_numbers, host.tune, name, default, lo, hi)
    end
    return v
end

function tune_bool(name, default)
    local v = tuned_switches[name]
    if v == nil then
        v = ask_tuned(tuned_switches, host.tune_bool, name, default)
    end
    return v
end

function tune_color(name, default)
    local v = tuned_colors[name]
    if v == nil then
        v = ask_tuned(tuned_colors, host.tune_color, name, default)
    end
    return v
end

rng = {
    range = function(lo, hi) return lo + (hi - lo) * host.rand() end,
    chance = function(p) return host.rand() < p end,
}

time = {
    tick = function() return current_tick end,
    -- Slow motion: 1 is normal, 0.5 runs half as many ticks per second.
    scale = host.time_scale,
    set_scale = host.set_time_scale,
    -- Turns the world back this many ticks after this tick, if the game called
    -- Engine::keep_rewind; rewind_range says how far back it can go.
    rewind = host.rewind,
    rewind_range = host.rewind_range,
    -- Ticks played, which a rewind does not turn back: what world.set_input counts in.
    played = host.played,
    -- The ticks played whose input is kept for world.set_input, as two numbers: from, to.
    history_range = host.history_range,
    -- Holds time going back from the next tick on, set_rewind_speed snapshots a tick
    -- (1 to 4). No behaviour runs while it does: the game's Rust while_rewinding hook
    -- turns it off.
    rewinding = host.rewinding,
    set_rewind_speed = host.set_rewind_speed,
    -- Time bubbles: where time runs at another rate, 0 (still) to 4. An actor inside
    -- one moves and runs its update and run hooks once for each whole step its time
    -- gathers; particles slow or speed with it. Where bubbles overlap, rates multiply.
    -- Up to 16; each returns false past that.
    bubble = function(id, center, radius, rate)
        return host.bubble(id, center.x, center.y, radius, rate)
    end,
    bubble_rect = function(id, a, b, rate)
        return host.bubble_rect(id, a.x, a.y, b.x, b.y, rate)
    end,
    pop_bubble = host.pop_bubble,
    rate_at = function(pos) return host.rate_at(pos.x, pos.y) end,
}

-- Tweens (SPEC 10.1, 14.3). Ask with a count of the actor's own ticks kept in `self.vars`:
-- `time.tick()` runs on through a held world and at the world's rate in a time bubble.
local tween_at = host.tween_at

ease = table.freeze({
    linear = 0, in_quad = 1, out_quad = 2, in_out_quad = 3,
    in_cubic = 4, out_cubic = 5, in_out_cubic = 6, out_back = 7,
    -- A curve that jumps in n equal steps, n a whole number from 0 to 255.
    steps = function(n)
        if type(n) ~= "number" or n ~= math.floor(n) or n < 0 or n > 255 then
            error("ease.steps takes a whole number from 0 to 255", 2)
        end
        return 100 + n
    end,
})

local Tween = {}
Tween.__index = Tween

-- Its value `age` ticks after the start: `from` before it, `to` from `ticks` on (up to the
-- f32 rounding of `from + (to - from) * 1`). `age` may have a fraction.
function Tween:at(age)
    return tween_at(self.from, self.to, self.ticks, self.ease, age)
end

-- Has it reached its end `age` ticks after the start?
function Tween:done(age)
    return age >= self.ticks
end
table.freeze(Tween)

tween = table.freeze({
    -- A tween from `from` to `to` over `ticks` ticks along `ease` (default `ease.linear`);
    -- `from` and `to` are both numbers or both vectors.
    new = function(from, to, ticks, ...)
        local kind = type(from)
        if (kind ~= "number" and kind ~= "vector") or type(to) ~= kind then
            error("a tween moves between two numbers or two vectors", 2)
        end
        if type(ticks) ~= "number" or ticks ~= math.floor(ticks) or ticks < 0 or ticks > 4294967295 then
            error("a tween lasts a whole number of ticks, from 0 to 4294967295", 2)
        end
        local curve = if select("#", ...) == 0 then 0 else (...)
        if type(curve) ~= "number" or curve ~= math.floor(curve) or not (curve >= 0 and curve <= 7 or curve >= 100 and curve <= 355) then
            error("a tween's ease is one of ease.linear and the rest, or ease.steps(n)", 2)
        end
        return setmetatable({ from = from, to = to, ticks = ticks, ease = curve }, Tween)
    end,
})

-- Lua's own generator would break replays; route it through the engine's.
math.random = function(a, b)
    local r = host.rand()
    if a == nil then
        return r
    end
    if b == nil then
        return 1 + math.floor(r * a)
    end
    return a + math.floor(r * (b - a + 1))
end

return api
