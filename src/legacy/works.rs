//! Inbyggd läsare (under arbete).

use super::model::Doc;

/// Läser filen till dokumentmodellen.
pub fn read(_bytes: &[u8]) -> Result<Doc, String> {
    Err("inte klart".into())
}

/// Är OLE2-behållaren en Works-fil?
pub fn sniff_cfb(_c: &super::cfb::Cfb<'_>) -> bool {
    false
}

/// Är filen (utan OLE2) en Works-fil (DOS-versionerna)?
pub fn sniff(_bytes: &[u8]) -> bool {
    false
}
