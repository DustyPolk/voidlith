//! Forces `voidlith-internal` and its transitive dependencies (`voidlith-gfx`, `voidlith-sim`,
//! `voidlith-sound`, `wgpu`, `winit`, `mlua`, `cpal`, `gilrs`, ...) into one dynamic library
//! when the `dynamic-linking` feature is enabled on `voidlith`.
//!
//! Development only: do not enable `dynamic-linking` for release, `voidlith package`, or
//! `voidlith web` builds.

#![allow(unused_imports)]

#[cfg(target_arch = "wasm32")]
compile_error!(
    "`voidlith`'s `dynamic-linking` feature is not supported on wasm32 targets; \
     disable `dynamic-linking` for web builds"
);

#[cfg(not(target_arch = "wasm32"))]
use voidlith_internal;
