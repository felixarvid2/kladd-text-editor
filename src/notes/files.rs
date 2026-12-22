//! Anteckningarna på disk: läsning av mappen i en bakgrundstråd, nya filer och namnbyten.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::SystemTime;

use super::text;
use crate::i18n::t;

const EXTENSIONS: &[&str] = &["md", "markdown"];
/// Så mycket av varje fil läses för titel, förhandsrad och sökning.
pub const READ_CAP: u64 = 256 * 1024;
/// Så mycket text hålls i minnet för sökning, över alla anteckningar. De nyaste får plats först; resten söks på
/// titel, filnamn och förhandsrad. Gränsen håller också sökningen per tangenttryck på några tiotal millisekunder.
const SEARCH_BUDGET: usize = 32 * 1024 * 1024;
const MAX_NOTES: usize = 20_000;
const MAX_DEPTH: usize = 16;

#[derive(Debug)]
pub struct Note {
    pub path: PathBuf,
    /// Sökvägen relativt mappen, med `/`.
    pub rel: String,
    /// Undermappen med `/`, tom i roten.
    pub folder: String,
    pub title: String,
    pub preview: String,
    /// Titel, filnamn och text, vikta för sökning (`text::fold_text`).
    pub folded: String,
    pub modified: SystemTime,
    len: u64,
    /// `folded` har hela den lästa texten (inte bara titel och förhandsrad).
    full: bool,
}

impl Note {
    pub fn new(path: PathBuf, rel: String, body: &str, modified: SystemTime, len: u64, full: bool) -> Self {
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let o = text::outline(body);
        let title = o.title.unwrap_or_else(|| stem.clone());
        let searched = if full { body } else { &o.preview };
        let folded = text::fold_text(&format!("{title}\n{stem}\n{searched}"));
        let folder = rel.rsplit_once('/').map(|(f, _)| f.to_owned()).unwrap_or_default();
        Self { path, rel, folder, title, preview: o.preview, folded, modified, len, full }
    }
}

pub struct Scan {
    pub notes: Vec<Arc<Note>>,
}

pub fn is_note_file(path: &Path) -> bool {
    path.extension().is_some_and(|e| EXTENSIONS.iter().any(|x| e.eq_ignore_ascii_case(x)))
}

/// Filens text, högst `READ_CAP` byte: UTF-8, UTF-16 med BOM eller annars Windows-1252, som i `doc.rs`.
fn read_text(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(READ_CAP).read_to_end(&mut bytes).ok()?;
    if let Some((enc, _)) = encoding_rs::Encoding::for_bom(&bytes) {
        return Some(enc.decode(&bytes).0.into_owned());
    }
    match String::from_utf8(bytes) {
        Ok(s) => Some(s),
        // Ett tecken som delats av gränsen är inget teckenkodningsfel.
        Err(e) if e.utf8_error().error_len().is_none() => {
            let n = e.utf8_error().valid_up_to();
            let mut b = e.into_bytes();
            b.truncate(n);
            String::from_utf8(b).ok()
        }
        Err(e) => Some(encoding_rs::WINDOWS_1252.decode(e.as_bytes()).0.into_owned()),
    }
}

