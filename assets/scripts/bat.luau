-- A bat: drifts around its roost and swoops at the player. Three blows of the pick break
-- it, or two of the sword. It burns: on fire it flits about at random and loses a point
-- of health every 40 ticks.
local Bat = {}

-- How far it sees the player, and how fast it swoops.
local SIGHT = 110
local SWOOP = 2.3
-- Ticks of fire for each point of health it loses.
local BURN_EVERY = 40

function Bat.spawn(self)
    self:tag("enemy")
    self.half_width = 5
    self.height = 7
    self.gravity = 0
    self.collides = false
    self.vars.home = self.pos
    self.vars.hp = 3
    self:play("fly")
    self:light(26, 0xe08ad8, 0.7)
    self.flammability = 0.8
end

local function die(self)
    fx.burst(self.center, { count = 25, speed = 2, color = 0x9b4bb0, kind = 0, life = 90 })
    self:despawn()
end

function Bat.run(self)
    local home = self.vars.home
    while true do
        -- On fire it flits about where it is, fast, until it goes out or burns away.
        while self.burning do
            self:move_to(self.pos + vec2(rng.range(-24, 24), rng.range(-14, 10)), 2.2)
        end
        self:move_to(home + vec2(rng.range(-40, 40), rng.range(-10, 14)), 0.8)
        wait(12)
        local player = world.nearest(self.pos, "player", SIGHT)
        if player then
            self:move_to(player.center, SWOOP)
            if self:overlaps(player) then
                player:send("hurt", self)
            end
            self:move_to(home, 1.2)
        end
    end
end

function Bat.update(self)
    if self.vel.x ~= 0 then
        self.flip = self.vel.x < 0
    end
    if self.burning and self.burned > 0 and self.burned % BURN_EVERY == 0 then
        self.vars.hp -= 1
        self.flash = 1
        if self.vars.hp <= 0 then
            die(self)
        end
    end
end

function Bat.hit(self, from, damage)
    self.vars.hp -= damage or 1
    self.flash = 1
    if self.vars.hp > 0 then
        fx.burst(self.center, { count = 6, speed = 1.5, color = 0x9b4bb0, kind = 0, life = 40 })
        return
    end
    die(self)
end

return Bat
