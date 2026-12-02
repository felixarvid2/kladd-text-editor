//! Inbyggd konvertering av äldre format till .docx, utan LibreOffice. Formatet avgörs av
//! innehållet (inte filändelsen): `.wps` kan vara både Microsoft Works och Word-binärt
//! (Kingsoft WPS), och en `.doc` kan vara RTF.

use super::cfb::{Cfb, is_cfb};
use super::model::Doc;

/// Format som de inbyggda läsarna känner igen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Rtf,
    /// Word 97–2003 (och Word 6/95, Kingsoft WPS): OLE2 med strömmen `WordDocument`.
    Word,
    /// Microsoft Works ordbehandling (DOS och Windows).
    Works,
    /// WordPerfect.
    WordPerfect,
}

/// Känner igen formatet från innehållet. `None` = inget av de inbyggda formaten (t.ex. .ppt).
pub fn sniff(bytes: &[u8]) -> Option<Kind> {
    if bytes.starts_with(b"{\\rtf") {
        return Some(Kind::Rtf);
    }
    if is_cfb(bytes) {
        let c = Cfb::open(bytes).ok()?;
        if c.find("WordDocument").is_some() {
            return Some(Kind::Word);
        }
        if super::works::sniff_cfb(&c) {
            return Some(Kind::Works);
        }
        return None;
    }
    if super::wpd::sniff(bytes) {
        return Some(Kind::WordPerfect);
    }
    if super::works::sniff(bytes) {
        return Some(Kind::Works);
    }
    None
}

/// Läser filen med rätt inbyggd läsare.
pub fn read(bytes: &[u8]) -> Result<Doc, String> {
    match sniff(bytes) {
        Some(Kind::Rtf) => super::rtf::read(bytes),
        Some(Kind::Word) => super::doc::read(bytes),
        Some(Kind::Works) => super::works::read(bytes),
        Some(Kind::WordPerfect) => super::wpd::read(bytes),
        None => Err("okänt format".into()),
    }
}

/// Konverterar filen till .docx-byte.
pub fn convert(bytes: &[u8]) -> Result<Vec<u8>, String> {
    super::ooxml::write(&read(bytes)?)
}
