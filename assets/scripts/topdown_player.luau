-- The player of a level seen from above (the map property `view` is `top`): walk in eight
-- directions, and shock nearby enemies. The "move" and "move_y" axes and the "shock" button
-- are bound in examples/topdown. Nothing pulls the player south in this view, so it only
-- moves as it is told.
local Player = {}

local SPEED = 1.3

function Player.spawn(self)
    self:tag("player")
    self.half_width = 3
    -- Seen from above the height is how deep the footprint is, not how tall the picture.
    self.height = 4
    self.vars.hp = 5
    self:light(84, 0xf9c87a, 1.2)
end

function Player.update(self)
    local x, y = input.axis("move"), input.axis("move_y")
    local length = math.sqrt(x * x + y * y)
    if length > 1 then
        x, y = x / length, y / length
    end
    self.vel = vec2(x * SPEED, y * SPEED)
    if x ~= 0 or y ~= 0 then
        if x ~= 0 then
            self.flip = x < 0
        end
        self:play("walk")
    else
        self:play("idle")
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

return Player
