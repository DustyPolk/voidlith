---
status: accepted
---

# Tall grass is one depth-sorted draw, and its treaders are taken from the sprite as drawn

Tall grass (`sim::Meadow`, `Renderer::add_meadow`, `Frame::grass`) is an **Optional Pass** (ADR-0008, the 21st) that draws every tuft of a map as one instanced quad inside the opaque pass, after the silhouettes. Each tuft has one depth, from its base row on the y-sorted layer, taken off by half a row. A character marked with `SpriteBuilder::treads(width)` is a **Treader**: its base row is worked out when the frame is rendered, from the sprite as it is drawn (pivot, flips, crop, `floor(pos + 0.5)`), and the same row is the **Foot Cut** the shader squashes by. The depth test therefore sorts every tuft against every body at once: a tuft based on a body's row is behind it, and one a row lower covers it.

It extends ADR-0002. Grass reads the Push Field and the fluid through the same function as `.sway()` (`foliage_push`, moved out of `place()` in `sprite.wgsl`), so wind, blasts and gusts move trees and grass alike. It does not take its characters and footprints from the Push Field.

## Considered Options

- **Split the grass draw at each character's feet.** The request's literal form: draw the bands behind the feet, then the character, then the bands in front. Rejected: every character is a sort key, up to 9 draws and the sprite draw split between them (R5), and it fixes no case that per-pixel depth does not.
- **Static batch with `.sway()`.** Rejected: each swaying tuft needs a 128-byte effect entry, there is no place for treaders or squash, and the chunks are not bands.
- **Characters and footprints as Push Field entries.** Rejected: an entry has no width, no base row and no identity, 8 tracks would fill its 32 shared slots, ropes would react to steps, and squash could disagree with depth.
- **The caller passes each character's feet.** Rejected: every caller would repeat the sprite's interpolation, pivot, flip, crop and rounding, and one slip squashes grass drawn behind the body.
- **One depth per tuft, with the treader taken from the drawn sprite (chosen).**

## Consequences

- Grass and the characters it sorts against must be on one y-sorted layer; `add_meadow` returns an error if the layer is not y-sorted, and does not change it. A body's sprite must end at its feet: transparent rows below move the foot cut down. A long or diagonal body would need several sprites.
- Each tuft's depth is half a row off, so the tie goes to the body without depending on draw order. A character's `order` stays at 0.
- Squash drops whole rows and never changes a tuft's depth. Every drawn row is a row of art moved by whole pixels, at most a pixel from its neighbour (a bend of at most 45 degrees), so the picture stays crisp pixel art.
- Footprints are plain `Copy` data the game owns (`sim::Footsteps`), aged on ticks with `Footsteps::tick`, so they rewind, hash with the game (`hash_into`) and do not depend on the frame rate. They are not in World Saves.
- Over a body's own column its push fades through zero (`BODY_TAPER`). A plain sign there flips a tuft's tip by up to 12 pixels in one frame as the body crosses it. A footprint does not move, so it keeps the sign.
- A tuft that a body holds aside ignores the springs by the same share (`held` in `trodden`). Otherwise each new footprint adds a full push beside the body that made it.
- The nearest tuft in front keeps `floor(squash × height)` rows, and one `n` rows farther down may keep `n` more. So no upright tuft over the body's width hides more of it than the nearest does. A tuft beside the body can still lean over its edge: counting the lean would make the squashed area move with every gust.
- A footprint fades out over its last second, and the one a full track drops next fades over the stride before, so neither jumps at any damping. At the default spring the expiry fade starts after the push is under 0.01 pixels.
- The vertex shader drops tufts beside the view before its loops, since bands cull only up and down. The room it leaves is the tallest lean, 45 degrees.
- The bake is a pure function of ground pixels, map number and plan (`Meadow::bake`, no GPU), counted from layer pixel (0, 0), so a cropped or moved window grows the same tufts where both cover the footing. Bands are cut from a row index at draw time, so the band count is live and costs no bake or upload.
- A frame that asks for no grass costs nothing, and no pipeline exists before the first `add_meadow` (R9, R6).
