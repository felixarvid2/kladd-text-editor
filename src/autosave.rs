//! Automatisk sparning: ändrade flikar med sökväg sparas till sin egen fil en stund efter att
//! skrivandet stannat och när fönstret tappar fokus eller fliken byts. Reglerna för vad som får
//! sparas automatiskt och kontrollen av att filen inte ändrats på disk ligger här som rena funktioner.

use std::collections::HashMap;
use std::path::Path;
use std::time::SystemTime;

use crate::doc::Document;
use crate::tf;

/// Sekunder utan ändringar innan en flik sparas.
pub const DELAY_SECS: f64 = 2.0;
/// Samma för en anteckning (`notes/`), som alltid sparas automatiskt.
pub const NOTE_DELAY_SECS: f64 = 1.0;

/// Ändringstid och storlek, som när filen öppnades eller senast sparades av Kladd.
pub type Stamp = (SystemTime, u64);

pub fn stamp_of(path: &Path) -> Option<Stamp> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Filer upp till så här stora läses om och jämförs på innehåll innan en automatisk sparning skriver över dem.
/// Större filer jämförs bara på stämpel (ändringstid och storlek): en ändring av samma storlek inom
/// tidsstämpelns upplösning kan då missas, men att läsa om hundratals MiB vid varje sparning vore dyrare.
pub const FINGERPRINT_MAX: u64 = 16 * 1024 * 1024;

/// Kontrollsumma av filens bytes (std:s `DefaultHasher`; ingen snabbare hash finns bland beroendena).
pub fn fingerprint_of(bytes: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    h.finish()
}

/// Kontrollsumman av filen på disk, om den är högst `limit` byte och går att läsa.
pub(crate) fn fingerprint_file(path: &Path, limit: u64) -> Option<u64> {
    if std::fs::metadata(path).ok()?.len() > limit {
        return None;
    }
    std::fs::read(path).ok().map(|b| fingerprint_of(&b))
}

/// Det som avgör om en flik får sparas automatiskt.
#[derive(Clone, Copy, Debug, Default)]
pub struct Facts {
    pub dirty: bool,
    pub has_path: bool,
    pub needs_save_as: bool,
    pub pdf_viewer: bool,
    /// PDF som öppnats som text: att spara skriver om hela PDF:en.
    pub converted_pdf: bool,
    /// Word/ODT med innehåll som Kladd inte kan skriva tillbaka.
    pub has_dropped: bool,
}

impl Facts {
    pub fn of(doc: &Document) -> Self {
        Self {
            dirty: doc.dirty,
            has_path: doc.path.is_some(),
            needs_save_as: doc.needs_save_as(),
            pdf_viewer: doc.pdfv.is_some(),
            converted_pdf: doc.pdf,
            has_dropped: !doc.docx_dropped.is_empty(),
        }
    }
}

/// Sant om fliken får sparas automatiskt. Allt som ger dataförlust eller kräver ett aktivt val
/// (Spara som, varningsdialogen) sparas bara med ett uttryckligt Spara.
pub fn eligible(f: &Facts) -> bool {
    f.dirty && f.has_path && !f.needs_save_as && !f.pdf_viewer && !f.converted_pdf && !f.has_dropped
}

/// Hur filen på disk förhåller sig till det Kladd senast såg.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Disk {
    Unchanged,
    /// Ändrad av någon annan sedan den öppnades eller sparades.
    Changed,
    /// Borttagen eller flyttad.
    Missing,
}

pub fn check_disk(recorded: Option<Stamp>, current: Option<Stamp>) -> Disk {
    match (recorded, current) {
        (_, None) if recorded.is_some() => Disk::Missing,
        (a, b) if a == b => Disk::Unchanged,
        _ => Disk::Changed,
    }
}

/// Som `check_disk`, men en fil vars stämpel ser oförändrad ut läses om (högst `limit` byte) och
/// jämförs mot kontrollsumman av det Kladd senast läste eller skrev. Saknas kontrollsumma, eller är
/// filen större än `limit`, gäller bara stämpeln.
pub fn check_disk_content(path: &Path, recorded: Option<Stamp>, fingerprint: Option<u64>, limit: u64) -> Disk {
    let state = check_disk(recorded, stamp_of(path));
    match (state, recorded, fingerprint) {
        (Disk::Unchanged, Some((_, len)), Some(fp)) if len <= limit => match fingerprint_file(path, limit) {
            Some(now) if now == fp => Disk::Unchanged,
            // Annat innehåll, eller filen gick inte att läsa: spara inte i blindo.
            _ => Disk::Changed,
        },
        _ => state,
    }
}

