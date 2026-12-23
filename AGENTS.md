# Working in this repository

`voidlith` is a Rust library for pixel-art games. `node scripts/check.mjs` runs every check.
A change that alters a behaviour, a contract or a limit that `SPEC.md` records updates `SPEC.md` in the same change.

`git config core.hooksPath .githooks` makes a push run the checks (only the doc checks when a push changes only documents).
