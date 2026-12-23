-- The hoppers of the showcase's seventh room (examples/showcase.rs). Run the showcase as a
-- development build (`cargo run --example showcase`) and save this file while it runs: the
-- hoppers change at once, without a restart. Try HOP = -3.5, or SPEED = 1.5.

-- How fast a hopper goes along, in pixels a tick.
local SPEED = 0.5
-- How hard it pushes off the ground: negative is up.
local HOP = -2.0
-- How far from where it started it goes before it turns.
local RANGE = 12

return {
    spawn = function(self)
        self.vars.dir = 1
        self.vars.home = self.pos.x
    end,
    update = function(self)
        local v = self.vars
        if self.pos.x > v.home + RANGE then
            v.dir = -1
        elseif self.pos.x < v.home - RANGE then
            v.dir = 1
        end
        local fall = self.vel.y
        if self.on_ground then
            fall = HOP
        end
        self.vel = vec2(v.dir * SPEED, fall)
        self.flip = v.dir < 0
    end,
}
