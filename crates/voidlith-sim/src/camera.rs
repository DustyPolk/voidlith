//! A camera that follows a target (SPEC 7.2, 7.4).
//!
//! By default (`pixel_snap = false`), the camera tracks the target's continuous sub-pixel
//! position for smooth HD motion and supports floating-point zoom. With `pixel_snap = true`
//! it tracks the target's *snapped* position, the whole pixel its sprite is drawn on, so a
//! followed pixel-art sprite never jitters against a snapped camera. While the target moves
//! the camera moves with it, rigidly. Easing is kept for everything that is not the target's
//! own motion: the lean toward a look point, the first approach, and a target that jumps. A
//! dead zone lets the target move without the camera following, and bounds keep the view
//! inside the world.
//!
//! Plain data on game time: copied into every snapshot with the game that holds it.

use glam::Vec2;

/// A camera that follows a target. Call `follow` once a tick in `update` and hand
/// `at(frame.alpha())` to `frame.camera` (and `zoom_at(frame.alpha())` to
/// `frame.camera_zoom`) in `draw`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// The size of the view in world pixels at zoom `1.0`: the virtual size.
    pub view: Vec2,
    /// Camera zoom factor (`1.0` = 1:1 virtual size, `2.0` = 2x zoomed in, `0.5` = 2x zoomed out).
    pub zoom: f32,
    /// Snap target tracking to whole pixels for pixel-art games (`false` by default for smooth HD).
    pub pixel_snap: bool,
    /// Half the size of the box round the view's centre inside which the target moves
    /// without the camera following. Zero (the default) keeps the target centred.
    pub dead_zone: Vec2,
    /// The share of the way to its goal that the lean covers each tick, in (0, 1]. 0.1.
    pub ease: f32,
    /// How far the camera leans toward the look point, as a share of the distance to it. 0.2.
    pub lead: f32,
    /// The longest lean, in pixels. 32.
    pub lead_max: f32,
    /// The world rectangle (top-left, bottom-right) the view stays inside. On an axis
    /// where the world is smaller than the view, the view is centred on it.
    pub bounds: Option<(Vec2, Vec2)>,
    /// A target that moves farther than this in one tick, on either axis, has jumped
    /// (a teleport, a respawn): the camera eases to it instead of cutting. 32.
    pub jump: f32,
    /// Where the camera would be without the lean and the bounds: the dead zone's centre.
    base: Vec2,
    /// The lean and what is left of an approach, added to `base`.
    offset: Vec2,
    center: Vec2,
    prev: Vec2,
    /// Zoom at the previous tick, for smooth interpolation via `zoom_at(alpha)`.
    zoom_prev: f32,
    /// `center` and `prev` less the tracked target at each, for drawing between ticks.
    rel: Vec2,
    rel_prev: Vec2,
    /// The tracked target at the last `follow`.
    snap: Vec2,
    /// The target at the last two ticks, as given, for where it is drawn between them.
    target: Vec2,
    target_prev: Vec2,
    /// A target has been followed since `new` or `cut`.
    tracking: bool,
    /// The last tick is drawn as a plain blend, not pinned to the target: it jumped.
    blend: bool,
}

fn sanitize_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() { zoom.clamp(0.05, 64.0) } else { 1.0 }
}

/// How close the lean must get to its goal before it is put there exactly. Until then the
/// followed sprite drifts against the view by less than this.
const SETTLE: f32 = 1.0 / 64.0;

impl Camera {
    /// A camera for a view of `view` pixels, centred on `center`, following nothing yet.
    pub fn new(view: Vec2, center: Vec2) -> Camera {
        Camera {
            view,
            zoom: 1.0,
            pixel_snap: false,
            dead_zone: Vec2::ZERO,
            ease: 0.1,
            lead: 0.2,
            lead_max: 32.0,
            bounds: None,
            jump: 32.0,
            base: center,
            offset: Vec2::ZERO,
            center,
            prev: center,
            zoom_prev: 1.0,
            rel: Vec2::ZERO,
            rel_prev: Vec2::ZERO,
            snap: center,
            target: center,
            target_prev: center,
            tracking: false,
            blend: true,
        }
    }

    pub fn zoom(mut self, zoom: f32) -> Camera {
        let z = sanitize_zoom(zoom);
        self.zoom = z;
        self.zoom_prev = z;
        self
    }

    pub fn pixel_snap(mut self, snap: bool) -> Camera {
        self.pixel_snap = snap;
        self
    }

    pub fn dead_zone(mut self, half: Vec2) -> Camera {
        self.dead_zone = half;
        self
    }

    pub fn ease(mut self, ease: f32) -> Camera {
        self.ease = ease;
        self
    }

