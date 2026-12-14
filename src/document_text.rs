//! Läsbara utdrag för sökning och jämförelse. Inga ändringar görs i källan.
//! Platsen hör till dokumentets egen vy, inte till textredigerarens byteindex.
use crate::{doc::Document, i18n::t};
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MAX_DISK: u64 = 32 << 20;
const MAX_UNPACKED: u64 = 192 << 20;
pub enum Input {
    Disk(PathBuf),
    Text(String, bool),
    Pdf(Arc<Vec<u8>>),
    Slides(Arc<crate::pptx::Deck>),
    Book(Arc<crate::epub::Book>),
    Parts(Vec<Part>),
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Location {
    Text,
    Markup,
    Pmd(usize),
    Page(usize),
    Slide(usize),
    Section(usize),
    Sheet(String, Arc<Vec<(usize, u32, u32)>>),
}
pub struct Part {
    pub label: String,
    pub text: String,
    pub location: Location,
}
impl Input {
    pub fn from_tab(d: &Document) -> Self {
        if d.pmd {
            return Self::pmd(&d.text);
        }
        if let Some(tab) = &d.pdfv {
            return Self::Pdf(tab.view.bytes().clone());
        }
        if let Some(tab) = &d.pptx {
            return Self::Slides(tab.deck.clone());
        }
        if let Some(tab) = &d.epub {
            return Self::Book(tab.book.clone());
        }
        if let Some(book) = &d.excel {
            return Self::Parts(book.search_parts());
        }
        Self::Text(d.text.clone(), d.docx || d.word_view || d.pdf)
    }

    fn pmd(src: &str) -> Self {
        Self::Parts(
            crate::pmd::body(src)
                .map(|(offset, text)| Part {
                    label: String::new(),
                    text: text.to_owned(),
                    location: Location::Pmd(offset),
                })
                .into_iter()
                .collect(),
        )
    }

    fn from_path(p: &Path) -> Option<Self> {
        let meta = std::fs::metadata(p).ok()?;
        if !meta.is_file() || meta.len() > MAX_DISK {
            return None;
        }
        let ext = crate::doc::ext_of(p);
        if ext == "pmd" {
            let source = crate::pmd::decode(std::fs::read(p).ok()?).ok()?;
            return Some(Self::pmd(&source));
        }
        if crate::doc::is_package(&ext) {
            if crate::bigfiles::unpacked_len(p) > MAX_UNPACKED {
                return None;
            }
            let d = Document::load(0, p).ok()?;
            return Some(Self::from_tab(&d));
        }
        if ext == "pdf" {
            return Some(Self::Pdf(Arc::new(std::fs::read(p).ok()?)));
        }
        if crate::legacy::needs_conversion(p) {
            return None;
        }
        let raw = crate::find_files::read_text_file(p)?;
        Some(Self::Text(raw.trim_start_matches('\u{feff}').replace("\r\n", "\n"), false))
    }

    pub fn read(self, cancel: &AtomicBool) -> Option<Vec<Part>> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.parts(cancel))).ok().flatten()
    }

    fn parts(self, cancel: &AtomicBool) -> Option<Vec<Part>> {
        let running = || !cancel.load(Ordering::Relaxed);
        if !running() {
            return None;
        }
        match self {
            Self::Disk(p) => Self::from_path(&p)?.parts(cancel),
            Self::Text(text, markup) => Some(vec![Part {
                label: String::new(),
                text,
                location: if markup { Location::Markup } else { Location::Text },
            }]),
            Self::Parts(parts) => Some(parts),
            Self::Book(book) => Some(
                book.sections
                    .iter()
                    .enumerate()
                    .take_while(|_| running())
                    .map(|(i, s)| Part {
                        label: book.chapters.get(s.chapter).map_or_else(|| (i + 1).to_string(), |c| c.title.clone()),
                        text: s.md.clone(),
                        location: Location::Section(i),
                    })
                    .collect(),
            ),
            Self::Slides(deck) => {
                let mut out = vec![];
                for (i, s) in deck.slides.iter().enumerate().take_while(|_| running()) {
                    let mut text = String::new();
                    s.root.walk(&mut |n| {
                        if n.name == "a:p" {
                            text.push('\n')
                        } else if n.name == "a:t" {
                            text.push_str(&n.text)
                        }
                    });
                    text.push('\n');
                    text.push_str(&crate::pptx::notes::notes_text(&deck, i));
                    out.push(Part { label: format!("{} {}", t("Bild"), i + 1), text, location: Location::Slide(i) });
                }
                Some(out)
            }
            Self::Pdf(bytes) => {
                use hayro::hayro_interpret::{InterpreterCache, hayro_syntax::Pdf};
                let pdf = Pdf::new_with_password(bytes, "").ok()?;
                let cache = InterpreterCache::new();
                let mut out = Vec::new();
                for (i, page) in pdf.pages().iter().enumerate().take_while(|_| running()) {
                    let text = crate::pdfview::text::extract_page(page, &cache).text().to_owned();
                    out.push(Part { label: format!("{} {}", t("Sida"), i + 1), text, location: Location::Page(i) });
                }
                Some(out)
            }
        }
    }

    pub fn comparison(self) -> Result<String, String> {
        let parts = self
            .read(&AtomicBool::new(false))
            .ok_or_else(|| t("Dokumentet kunde inte läsas för jämförelse.").to_owned())?;
        let mut out = String::new();
        for part in parts {
            if !part.label.is_empty() {
                out.push_str(&part.label);
                out.push('\n');
            }
            if matches!(part.location, Location::Markup | Location::Pmd(_) | Location::Section(_)) {
                out.push_str(&crate::epub::plain_lines(&part.text).join("\n"));
            } else {
                out.push_str(&part.text)
            }
            if out.len() > 4 << 20 {
                return Err(t("Texten är för stor för jämförelse.").into());
            }
            if !out.ends_with('\n') {
                out.push('\n')
            }
        }
        Ok(out)
    }
}
