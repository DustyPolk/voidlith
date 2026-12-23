//! voidlith: a library for pixel-art games with GPU effects. See SPEC.md.
//!
//! This crate is the public facade over `voidlith-internal`. Enabling the opt-in
//! `dynamic-linking` Cargo feature links `voidlith-dylib`, compiling the engine and its
//! dependencies once into a shared library for fast iterative development builds.

#[cfg(feature = "dynamic-linking")]
#[allow(unused_imports)]
use voidlith_dylib;

pub use voidlith_internal::*;