/// Läser mappen och dess undermappar. Dolda filer och mappar och symboliska länkar hoppas över (en länk kan
/// peka tillbaka in i mappen). Poster vars ändringstid och storlek är oförändrade återanvänds ur `prev`.
pub fn scan(root: &Path, prev: &[Arc<Note>], cancel: &AtomicBool) -> Scan {
    let old: HashMap<&Path, &Arc<Note>> = prev.iter().map(|n| (n.path.as_path(), n)).collect();
    let mut found: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    // Inga ignore-filer: en anteckning ska synas även om mappen är ett git-arkiv med .gitignore.
    let walker = ignore::WalkBuilder::new(root).standard_filters(false).hidden(true).follow_links(false).max_depth(Some(MAX_DEPTH)).build();
    for e in walker.filter_map(|e| e.ok()) {
        if cancel.load(Ordering::Relaxed) || found.len() >= MAX_NOTES {
            break;
        }
        if !e.file_type().is_some_and(|t| t.is_file()) || !is_note_file(e.path()) {
            continue;
        }
        let Some(m) = e.metadata().ok() else { continue };
        found.push((e.into_path(), m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
    }
    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let mut used = 0usize;
    let mut notes = Vec::with_capacity(found.len());
    for (path, modified, len) in found {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let full = used < SEARCH_BUDGET;
        let kept = old.get(path.as_path()).filter(|n| n.modified == modified && n.len == len && n.full == full);
        let note = match kept {
            Some(n) => (*n).clone(),
            None => {
                let Some(rel) = super::rel_of(root, &path) else { continue };
                // En fil som inte går att läsa syns ändå, med filnamnet som titel.
                let body = read_text(&path).unwrap_or_default();
                Arc::new(Note::new(path, rel, &body, modified, len, full))
            }
        };
        if note.full {
            used += note.folded.len();
        }
        notes.push(note);
    }
    Scan { notes }
}

pub fn spawn(ctx: &egui::Context, root: PathBuf, prev: Vec<Arc<Note>>, cancel: Arc<AtomicBool>) -> Receiver<Scan> {
    let (tx, rx) = channel();
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        let found = scan(&root, &prev, &cancel);
        if !cancel.load(Ordering::Relaxed) && tx.send(found).is_ok() {
            ctx.request_repaint();
        }
    });
    rx
}

/// Reserverar ett ledigt filnamn ("Möte.md", "Möte 2.md" …) genom att skapa filen. Skriver aldrig över något,
/// inte ens om ett synkprogram hinner emellan.
fn reserve(dir: &Path, stem: &str, ext: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    let mut n = 1u32;
    loop {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} {n}.{ext}") };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Skapar en ny anteckning med `text` i `dir` (som skapas vid behov).
pub fn create(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let (path, mut f) = reserve(dir, t("Ny anteckning"), "md")?;
    std::io::Write::write_all(&mut f, text.as_bytes())?;
    Ok(path)
}

/// Byter namn till `stem` i samma mapp, med löpnummer om namnet är upptaget. Ger den nya sökvägen.
pub fn rename_free(path: &Path, stem: &str) -> std::io::Result<PathBuf> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let ext = path.extension().map(|e| e.to_string_lossy().into_owned()).unwrap_or_else(|| "md".into());
    let (target, file) = reserve(dir, stem, &ext)?;
    drop(file);
    // Målet är den tomma fil vi just skapade: bara den ersätts.
    if let Err(e) = std::fs::rename(path, &target) {
        let _ = std::fs::remove_file(&target);
        return Err(e);
    }
    Ok(target)
}

