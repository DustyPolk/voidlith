# Sprite sheets and Aseprite JSON **Sidecar**s

A sprite sheet is either an `.aseprite`/`.ase` file or a `.png` paired with an Aseprite JSON **Sidecar** (`<stem>.json` beside `<stem>.png`, located via `sidecar_path`). Every sidecar written by the engine, CLI, or `SidecarBuilder` uses standard Aseprite JSON array layout with `meta.app = "voidlith"` (`SIDECAR_APP`).

## Ownership guardrail (`SIDECAR_APP`)

`SidecarBuilder::write`, `SidecarBuilder::write_for_png`, `edit_sidecar`, `voidlith sheet` commands, and the in-game **Sheet Editor** only modify **Sidecar**s whose `meta.app` is `"voidlith"` (or create new ones beside bare PNGs). Sidecars exported by Aseprite, pixl, or TexturePacker are treated as read-only and refused with zero disk writes, because the external tool's next export would overwrite manual edits.

## CLI recipes (`voidlith sheet`)

All actions accept `--json` and validate the resulting **Sidecar** before writing to disk:

```bash
# Inspect any PNG+Sidecar, bare PNG, or .aseprite sheet
voidlith sheet inspect assets/hero.png --json

# Make a placeholder sheet to draw over (PNG + Sidecar, one flat colour per frame); refuses to replace an existing PNG without --force
voidlith sheet new assets/hero.png --frames 6 --frame-w 16 --frame-h 24 --duration 100 --pivot 8,24
voidlith sheet new assets/coin.png --frames 8 --frame-w 8 --frame-h 8 --columns 4

# Create a validated Sidecar beside a grid PNG
voidlith sheet init assets/hero.png --frame-w 16 --frame-h 16 --duration 100 --pivot 8,16

# Re-cut an existing Sidecar's grid (preserves compatible tags and durations)
voidlith sheet grid assets/hero.png --frame-w 16 --frame-h 24 --margin 0 --spacing 0

# Author animation Tags (inclusive 0-based frame indices)
voidlith sheet tag assets/hero.png add idle --from 0 --to 3
voidlith sheet tag assets/hero.png add run  --from 4 --to 9
voidlith sheet tag assets/hero.png direction run forward      # forward|reverse|pingpong|pingpong_reverse
voidlith sheet tag assets/hero.png repeat run 0               # 0 loops forever; N stops after N passes
voidlith sheet tag assets/hero.png duration run --ms 80       # set all frames in tag
voidlith sheet tag assets/hero.png event run --event step     # tag userData fired each pass
voidlith sheet tag assets/hero.png rename run --to sprint
voidlith sheet tag assets/hero.png range sprint --from 4 --to 9
voidlith sheet tag assets/hero.png delete sprint

# Set single-frame duration (1..=65535 ms) and untrimmed frame pivot
voidlith sheet duration assets/hero.png --frame 5 --ms 60
voidlith sheet pivot assets/hero.png --x 8 --y 16

# Author named slices (hitboxes, hurtboxes, 9-slice panels, keyed slices)
voidlith sheet slice assets/hero.png set hitbox --bounds 4,2,8,14 --frame 0
voidlith sheet slice assets/ui_box.png set panel --bounds 0,0,24,24 --center 6,6,12,12
voidlith sheet slice assets/hero.png add attack_box --bounds 10,4,12,8 --frame 6 --data sword
voidlith sheet slice assets/hero.png remove attack_box

# Author frame userData events (e.g. footstep/strike cues)
voidlith sheet event assets/hero.png set --frame 5 --event footstep
voidlith sheet event assets/hero.png add --frame 5 --event dust
voidlith sheet event assets/hero.png clear --frame 5
```

## Pure-CPU Rust builders (`voidlith::assets` / `voidlith_sim::assets`)

Available under the `aseprite` feature (included in `game-2d`) with zero GPU dependency:

### Creating a Sidecar with `SidecarBuilder`

