//! Inbyggd läsare av WordPerfect-dokument (.wpd, .wp, .wp5, .wp6): WordPerfect 5.x (DOS) och
//! WordPerfect 6 och senare (DOS och Windows, filversion 2.x). Äldre WordPerfect (4.2 och tidigare,
//! som saknar `\xFFWPC`-huvudet) och Mac-versionerna känns inte igen; de går via LibreOffice.
//!
//! Båda versionerna har samma huvud: `FF 'W' 'P' 'C'`, var texten börjar (u32), produkttyp (1 =
//! WordPerfect), filtyp (10 = dokument), större och mindre version, och ett krypteringsfält.
//! Texten är en ström av tecken och koder; koderna slår på och av format (fet, kursiv …) eller
//! ändrar styckeformat från den punkten och framåt.

pub(crate) mod build;
mod chars;
mod wp5;
mod wp6;

use super::model::Doc;
use build::u32_at;

/// Vilken WordPerfect-version huvudet säger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Version {
    Wp5,
    Wp6,
}

/// Läser huvudet; `None` om filen inte säkert är ett WordPerfect 5/6-dokument.
fn header(b: &[u8]) -> Option<(Version, usize)> {
    if b.len() < 16 || !b.starts_with(b"\xFFWPC") {
        return None;
    }
    let doc = u32_at(b, 4)? as usize;
    // Produkttyp 1 = WordPerfect, filtyp 10 = dokument.
    if b[8] != 1 || b[9] != 10 {
        return None;
    }
    let v = match (b[10], b[11]) {
        (0, 0..=2) => Version::Wp5,
        (2, _) => Version::Wp6,
        _ => return None,
    };
    if doc < 16 || doc > b.len() {
        return None;
    }
    Some((v, doc))
}

/// Läser filen till dokumentmodellen.
pub fn read(bytes: &[u8]) -> Result<Doc, String> {
    let (v, doc) = header(bytes).ok_or("inte ett WordPerfect 5/6-dokument")?;
    // Krypteringsfältet (u16 på plats 12) är 0 i okrypterade filer.
    if build::u16_at(bytes, 12).unwrap_or(0) != 0 {
        return Err("lösenord: WordPerfect-dokumentet är lösenordsskyddat".into());
    }
    match v {
        Version::Wp5 => wp5::read(bytes, doc),
        Version::Wp6 => wp6::read(bytes, doc),
    }
}

/// Är filen ett WordPerfect-dokument (5.x eller 6+)?
pub fn sniff(bytes: &[u8]) -> bool {
    header(bytes).is_some()
}

/// WordPerfect-enheter (1/1200 tum) till twips (1/1440 tum).
fn wpu_to_twips(v: i32) -> i32 {
    v.saturating_mul(6) / 5
}

/// Rensar ett teckensnittsnamn från WordPerfects tillägg ("Times New Roman Regular", "Arial-WP").
fn clean_font_name(name: &str) -> Option<String> {
    let mut s = name.trim().trim_end_matches("-WP").trim().to_string();
    for suffix in [" Regular", " Standaard", " Standard", " Normal", " Normaali", " Normale"] {
        if s.len() > suffix.len() && s.ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
        }
    }
    let s = s.trim().trim_end_matches('-').trim().to_string();
    (!s.is_empty() && s.chars().all(|c| !c.is_control())).then_some(s)
}

#[cfg(test)]
pub(crate) mod tests;
