-- The warden of the last room: a golem of crystal. It sleeps until the hero comes near.
-- Then it leaps at the hero, each leap ending in a slam that knocks down whoever stands
-- close, and after the last leap of a round it is out of breath and stands still. That is
-- the time to strike. A blow of the pick takes one of its twenty health, a blow of the
-- sword two. At half health it is enraged: it roars and glows like an ember, gathers itself
-- faster, leaps four times a round and further, its slams reach further and throw shards,
-- and it rests for less. Broken, its door opens.
local Boss = {}

local HP = 20
-- How it fights, calm and enraged.
local CALM = { gather = 26, leaps = 3, speed = 1.5, reach = 34, rest = 100, color = 0x6fc3f0 }
local ENRAGED = { gather = 16, leaps = 4, speed = 2.1, reach = 50, rest = 60, color = 0xf07b23 }

local function phase(self)
    return if self.vars.hp > HP / 2 then CALM else ENRAGED
end

function Boss.spawn(self)
    self:tag("enemy")
    self:tag("boss")
    self.half_width = 8
    self.height = 15
    self.vars.hp = HP
    self.vars.tired = false
    self:light(70, CALM.color, 1.0)
end

-- The pattern is one coroutine: it reads from top to bottom as the fight goes.
function Boss.run(self)
    wait_until(function() return world.nearest(self.pos, "player", 150) ~= nil end)
    while true do
        local fight = phase(self)
        for leap = 1, fight.leaps do
            -- It gathers itself, and shows it: a flash before every leap.
            self.flash = 0.7
            wait(fight.gather)
            local player = world.nearest(self.pos, "player", 400)
            local dir = if player and player.pos.x < self.pos.x then -1 else 1
            self.flip = dir < 0
            self.vel = vec2(dir * fight.speed, -3.2)
            wait(6)
            wait_until(function() return self.on_ground end)
            self.vel = vec2(0, 0)
            -- The slam: one call for the ring, the flash and the shake.
            fx.impact(self.pos, { radius = fight.reach, strength = 4, color = fight.color, intensity = 2, shake = 3, hitstop = 0, ticks = 18 })
            if fight == ENRAGED then
                fx.burst(self.pos - vec2(0, 2), { count = 14, speed = 2.4, color = 0xb5ecf7, kind = 0, life = 50 })
            end
            audio.play("slam")
            local near = world.nearest(self.pos, "player", fight.reach)
            if near and near.on_ground then
                near:send("hurt", self)
            end
        end
        -- Out of breath, until its rest is over or it is enraged.
        self.vars.tired = true
        local rested = time.tick() + fight.rest
        wait_until(function() return time.tick() >= rested or phase(self) ~= fight end)
        self.vars.tired = false
    end
end

function Boss.update(self)
    if self.on_ground then
        self.vel = vec2(self.vel.x * 0.8, self.vel.y)
    end
    local player = world.nearest(self.pos, "player", 24)
    if player and self:overlaps(player) then
        player:send("hurt", self)
    end
end

function Boss.hit(self, from, damage)
    local before = phase(self)
    self.vars.hp -= damage or 1
    self.flash = 1
    local fight = phase(self)
    -- Its light goes down with its health, and turns to an ember's when it is enraged.
    self:light(30 + self.vars.hp * 2, fight.color, if fight == ENRAGED then 1.4 else 1.0)
    if fight ~= before and self.vars.hp > 0 then
        fx.impact(self.center, { radius = 60, strength = 5, color = ENRAGED.color, intensity = 2.5, shake = 4, hitstop = 4, ticks = 24 })
        audio.play("roar")
    end
    if self.vars.tired then
        local away = if self.pos.x < from.pos.x then -1 else 1
        self.vel = vec2(away * 1.2, -1.2)
    end
    if self.vars.hp <= 0 then
        -- Broken: its own pixels fly, and the whole room feels it.
        fx.impact(self.center, {
            shatter = self, from = from.center, speed = 2.6, life = 160,
            radius = 48, strength = 5, color = 0x6fc3f0, intensity = 3, shake = 4, hitstop = 6, ticks = 26,
        })
        self:despawn()
    end
end

return Boss
