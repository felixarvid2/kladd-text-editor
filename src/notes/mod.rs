//! Anteckningsläget: en mapp med vanliga Markdown-filer som visas som anteckningar i en sidopanel.
//!
//! * `text.rs`: titel, förhandsrad, filnamn, sökning och datum (rena funktioner).
//! * `files.rs`: läsning av mappen, nya filer och namnbyten som aldrig skriver över något.
//! * `panel.rs`: ritningen av panelen; den ger tillbaka vad användaren bad om.
//! * `glue.rs`: kopplingen till appen (flikar, autosparning, dialoger). Undermodul till `app`.
//! * `tests.rs`: gränssnittstesterna (undermodul till `glue`).
//!
//! En anteckning är alltid en vanlig fil i en vanlig flik. Det enda som sparas utanför filerna är mappens
//! sökväg och vilka anteckningar som är fästa (`Settings`).

pub mod files;
pub mod panel;
pub mod text;

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;

use crate::i18n::{self, Lang, t};
use files::{Note, Scan};

/// Så ofta (sekunder) mappen läses om medan fönstret har fokus, som filträdet i `workspace.rs`.
pub const REFRESH_SECS: f64 = 3.0;

/// Det som kommandoraden kan be om (även av ett Kladd som redan är öppet, se `single.rs`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Start {
    /// `--notes`: visa anteckningarna.
    Show,
    /// `--new-note`: börja på en ny anteckning.
    New,
}

/// Standardmappen: *Anteckningar* (eller *Notes*) i dokumentmappen, annars i hemmappen. Finns bara den
/// andra språkversionen används den, så att ett språkbyte inte får anteckningarna att försvinna.
pub fn default_dir() -> PathBuf {
    default_dir_in(&crate::platform::documents_dir().or_else(crate::platform::home_dir).unwrap_or_else(|| PathBuf::from(".")))
}

fn default_dir_in(base: &Path) -> PathBuf {
    let dir = base.join(t("Anteckningar"));
    let other = base.join(i18n::translate("Anteckningar", if i18n::lang() == Lang::Sv { Lang::En } else { Lang::Sv }));
    if !dir.is_dir() && other.is_dir() { other } else { dir }
}

/// Anteckningarnas sökväg relativt mappen, med `/` (nyckeln för fästa anteckningar).
pub fn rel_of(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root).ok().map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// Urvalet i listan sparas mellan bilderna: sökningen görs bara om när något av det här ändrats.
#[derive(Default, PartialEq, Clone)]
struct ShownKey {
    query: String,
    folder: Option<String>,
    generation: u64,
    pinned: Vec<String>,
}

#[derive(Default)]
pub struct State {
    /// Mappen (kanonisk om den finns) och valet den räknades ut från.
    dir: PathBuf,
    dir_key: Option<(Option<PathBuf>, Lang)>,
    pub notes: Vec<Arc<Note>>,
    /// Undermappar med anteckningar, i bokstavsordning.
    pub folders: Vec<String>,
    /// Räknas upp när listan har ändrats.
    generation: u64,
    /// Mappen har lästs minst en gång.
    pub loaded: bool,
    rx: Option<Receiver<Scan>>,
    cancel: Arc<AtomicBool>,
    /// Läs om så snart som möjligt (Kladd har själv ändrat något).
    rescan: bool,
    last_scan: f64,
    was_focused: bool,
    pub query: String,
    /// Vald undermapp; `None` = alla.
    pub folder: Option<String>,
    shown_key: Option<ShownKey>,
    pub shown: Vec<usize>,
    /// Markerad rad när man går i listan med pilarna.
    pub selected: Option<usize>,
    pub focus_search: bool,
    /// Sökfältet hade fokus i förra bilden.
    pub search_focused: bool,
    /// Fliken som återanvänds när man bläddrar mellan anteckningar.
    pub browse: Option<u64>,
    /// Den nya anteckningen vars filnamn följer rubriken tills man lämnar den, och filen den senast hade. Har
    /// fliken en annan sökväg har användaren valt namnet själv (Spara som, Byt namn): då följer det inte längre.
    pub fresh: Option<(u64, PathBuf)>,
    /// Flikar som öppnats från panelen: sparas automatiskt även när panelen är stängd.
    pub opened: HashSet<u64>,
    pub start: Option<Start>,
    pub folder_dialog: Option<Receiver<Option<PathBuf>>>,
    /// Panelen visades i förra bilden.
    pub visible: bool,
}