/// Sant när tystnaden efter senaste ändringen räckt.
pub fn due(last_change: f64, now: f64, delay: f64) -> bool {
    now - last_change >= delay
}

/// Läge för den automatiska sparningen i appen.
#[derive(Default)]
pub struct Autosave {
    stamps: HashMap<u64, Stamp>,
    /// Kontrollsumma av filens bytes när Kladd senast läste eller skrev den (saknas för stora filer).
    fingerprints: HashMap<u64, u64>,
    /// Senast sedda textens hash och tidpunkten den ändrades, för den aktiva fliken.
    seen: HashMap<u64, (u64, f64)>,
    /// Flikar där en notis om ändring på disk redan visats (med stämpeln den gällde).
    warned: HashMap<u64, NoticeKey>,
    /// Flikar vars senaste automatiska sparning misslyckades, med textens hash (så att felet inte upprepas).
    failed: HashMap<u64, u64>,
    last_active: Option<u64>,
    had_focus: bool,
    /// Stora texter: senast beräknade hash och när (hashas högst två gånger i sekunden).
    big_hash: HashMap<u64, (f64, u64)>,
}

/// Vad en notis om ändring på disk gällde: stämpeln och, när filen gick att läsa, kontrollsumman av innehållet.
/// Två olika externa ändringar med samma stämpel ger då två notiser.
type NoticeKey = (Option<Stamp>, Option<u64>);

fn notice_key(path: &Path) -> NoticeKey {
    (stamp_of(path), fingerprint_file(path, FINGERPRINT_MAX))
}

/// Något som appen ska göra efter en genomgång.
pub enum Step {
    /// Spara fliken med detta id automatiskt.
    Save(u64),
    /// Visa en notis (filen har ändrats på disk).
    Notice(String),
}

fn hash(doc: &Document) -> u64 {
    if let Some(book) = &doc.excel { return book.revision(); }
    // Samma som förut för vanliga texter; stora texter får en snabb hash (`doc::hash_text`).
    crate::doc::hash_text(&doc.text)
}

impl Autosave {
    /// Minns filens stämpel (vid öppning och efter varje sparning).
    pub fn record_stamp(&mut self, doc_id: u64, path: &Path) {
        self.record_stamp_with(doc_id, path, None);
    }

    /// Som `record_stamp`; `bytes` är filens innehåll om anroparen redan har läst det (annars läses den här).
    pub fn record_stamp_with(&mut self, doc_id: u64, path: &Path, bytes: Option<&[u8]>) {
        let fp = match bytes {
            Some(b) if b.len() as u64 <= FINGERPRINT_MAX => Some(fingerprint_of(b)),
            Some(_) => None,
            None => fingerprint_file(path, FINGERPRINT_MAX),
        };
        match fp {
            Some(f) => {
                self.fingerprints.insert(doc_id, f);
            }
            None => {
                self.fingerprints.remove(&doc_id);
            }
        }
        match stamp_of(path) {
            Some(s) => {
                self.stamps.insert(doc_id, s);
            }
            None => {
                self.stamps.remove(&doc_id);
            }
        }
        self.warned.remove(&doc_id);
        self.seen.remove(&doc_id);
        self.failed.remove(&doc_id);
    }

    /// Kom ihåg att sparningen av den här texten misslyckades: nytt försök först när texten ändras.
    pub fn mark_failed(&mut self, doc: &Document) {
        self.failed.insert(doc.id, hash(doc));
    }

    pub fn forget(&mut self, doc_id: u64) {
        self.big_hash.remove(&doc_id);
        self.failed.remove(&doc_id);
        self.stamps.remove(&doc_id);
        self.fingerprints.remove(&doc_id);
        self.seen.remove(&doc_id);
        self.warned.remove(&doc_id);
    }

    /// Filens stämpel när Kladd senast läste eller skrev den.
    pub fn stamp(&self, doc_id: u64) -> Option<Stamp> {
        self.stamps.get(&doc_id).copied()
    }

