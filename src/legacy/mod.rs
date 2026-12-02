//! Gamla dokumentformat (.doc, .rtf, .wpd, .wps): läses av Kladds egna läsare (`native`) till en
//! dokumentmodell som skrivs som .docx i minnet och öppnas i dokumentläget. Allt sker i en
//! bakgrundstråd. Kan Kladd inte läsa filen (okänt format, trasig fil) och LibreOffice finns,
//! konverterar LibreOffice den i stället. Gamla PowerPoint-filer (.ppt) konverteras alltid med
//! LibreOffice till .pptx och öppnas i presentationsvyn.

pub mod cfb;
pub mod doc;
pub mod model;
pub mod native;
#[cfg(test)]
pub mod oracle;
pub mod pict;
pub mod ooxml;
pub mod rtf;
pub mod works;
pub mod wpd;

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use egui::{Align2, Color32, Context, FontFamily, FontId, Rect, Stroke, pos2, vec2};

use crate::theme::Palette;
use crate::{i18n::t, tf};

/// Filändelser för äldre dokument (läses av Kladd; .ppt konverteras med LibreOffice).
pub const EXTENSIONS: &[&str] = &["doc", "rtf", "wpd", "wps", "wp", "wp5", "wp6", "wpt", "ppt"];

/// Så länge får en konvertering ta innan den avbryts.
pub const TIMEOUT: Duration = Duration::from_secs(120);

/// Gammal Word-fil (OLE2-behållare).
const OLE_MAGIC: [u8; 4] = [0xD0, 0xCF, 0x11, 0xE0];

/// Ska filen läsas som äldre dokument? Avgörs på filändelse och de första byten: en .doc som
/// egentligen är en zip (docx) eller vanlig text går den vanliga vägen, medan en .doc som egentligen
/// är RTF läses som RTF. Vilket format det är avgörs sedan på innehållet (`native::sniff`).
pub fn needs_conversion(path: &Path) -> bool {
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !EXTENSIONS.contains(&ext.as_str()) {
        return false;
    }
    let mut head = [0u8; 8];
    let n = std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut head)).unwrap_or(0);
    classify(&ext, &head[..n])
}

fn classify(ext: &str, head: &[u8]) -> bool {
    match ext {
        "ppt" => head.starts_with(&OLE_MAGIC),
        "doc" | "rtf" => head.starts_with(&OLE_MAGIC) || head.starts_with(b"{\\rtf") || head.starts_with(b"\xFFWPC"),
        "wpd" | "wps" => true,
        // Andra WordPerfect-ändelser bara när huvudet visar att det är WordPerfect.
        "wp" | "wp5" | "wp6" | "wpt" => head.starts_with(b"\xFFWPC"),
        _ => false,
    }
}

// ------------------------------------------------------------------ hitta LibreOffice

/// Fasta platser där LibreOffice brukar ligga om det inte finns i `PATH`.
fn fixed_locations() -> Vec<PathBuf> {
    if cfg!(windows) {
        vec![
            PathBuf::from(r"C:\Program Files\LibreOffice\program\soffice.exe"),
            PathBuf::from(r"C:\Program Files (x86)\LibreOffice\program\soffice.exe"),
        ]
    } else if cfg!(target_os = "macos") {
        vec![PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice")]
    } else {
        vec![PathBuf::from("/usr/lib/libreoffice/program/soffice"), PathBuf::from("/opt/libreoffice/program/soffice")]
    }
}

/// LibreOffice på den här datorn (`soffice`/`libreoffice` i `PATH`, annars de fasta platserna).
/// Med `KLADD_NO_SOFFICE=1` låtsas Kladd att LibreOffice saknas (för prov och kontroller).
pub fn find_soffice() -> Option<PathBuf> {
    if soffice_disabled(std::env::var_os("KLADD_NO_SOFFICE").as_deref()) {
        return None;
    }
    find_in(std::env::var_os("PATH").as_deref(), &fixed_locations())
}

/// Är LibreOffice avstängt med miljövariabeln (`1`, `true`, `ja` …; inte `0` eller tom)?
fn soffice_disabled(v: Option<&OsStr>) -> bool {
    v.is_some_and(|v| !v.is_empty() && v != "0" && !v.eq_ignore_ascii_case("false"))
}

/// Letar efter `soffice` eller `libreoffice` i katalogerna i `path` och sedan i `extras`.
pub fn find_in(path: Option<&OsStr>, extras: &[PathBuf]) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) { &["soffice.exe", "libreoffice.exe"] } else { &["soffice", "libreoffice"] };
    let in_path = path.into_iter().flat_map(std::env::split_paths).flat_map(|dir| names.iter().map(move |n| dir.join(n)));
    in_path.chain(extras.iter().cloned()).find(|p| p.is_file())
}

