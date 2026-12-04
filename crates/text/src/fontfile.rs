//! What a font file says about itself, read without adding it to the font database: the faces it
//! holds and what its licence allows ([`embedding_rights`]), for the font manager.

use skrifa::raw::TableProvider;

/// One face of a font file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileFace {
    /// Its number in the file (0 unless the file is a collection).
    pub index: u32,
    pub family: String,
    pub style: String,
    pub postscript: Option<String>,
}

/// The faces of font file `bytes` (empty: not a font file), as the font database would offer them.
pub fn read_faces(bytes: &[u8]) -> Vec<FileFace> {
    crate::fontdb::faces_in(bytes).into_iter().map(|(index, family, style, postscript)| FileFace { index, family, style, postscript }).collect()
}

/// What the face's `fsType` licence flags (OS/2 table) allow about embedding it in a file made
/// from a design (a PDF or an SVG that carries the glyphs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Embedding {
    /// Embedding is allowed, also to edit with the font afterwards (installable or editable).
    Allowed,
    /// Embedding is allowed to view and print the file only.
    PreviewPrint,
    /// The font's licence forbids embedding it.
    Restricted,
    /// The face has no licence flags (no OS/2 table): nothing forbids embedding it.
    Unflagged,
}

impl Embedding {
    /// A stable name for commands.
    pub fn name(self) -> &'static str {
        match self {
            Self::Allowed => "allowed",
            Self::PreviewPrint => "preview-print",
            Self::Restricted => "restricted",
            Self::Unflagged => "unflagged",
        }
    }
}

/// A face's embedding licence ([`embedding_rights`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmbeddingRights {
    /// The raw `fsType` value, if the face has an OS/2 table.
    pub fs_type: Option<u16>,
    pub embedding: Embedding,
    /// Only the whole font may be embedded, not a subset of the glyphs a design uses.
    pub no_subsetting: bool,
    /// Only bitmaps of the glyphs may be embedded, not outlines.
    pub bitmap_only: bool,
}

impl EmbeddingRights {
    /// The least permissive of two faces' rights: what holds for a family whose faces differ.
    pub fn strictest(self, other: Self) -> Self {
        fn rank(e: Embedding) -> u8 {
            match e {
                Embedding::Unflagged | Embedding::Allowed => 0,
                Embedding::PreviewPrint => 1,
                Embedding::Restricted => 2,
            }
        }
        Self {
            fs_type: self.fs_type.or(other.fs_type),
            embedding: if rank(other.embedding) > rank(self.embedding) { other.embedding } else { self.embedding },
            no_subsetting: self.no_subsetting || other.no_subsetting,
            bitmap_only: self.bitmap_only || other.bitmap_only,
        }
    }
}

/// The licence flags of face `index` of font file `bytes`; `None` when it isn't a font. Bits 1 to 3
/// of `fsType` are meant to be exclusive; where several are set the least restrictive counts, as the
/// OpenType specification has it for old fonts.
pub fn embedding_rights(bytes: &[u8], index: u32) -> Option<EmbeddingRights> {
    let font = skrifa::FontRef::from_index(bytes, index).ok()?;
    let Ok(os2) = font.os2() else {
        return Some(EmbeddingRights { fs_type: None, embedding: Embedding::Unflagged, no_subsetting: false, bitmap_only: false });
    };
    let fs = os2.fs_type();
    let embedding = if fs & 0x0008 != 0 || fs & 0x000e == 0 {
        Embedding::Allowed
    } else if fs & 0x0004 != 0 {
        Embedding::PreviewPrint
    } else {
        Embedding::Restricted
    };
    Some(EmbeddingRights { fs_type: Some(fs), embedding, no_subsetting: fs & 0x0100 != 0, bitmap_only: fs & 0x0200 != 0 })
}