    /// Jämför mot disken. `Unchanged` betyder att det är säkert att skriva.
    pub fn disk_state(&self, doc_id: u64, path: &Path) -> Disk {
        match self.stamps.get(&doc_id) {
            // Okänd stämpel (borde inte hända): spara inte i blindo.
            None if stamp_of(path).is_some() => Disk::Changed,
            recorded => check_disk_content(path, recorded.copied(), self.fingerprints.get(&doc_id).copied(), FINGERPRINT_MAX),
        }
    }

    /// Går igenom flikarna och ger vad som ska göras. `now` är egui-tid i sekunder.
    #[cfg(test)]
    pub fn poll(&mut self, docs: &[Document], active: usize, now: f64, focused: bool, enabled: bool) -> Vec<Step> {
        self.poll_with(docs, active, now, focused, enabled, &|_| false)
    }

    /// Som `poll`; flikar som `note` säger ja till sparas även när `enabled` är falskt, och efter en kortare paus.
    pub fn poll_with(&mut self, docs: &[Document], active: usize, now: f64, focused: bool, enabled: bool, note: &dyn Fn(&Document) -> bool) -> Vec<Step> {
        let eligible = |d: &Document| (enabled || note(d)) && eligible(&Facts::of(d));
        let active_id = docs.get(active).map(|d| d.id);
        let lost_focus = self.had_focus && !focused;
        let switched = self.last_active.is_some() && self.last_active != active_id;
        let prev_active = self.last_active;
        self.had_focus = focused;
        self.last_active = active_id;
        if !enabled && !docs.iter().any(note) {
            self.seen.clear();
            return Vec::new();
        }
        let mut ids: Vec<u64> = Vec::new();
        if lost_focus {
            ids.extend(docs.iter().filter(|d| eligible(d)).map(|d| d.id));
        }
        if switched {
            ids.extend(prev_active.filter(|id| docs.iter().any(|d| d.id == *id && eligible(d))));
        }
        if let Some(doc) = docs.get(active) {
            if eligible(doc) {
                let h = match self.big_hash.get(&doc.id) {
                    Some(&(at, h)) if doc.text.len() >= crate::bigtext::BIG_BYTES && now - at < 0.5 => h,
                    _ => {
                        let h = hash(doc);
                        self.big_hash.insert(doc.id, (now, h));
                        h
                    }
                };
                let entry = self.seen.entry(doc.id).or_insert((h, now));
                if entry.0 != h {
                    *entry = (h, now);
                }
                if due(entry.1, now, if note(doc) { NOTE_DELAY_SECS } else { DELAY_SECS }) {
                    ids.push(doc.id);
                }
            } else {
                self.seen.remove(&doc.id);
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.retain(|id| {
            let text = docs.iter().find(|d| d.id == *id).map(hash);
            self.failed.get(id).is_none_or(|h| Some(*h) != text)
        });
        let mut steps = Vec::new();
        for id in ids {
            let Some(path) = docs.iter().find(|d| d.id == id).and_then(|d| d.path.as_deref()) else { continue };
            match self.disk_state(id, path) {
                Disk::Unchanged => steps.push(Step::Save(id)),
                state => {
                    let current = notice_key(path);
                    // Visa notisen en gång per ändring, inte varannan sekund.
                    if self.warned.get(&id) != Some(&current) {
                        self.warned.insert(id, current);
                        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                        steps.push(Step::Notice(if state == Disk::Missing {
                            tf!("{name} har tagits bort. Sparar inte automatiskt. Spara manuellt för att skriva över.", name = name)
                        } else {
                            tf!("{name} har ändrats på disk. Sparar inte automatiskt. Spara manuellt för att skriva över.", name = name)
                        }));
                    }
                }
            }
            // Ett nytt försök tidigast efter nästa ändring.
            self.seen.remove(&id);
        }
        steps
    }

    /// Sant om appen behöver väckas igen för att tiden ska kunna löpa ut.
    pub fn pending(&self) -> bool {
        !self.seen.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn ok() -> Facts {
        Facts { dirty: true, has_path: true, ..Facts::default() }
    }

    #[test]
    fn plain_dirty_file_with_path_is_eligible() {
        assert!(eligible(&ok()));
    }

    #[test]
    fn clean_or_untitled_tabs_are_never_saved() {
        assert!(!eligible(&Facts { dirty: false, ..ok() }));
        assert!(!eligible(&Facts { has_path: false, ..ok() }));
    }

    #[test]
    fn lossy_or_readonly_formats_need_an_explicit_save() {
        assert!(!eligible(&Facts { needs_save_as: true, ..ok() }));
        assert!(!eligible(&Facts { pdf_viewer: true, ..ok() }));
        assert!(!eligible(&Facts { converted_pdf: true, ..ok() }));
        assert!(!eligible(&Facts { has_dropped: true, ..ok() }));
    }

    #[test]
    fn facts_follow_the_document() {
        let mut d = Document::new_untitled(1, 1);
        d.dirty = true;
        assert!(!eligible(&Facts::of(&d)), "namnlös");
        d.path = Some("/tmp/x.txt".into());
        assert!(eligible(&Facts::of(&d)));
        d.docx = true;
        d.docx_dropped = vec!["bilder"];
        assert!(!eligible(&Facts::of(&d)));
        d.docx_dropped.clear();
        d.path = Some("/tmp/x.docm".into());
        assert!(!eligible(&Facts::of(&d)), "makron kräver Spara som");
        d.pdf = true;
        d.path = Some("/tmp/x.pdf".into());
        d.docx = false;
        assert!(!eligible(&Facts::of(&d)));
    }

    fn stamp(secs: u64, len: u64) -> Stamp {
        (SystemTime::UNIX_EPOCH + Duration::from_secs(secs), len)
    }

    #[test]
    fn mtime_or_size_change_is_a_conflict() {
        assert_eq!(check_disk(Some(stamp(5, 10)), Some(stamp(5, 10))), Disk::Unchanged);
        assert_eq!(check_disk(Some(stamp(5, 10)), Some(stamp(6, 10))), Disk::Changed);
        assert_eq!(check_disk(Some(stamp(5, 10)), Some(stamp(5, 11))), Disk::Changed);
        assert_eq!(check_disk(Some(stamp(5, 10)), None), Disk::Missing);
        assert_eq!(check_disk(None, None), Disk::Unchanged);
        assert_eq!(check_disk(None, Some(stamp(5, 10))), Disk::Changed);
    }

    fn disk_file(name: &str, content: &[u8]) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("kladd-fp-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, content).unwrap();
        (dir, file)
    }

    #[test]
    fn same_size_external_change_is_caught_by_fingerprint() {
        let (dir, file) = disk_file("same", b"abcd");
        let stamp = stamp_of(&file);
        let fp = Some(fingerprint_of(b"abcd"));
        // Samma längd och, med tvingad stämpel, samma ändringstid: bara innehållet skiljer.
        std::fs::write(&file, b"abce").unwrap();
        let mtime = stamp.unwrap().0;
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(mtime).unwrap();
        assert_eq!(stamp_of(&file), stamp, "förutsättning: stämpeln är densamma");
        assert_eq!(check_disk_content(&file, stamp, None, FINGERPRINT_MAX), Disk::Unchanged, "stämpeln ensam missar det");
        assert_eq!(check_disk_content(&file, stamp, fp, FINGERPRINT_MAX), Disk::Changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn different_size_is_detected() {
        let (dir, file) = disk_file("size", b"abcd");
        let (stamp, fp) = (stamp_of(&file), Some(fingerprint_of(b"abcd")));
        std::fs::write(&file, b"abcdef").unwrap();
        assert_eq!(check_disk_content(&file, stamp, fp, FINGERPRINT_MAX), Disk::Changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unchanged_file_passes() {
        let (dir, file) = disk_file("same-ok", b"abcd");
        let (stamp, fp) = (stamp_of(&file), Some(fingerprint_of(b"abcd")));
        assert_eq!(check_disk_content(&file, stamp, fp, FINGERPRINT_MAX), Disk::Unchanged);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_over_limit_falls_back_to_metadata() {
        let (dir, file) = disk_file("big", b"abcd");
        let stamp = stamp_of(&file);
        let fp = Some(fingerprint_of(b"abcd"));
        std::fs::write(&file, b"abce").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(stamp.unwrap().0).unwrap();
        // Gränsen under filens storlek: ingen omläsning, alltså missas ändringen med samma stämpel.
        assert_eq!(check_disk_content(&file, stamp, fp, 3), Disk::Unchanged);
        // Men en ändrad storlek fångas fortfarande av stämpeln.
        std::fs::write(&file, b"abcdef").unwrap();
        assert_eq!(check_disk_content(&file, stamp, fp, 3), Disk::Changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_file_is_missing() {
        let (dir, file) = disk_file("gone", b"abcd");
        let (stamp, fp) = (stamp_of(&file), Some(fingerprint_of(b"abcd")));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(check_disk_content(&file, stamp, fp, FINGERPRINT_MAX), Disk::Missing);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn record_stamp_remembers_content_for_disk_state() {
        let (dir, file) = disk_file("rec", b"abcd");
        let mut a = Autosave::default();
        a.record_stamp(1, &file);
        assert_eq!(a.disk_state(1, &file), Disk::Unchanged);
        let stamp = stamp_of(&file).unwrap();
        std::fs::write(&file, b"abce").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(stamp.0).unwrap();
        assert_eq!(a.disk_state(1, &file), Disk::Changed);
        // Kladd skriver själv: nya bytes blir den nya utgångspunkten.
        a.record_stamp_with(1, &file, Some(b"abce"));
        assert_eq!(a.disk_state(1, &file), Disk::Unchanged);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn notice_key_tells_same_stamp_changes_apart() {
        let (dir, file) = disk_file("notice", b"abcd");
        let stamp = stamp_of(&file).unwrap();
        let first = notice_key(&file);
        std::fs::write(&file, b"abce").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(stamp.0).unwrap();
        let second = notice_key(&file);
        assert_eq!(first.0, second.0, "samma stämpel");
        assert_ne!(first, second);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn due_after_two_seconds_of_silence() {
        assert!(!due(10.0, 11.9, DELAY_SECS));
        assert!(due(10.0, 12.0, DELAY_SECS));
    }

    fn dirty_doc(id: u64, path: &Path) -> Document {
        let mut d = Document::new_untitled(id, 1);
        d.path = Some(path.to_path_buf());
        d.text = "ändrad".into();
        d.dirty = true;
        d
    }

    #[test]
    fn poll_saves_after_silence_and_resets_on_typing() {
        let dir = std::env::temp_dir().join(format!("kladd-auto-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let mut a = Autosave::default();
        a.record_stamp(1, &file);
        let mut docs = vec![dirty_doc(1, &file)];
        assert!(a.poll(&docs, 0, 0.0, true, true).is_empty());
        assert!(a.pending());
        docs[0].text.push('!');
        assert!(a.poll(&docs, 0, 1.5, true, true).is_empty(), "ny ändring startar om tiden");
        assert!(a.poll(&docs, 0, 3.0, true, true).is_empty());
        let steps = a.poll(&docs, 0, 3.6, true, true);
        assert!(matches!(steps.as_slice(), [Step::Save(1)]));
        // Avstängd: inget sparas och inget väntar.
        let mut b = Autosave::default();
        b.record_stamp(1, &file);
        assert!(b.poll(&docs, 0, 0.0, true, false).is_empty());
        assert!(b.poll(&docs, 0, 10.0, true, false).is_empty());
        assert!(!b.pending());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_saves_on_focus_loss_and_tab_switch() {
        let dir = std::env::temp_dir().join(format!("kladd-auto2-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (f1, f2) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&f1, "x").unwrap();
        std::fs::write(&f2, "y").unwrap();
        let mut a = Autosave::default();
        a.record_stamp(1, &f1);
        a.record_stamp(2, &f2);
        let docs = vec![dirty_doc(1, &f1), dirty_doc(2, &f2)];
        assert!(a.poll(&docs, 0, 0.0, true, true).is_empty());
        // Flikbyte: den förra sparas direkt.
        let steps = a.poll(&docs, 1, 0.1, true, true);
        assert!(matches!(steps.as_slice(), [Step::Save(1)]));
        // Fokus förlorat: alla ändrade flikar sparas.
        let steps = a.poll(&docs, 1, 0.2, false, true);
        assert!(matches!(steps.as_slice(), [Step::Save(1), Step::Save(2)]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn poll_refuses_changed_file_and_warns_once() {
        let dir = std::env::temp_dir().join(format!("kladd-auto3-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, "x").unwrap();
        let mut a = Autosave::default();
        a.record_stamp(1, &file);
        std::fs::write(&file, "ändrad av någon annan").unwrap();
        let docs = vec![dirty_doc(1, &file)];
        let _ = a.poll(&docs, 0, 0.0, true, true);
        let steps = a.poll(&docs, 0, 2.5, true, true);
        assert!(matches!(steps.as_slice(), [Step::Notice(_)]));
        let _ = a.poll(&docs, 0, 3.0, true, true);
        assert!(a.poll(&docs, 0, 6.0, true, true).is_empty(), "samma ändring varnar inte igen");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
