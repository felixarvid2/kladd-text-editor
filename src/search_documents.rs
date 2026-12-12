//! Sök i filernas egna textlager. Paket ingår bara i läsläget.
use super::*;
use crate::document_text::{Input, Location, Part};

pub(crate) struct Documents {
    root: Option<PathBuf>,
    tabs: Vec<(u64, Option<PathBuf>, String, Input)>,
}

pub(super) fn source(app: &KladdApp, root: Option<PathBuf>) -> Documents {
    let tabs = app
        .docs
        .iter()
        .filter(|d| root.as_ref().is_none_or(|r| d.path.as_ref().is_some_and(|p| p.starts_with(r))))
        .map(|d| (d.id, d.path.clone(), d.title(), Input::from_tab(d)))
        .collect();
    Documents { root, tabs }
}

fn part_hits(part: &Part, spec: &Spec, limit: usize) -> Vec<Hit> {
    if !matches!(part.location, Location::Markup | Location::Section(_)) {
        let mut hits = hits_in_text(&part.text, spec).unwrap_or_default();
        hits.truncate(limit);
        return hits;
    }
    let text = &part.text;
    let a = crate::word::markup::analyze(text);
    let mut line = 1;
    let mut prev = 0;
    search::search_doc(text, &a, spec)
        .matches
        .into_iter()
        .take(limit)
        .map(|m| {
            line += text.as_bytes()[prev..m.start].iter().filter(|&&b| b == b'\n').count();
            prev = m.start;
            make_hit(text, line, m.start, m.end)
        })
        .collect()
}

pub(super) fn run(documents: Documents, spec: &Spec, cancel: &AtomicBool, mut emit: impl FnMut(Msg)) {
    let mut total = 0;
    let mut files = 0;
    let mut skipped = 0;
    let mut scan = |id: Option<u64>, path: Option<PathBuf>, label: String, input: Input| {
        if cancel.load(Ordering::Relaxed) || total >= MAX_HITS {
            return false;
        }
        files += 1;
        let Some(parts) = input.read(cancel) else {
            skipped += 1;
            return true;
        };
        for part in parts {
            if cancel.load(Ordering::Relaxed) || total >= MAX_HITS {
                return false;
            }
            let hits = part_hits(&part, spec, MAX_HITS - total);
            if hits.is_empty() {
                continue;
            }
            total += hits.len();
            let label = if part.label.is_empty() { label.clone() } else { format!("{label}  ·  {}", part.label) };
            let target = Target::Document { id, path: path.clone(), location: part.location };
            emit(Msg::Found(FileHits { target, label, hits, fingerprint: crate::doc::hash_text(&part.text) }));
        }
        total < MAX_HITS
    };
    if let Some(root) = documents.root {
        let mut tabs: HashMap<_, _> =
            documents.tabs.into_iter().filter_map(|(id, p, _, input)| Some((p?, (id, input)))).collect();
        crate::workspace::walk_files(&root, cancel, |path| {
            let label = path.strip_prefix(&root).unwrap_or(&path).to_string_lossy().to_string();
            let (id, input) = match tabs.remove(&path) {
                Some((i, d)) => (Some(i), d),
                None => (None, Input::Disk(path.clone())),
            };
            scan(id, Some(path), label, input)
        });
    } else {
        for (i, p, name, input) in documents.tabs {
            if !scan(Some(i), p, name, input) {
                break;
            }
        }
    }
    emit(Msg::Done { files, skipped, truncated: total >= MAX_HITS });
}

impl KladdApp {
    pub(super) fn goto_document(&mut self, ctx: &egui::Context, target: &Target, start: usize, end: usize) {
        let Target::Document { id, path, location } = target else { return };
        let mut index = id.and_then(|i| self.index_of(i));
        if index.is_none()
            && let Some(p) = path
        {
            self.open_path(ctx, p);
            let canon = p.canonicalize().unwrap_or_else(|_| p.clone());
            index = self.docs.iter().position(|d| d.path.as_ref() == Some(&canon));
            if index.is_none() && self.big.is_loading(&canon) {
                self.ff.pending = Some((canon, location.clone(), start, end));
                return;
            }
        }
        let Some(i) = index else { return };
        self.active = i;
        let doc = &mut self.docs[i];
        match location {
            Location::Page(n) => {
                if let Some(pdf) = &mut doc.pdfv {
                    pdf.view.go_to_page(*n)
                }
            }
            Location::Slide(n) => {
                if let Some(ppt) = &mut doc.pptx
                    && *n < ppt.deck.slides.len()
                {
                    ppt.go_to(*n)
                }
            }
            Location::Section(n) => {
                if let Some(epub) = &mut doc.epub
                    && *n < epub.book.sections.len()
                {
                    epub.follow(crate::epub::Dest { section: *n, byte: start });
                }
            }
            Location::Sheet(name, cells) => {
                if let Some(book) = &mut doc.excel
                    && let Some(&(_, r, c)) = cells.get(cells.partition_point(|p| p.0 <= start).saturating_sub(1))
                {
                    book.restore_location((name.clone(), r, c));
                }
            }
            Location::Markup | Location::Text => {
                let id = doc.id;
                self.md_reading.remove(&id);
                self.goto_hit(ctx, &Target::Tab(id), start, end);
            }
        }
    }
    pub(super) fn pending_search_hit(&mut self, ctx: &egui::Context) {
        if let Some((path, loc, s, e)) = self.ff.pending.take() {
            if self.big.is_loading(&path) {
                self.ff.pending = Some((path, loc, s, e))
            } else if let Some(d) = self.docs.iter().find(|d| d.path.as_ref() == Some(&path)) {
                self.goto_document(ctx, &Target::Document { id: Some(d.id), path: None, location: loc }, s, e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_office_and_plain_tabs() {
        let docs = Documents {
            root: None,
            tabs: vec![
                (1, None, "a.docx".into(), Input::Text("Sök **i** allt".into(), true)),
                (2, None, "b.txt".into(), Input::Text("Sök i allt".into(), false)),
            ],
        };
        let mut labels = Vec::new();
        run(docs, &Spec { query: "Sök i allt".into(), ..Default::default() }, &AtomicBool::new(false), |m| {
            if let Msg::Found(f) = m {
                labels.push(f.label)
            }
        });
        assert_eq!(labels, ["a.docx", "b.txt"]);
    }
}
