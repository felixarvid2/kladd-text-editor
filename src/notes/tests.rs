//! Gränssnittstester för anteckningsläget (se `docs/dev/gransnittstester.md`).

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;

use super::*;
use crate::app::ui_tests::Ui;

const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

/// Appen med anteckningsmappen i testets egen mapp. `files` = (relativ sökväg, text), äldst först.
fn with_notes(files: &[(&str, &str)]) -> (Ui, PathBuf) {
    let mut ui = Ui::new();
    let dir = ui.dir.join("Anteckningar");
    let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for (i, (name, text)) in files.iter().enumerate() {
        let p = ui.dir.write(&format!("Anteckningar/{name}"), text);
        let f = std::fs::File::options().write(true).open(p).unwrap();
        f.set_modified(t0 + std::time::Duration::from_secs(i as u64 * 60)).unwrap();
    }
    ui.app_mut().settings.notes_dir = Some(dir.clone());
    (ui, dir)
}

fn show(ui: &mut Ui, notes: usize) {
    ui.key(CTRL_SHIFT, Key::A);
    ui.wait_until("anteckningarna är lästa", move |a| a.notes.loaded && a.notes.notes.len() == notes);
}

fn titles(ui: &Ui) -> Vec<String> {
    let n = &ui.app().notes;
    n.shown.iter().map(|&i| n.notes[i].title.clone()).collect()
}

fn tab_names(ui: &Ui) -> Vec<String> {
    ui.app().docs.iter().map(|d| d.title()).collect()
}

fn act(ui: &mut Ui, a: panel::Action) {
    let ctx = ui.h.ctx.clone();
    ui.app_mut().notes_action(&ctx, a);
    ui.settle();
}

fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p).unwrap_or_default()
}

#[test]
fn toggling_shows_the_panel_and_creates_nothing() {
    let (mut ui, dir) = with_notes(&[]);
    show(&mut ui, 0);
    assert!(ui.has("Inga anteckningar än"));
    assert!(!dir.exists(), "mappen skapas först med den första anteckningen");
    ui.key(CTRL_SHIFT, Key::A);
    assert!(!ui.app().settings.notes_panel);
    assert!(!ui.has("Inga anteckningar än"));
    // Samma kommando i Visa-menyn.
    ui.click("Visa");
    ui.click_contains("Anteckningar");
    assert!(ui.app().settings.notes_panel);
}

#[test]
fn list_shows_title_newest_first_and_pinned_on_top() {
    let (mut ui, _) = with_notes(&[("gammal.md", "---\ntags: x\n---\n# Gammal\n\nrad"), ("ny.md", "# Ny\n"), ("Recept/soppa.md", "Soppa\nlök")]);
    show(&mut ui, 3);
    assert_eq!(titles(&ui), ["Soppa", "Ny", "Gammal"]);
    act(&mut ui, panel::Action::Pin("gammal.md".into()));
    assert_eq!(titles(&ui), ["Gammal", "Soppa", "Ny"]);
    act(&mut ui, panel::Action::Pin("gammal.md".into()));
    assert_eq!(titles(&ui), ["Soppa", "Ny", "Gammal"]);
    // Undermappen som filter.
    ui.click("Alla mappar ▾");
    ui.click_last("Recept");
    assert_eq!(titles(&ui), ["Soppa"]);
}

#[test]
fn new_note_is_saved_and_named_after_its_title() {
    let (mut ui, dir) = with_notes(&[("Möte.md", "annans anteckning")]);
    show(&mut ui, 1);
    ui.click("Ny anteckning (Ctrl+N)");
    assert_eq!(tab_names(&ui), ["Ny anteckning.md"]);
    assert!(!ui.app().md_read_mode(), "en anteckning öppnas i redigeringsläget");
    // Markören står efter rubrikmarkeringen.
    ui.type_text("Möte");
    assert_eq!(ui.text(), "# Möte");
    ui.wait_until("sparad", |a| !a.docs[0].dirty);
    // Namnet är upptaget: den andra filen rörs inte.
    assert_eq!(tab_names(&ui), ["Möte 2.md"]);
    assert_eq!(read(dir.join("Möte 2.md")), "# Möte");
    assert_eq!(read(dir.join("Möte.md")), "annans anteckning");
    assert!(!dir.join("Ny anteckning.md").exists());
    ui.wait_until("listan är uppdaterad", |a| a.notes.notes.iter().any(|n| n.title == "Möte"));

    // Medan man är kvar följer filnamnet rubriken.
    ui.type_text(" om budget");
    ui.wait_until("sparad igen", |a| !a.docs[0].dirty);
    assert_eq!(tab_names(&ui), ["Möte om budget.md"]);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "inga rester efter namnbytena");

    // När man har lämnat anteckningen byter filen aldrig namn av sig själv.
    let path = dir.join("Möte om budget.md");
    act(&mut ui, panel::Action::Open { path: dir.join("Möte.md"), keep: false });
    act(&mut ui, panel::Action::Open { path: path.clone(), keep: false });
    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("# Annat");
    ui.wait_until("sparad", |a| !a.docs[0].dirty);
    assert_eq!(read(&path), "# Annat");
}