// ------------------------------------------------------------------ konvertering

/// `file://`-adress för en katalog (LibreOffices `-env:UserInstallation`).
pub fn file_url(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from(if s.starts_with('/') { "file://" } else { "file:///" });
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b':' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Formatet LibreOffice ska konvertera till: .pptx för presentationer, annars .docx.
pub fn target_ext(input: &Path) -> &'static str {
    let ext = input.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if ext == "ppt" { "pptx" } else { "docx" }
}

/// Argumenten till `soffice`. Eget användarprofil-bibliotek gör att en redan öppen LibreOffice inte
/// tar över anropet (då skulle konverteringen aldrig köras).
pub fn convert_args(profile: &Path, outdir: &Path, input: &Path) -> Vec<OsString> {
    vec![
        format!("-env:UserInstallation={}", file_url(profile)).into(),
        "--headless".into(),
        "--norestore".into(),
        "--nolockcheck".into(),
        "--convert-to".into(),
        target_ext(input).into(),
        "--outdir".into(),
        outdir.into(),
        input.into(),
    ]
}

/// Temporär katalog som tas bort när den släpps.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("kladd-lo-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Konverterar `input` till .docx (eller .pptx, se [`target_ext`]) med `soffice` och ger filens innehåll. Avbryts efter `timeout`.
pub fn convert(soffice: &Path, input: &Path, timeout: Duration) -> Result<Vec<u8>, String> {
    let tmp = TempDir::new().map_err(|e| tf!("Kunde inte skapa en temporär katalog: {e}", e = e))?;
    let out = tmp.0.join("ut");
    std::fs::create_dir_all(&out).map_err(|e| tf!("Kunde inte skapa en temporär katalog: {e}", e = e))?;
    let mut child = Command::new(soffice)
        .args(convert_args(&tmp.0.join("profil"), &out, input))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| tf!("Kunde inte starta LibreOffice: {e}", e = e))?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() > timeout => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(tf!("LibreOffice svarade inte inom {s} sekunder. Konverteringen avbröts.", s = timeout.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(tf!("Kunde inte starta LibreOffice: {e}", e = e)),
        }
    }
    let stem = input.file_stem().unwrap_or_default();
    let mut name = stem.to_os_string();
    name.push(".");
    name.push(target_ext(input));
    // Inte `with_extension`: "Rapport v1.2" skulle bli "Rapport v1.docx".
    let result = out.join(name);
    std::fs::read(&result).map_err(|_| t("LibreOffice kunde inte konvertera filen.").to_owned())
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Felet när en .ppt ska öppnas och LibreOffice saknas.
pub fn missing_message(path: &Path) -> String {
    let name = file_name(path);
    if target_ext(path) == "pptx" {
        return tf!("{name} kan bara öppnas med LibreOffice, som inte hittades. Installera det från libreoffice.org eller öppna filen i PowerPoint och spara som .pptx.", name = name);
    }
    unreadable_message(path)
}

/// Felet när Kladd inte kunde läsa ett äldre dokument och LibreOffice inte finns att ta till.
pub fn unreadable_message(path: &Path) -> String {
    tf!("Kladd kunde inte läsa {name}: formatet stöds inte eller filen är skadad. Med LibreOffice installerat (libreoffice.org) öppnar Kladd fler äldre format; annars kan du öppna filen i Word och spara som .docx.", name = file_name(path))
}

/// Felet när filen är lösenordsskyddad.
pub fn password_message(path: &Path) -> String {
    tf!("{name} är lösenordsskyddad. Kladd kan inte öppna krypterade dokument: ta bort lösenordet i Word och öppna filen igen.", name = file_name(path))
}

/// Notisen när LibreOffice har konverterat filen.
pub fn converted_note(path: &Path) -> String {
    let name = file_name(path);
    if target_ext(path) == "pptx" {
        return tf!("{name} konverterades med LibreOffice. Originalet ändras inte.", name = name);
    }
    tf!("{name} konverterades med LibreOffice. Originalet ändras inte: Spara som skapar en .docx.", name = name)
}