    pub fn lead(mut self, share: f32, max: f32) -> Camera {
        (self.lead, self.lead_max) = (share, max);
        self
    }

    pub fn bounds(mut self, min: Vec2, max: Vec2) -> Camera {
        self.bounds = Some((min, max));
        self
    }

    pub fn jump(mut self, distance: f32) -> Camera {
        self.jump = distance;
        self
    }

    /// Sets the camera zoom for this tick, recording the previous zoom for `zoom_at(alpha)`.
    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom_prev = self.zoom;
        self.zoom = sanitize_zoom(zoom);
    }

    /// Eases the camera zoom toward `target` by `ease` (in `[0, 1]`) for this tick.
    pub fn zoom_toward(&mut self, target: f32, ease: f32) {
        let target = sanitize_zoom(target);
        let ease = if ease.is_finite() { ease.clamp(0.0, 1.0) } else { 0.0 };
        self.zoom_prev = self.zoom;
        self.zoom += (target - self.zoom) * ease;
        if (target - self.zoom).abs() < 1e-4 {
            self.zoom = target;
        }
    }

    /// The interpolated zoom at `alpha` between the previous tick and this tick.
    pub fn zoom_at(&self, alpha: f32) -> f32 {
        (self.zoom_prev + (self.zoom - self.zoom_prev) * alpha).max(1e-3)
    }

    /// The visible world size at the current zoom (`view / zoom`).
    pub fn effective_view(&self) -> Vec2 {
        self.view / self.zoom.max(1e-3)
    }

    fn target_pos(&self, pos: Vec2) -> Vec2 {
        if self.pixel_snap { (pos + 0.5).floor() } else { pos }
    }

    /// The centre of the view this tick.
    pub fn center(&self) -> Vec2 {
        self.center
    }

    /// The centre of the view at the tick before.
    pub fn prev(&self) -> Vec2 {
        self.prev
    }

    /// The world rectangle the view shows this tick, as (top-left, bottom-right).
    pub fn view_rect(&self) -> (Vec2, Vec2) {
        let view = self.effective_view();
        let tl = self.center - view * 0.5;
        (tl, tl + view)
    }

    /// The lean toward `look` from the tracked target `s`.
    fn lean(&self, s: Vec2, look: Option<Vec2>) -> Vec2 {
        look.map_or(Vec2::ZERO, |p| ((p - s) * self.lead).clamp_length_max(self.lead_max))
    }

    /// `center` kept inside the bounds.
    fn keep_in(&self, center: Vec2) -> Vec2 {
        let Some((min, max)) = self.bounds else { return center };
        let half = self.effective_view() * 0.5;
        let axis = |c: f32, lo: f32, hi: f32, h: f32| if hi - lo <= 2.0 * h { (lo + hi) * 0.5 } else { c.clamp(lo + h, hi - h) };
        Vec2::new(axis(center.x, min.x, max.x, half.x), axis(center.y, min.y, max.y, half.y))
    }

    /// Moves the camera for this tick toward `target`, leaning toward `look` if there is one
    /// (the aim, or for the direction of travel the target's position plus its velocity
    /// times some ticks). Call once a tick, in `update`.
    pub fn follow(&mut self, target: Vec2, look: Option<Vec2>) {
        let s = self.target_pos(target);
        let jumped = !self.tracking || (s - self.snap).abs().max_element() > self.jump;
        self.prev = self.center;
        self.rel_prev = if self.tracking { self.center - self.snap } else { self.center - s };
        self.target_prev = if self.tracking { self.target } else { target };
        self.target = target;
        // The dead zone: the base stays where it is while the target is inside the box,
        // and is pushed along by it, pixel for pixel, at the box's edge.
        let push = |b: f32, s: f32, d: f32| if (b - s).abs() <= d { b } else { s + (b - s).clamp(-d, d) };
        let base = Vec2::new(push(self.base.x, s.x, self.dead_zone.x), push(self.base.y, s.y, self.dead_zone.y));
        if jumped {
            // The view does not move on its own: what the base jumped by is made up by the
            // offset, which then eases away.
            self.offset = self.center - base;
        }
        self.base = base;
        let goal = self.lean(s, look);
        self.offset += (goal - self.offset) * self.ease;
        if (goal - self.offset).length() < SETTLE {
            self.offset = goal;
        }
        self.center = self.keep_in(self.base + self.offset);
        self.rel = self.center - s;
        self.snap = s;
        self.tracking = true;
        self.blend = jumped;
    }

    /// Puts the camera on `target` at once, leaning toward `look`, with nothing to ease and
    /// no blend from where it was: for a new room or a restart.
    pub fn cut(&mut self, target: Vec2, look: Option<Vec2>) {
        let s = self.target_pos(target);
        self.base = s;
        self.offset = self.lean(s, look);
        self.center = self.keep_in(self.base + self.offset);
        self.prev = self.center;
        self.zoom_prev = self.zoom;
        self.rel = self.center - s;
        self.rel_prev = self.rel;
        self.snap = s;
        (self.target, self.target_prev) = (target, target);
        self.tracking = true;
        self.blend = true;
    }

    /// Keeps the camera where it is for this tick, for a tick with nothing to follow.
    pub fn hold(&mut self) {
        self.prev = self.center;
        self.rel_prev = self.rel;
        self.target_prev = self.target;
        self.blend = true;
    }

    /// The centre to hand to `frame.camera` at `alpha` between the last two ticks. The target
    /// is taken to be drawn where it was at the tick before, blended toward where it is by
    /// `alpha`, as actors are. On an axis where the camera moved with the target it is pinned
    /// to the target's tracked position (whole pixel when `pixel_snap` is set, continuous
    /// otherwise), so the target's sprite stays still on screen; otherwise it is blended
    /// between the two ticks.
    pub fn at(&self, alpha: f32) -> Vec2 {
        let blended = self.prev.lerp(self.center, alpha);
        if self.blend {
            return blended;
        }
        let pinned = self.target_pos(self.target_prev.lerp(self.target, alpha)) + self.rel_prev.lerp(self.rel, alpha);
        let pick = |still: bool, b: f32, p: f32| if still { b } else { p };
        let still = (self.center - self.prev).abs().cmplt(Vec2::splat(1e-4));
        Vec2::new(pick(still.x, blended.x, pinned.x), pick(still.y, blended.y, pinned.y))
    }
}