/// Ett namn som användaren själv har valt ändras aldrig, även om anteckningen är ny.
#[test]
fn a_chosen_name_stays() {
    let (mut ui, dir) = with_notes(&[]);
    show(&mut ui, 0);
    ui.key(CTRL, Key::N);
    ui.type_text("Rubrik");
    let chosen = dir.join("mitt namn.md");
    let ctx = ui.h.ctx.clone();
    ui.app_mut().write_doc(&ctx, 0, &chosen, false, false);
    ui.settle();
    ui.type_text(" två");
    ui.wait_until("sparad", |a| !a.docs[0].dirty);
    assert_eq!(read(&chosen), "# Rubrik två");
    assert_eq!(tab_names(&ui), ["mitt namn.md"]);
    // Versionshistoriken följer med när anteckningen byter namn i panelen.
    act(&mut ui, panel::Action::Rename(chosen.clone()));
    ui.key(CTRL, Key::A);
    ui.type_text("bytt");
    ui.click_last("Byt namn");
    let new = dir.join("bytt.md");
    assert!(!crate::history::list(&crate::history::root(), &new).is_empty());
}

/// Avslut: en ändrad anteckning sparas utan fråga och en tom ny lämnar ingen fil.
#[test]
fn quitting_saves_and_tidies() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n")]);
    show(&mut ui, 1);
    act(&mut ui, panel::Action::Open { path: dir.join("a.md"), keep: true });
    ui.type_text("x");
    ui.key(CTRL, Key::N);
    assert_eq!(ui.app().docs.len(), 2);
    let ctx = ui.h.ctx.clone();
    ui.app_mut().notes_before_exit(&ctx);
    assert!(ui.app().docs.iter().all(|d| !d.dirty));
    assert!(read(dir.join("a.md")).contains('x'));
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
}

#[test]
fn ctrl_n_makes_a_note_only_in_notes_mode() {
    let (mut ui, dir) = with_notes(&[]);
    ui.key(CTRL, Key::N);
    assert_eq!(ui.app().docs[0].path, None);
    assert!(!dir.exists());
    show(&mut ui, 0);
    ui.key(CTRL, Key::N);
    assert!(dir.join("Ny anteckning.md").is_file());
    // Igen: den tomma används, ingen till skapas.
    ui.key(CTRL, Key::N);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    // Stängs den utan innehåll försvinner den tomma filen.
    ui.key(CTRL, Key::W);
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    ui.key(CTRL, Key::T);
    assert!(ui.app().docs.iter().all(|d| d.path.is_none()), "Ctrl+T är alltid en vanlig flik");
}

#[test]
fn search_filters_while_typing_and_enter_opens() {
    let (mut ui, _) = with_notes(&[("a.md", "# Resa\n\nboka hotell i Malmö"), ("b.md", "# Malmö\n"), ("c.md", "# Annat\n")]);
    show(&mut ui, 3);
    // Sökfältet har fokus när panelen öppnas.
    ui.type_text("malmo");
    assert_eq!(titles(&ui), ["Malmö", "Resa"]);
    assert!(!ui.has("Annat"));
    ui.type_text(" hotell");
    assert_eq!(titles(&ui), ["Resa"]);
    ui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(tab_names(&ui), ["a.md"]);
    // Esc rensar sökningen.
    ui.focus_nth_input(0);
    ui.key(Modifiers::NONE, Key::Escape);
    assert_eq!(titles(&ui).len(), 3);
    // Pilarna går i listan, och Esc i ett tomt fält går tillbaka till texten.
    ui.key(Modifiers::NONE, Key::ArrowDown);
    ui.key(Modifiers::NONE, Key::ArrowDown);
    ui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(tab_names(&ui), ["b.md"]);
    ui.focus_nth_input(0);
    ui.key(Modifiers::NONE, Key::Escape);
    ui.type_text("x");
    assert!(ui.text().contains('x'));
}

