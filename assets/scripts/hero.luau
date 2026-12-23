-- The hero of the reference game: walk, jump, swing a pick that digs through rubble and
-- hurts enemies, and swing a sword that hurts them twice as much and digs nothing. It asks
-- for actions by name ("move", "jump", "dig", "attack"); which keys those are is decided
-- where the game binds them, in examples/game.rs.
local Hero = {}

-- What a blow of each costs an enemy in health.
local PICK_DAMAGE = 1
local SWORD_DAMAGE = 2

function Hero.spawn(self)
    self:tag("player")
    self.half_width = 3
    self.height = 11
    self.health = 5
    self.vars.start = self.pos
    self.vars.cooldown = 0
    self:light(84, 0xf9c87a, 1.2)
end

function Hero.update(self)
    local move = input.axis("move")
    -- The panel's numbers (F3): the first call registers each with its default and range.
    local speed, jump = tune('hero.speed', 1.3, 0.3, 3), tune('hero.jump', 3.6, 1, 8)
    local v = self.vel
    self.vel = vec2(v.x + (move * speed - v.x) * 0.3, v.y)
    if move ~= 0 then
        self.flip = move < 0
        self:play("walk")
    else
        self:play("idle")
    end
    if input.pressed("jump") and self.on_ground then
        self.vel = vec2(self.vel.x, -jump)
        audio.play("jump", { volume = 0.6 })
    end

    -- The sword is an actor of its own that follows the hero. It is made on the first tick,
    -- and again if it is ever gone.
    local sword = self.vars.sword
    if sword == nil or not sword:alive() then
        sword = world.spawn("sword", self.pos)
        sword.vars.owner = self
        self.vars.sword = sword
    end
    -- One swing at a time, of the sword or the pick: they share the time to recover.
    self.vars.cooldown = math.max(self.vars.cooldown - 1, 0)
    if input.pressed("attack") and self.vars.cooldown == 0 then
        self.vars.cooldown = 18
        sword:send("swing")
        audio.play("slash", { volume = 0.7 })
        -- The blade sweeps the space just ahead of the hero, from overhead to the ground.
        local dir = if self.flip then -1 else 1
        local at = self.center + vec2(dir * 9, -1)
        local struck = false
        for _, enemy in world.find("enemy") do
            if length(enemy.center - at) < 16 then
                enemy:send("hit", self, SWORD_DAMAGE)
                struck = true
            end
        end
        if struck then
            audio.play("hit", { pitch = 1.3 })
            fx.impact(at, { radius = 18, strength = 3, color = 0xcdd6e3, intensity = 1.6, shake = 2, hitstop = 3, ticks = 12 })
        end
        fx.burst(at + vec2(dir * 4, -4), { count = 4, speed = 1.2, color = 0xb5ecf7, kind = 1, life = 10 })
    end

    if input.pressed("dig") and self.vars.cooldown == 0 then
        self.vars.cooldown = 14
        -- The pick lands just ahead of the hero. The hole is tall enough to walk through:
        -- it clears the rock from above the head down to the feet.
        local dir = if self.flip then -1 else 1
        local at = self.center + vec2(dir * 6, -1)
        -- Rock that is dug out flies off as debris: particle kind 0.
        local dug = world.carve(at, 9, 0)
        local struck = false
        for _, enemy in world.find("enemy") do
            if length(enemy.center - at) < 14 then
                enemy:send("hit", self, PICK_DAMAGE)
                struck = true
            end
        end
        -- What the pick cannot dig it strikes sparks from: brambles too tough to cut catch
        -- fire.
        local lit = 0
        if dug == 0 and not struck then
            lit = world.ignite(at, 5)
        end
        if struck then
            audio.play("hit")
        elseif dug > 0 then
            -- Deeper when more rock came away.
            audio.play("dig", { pitch = 0.8 + math.min(dug, 200) / 500 })
        elseif lit > 0 then
            audio.play("dig", { pitch = 1.8 })
        end
        if dug > 0 or struck then
            -- A blow that landed: one call for the shockwave, the flash, the shake and the hit-stop.
            fx.impact(at, { radius = 20, strength = 3, color = 0xf9b83a, intensity = 1.5, shake = 2, hitstop = if struck then 2 else 1, ticks = 14 })
        end
        fx.burst(at, { count = 6, speed = 1.5, color = 0xfdf07a, kind = 1, life = 18 })
    end
end

-- Live water: a discharge reached us. It throws us back and makes us flash, but costs no
-- health. Defining this hook is what makes the hero sense the elements.
function Hero.shocked(self, strength)
    self.flash = 1
    self.vel = vec2(-2.6, -2.8)
    audio.play("hurt", { pitch = 1.5 })
    fx.shake(2, 8)
end

-- Called by enemies that touch us. The hero's torch sets alight whatever touches him, if
-- it burns: slimes and bats do, the warden does not.
function Hero.hurt(self, from)
    world.ignite_actor(from, 180)
    if self.flash > 0 then
        return -- still flashing from the last hit
    end
    self.health -= 1
    self.flash = 1
    audio.play("hurt")
    local away = if self.pos.x < from.pos.x then -1 else 1
    self.vel = vec2(away * 2.5, -2.5)
    fx.shake(3, 10)
    fx.hitstop(2)
    if self.health <= 0 then
        -- Out of health: back to where the room began, with what was dug still dug.
        fx.impact(self.center, { shatter = self, color = 0xd1401f, radius = 30, hitstop = 4 })
        self.pos = self.vars.start
        self.vel = vec2(0, 0)
        self.health = 5
    end
end

return Hero
