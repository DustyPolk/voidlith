local Crusher = {}

function Crusher.update(self)
    local drop, period = self.props.drop or 20, self.props.period or 120
    local t = time.tick() % period
    local v = 0
    if t < 20 then
        v = drop / 20
    elseif t >= 60 and t < 100 then
        v = -drop / 40
    end
    self.vel = vec2(0, v)
end

function Crusher.crush(self, actor, dir, against)
    fx.shake(2, 6)
end

return Crusher
