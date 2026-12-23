local B = {}

function B.spawn(self)
    self.gravity = 0
    self.collides = false
    local slot, why = material.load("assets/shaders/lua_pulse.wgsl")
    if not slot then
        error(why)
    end
    self.vars.slot = slot
    self.material = slot
end

function B.update(self)
    local k = 0.5 + 0.5 * math.sin(time.tick() * 0.1)
    material.set(self.vars.slot, 0, 1.0, 0.35, 0.1, k, 0.4 + 0.6 * k)
end

return B