/// Notisen när Kladd själv har läst filen.
pub fn native_note(path: &Path) -> String {
    tf!("{name} lästes av Kladd. Originalet ändras inte: Spara som skapar en .docx.", name = file_name(path))
}

/// Prefix för läsarnas fel när filen är lösenordsskyddad (`Err("lösenord: …")`).
pub const PASSWORD_PREFIX: &str = "lösenord:";

/// Vem som läste filen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    Kladd,
    LibreOffice,
}

/// Nästa steg efter Kladds egen läsning.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Kladd läste filen (docx-byte).
    Done(Vec<u8>),
    /// Låt LibreOffice försöka.
    LibreOffice(PathBuf),
    /// Ge upp med det här felet.
    Fail(String),
}

/// Väljer nästa steg utifrån den inbyggda läsningen och om LibreOffice finns. Ett lösenordsskyddat
/// dokument går inte till LibreOffice (det kan inte heller öppna det utan lösenord).
pub fn after_native(path: &Path, native: Result<Vec<u8>, String>, soffice: Option<PathBuf>) -> Next {
    match native {
        Ok(docx) => Next::Done(docx),
        Err(e) if e.starts_with(PASSWORD_PREFIX) => Next::Fail(password_message(path)),
        Err(_) => match soffice {
            Some(s) => Next::LibreOffice(s),
            None => Next::Fail(unreadable_message(path)),
        },
    }
}

/// Kladds egen läsning av byten till docx. En panik i en läsare blir ett fel (då får LibreOffice försöka).
pub fn native_docx(bytes: &[u8]) -> Result<Vec<u8>, String> {
    std::panic::catch_unwind(|| native::convert(bytes)).unwrap_or_else(|_| Err("läsaren avbröts".into()))
}

/// Steget i en pågående öppning (för förloppsrutan).
const STAGE_NATIVE: u8 = 0;
const STAGE_SOFFICE: u8 = 1;

/// Öppnar filen: först Kladds egen läsare, sedan LibreOffice om den inte räckte. `.ppt` går direkt
/// till LibreOffice. Körs i bakgrundstråden.
pub fn open_file(path: &Path, soffice: Option<PathBuf>, stage: &AtomicU8) -> Outcome {
    if target_ext(path) == "pptx" {
        let Some(s) = soffice else { return Err(missing_message(path)) };
        stage.store(STAGE_SOFFICE, Ordering::Relaxed);
        return convert(&s, path, TIMEOUT).map(|b| (b, Reader::LibreOffice));
    }
    let bytes = std::fs::read(path).map_err(|e| tf!("Kunde inte läsa {name}: {e}", name = file_name(path), e = e))?;
    match after_native(path, native_docx(&bytes), soffice) {
        Next::Done(docx) => Ok((docx, Reader::Kladd)),
        Next::Fail(e) => Err(e),
        Next::LibreOffice(s) => {
            stage.store(STAGE_SOFFICE, Ordering::Relaxed);
            convert(&s, path, TIMEOUT).map(|b| (b, Reader::LibreOffice))
        }
    }
}

// ------------------------------------------------------------------ bakgrundstråd

/// Resultatet av en öppning: .docx- (eller .pptx-) byte och vem som läste filen.
pub type Outcome = Result<(Vec<u8>, Reader), String>;

struct Job {
    path: PathBuf,
    started: Instant,
    stage: Arc<AtomicU8>,
    rx: Receiver<Outcome>,
}

/// Öppningar av äldre dokument som pågår.
#[derive(Default)]
pub struct State {
    jobs: Vec<Job>,
}

impl State {
    pub fn is_converting(&self, path: &Path) -> bool {
        self.jobs.iter().any(|j| j.path == path)
    }

