//! Text files for Birchpad: detecting and converting encodings, reading files, and saving them
//! without losing data.
//!
//! The guiding rule is that no operation silently changes bytes of a file. Decoding reports
//! every reason the text might not save back to the same bytes ([`DecodeProblem`]) and where it
//! would not ([`ByteChanges`]); encoding refuses characters the target encoding lacks
//! ([`Unencodable`]) instead of replacing them; saving overwrites files in place after keeping a
//! recovery copy ([`save`]).

mod changes;
mod code_pages;
mod codec;
mod decode;
mod detect;
mod disk;
mod encode;
mod encoding;
mod entries;
mod file;
mod folder;
pub mod large_file;
pub mod search_files;
pub mod sftp;

pub use changes::{ByteChange, ByteChanges, LISTED, byte_changes};
pub use decode::{DecodeProblem, Decoded, bom_bytes, decode, sniff_bom};
pub use detect::{DetectedBy, Detection, detect, detect_without_guess};
pub use disk::{DiskStamp, HEAD_LEN, Head, decode_appended, read_from, stamp};
pub use encode::{Unencodable, check_encodable, encode, encode_document, is_ebcdic};
pub use encoding::{
    CHARACTER_SETS, display_name, encoding_name, from_code_page, parse_encoding, system_ansi,
};
pub use entries::{
    EntryError, FileKey, check_name, copy_for_move, copy_into, create_file, create_folder,
    duplicate, file_key, free_name, move_into, relocated, rename,
};
pub use file::{
    FileInfo, LoadOptions, LoadedFile, MAX_FILE_SIZE, ReadError, Recovery, SaveError, decode_file,
    discard_recovery, exceeds_editable_limit, load, pending_recoveries, read_file,
    read_file_within, same_source, save, source_index, write_browser_page,
};
pub use folder::{FilterError, Filters, FolderOptions, files_in, path_completions};