#[test]
fn browsing_reuses_one_tab() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n"), ("b.md", "# B1\n"), ("c.md", "# C1\n")]);
    let other = ui.dir.write("annan.txt", "x");
    ui.open(&other);
    let recent = ui.app().settings.recent.clone();
    show(&mut ui, 3);
    ui.click("A1");
    ui.click("B1");
    assert_eq!(tab_names(&ui), ["annan.txt", "b.md"]);
    assert_eq!(ui.app().settings.recent, recent, "bläddring hamnar inte bland senast öppnade");
    // En ändrad anteckning sparas vid bytet och fliken återanvänds.
    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("# B2");
    ui.click("C1");
    assert_eq!(tab_names(&ui), ["annan.txt", "c.md"]);
    assert_eq!(read(dir.join("b.md")), "# B2");
    // Öppnad i egen flik: ligger kvar.
    act(&mut ui, panel::Action::Open { path: dir.join("c.md"), keep: true });
    ui.click("A1");
    ui.wait_for("B2");
    ui.click("B2");
    assert_eq!(tab_names(&ui), ["annan.txt", "c.md", "b.md"]);
    // En fäst flik ligger också kvar.
    let id = ui.app().docs[2].id;
    ui.app_mut().tabs_state.pinned.insert(id);
    ui.click("A1");
    assert_eq!(tab_names(&ui).len(), 4);
}

#[test]
fn rename_from_the_menu_keeps_text_and_pin() {
    let (mut ui, dir) = with_notes(&[("a.md", "# Titel\n"), ("b.md", "# B\n")]);
    show(&mut ui, 2);
    ui.click("Titel");
    act(&mut ui, panel::Action::Pin("a.md".into()));
    ui.h.get_by_label("Titel").click_secondary();
    ui.settle();
    ui.click("Byt namn…");
    ui.key(CTRL, Key::A);
    ui.type_text("b");
    ui.click_last("Byt namn");
    assert!(ui.has("b.md finns redan."), "upptaget namn: inget skrivs över");
    ui.focus_nth_input(1);
    ui.key(CTRL, Key::A);
    ui.type_text("Nytt namn");
    ui.click_last("Byt namn");
    assert_eq!(read(dir.join("Nytt namn.md")), "# Titel\n");
    assert_eq!(read(dir.join("b.md")), "# B\n");
    assert!(!dir.join("a.md").exists());
    assert_eq!(tab_names(&ui), ["Nytt namn.md"]);
    assert_eq!(ui.app().settings.notes_pinned, ["Nytt namn.md"]);
}

#[test]
fn delete_moves_to_the_trash_and_closes_the_tab() {
    let (mut ui, dir) = with_notes(&[("bort-med-mig.md", "# Bort\n"), ("kvar.md", "# Kvar\n")]);
    show(&mut ui, 2);
    ui.click("Bort");
    act(&mut ui, panel::Action::Pin("bort-med-mig.md".into()));
    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("# Senaste texten");
    act(&mut ui, panel::Action::Delete(dir.join("bort-med-mig.md")));
    assert!(ui.has("Ta bort bort-med-mig.md?"));
    assert!(dir.join("bort-med-mig.md").exists(), "inget händer före bekräftelsen");
    ui.click_last("Ta bort");
    assert!(!dir.join("bort-med-mig.md").exists());
    let trashed = crate::platform::data_dir().ancestors().nth(2).unwrap().join("trash/bort-med-mig.md");
    assert_eq!(read(trashed), "# Senaste texten", "papperskorgen får den senaste texten");
    assert!(ui.app().docs.is_empty() && ui.app().settings.notes_pinned.is_empty());
    ui.wait_until("listan är uppdaterad", |a| a.notes.notes.len() == 1);
}

#[test]
fn external_changes_are_never_overwritten() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n"), ("b.md", "# B1\n")]);
    show(&mut ui, 2);
    ui.click("A1");
    let file = dir.join("a.md");
    // Utan egna ändringar läses den nya texten in, och den gamla går att ångra fram.
    std::fs::write(&file, "# Synkad version\n").unwrap();
    ui.wait_until("omläst", |a| a.docs[0].text == "# Synkad version\n");
    assert!(!ui.app().docs[0].dirty);
    ui.focus_editor();
    ui.key(CTRL, Key::Z);
    assert_eq!(ui.text(), "# A1\n");
    ui.key(CTRL, Key::Y);

    // Med egna ändringar: varken automatisk sparning eller byte av anteckning skriver över.
    // Båda ändringarna sker mellan två bilder: annars kan texten hinna sparas automatiskt före den andras.
    let doc = &mut ui.app_mut().docs[0];
    doc.text = "# Min text".into();
    doc.dirty = true;
    std::fs::write(&file, "# Annans text, längre\n").unwrap();
    ui.wait_until("beskedet", |a| a.toast.as_ref().is_some_and(|t| t.error && t.text.contains("ändrats på disk")));
    ui.click("B1");
    assert_eq!(read(&file), "# Annans text, längre\n");
    assert_eq!(tab_names(&ui), ["a.md", "b.md"], "fliken med osparad text återanvänds inte");
    assert_eq!(ui.app().docs[0].text, "# Min text");
    // Att stänga frågar, och Spara leder till konfliktfrågan.
    ui.app_mut().request_close_tab(0);
    ui.settle();
    ui.click("Spara");
    assert!(ui.app().conflict.is_some());
    assert_eq!(read(&file), "# Annans text, längre\n");
}

