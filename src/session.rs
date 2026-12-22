//! Flikhistorik och återstart. Bara sökvägar och vyläge lagras här.
//! Osparad text hör till kraschåterställningen, aldrig till inställningarna.
use super::*;
use std::collections::{HashSet, VecDeque};

pub(super) const KEY: &str = "kladd-tabs-v1";
#[derive(Default, Serialize, Deserialize, Clone)]
pub(super) struct Snapshot {
    tabs: Vec<Tab>,
    active: Option<PathBuf>,
    split: Option<([PathBuf; 2], bool, usize)>,
    /// Fliken som anteckningsläget återanvänder.
    #[serde(default)]
    notes_tab: Option<PathBuf>,
}
#[derive(Clone, Serialize, Deserialize)]
struct Tab {
    path: PathBuf,
    pinned: bool,
    cursors: [Option<usize>; 2],
    reading: bool,
    sheet: Option<(String, u32, u32)>,
}
#[derive(Default)]
pub(super) struct Tabs {
    pub(super) pinned: HashSet<u64>,
    pub(super) ctx: Option<egui::Context>,
    pub(super) primary: bool,
    closed: Vec<Tab>,
    queue: VecDeque<Tab>,
    waiting: bool,
    pending: Option<Snapshot>,
}
pub(super) fn text_id(id: u64, pane: u8) -> Id {
    Id::unique(("kladd-editor", id, pane))
}
impl KladdApp {
    fn tab_state(&self, d: &Document) -> Option<Tab> {
        let path = d.path.clone()?;
        if d.pdfv.as_ref().is_some_and(|p| p.password.is_some()) {
            return None;
        }
        let cursors = [0, 1].map(|pane| {
            Some(
                TextEditState::load(self.tabs_state.ctx.as_ref()?, text_id(d.id, pane))?
                    .cursor
                    .char_range()?
                    .primary
                    .index
                    .0,
            )
        });
        Some(Tab {
            path,
            pinned: self.tabs_state.pinned.contains(&d.id),
            cursors,
            reading: self.md_reading.contains(&d.id),
            sheet: d.excel.as_ref().map(|b| b.location()),
        })
    }
    pub(super) fn save_tabs(&self, storage: &mut dyn eframe::Storage) {
        if !self.tabs_state.primary || self.tabs_state.pending.is_some() || self.recovery_prompt.is_some() {
            return;
        }
        let state = if self.settings.restore_tabs { self.tab_snapshot() } else { Snapshot::default() };
        eframe::set_value(storage, KEY, &state);
    }
    pub(super) fn tab_snapshot(&self) -> Snapshot {
        let path = |id| self.docs.get(self.index_of(id)?)?.path.clone();
        let split = self.panes.orient.and_then(|o| {
            Some(([path(self.panes.docs[0])?, path(self.panes.docs[1])?], o == Orient::Vertical, self.panes.active))
        });
        Snapshot {
            tabs: self.docs.iter().filter_map(|d| self.tab_state(d)).collect(),
            active: self.docs.get(self.active).and_then(|d| d.path.clone()),
            split,
            notes_tab: self.notes.browse.and_then(path),
        }
    }
    /// Väntar flikarna från förra gången fortfarande på att öppnas?
    pub(super) fn restoring_tabs(&self) -> bool {
        !self.tabs_state.queue.is_empty() || self.tabs_state.pending.is_some()
    }
    pub(super) fn start_tabs(&mut self, mut state: Snapshot) {
        self.tabs_state.queue = std::mem::take(&mut state.tabs).into();
        self.tabs_state.pending = Some(state);
    }
    // En fil i taget bevarar ordningen även om några läses i bakgrunden.
    pub(super) fn resume_tabs(&mut self, ctx: &egui::Context) {
        if self.recovery_prompt.is_some() || self.pending_password.is_some() {
            return;
        }
        if let Some(tab) = self.tabs_state.queue.front().cloned() {
            if self.big.is_loading(&tab.path) || self.legacy.is_converting(&tab.path) {
                return;
            }
            self.tabs_state.queue.pop_front();
            let waiting = std::mem::take(&mut self.tabs_state.waiting);
            if tab.path.is_file() {
                // Öppna bara en gång. Ett läsfel i bakgrundstråden får inte
                // starta samma jobb på nytt och blockera alla följande flikar.
                if !waiting && !self.docs.iter().any(|d| d.path.as_ref() == Some(&tab.path)) {
                    self.open_path(ctx, &tab.path);
                    if self.big.is_loading(&tab.path)
                        || self.legacy.is_converting(&tab.path)
                        || self.pending_password.is_some()
                    {
                        self.tabs_state.waiting = true;
                        self.tabs_state.queue.push_front(tab);
                        return;
                    }
                }
                if let Some(doc) = self.docs.iter_mut().find(|d| d.path.as_ref() == Some(&tab.path)) {
                    let id = doc.id;
                    if tab.pinned {
                        self.tabs_state.pinned.insert(id);
                    }
                    if !tab.reading {
                        self.md_reading.remove(&id);
                    }
                    if let (Some(b), Some(loc)) = (&mut doc.excel, tab.sheet) {
                        b.restore_location(loc);
                    }
                    for (pane, c) in tab.cursors.into_iter().enumerate() {
                        if let Some(c) = c {
                            let mut state = TextEditState::default();
                            state
                                .cursor
                                .set_char_range(Some(CCursorRange::one(CCursor::new(c.min(doc.text.chars().count())))));
                            state.store(ctx, text_id(id, pane as u8));
                        }
                    }
                }
            }
            ctx.request_repaint();
            if !self.tabs_state.queue.is_empty() {
                return;
            }
        } else if self.tabs_state.pending.is_none() {
            return;
        }
        if let Some(state) = self.tabs_state.pending.take() {
            let index = |p: &PathBuf| self.docs.iter().position(|d| d.path.as_ref() == Some(p));
            if let Some(i) = state.active.as_ref().and_then(index) {
                self.active = i;
            }
            if let Some(i) = state.notes_tab.as_ref().and_then(index) {
                let id = self.docs[i].id;
                self.notes.browse = Some(id);
                self.notes.opened.insert(id);
            }
            if let Some(([a, b], vert, focus)) = state.split
                && let (Some(l), Some(r)) = (index(&a), index(&b))
            {
                self.panes.orient = Some(if vert { Orient::Vertical } else { Orient::Horizontal });
                self.panes.docs = [self.docs[l].id, self.docs[r].id];
                self.panes.active = focus.min(1);
            }
        }
        if let Some(d) = self.docs.get(self.active) {
            self.scroll_to_char = TextEditState::load(ctx, text_id(d.id, self.panes.active as u8))
                .and_then(|s| s.cursor.char_range())
                .map(|r| r.primary.index.0);
        }
    }
    pub(super) fn remember_closed(&mut self, i: usize) {
        if let Some(t) = self.tab_state(&self.docs[i]) {
            self.tabs_state.closed.retain(|other| other.path != t.path);
            self.tabs_state.closed.push(t);
            if self.tabs_state.closed.len() > 25 {
                self.tabs_state.closed.remove(0);
            }
        }
        self.tabs_state.pinned.remove(&self.docs[i].id);
    }
    pub(super) fn reopen_tab(&mut self, ctx: &egui::Context) {
        while let Some(t) = self.tabs_state.closed.pop() {
            if t.path.is_file() && !self.docs.iter().any(|d| d.path.as_ref() == Some(&t.path)) {
                self.tabs_state.queue.push_back(t);
                self.resume_tabs(ctx);
                return;
            }
        }
        self.notify(ctx, t("Ingen stängd fil att öppna"), false);
    }
    pub(super) fn tab_order(&self) -> Vec<usize> {
        let mut order: Vec<_> = (0..self.docs.len()).collect();
        if self.settings.group_tabs {
            order.sort_by_key(|&i| self.docs[i].path.as_deref().and_then(Path::parent));
        }
        if !self.tabs_state.pinned.is_empty() {
            order.sort_by_key(|&i| !self.tabs_state.pinned.contains(&self.docs[i].id));
        }
        order
    }
    pub(super) fn cycle_tabs(&mut self, back: bool) {
        let order = self.tab_order();
        if let Some(i) = order.iter().position(|&i| i == self.active) {
            self.active = order[(i + if back { order.len() - 1 } else { 1 }) % order.len()];
            self.focus_editor = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tabs_roundtrip_and_reopen() {
        let mut ui = ui_tests::Ui::new();
        let a = ui.dir.write("a.txt", "hej åäö");
        let b = ui.dir.write("b.txt", "text");
        ui.open(&a);
        ui.open(&b);
        let id = ui.app().docs[1].id;
        ui.app_mut().tabs_state.pinned.insert(id);
        assert_eq!(ui.app().tab_order(), [1, 0]);
        ui.app_mut().toggle_split(Orient::Vertical);
        ui.app_mut().panes.docs[1] = ui.app().docs[0].id;
        let snap = ui.app().tab_snapshot();
        ui.app_mut().close_tab_now(1);
        ui.app_mut().close_tab_now(0);
        ui.app_mut().start_tabs(snap);
        let ctx = ui.app().tabs_state.ctx.clone().unwrap();
        ui.app_mut().resume_tabs(&ctx);
        ui.app_mut().resume_tabs(&ctx);
        assert_eq!(ui.app().tab_order(), [1, 0]);
        assert_eq!(ui.app().active, 1);
        assert!(ui.app().panes.is_split());
        ui.key(Modifiers::COMMAND, Key::W);
        ui.key(Modifiers::COMMAND | Modifiers::SHIFT, Key::T);
        assert_eq!(ui.app().docs[1].text, "text");
    }
}