    /// Öppnar filen i en bakgrundstråd (`open_file`); `soffice` är reserven.
    pub fn spawn(&mut self, ctx: &Context, soffice: Option<PathBuf>, path: &Path) {
        let (tx, rx) = channel();
        let (p, ctx2) = (path.to_path_buf(), ctx.clone());
        let stage = Arc::new(AtomicU8::new(STAGE_NATIVE));
        let stage2 = stage.clone();
        std::thread::spawn(move || {
            let _ = tx.send(open_file(&p, soffice, &stage2));
            ctx2.request_repaint();
        });
        self.jobs.push(Job { path: path.to_path_buf(), started: Instant::now(), stage, rx });
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    /// Färdiga konverteringar (och fel).
    pub fn poll(&mut self, ctx: &Context) -> Vec<(PathBuf, Outcome)> {
        let mut done = Vec::new();
        let mut i = 0;
        while i < self.jobs.len() {
            match self.jobs[i].rx.try_recv() {
                Ok(r) => done.push((self.jobs.remove(i).path, r)),
                Err(TryRecvError::Empty) => i += 1,
                Err(TryRecvError::Disconnected) => {
                    done.push((self.jobs.remove(i).path, Err(t("Konverteringen avbröts.").to_owned())));
                }
            }
        }
        if !self.jobs.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        done
    }

    /// Ruta nere till vänster ("Läser …" / "Konverterar …") med en löpande stapel och tidsgränsen.
    pub fn show_progress(&self, ctx: &Context, p: &Palette) {
        let Some(j) = self.jobs.first() else { return };
        let name = j.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let secs = j.started.elapsed().as_secs();
        egui::Area::new(egui::Id::unique("kladd-legacy-progress"))
            .anchor(Align2::LEFT_BOTTOM, vec2(16.0, -44.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let font = FontId::new(13.0, FontFamily::Proportional);
                let msg = if j.stage.load(Ordering::Relaxed) == STAGE_SOFFICE {
                    tf!("Konverterar {name} med LibreOffice … {s} s", name = name, s = secs)
                } else {
                    tf!("Läser {name} … {s} s", name = name, s = secs)
                };
                let galley = ui.painter().layout_no_wrap(msg, font, p.text);
                let size = vec2(galley.size().x.max(220.0) + 24.0, galley.size().y + 30.0);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                ui.painter().rect_filled(rect, 8.0, p.surface);
                ui.painter().rect_stroke(rect, 8.0, Stroke::new(1.0, p.line), egui::StrokeKind::Inside);
                ui.painter().galley(pos2(rect.left() + 12.0, rect.top() + 8.0), galley, p.text);
                let bar = Rect::from_min_size(pos2(rect.left() + 12.0, rect.bottom() - 12.0), vec2(size.x - 24.0, 4.0));
                ui.painter().rect_filled(bar, 2.0, Color32::from_rgba_unmultiplied(128, 128, 128, 60));
                // Vet inte hur lång tid det tar: stapeln visar tiden mot tidsgränsen.
                let frac = (j.started.elapsed().as_secs_f32() / TIMEOUT.as_secs_f32()).clamp(0.02, 1.0);
                ui.painter().rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * frac, 4.0)), 2.0, p.accent);
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Document;

    #[test]
    fn detects_what_to_convert() {
        assert!(classify("doc", &OLE_MAGIC));
        assert!(!classify("doc", b"PK\x03\x04"));
        assert!(!classify("doc", b"Vanlig text"));
        assert!(classify("rtf", b"{\\rtf1\\ansi"));
        assert!(!classify("rtf", b"just text"));
        assert!(classify("wpd", b"\xFFWPC"));
        assert!(!classify("txt", &OLE_MAGIC));
        // En .doc som egentligen är RTF (vanligt från äldre program) läses som RTF.
        assert!(classify("doc", b"{\\rtf1"));
        assert!(!classify("ppt", b"{\\rtf1"));
        // WordPerfect med andra ändelser, men bara med WordPerfect-huvud.
        assert!(classify("wp", b"\xFFWPC\x10\x00"));
        assert!(classify("wp5", b"\xFFWPC"));
        assert!(!classify("wp", b"vanlig text"));
    }

    #[test]
    fn libreoffice_can_be_disabled_with_an_env_value() {
        assert!(!soffice_disabled(None));
        assert!(!soffice_disabled(Some(OsStr::new(""))));
        assert!(!soffice_disabled(Some(OsStr::new("0"))));
        assert!(!soffice_disabled(Some(OsStr::new("false"))));
        assert!(soffice_disabled(Some(OsStr::new("1"))));
        assert!(soffice_disabled(Some(OsStr::new("ja"))));
    }

    #[test]
    fn native_first_then_libreoffice_then_a_clear_error() {
        let p = Path::new("/h/brev.doc");
        let so = Some(PathBuf::from("/usr/bin/soffice"));
        assert_eq!(after_native(p, Ok(b"DOCX".to_vec()), so.clone()), Next::Done(b"DOCX".to_vec()));
        assert_eq!(after_native(p, Err("okänt format".into()), so.clone()), Next::LibreOffice(PathBuf::from("/usr/bin/soffice")));
        let Next::Fail(e) = after_native(p, Err("okänt format".into()), None) else { panic!() };
        assert!(e.contains("brev.doc") && e.contains("libreoffice.org") && !e.contains("kan bara öppnas"), "{e}");
        // Lösenordsskyddat: ingen LibreOffice-reserv, och felet säger varför.
        let Next::Fail(e) = after_native(p, Err("lösenord: RC4".into()), so) else { panic!() };
        assert!(e.contains("lösenordsskyddad"), "{e}");
    }

    #[test]
    fn open_file_reads_rtf_itself_and_gives_up_cleanly_on_garbage() {
        let stage = AtomicU8::new(STAGE_NATIVE);
        let (docx, who) = open_file(&data("aldre-brev.rtf"), None, &stage).unwrap();
        assert_eq!(who, Reader::Kladd);
        assert_eq!(stage.load(Ordering::Relaxed), STAGE_NATIVE);
        let doc = Document::from_native(1, &data("aldre-brev.rtf"), docx).unwrap();
        assert!(doc.text.contains("**skörden**") && doc.text.contains("*någonsin*") && doc.text.contains("Åsa och Örjan från Västerås"), "{}", doc.text);
        assert!(doc.docx && doc.word_view && doc.needs_save_as() && !doc.dirty);
        assert!(doc.open_note.as_deref().is_some_and(|n| n.contains("lästes av Kladd")), "{:?}", doc.open_note);
        // En trasig OLE-fil som ingen läsare känner igen, utan LibreOffice: tydligt fel.
        let dir = TempDir::new().unwrap();
        let bad = dir.0.join("trasig.doc");
        std::fs::write(&bad, [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 1, 2, 3]).unwrap();
        let e = open_file(&bad, None, &stage).unwrap_err();
        assert!(e.contains("trasig.doc") && e.contains("libreoffice.org"), "{e}");
        // .ppt utan LibreOffice: samma fel som förut.
        let ppt = dir.0.join("bilder.ppt");
        std::fs::write(&ppt, OLE_MAGIC).unwrap();
        assert!(open_file(&ppt, None, &stage).unwrap_err().contains("PowerPoint"));
    }

    #[test]
    fn needs_conversion_reads_the_file() {
        let dir = TempDir::new().unwrap();
        let ole = dir.0.join("a.DOC");
        std::fs::write(&ole, [0xD0, 0xCF, 0x11, 0xE0, 0, 0, 0, 0, 1]).unwrap();
        assert!(needs_conversion(&ole));
        let zip = dir.0.join("b.doc");
        std::fs::write(&zip, b"PK\x03\x04....").unwrap();
        assert!(!needs_conversion(&zip));
        assert!(!needs_conversion(&dir.0.join("saknas.rtf")));
        assert!(!needs_conversion(&dir.0.join("c.txt")));
    }

    #[test]
    fn finds_soffice_in_path_and_extras() {
        let dir = TempDir::new().unwrap();
        let bin = dir.0.join(if cfg!(windows) { "soffice.exe" } else { "soffice" });
        std::fs::write(&bin, b"").unwrap();
        let other = dir.0.join("tom");
        std::fs::create_dir_all(&other).unwrap();
        let path = std::env::join_paths([&other, &dir.0]).unwrap();
        assert_eq!(find_in(Some(&path), &[]), Some(bin.clone()));
        assert_eq!(find_in(None, std::slice::from_ref(&bin)), Some(bin.clone()));
        assert_eq!(find_in(Some(other.as_os_str()), &[other.join("nej")]), None);
        assert_eq!(find_in(None, &[]), None);
    }

    #[test]
    fn builds_the_command() {
        assert_eq!(file_url(Path::new("/tmp/a b/profil")), "file:///tmp/a%20b/profil");
        assert_eq!(file_url(Path::new(r"C:\Temp\p")), "file:///C:/Temp/p");
        let args = convert_args(Path::new("/tmp/x/profil"), Path::new("/tmp/x/ut"), Path::new("/h/brev.doc"));
        let s: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(s[0], "-env:UserInstallation=file:///tmp/x/profil");
        assert!(s.contains(&"--headless".to_owned()));
        let at = s.iter().position(|a| a == "--convert-to").unwrap();
        assert_eq!(s[at + 1], "docx");
        let at = s.iter().position(|a| a == "--outdir").unwrap();
        assert_eq!(s[at + 1], "/tmp/x/ut");
        assert_eq!(s.last().unwrap(), "/h/brev.doc");
    }

    #[test]
    fn missing_libreoffice_error_is_clear() {
        let m = missing_message(Path::new("/h/brev.doc"));
        assert!(m.contains("brev.doc") && m.contains("LibreOffice") && m.contains("libreoffice.org"), "{m}");
    }

    #[test]
    fn failing_converter_gives_an_error_not_a_panic() {
        let dir = TempDir::new().unwrap();
        let input = dir.0.join("x.doc");
        std::fs::write(&input, [0xD0, 0xCF, 0x11, 0xE0]).unwrap();
        // Finns inte alls.
        assert!(convert(&dir.0.join("saknas"), &input, Duration::from_secs(5)).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Ett program som lyckas men inte skriver någon fil.
            let ok = dir.0.join("true.sh");
            std::fs::write(&ok, "#!/bin/sh\nexit 0\n").unwrap();
            std::fs::set_permissions(&ok, std::fs::Permissions::from_mode(0o755)).unwrap();
            let e = convert(&ok, &input, Duration::from_secs(5)).unwrap_err();
            assert!(e.contains("LibreOffice"), "{e}");
            // Ett program som hänger sig: tidsgränsen avbryter det.
            let hang = dir.0.join("hang.sh");
            std::fs::write(&hang, "#!/bin/sh\nexec sleep 30\n").unwrap();
            std::fs::set_permissions(&hang, std::fs::Permissions::from_mode(0o755)).unwrap();
            let t0 = Instant::now();
            let e = convert(&hang, &input, Duration::from_millis(300)).unwrap_err();
            assert!(t0.elapsed() < Duration::from_secs(10) && e.contains("svarade inte"), "{e}");
            // Ett program som skriver resultatet.
            let fake = dir.0.join("fake.sh");
            std::fs::write(&fake, "#!/bin/sh\nfor a; do last=\"$a\"; done\nprev=\"\"\nfor a; do [ \"$prev\" = \"--outdir\" ] && out=\"$a\"; prev=\"$a\"; done\nprintf 'DOCX' > \"$out/x.docx\"\n").unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(convert(&fake, &input, Duration::from_secs(5)).unwrap(), b"DOCX");
        }
    }

    fn data(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name)
    }

