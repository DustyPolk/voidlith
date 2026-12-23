-- A slime: hops around, and once it has seen the player it hops at it, further and more
-- often. Four blows of the pick break it, or two of the sword. It burns: on fire it hops
-- about wildly and loses a point of health every 40 ticks, and the engine spreads its fire
-- to the grass and to other enemies it touches.
local Slime = {}

-- How far it sees the player, and how it hops: idle, and when it has seen the player.
local SIGHT = 140
local IDLE = { wait_min = 40, wait_max = 90, speed = 1.1, jump = 2.6 }
local HUNT = { wait_min = 22, wait_max = 44, speed = 1.7, jump = 3.0 }
local PANIC = { wait_min = 6, wait_max = 14, speed = 2.0, jump = 2.4 }
-- Ticks of fire for each point of health it loses.
local BURN_EVERY = 40

function Slime.spawn(self)
    self:tag("enemy")
    self.half_width = 4
    self.height = 6
    self.vars.hp = 4
    self.vars.dir = 1
    self.flammability = 0.6
end

-- Out of health: one call for the whole death, a shockwave, a green flash, a shake, a
-- moment of hit-stop, and the slime broken into its own pixels, thrown away from `from`.
local function die(self, from)
    fx.impact(self.center, {
        shatter = self, from = from, speed = 2.2, life = 120,
        radius = 28, strength = 3, color = 0x9bd14f, intensity = 2, shake = 2, hitstop = 2, ticks = 16,
    })
    self:despawn()
end

-- The hop pattern runs as a coroutine: wait, pick a direction, jump, repeat.
function Slime.run(self)
    while true do
        local hop = if self.burning then PANIC elseif world.nearest(self.pos, "player", SIGHT) then HUNT else IDLE
        wait(rng.range(hop.wait_min, hop.wait_max))
        local dir = self.vars.dir
        local player = world.nearest(self.pos, "player", SIGHT)
        hop = if self.burning then PANIC elseif player then HUNT else IDLE
        if self.burning then
            dir = if rng.chance(0.5) then -1 else 1
        elseif player then
            dir = if player.pos.x < self.pos.x then -1 else 1
        elseif rng.chance(0.3) then
            dir = -dir
        end
        self.vars.dir = dir
        self.flip = dir < 0
        if self.on_ground then
            self.vel = vec2(dir * hop.speed, -hop.jump)
        end
    end
end

function Slime.update(self)
    if self.on_ground then
        self.vel = vec2(self.vel.x * 0.8, self.vel.y)
    end
    local player = world.nearest(self.pos, "player", 16)
    if player and self:overlaps(player) then
        player:send("hurt", self)
    end
    if self.burning and self.burned > 0 and self.burned % BURN_EVERY == 0 then
        self.vars.hp -= 1
        self.flash = 1
        if self.vars.hp <= 0 then
            die(self, self.center + vec2(0, 4))
        end
    end
end

function Slime.hit(self, from, damage)
    self.vars.hp -= damage or 1
    self.flash = 1
    local away = if self.pos.x < from.pos.x then -1 else 1
    self.vel = vec2(away * 2, -2)
    if self.vars.hp <= 0 then
        die(self, from.center)
    end
end

return Slime
