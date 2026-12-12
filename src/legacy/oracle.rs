//! Provhjälp: jämför den inbyggda läsningen med LibreOffices konvertering av samma fil.
//!
//! Båda vägarna läses av Kladds docx-läsare till Markdown, och orden jämförs. LibreOffices resultat
//! sparas i `KLADD_LEGACY_CACHE` (om satt) så att `soffice` bara körs en gång per fil.

use std::path::Path;

/// Resultatet för en fil.
pub struct Compared {
    pub native: Result<String, String>,
    pub libreoffice: Option<String>,
    /// Andel av LibreOffices ord (i ordning, via längsta gemensamma delföljd) som den inbyggda
    /// läsningen också har. 1.0 = all text finns med.
    pub recall: f64,
    /// Andel av den inbyggda läsningens ord som också finns hos LibreOffice (skräp ger lägre värde).
    pub precision: f64,
}

fn words(md: &str) -> Vec<String> {
    // Kladds formatkommentarer (`<!-- kladd: … -->`) och HTML-taggar (`<span style=…>`) beskriver
    // format, inte innehåll: bara texten jämförs.
    let md = &md.replace("&#8203;", " ");
    let mut text = String::with_capacity(md.len());
    let mut rest: &str = md;
    while let Some(i) = rest.find('<') {
        text.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = if tail.starts_with("<!--") {
            tail.find("-->").map(|j| j + 3)
        } else if tail[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/') {
            // Radbrytningar och block skiljer ord åt; inline-taggar (`<span>`, `<u>`) gör det inte.
            let name: String = tail[1..].trim_start_matches('/').chars().take_while(char::is_ascii_alphanumeric).collect();
            if matches!(name.as_str(), "br" | "div" | "p" | "img" | "table" | "tr" | "td" | "th" | "li") {
                text.push(' ');
            }
            tail.find('>').map(|j| j + 1)
        } else {
            text.push('<');
            Some(1)
        };
        rest = end.map_or("", |j| &tail[j..]);
    }
    text.push_str(rest);
    text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect()
}

/// Längsta gemensamma delföljd (ord), begränsad för stora filer.
pub(crate) fn lcs(a: &[String], b: &[String]) -> usize {
    let (a, b) = (&a[..a.len().min(6000)], &b[..b.len().min(6000)]);
    let mut prev = vec![0u32; b.len() + 1];
    let mut cur = vec![0u32; b.len() + 1];
    for x in a {
        for (j, y) in b.iter().enumerate() {
            cur[j + 1] = if x == y { prev[j] + 1 } else { prev[j + 1].max(cur[j]) };
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()] as usize
}

/// Markdown från ett docx-paket.
pub fn docx_markdown(bytes: &[u8]) -> Result<String, String> {
    crate::docx::read(bytes).map(|l| l.markdown)
}

/// LibreOffices docx för filen (från cachen om den finns), eller `None` om `soffice` saknas eller misslyckas.
pub fn libreoffice_docx(path: &Path) -> Option<Vec<u8>> {
    let cache = std::env::var_os("KLADD_LEGACY_CACHE").map(std::path::PathBuf::from);
    let key = path.file_name()?.to_string_lossy().replace(['/', '\\'], "_") + ".docx";
    if let Some(c) = &cache
        && let Ok(b) = std::fs::read(c.join(&key))
    {
        return Some(b);
    }
    let soffice = super::find_soffice()?;
    // LibreOffice konverterar efter filändelsen; .wps/.wpd/.doc/.rtf går alla till docx.
    let b = super::convert(&soffice, path, std::time::Duration::from_secs(120)).ok()?;
    if let Some(c) = &cache {
        let _ = std::fs::create_dir_all(c);
        let _ = std::fs::write(c.join(&key), &b);
    }
    Some(b)
}

/// Jämför den inbyggda läsningen av `path` med LibreOffices.
pub fn compare(path: &Path) -> Compared {
    let bytes = std::fs::read(path).unwrap_or_default();
    let native = super::native::convert(&bytes).and_then(|d| docx_markdown(&d));
    let libreoffice = libreoffice_docx(path).and_then(|d| docx_markdown(&d).ok());
    let (mut recall, mut precision) = (0.0, 0.0);
    if let (Ok(n), Some(l)) = (&native, &libreoffice) {
        let (wn, wl) = (words(n), words(l));
        let common = lcs(&wn, &wl) as f64;
        recall = if wl.is_empty() { 1.0 } else { common / wl.len().min(6000) as f64 };
        precision = if wn.is_empty() { if wl.is_empty() { 1.0 } else { 0.0 } } else { common / wn.len().min(6000) as f64 };
    }
    Compared { native, libreoffice, recall, precision }
}