#[test]
fn closing_a_changed_note_saves_without_asking() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n")]);
    show(&mut ui, 1);
    ui.click("A1");
    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("# Klar");
    ui.key(CTRL, Key::W);
    assert!(ui.app().docs.is_empty() && ui.app().pending_close.is_none());
    assert_eq!(read(dir.join("a.md")), "# Klar");
}

#[test]
fn other_files_follow_the_ordinary_autosave_setting() {
    let (mut ui, _) = with_notes(&[]);
    let file = ui.dir.write("vanlig.md", "# Vanlig\n");
    show(&mut ui, 0);
    ui.open(&file);
    ui.app_mut().md_reading.clear();
    ui.settle();
    ui.focus_editor();
    ui.type_text("x");
    ui.h.run_steps(20);
    assert!(ui.app().docs[0].dirty, "en fil utanför anteckningsmappen sparas inte av sig själv");
    assert_eq!(read(&file), "# Vanlig\n");
}

#[test]
fn command_line_starts_in_notes_mode() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n")]);
    ui.app_mut().notes.start = Some(Start::Show);
    ui.wait_for("A1");
    assert!(ui.app().docs.is_empty());
    // Från en annan process, som `single.rs` levererar det.
    let (tx, rx) = channel();
    ui.app_mut().incoming = Some(rx);
    tx.send(Incoming::Open(vec![])).unwrap();
    tx.send(Incoming::Notes(Start::New)).unwrap();
    ui.wait_until("ny anteckning", |a| a.docs.len() == 1);
    assert!(dir.join("Ny anteckning.md").is_file());
    ui.type_text("Direkt");
    assert_eq!(ui.text(), "# Direkt", "det går att skriva på en gång");
}

#[test]
fn new_note_waits_for_the_restored_tabs() {
    let (mut ui, dir) = with_notes(&[("a.md", "# A1\n"), ("b.md", "# B1\n")]);
    show(&mut ui, 2);
    ui.click("A1");
    let snap = ui.app().tab_snapshot();
    ui.app_mut().close_tab_now(0);
    ui.app_mut().start_tabs(snap);
    ui.app_mut().notes.start = Some(Start::New);
    ui.wait_until("ny anteckning", |a| a.notes.fresh.is_some());
    let app = ui.app();
    assert_eq!(app.docs[app.active].path.as_deref(), Some(dir.join("Ny anteckning.md").as_path()));
    assert_eq!(app.docs.len(), 1, "den återställda anteckningsfliken återanvänds");
}

#[test]
fn folder_tree_and_notes_share_the_place() {
    let (mut ui, _) = with_notes(&[("a.md", "# A1\n")]);
    show(&mut ui, 1);
    let root = ui.dir.path().to_path_buf();
    let ctx = ui.h.ctx.clone();
    ui.app_mut().set_workspace(&ctx, &root);
    ui.settle();
    assert!(ui.app().settings.workspace_panel && !ui.app().settings.notes_panel);
    ui.key(CTRL_SHIFT, Key::A);
    assert!(!ui.app().settings.workspace_panel && ui.app().settings.notes_panel);
}

#[test]
fn default_folder_is_created_with_the_first_note_and_remembered() {
    let mut ui = Ui::new();
    ui.key(CTRL_SHIFT, Key::A);
    let dir = crate::platform::documents_dir().unwrap().join("Anteckningar");
    ui.wait_until("läst", |a| a.notes.loaded);
    assert!(!dir.exists());
    ui.key(CTRL, Key::N);
    assert!(dir.join("Ny anteckning.md").is_file());
    assert_eq!(ui.app().settings.notes_dir, Some(dir.canonicalize().unwrap()));
    let _ = std::fs::remove_dir_all(dir);
}
