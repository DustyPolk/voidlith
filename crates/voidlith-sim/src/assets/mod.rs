//! Pure-CPU asset metadata, animation playback, and PNG/Aseprite decoding.

pub mod anim;
pub mod bmfont;
pub mod decode;
mod grid;
mod pack;
mod quantize;
#[cfg(feature = "aseprite")]
mod sheet;
#[cfg(feature = "aseprite")]
mod sheet_edit;
#[cfg(feature = "aseprite")]
mod sidecar;

pub use anim::{Anim, AnimDirection, NO_TAG, Pivot, Rect, SheetId, Slice, SliceKey, SpriteSheet, Tag};
#[cfg(feature = "save")]
pub use anim::{AnimDirectionSave, AnimSave};
#[cfg(feature = "aseprite")]
pub use decode::{decode_aseprite, decode_aseprite_bytes, decode_aseprite_bytes_with, decode_aseprite_with};
#[cfg(feature = "aseprite")]
pub use sheet::{DecodedSheet, SheetOrigin, decode_sheet_with, sidecar_path};
#[cfg(feature = "aseprite")]
pub use sheet_edit::{MOST_MS, SIDECAR_APP, SheetEdit, SidecarBuilder, SidecarSlice, SidecarSliceKey, edit_sidecar};
pub use grid::Grid;
#[cfg(feature = "aseprite")]
pub use grid::decode_grid;
pub use pack::{PackFrame, PackOpts, PackedSheet, encode_png, pack_png_strip, pack_sheet, write_png};
pub use quantize::{load_palette_colors, parse_palette_gpl, parse_palette_hex, parse_palette_png, quantize_png, quantize_png_with_palette_file, quantize_rgba};
#[cfg(feature = "aseprite")]
pub use quantize::parse_palette_aseprite;
pub use decode::{AUX_SIDE_SUFFIXES, Decoded, FrameImage, LoadOpts, Normals, SheetLayout, decode_image, decode_png, decode_png_bytes, is_aux_side_file, pack_aux_alpha, side_files};
#[cfg(feature = "aseprite")]
#[doc(hidden)]
pub use decode::{AsepriteExtras, parse_aseprite};
#[doc(hidden)]
pub use decode::{RawAuxLayers, decode_lit_png_with, locate};
