-- Slides 200 pixels along x in 60 ticks. The tween has no clock, so the ticks the slide has
-- run are kept in `self.vars`, which a rewind restores.
local Tweener = {}

local SLIDE = tween.new(0, 200, 60, ease.out_cubic)

function Tweener.spawn(self)
    self.gravity = 0
    self.collides = false
    self.vars.home = self.pos
    self.vars.age = 0
end

function Tweener.update(self)
    local age = self.vars.age
    self.pos = self.vars.home + vec2(SLIDE:at(age), 0)
    self.vars.age = age + 1
end

return Tweener