/// Avbryter en pågående läsning när appen stängs.
impl Drop for State {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl State {
    /// Räknar om mappen när inställningen eller språket ändrats. Skapar aldrig något på disk.
    pub fn sync_dir(&mut self, setting: &Option<PathBuf>) {
        let key = (setting.clone(), i18n::lang());
        if self.dir_key.as_ref() == Some(&key) {
            return;
        }
        self.dir_key = Some(key);
        let dir = setting.clone().unwrap_or_else(default_dir);
        let dir = dir.canonicalize().unwrap_or(dir);
        if dir != self.dir {
            self.cancel.store(true, Ordering::Relaxed);
            self.dir = dir;
            self.rx = None;
            self.notes.clear();
            self.folders.clear();
            self.folder = None;
            self.selected = None;
            self.loaded = false;
            self.rescan = true;
            self.generation += 1;
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Mappen har skapats (eller bytts): räkna om den kanoniska sökvägen vid nästa bild.
    pub fn reset_dir(&mut self) {
        self.dir_key = None;
    }

    pub fn refresh(&mut self) {
        self.rescan = true;
    }

    /// Startar en läsning i bakgrunden om det är dags, och tar emot en som blivit klar.
    /// Ger sant när listan har lästs om.
    pub fn poll(&mut self, ctx: &egui::Context, now: f64) -> bool {
        let mut done = false;
        if let Some(rx) = &self.rx {
            match rx.try_recv() {
                Ok(scan) => {
                    self.rx = None;
                    self.adopt(scan);
                    done = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let regained = focused && !self.was_focused;
        self.was_focused = focused;
        let due = focused && (regained || now - self.last_scan >= REFRESH_SECS);
        if self.rx.is_none() && (self.rescan || due) {
            self.rescan = false;
            self.last_scan = now;
            self.cancel = Arc::new(AtomicBool::new(false));
            self.rx = Some(files::spawn(ctx, self.dir.clone(), self.notes.clone(), self.cancel.clone()));
        }
        // Utan fokus läses inget om; när fokus kommer tillbaka läses mappen direkt.
        if focused {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(REFRESH_SECS));
        }
        done
    }

    fn adopt(&mut self, scan: Scan) {
        // Oförändrade filer delar post med förra läsningen, så jämförelsen är billig.
        let same = self.loaded && scan.notes.len() == self.notes.len() && scan.notes.iter().zip(&self.notes).all(|(a, b)| Arc::ptr_eq(a, b));
        self.loaded = true;
        if same {
            return;
        }
        self.notes = scan.notes;
        let mut folders: Vec<String> = self.notes.iter().map(|n| n.folder.clone()).filter(|f| !f.is_empty()).collect();
        folders.sort_by_key(|f| f.to_lowercase());
        folders.dedup();
        self.folders = folders;
        if self.folder.as_ref().is_some_and(|f| !self.folders.contains(f)) {
            self.folder = None;
        }
        self.generation += 1;
    }

    /// Räknar om vilka anteckningar som visas, och i vilken ordning, om något har ändrats.
    pub fn update_shown(&mut self, pinned: &[String]) {
        let key = ShownKey { query: self.query.trim().to_owned(), folder: self.folder.clone(), generation: self.generation, pinned: pinned.to_vec() };
        if self.shown_key.as_ref() == Some(&key) {
            return;
        }
        self.shown = arrange(&self.notes, &key.query, key.folder.as_deref(), pinned);
        if self.selected.is_some_and(|s| s >= self.shown.len()) || self.shown_key.as_ref().is_none_or(|k| k.query != key.query) {
            self.selected = None;
        }
        self.shown_key = Some(key);
    }
}

/// Anteckningarna som passar sökningen och mappen: fästa först, sedan nyast först.
pub fn arrange(notes: &[Arc<Note>], query: &str, folder: Option<&str>, pinned: &[String]) -> Vec<usize> {
    let words = text::words(query);
    let mut out: Vec<usize> = (0..notes.len())
        .filter(|&i| folder.is_none_or(|f| notes[i].folder == f) && text::matches(&notes[i].folded, &words))
        .collect();
    out.sort_by(|&a, &b| {
        let (na, nb) = (&notes[a], &notes[b]);
        let pin = |n: &Note| pinned.contains(&n.rel);
        pin(nb).cmp(&pin(na)).then(nb.modified.cmp(&na.modified)).then_with(|| na.rel.cmp(&nb.rel))
    });
    out
}

#[cfg(test)]
mod unit_tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn note(rel: &str, age: u64, body: &str) -> Arc<Note> {
        let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        Arc::new(Note::new(PathBuf::from("/n").join(rel), rel.to_owned(), body, t0 - Duration::from_secs(age), body.len() as u64, true))
    }

    #[test]
    fn pinned_first_then_newest() {
        let notes = [note("a.md", 30, "a"), note("b.md", 10, "b"), note("c.md", 20, "c")];
        assert_eq!(arrange(&notes, "", None, &[]), [1, 2, 0]);
        assert_eq!(arrange(&notes, "", None, &["a.md".into()]), [0, 1, 2]);
    }

    #[test]
    fn filter_on_words_and_folder() {
        let notes = [note("a.md", 1, "# Möte\n\nbudget för våren"), note("Recept/b.md", 2, "# Soppa\n\nbudgetvänlig"), note("c.md", 3, "annat")];
        assert_eq!(arrange(&notes, "budget", None, &[]), [0, 1]);
        assert_eq!(arrange(&notes, "mote VAREN", None, &[]), [0]);
        assert_eq!(arrange(&notes, "budget", Some("Recept"), &[]), [1]);
        assert!(arrange(&notes, "budget saknas", None, &[]).is_empty());
    }

    #[test]
    fn default_folder_follows_language_but_finds_the_other() {
        let tmp = tempfile::tempdir().unwrap();
        i18n::set_lang(Lang::Sv);
        assert!(default_dir_in(tmp.path()).ends_with("Anteckningar"));
        i18n::set_lang(Lang::En);
        assert!(default_dir_in(tmp.path()).ends_with("Notes"));
        std::fs::create_dir(tmp.path().join("Anteckningar")).unwrap();
        assert!(default_dir_in(tmp.path()).ends_with("Anteckningar"));
        i18n::set_lang(Lang::Sv);
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 1, "inget skapas av att fråga");
    }
}
