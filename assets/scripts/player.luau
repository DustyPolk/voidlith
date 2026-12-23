-- The player: walk, jump, and shock nearby enemies. The keys and pad buttons for "move",
-- "jump" and "shock" are bound in examples/scripted.rs.
local Player = {}

function Player.spawn(self)
    self:tag("player")
    self.half_width = 3
    self.height = 11
    self.vars.hp = 5
    self:light(84, 0xf9c87a, 1.2)
end

function Player.update(self)
    local move = input.axis("move")
    local v = self.vel
    self.vel = vec2(v.x + (move * 1.3 - v.x) * 0.3, v.y)
    if move ~= 0 then
        self.flip = move < 0
        self:play("walk")
    else
        self:play("idle")
    end
    if input.pressed("jump") and self.on_ground then
        self.vel = vec2(self.vel.x, -3.6)
    end
    if input.pressed("shock") then
        fx.shockwave(self.center, 44, 4, 16)
        fx.burst(self.center, { count = 30, speed = 2.5, color = 0xfdf07a, kind = 1, life = 30 })
        for _, enemy in world.find("enemy") do
            if self:distance(enemy) < 38 then
                enemy:send("hit", self, 2)
            end
        end
    end
end

-- Called by enemies that touch us.
function Player.hurt(self, from)
    if self.flash > 0 then
        return -- still flashing from the last hit
    end
    self.vars.hp -= 1
    self.flash = 1
    local away = if self.pos.x < from.pos.x then -1 else 1
    self.vel = vec2(away * 2.5, -2.5)
    fx.shake(3, 10)
    fx.hitstop(2)
end

function Player.crushed(self, solid, dir, against)
    if self.flash > 0 then
        return
    end
    self.vars.hp -= 1
    self.flash = 1
    local away = if self.pos.x < solid.pos.x + solid.size.x / 2 then -1 else 1
    self.vel = vec2(away * 2.5, -1)
    fx.shake(3, 10)
end

return Player