```rust
use std::path::Path;
use voidlith::assets::{AnimDirection, Grid, Rect, SidecarBuilder, SidecarSlice, SidecarSliceKey};

let builder = SidecarBuilder::from_png(Path::new("assets/hero.png"), Grid::new(16, 16))?
    .default_duration_ms(100)
    .frame_duration(5, 60)
    .pivot(8, 16)
    .tag("idle", 0, 3)
    .tag_with("attack", 4, 7, AnimDirection::Forward, 1, Some("swing".into()))
    .slice(SidecarSlice::new("hurtbox", Rect { x: 4, y: 2, w: 8, h: 14 }))
    .slice(SidecarSlice::keyed(
        "hitbox",
        vec![SidecarSliceKey::new(5, Rect { x: 10, y: 4, w: 10, h: 8 }).with_pivot(8, 16)],
    ))
    .nine_slice("frame", Rect { x: 0, y: 0, w: 24, h: 24 }, Rect { x: 6, y: 6, w: 12, h: 12 })
    .frame_event(5, "strike");

// Validates via the engine's sidecar parser before writing `<stem>.json`.
builder.write_for_png(Path::new("assets/hero.png"))?;
```

Key `SidecarBuilder` constructors and methods:

- Constructors: `SidecarBuilder::from_grid`, `SidecarBuilder::from_png`, `SidecarBuilder::from_packed`, `SidecarBuilder::from_frames`.
- Inspection: `SidecarBuilder::frame_count`, `SidecarBuilder::frame_size`, `SidecarBuilder::image_size`.
- Durations & tags: `SidecarBuilder::default_duration_ms`, `SidecarBuilder::frame_duration`, `SidecarBuilder::frame_durations`, `SidecarBuilder::tag`, `SidecarBuilder::tag_with`, `SidecarBuilder::add_tag`.
- Pivots, slices, events: `SidecarBuilder::pivot`, `SidecarBuilder::slice`, `SidecarBuilder::nine_slice`, `SidecarBuilder::frame_event`.
- Output: `SidecarBuilder::build` (returns validated JSON `String`), `SidecarBuilder::write`, `SidecarBuilder::write_for_png`.
- Slice builders: `SidecarSlice::new`, `SidecarSlice::nine_slice`, `SidecarSlice::keyed`, `SidecarSlice::with_data`; `SidecarSliceKey::new`, `SidecarSliceKey::with_center`, `SidecarSliceKey::with_pivot`.

### Patching an existing Sidecar with `SheetEdit` and `edit_sidecar`

Use `edit_sidecar(png, opts, existing_json, &edit)` to apply one atomic edit (`Ok(None)` when the edit is a no-op):

- Grid & timing: `SheetEdit::Grid`, `SheetEdit::FrameDuration`, `SheetEdit::TagDuration`.
- **Tag**s: `SheetEdit::AddTag`, `SheetEdit::RenameTag`, `SheetEdit::DeleteTag`, `SheetEdit::TagRange`, `SheetEdit::TagDirection`, `SheetEdit::TagRepeat`, `SheetEdit::TagEvent`.
- Pivot & slices: `SheetEdit::Pivot`, `SheetEdit::SetSlice`, `SheetEdit::AddSlice`, `SheetEdit::RemoveSlice`.
- Frame events: `SheetEdit::SetFrameEvent`, `SheetEdit::AddFrameEvent`.

## Reading Tags, slices, panels, and events at runtime

Once loaded into `Assets` (`Assets::load_sheet` / `Assets::load_sheet_with`), query `SpriteSheet` directly:

- `SpriteSheet::tag("run")` returns an `Anim` positioned on that **Tag** (`Anim::events` yields events fired on the latest frame advance).
- `SpriteSheet::slice("hitbox", frame)` returns the active `Option<Rect>` relative to the sheet's pivot; `SpriteSheet::slices_named("hitbox")` iterates all matching `Slice` entries.
- `SpriteSheet::panel("panel")` returns a 9-slice `Panel` ready for `Frame::panel` or `Frame::ui_panel`.
- `SpriteSheet::events_on(frame)` iterates frame event strings on a given frame index.

Sidecar constraints to respect:

- Every frame in a sheet shares one untrimmed `sourceSize`.
- Rotated frame packing (`"rotated": true`) is rejected; export sheets unrotated.
- Frame durations must be `1..=65535` ms (`MOST_MS`).