    #[test]
    fn plain_loader_reads_rtf_natively_and_gives_a_clear_error_for_unreadable_doc() {
        // Även vägar som inte går via bakgrundstråden (återställning, versioner) läser själva.
        let doc = Document::load(1, &data("aldre-brev.rtf")).unwrap();
        assert!(doc.text.contains("Västerås") && doc.needs_save_as(), "{}", doc.text);
        let dir = TempDir::new().unwrap();
        let bad = dir.0.join("trasig.doc");
        std::fs::write(&bad, [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 9, 9, 9]).unwrap();
        let e = Document::load(1, &bad).err().unwrap();
        assert!(e.contains("trasig.doc") && e.contains("LibreOffice"), "{e}");
    }

    /// Konverterar de riktiga filerna med LibreOffice (kör med `cargo test -- --ignored`).
    #[test]
    #[ignore = "kräver LibreOffice"]
    fn soffice_converts_doc_and_rtf() {
        let Some(soffice) = find_soffice() else {
            eprintln!("hoppar över: LibreOffice saknas");
            return;
        };
        for name in ["aldre-brev.doc", "aldre-brev.rtf"] {
            let path = data(name);
            assert!(needs_conversion(&path), "{name}");
            let docx = convert(&soffice, &path, TIMEOUT).unwrap_or_else(|e| panic!("{name}: {e}"));
            let doc = Document::from_converted(1, &path, docx).unwrap();
            assert!(doc.text.contains("Brev om äppelskörden") && doc.text.contains("Västerås"), "{name}: {}", doc.text);
            assert!(doc.docx && doc.word_view && doc.needs_save_as() && !doc.dirty, "{name}");
            assert!(doc.open_note.as_deref().is_some_and(|n| n.contains("LibreOffice")));
            assert_eq!(doc.path.as_deref(), Some(path.as_path()));
        }
    }
}