#[cfg(feature = "save")]
fn default_zoom() -> f32 {
    1.0
}

#[cfg(feature = "save")]
#[derive(serde::Serialize, serde::Deserialize)]
struct CameraSerde {
    view: [f32; 2],
    #[serde(default = "default_zoom")]
    zoom: f32,
    #[serde(default)]
    pixel_snap: bool,
    dead_zone: [f32; 2],
    ease: f32,
    lead: f32,
    lead_max: f32,
    bounds: Option<([f32; 2], [f32; 2])>,
    jump: f32,
    base: [f32; 2],
    offset: [f32; 2],
    center: [f32; 2],
    prev: [f32; 2],
    #[serde(default = "default_zoom")]
    zoom_prev: f32,
    rel: [f32; 2],
    rel_prev: [f32; 2],
    snap: [f32; 2],
    target: [f32; 2],
    target_prev: [f32; 2],
    tracking: bool,
    blend: bool,
}

#[cfg(feature = "save")]
impl serde::Serialize for Camera {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        CameraSerde {
            view: self.view.into(),
            zoom: self.zoom,
            pixel_snap: self.pixel_snap,
            dead_zone: self.dead_zone.into(),
            ease: self.ease,
            lead: self.lead,
            lead_max: self.lead_max,
            bounds: self.bounds.map(|(a, b)| (a.into(), b.into())),
            jump: self.jump,
            base: self.base.into(),
            offset: self.offset.into(),
            center: self.center.into(),
            prev: self.prev.into(),
            zoom_prev: self.zoom_prev,
            rel: self.rel.into(),
            rel_prev: self.rel_prev.into(),
            snap: self.snap.into(),
            target: self.target.into(),
            target_prev: self.target_prev.into(),
            tracking: self.tracking,
            blend: self.blend,
        }
        .serialize(serializer)
    }
}

#[cfg(feature = "save")]
impl<'de> serde::Deserialize<'de> for Camera {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = CameraSerde::deserialize(deserializer)?;
        Ok(Camera {
            view: s.view.into(),
            zoom: sanitize_zoom(s.zoom),
            pixel_snap: s.pixel_snap,
            dead_zone: s.dead_zone.into(),
            ease: s.ease,
            lead: s.lead,
            lead_max: s.lead_max,
            bounds: s.bounds.map(|(a, b)| (a.into(), b.into())),
            jump: s.jump,
            base: s.base.into(),
            offset: s.offset.into(),
            center: s.center.into(),
            prev: s.prev.into(),
            zoom_prev: sanitize_zoom(s.zoom_prev),
            rel: s.rel.into(),
            rel_prev: s.rel_prev.into(),
            snap: s.snap.into(),
            target: s.target.into(),
            target_prev: s.target_prev.into(),
            tracking: s.tracking,
            blend: s.blend,
        })
    }
}
