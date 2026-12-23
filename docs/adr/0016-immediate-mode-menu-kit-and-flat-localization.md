---
status: accepted
---

# Immediate-mode Menu Kit and flat pixel-font localization only

`voidlith` ships an immediate-mode **Menu Kit** for game menus (title, pause, options, save slots) and flat key-to-string locale tables for translation, rather than a general-purpose GUI framework or full international text-shaping stack. The engine owns immediate-mode focus navigation (keyboard, gamepad, and mouse), hit-testing, and menu controls (buttons, toggles, sliders, choice rows, key-capture rows, and single-line text input) rendered with existing 9-slice panels, **Rich Text**, and **UI Clip** under an overridable default pixel skin, while games own their screen routing and state machines.

## Considered Options

- **Build a retained widget tree with constraint/flexbox layout and ICU/HarfBuzz text shaping:** Supports complex nested UI, scroll views, plural grammars, and RTL scripts out of the box. Rejected: adds a second framework inside a pixel-art library, conflicts with fixed bitmap/BMFont pixel grids, and pulls in heavy layout and shaping complexity far outside game menus.
- **Leave all menu navigation and localization to each game:** Keeps the engine smaller. Rejected: every shippable game repeats the same gamepad focus loops, volume sliders, control-rebinding capture rows, and string-table lookups, making it hard to ship complete games cleanly.
- **Tight immediate-mode Menu Kit plus flat `{name}`-interpolated locale tables validated by `voidlith check` (chosen):** Covers every standard game menu and translation workflow while staying small, deterministic, and true to pixel-art fonts.

## Consequences

- **Menu Kit** provides stacked/grid focus navigation and menu widgets only; retained DOM trees, CSS/flexbox layout, and rich multi-line editors remain out of scope.
- Localization uses one flat table per locale with `{name}` placeholder substitution, fallback locale resolution, and offline `voidlith check` verification for missing keys and missing BMFont glyphs; ICU pluralization grammars, RTL shaping, and runtime font-fallback chains stay out of scope.