/// Tar bort en ny anteckning som aldrig fick något innehåll. Filen läses först: har något annat program
/// skrivit i den lämnas den.
pub fn discard_blank(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() < 64)
        && std::fs::read_to_string(path).is_ok_and(|s| text::is_blank(&s))
        && std::fs::remove_file(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rels(s: &Scan) -> Vec<&str> {
        let mut v: Vec<&str> = s.notes.iter().map(|n| n.rel.as_str()).collect();
        v.sort();
        v
    }

    fn scan_all(root: &Path, prev: &[Arc<Note>]) -> Scan {
        scan(root, prev, &AtomicBool::new(false))
    }

    #[test]
    fn scan_finds_markdown_in_subfolders_only() {
        let d = tempfile::tempdir().unwrap();
        for f in ["a.md", "Recept/b.MD", "Recept/Bak/c.markdown", ".dold/d.md", ".e.md", "f.txt", "ignorerad.md"] {
            let p = d.path().join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, format!("# Titel {f}\n\nrad")).unwrap();
        }
        std::fs::write(d.path().join(".gitignore"), "ignorerad.md").unwrap();
        let s = scan_all(d.path(), &[]);
        assert_eq!(rels(&s), ["Recept/Bak/c.markdown", "Recept/b.MD", "a.md", "ignorerad.md"]);
        let b = s.notes.iter().find(|n| n.rel == "Recept/b.MD").unwrap();
        assert_eq!((b.folder.as_str(), b.title.as_str(), b.preview.as_str()), ("Recept", "Titel Recept/b.MD", "rad"));
    }

    #[cfg(unix)]
    #[test]
    fn symlink_loops_are_not_followed() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.md"), "a").unwrap();
        std::os::unix::fs::symlink(d.path(), d.path().join("slinga")).unwrap();
        std::os::unix::fs::symlink(d.path().join("a.md"), d.path().join("b.md")).unwrap();
        assert_eq!(rels(&scan_all(d.path(), &[])), ["a.md"]);
    }

    #[test]
    fn unchanged_notes_are_reused_and_changed_are_reread() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.md"), "ett").unwrap();
        std::fs::write(d.path().join("b.md"), "två").unwrap();
        let one = scan_all(d.path(), &[]);
        std::fs::write(d.path().join("b.md"), "ändrad").unwrap();
        let two = scan_all(d.path(), &one.notes);
        let get = |s: &Scan, r: &str| s.notes.iter().find(|n| n.rel == r).unwrap().clone();
        assert!(Arc::ptr_eq(&get(&one, "a.md"), &get(&two, "a.md")));
        assert_eq!(get(&two, "b.md").title, "ändrad");
        // En mapp som inte finns ger en tom lista och skapas inte.
        let gone = d.path().join("finns inte");
        assert!(scan_all(&gone, &[]).notes.is_empty() && !gone.exists());
    }

    #[test]
    fn reading_is_capped_and_decodes_like_the_editor() {
        let d = tempfile::tempdir().unwrap();
        // Gränsen hamnar mitt i ett tvåbytestecken.
        std::fs::write(d.path().join("stor.md"), format!("a{}", "å".repeat(READ_CAP as usize))).unwrap();
        std::fs::write(d.path().join("gammal.md"), b"# M\xf6te").unwrap();
        let s = scan_all(d.path(), &[]);
        let get = |r: &str| s.notes.iter().find(|n| n.rel == r).unwrap().clone();
        assert!(get("stor.md").folded.len() <= READ_CAP as usize + 1024);
        assert!(get("stor.md").title.starts_with("aåå"));
        assert_eq!(get("gammal.md").title, "Möte");
    }

    #[test]
    fn new_and_renamed_files_never_replace_anything() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("Anteckningar");
        let a = create(&dir, "ett").unwrap();
        let b = create(&dir, "två").unwrap();
        assert_ne!(a, b);
        assert!(b.to_string_lossy().ends_with(" 2.md"));
        std::fs::write(dir.join("Möte.md"), "annans").unwrap();
        let moved = rename_free(&a, "Möte").unwrap();
        assert!(moved.ends_with("Möte 2.md") && !a.exists());
        assert_eq!(std::fs::read_to_string(moved).unwrap(), "ett");
        assert_eq!(std::fs::read_to_string(dir.join("Möte.md")).unwrap(), "annans");
        // Misslyckas flytten lämnas ingen tom fil efter sig.
        assert!(rename_free(&dir.join("borta.md"), "Ny").is_err());
        assert!(!dir.join("Ny.md").exists());
    }

    #[test]
    fn only_blank_notes_are_discarded() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.md");
        std::fs::write(&p, "# text").unwrap();
        assert!(!discard_blank(&p) && p.exists());
        std::fs::write(&p, "# ").unwrap();
        assert!(discard_blank(&p) && !p.exists());
    }

    /// Tusentals anteckningar: första läsningen och en omläsning utan ändringar.
    #[test]
    fn thousands_of_notes() {
        let d = tempfile::tempdir().unwrap();
        for i in 0..3000 {
            std::fs::write(d.path().join(format!("n{i}.md")), format!("# Anteckning {i}\n\n{}", "ord ".repeat(100))).unwrap();
        }
        let one = scan_all(d.path(), &[]);
        assert_eq!(one.notes.len(), 3000);
        let two = scan_all(d.path(), &one.notes);
        assert!(one.notes.iter().zip(&two.notes).all(|(a, b)| Arc::ptr_eq(a, b)));
        assert_eq!(super::super::arrange(&two.notes, "anteckning 2999", None, &[]).len(), 1);
    }
}
