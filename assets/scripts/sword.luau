-- The hero's sword: held at the hero's hand, on the side it faces, and swung when the hero
-- sends "swing". What the blow hits is the hero's business; the sword is how it looks.
local Sword = {}

-- Ticks the swing is shown: its three frames last 50, 50 and 100 ms.
local SWING_TICKS = 12

function Sword.spawn(self)
    self.gravity = 0
    self.collides = false
    self.ignores_liquid = true
    self.layer = 101
    self.vars.swing = 0
    self:play("rest")
end

function Sword.update(self)
    local owner = self.vars.owner
    if owner == nil then
        return
    elseif not owner:alive() then
        self:despawn()
        return
    end
    -- At the hand, a little ahead of the body and half way up it, where the hero will be
    -- once this tick's movement is done.
    local dir = if owner.flip then -1 else 1
    self.flip = owner.flip
    self.pos = owner.pos + owner.vel + vec2(dir * 3, -5)
    self.vel = vec2(0, 0)
    self.visible = owner.visible
    if self.vars.swing > 0 then
        self.vars.swing -= 1
        if self.vars.swing == 0 then
            self:play("rest")
        end
    end
end

function Sword.swing(self)
    self.vars.swing = SWING_TICKS
    self:play("swing")
end

return Sword
