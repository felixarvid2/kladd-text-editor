//! Inbyggd läsare (under arbete).

use super::model::Doc;

/// Läser filen till dokumentmodellen.
pub fn read(_bytes: &[u8]) -> Result<Doc, String> {
    Err("inte klart".into())
}

/// Är filen ett WordPerfect-dokument?
pub fn sniff(_bytes: &[u8]) -> bool {
    false
}
