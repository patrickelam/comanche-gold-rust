//! Asset pipeline: PFF archive reader, PCX images, 3DO models, MIDI, KDA audio.
//!
//! Format specs live in `docs/specs/`.
//! Validation gate: byte-parity against oracle extraction of CGOLD.PFF.

pub mod audio;
pub mod fnt;
pub mod kdv;
pub mod lzp1;
pub mod lzw;
pub mod pcx;
pub mod pff;
pub mod stored_zip;
pub mod three_do;
pub mod vfs;

pub use audio::{decode_kda, decode_wav, duration_ticks, DecodedSample};
pub use fnt::{parse as parse_fnt, FntError, FntFont, FntGlyph};
pub use kdv::{
    parse_audio as parse_kdv_audio, parse_chunks as parse_kdv_chunks,
    parse_palette as parse_kdv_palette, KdvAudio, KdvChunk, KdvError, KdvHeader,
    KdvPixelFormat, KdvSamp, KdvVideoDecoder,
};
pub use lzp1::{decode as decode_lzp1, Lzp1Error, Lzp1Image};
pub use pcx::{decode as decode_pcx, PcxError, PcxImage};
pub use pff::{Pff, PffEntry, PffError};
pub use vfs::{AssetSource, Vfs};
