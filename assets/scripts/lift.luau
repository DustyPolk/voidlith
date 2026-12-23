-- No state of its own: the velocity is a function of the tick, so a rewind keeps the lift in step.
local Lift = {}

function Lift.update(self)
    local travel, move, wait = self.props.travel or 12, self.props.move or 48, self.props.wait or 72
    local t = time.tick() % (2 * (move + wait))
    local speed = travel / move
    local v = 0
    if t < move then
        v = -speed
    elseif t >= move + wait and t < 2 * move + wait then
        v = speed
    end
    self.vel = vec2(0, v)
end

return Lift
