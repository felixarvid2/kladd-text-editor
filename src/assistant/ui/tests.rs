//! Verktygen mot hela appen: anropen går samma väg som från agenten, genom en tråd som väntar på svaret.

use std::sync::Arc;
use std::sync::mpsc::{TryRecvError, channel};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;
use crate::app::ui_tests::Ui;
use crate::assistant::tools;

/// Appen med assistenten på, mitt i ett svar från en påhittad agent.
fn start() -> Ui {
    let mut ui = Ui::new();
    let app = ui.app_mut();
    app.ai_set(true);
    app.ai.conv.on_event(Event::SessionStarted { reconnected: false });
    app.ai.conv.ask("x", "x", crate::assistant::redact::Redactor::new(&[], &[]));
    ui.h.run_steps(2);
    ui
}

/// Anropar ett verktyg. Kommer en fråga svaras den med `yes`.
fn call_with(ui: &mut Ui, yes: Option<bool>, tool: &str, args: Value) -> (String, bool) {
    let tools = Tools::new(host(ui.app().ai.tx.clone(), ui.app().ai.generation, ui.h.ctx.clone()));
    let (tx, rx) = channel();
    let name = tool.to_owned();
    std::thread::spawn(move || tx.send(tools.call(&name, args)));
    for _ in 0..2000 {
        ui.h.step();
        if let Some(id) = ui.app().ai.conv.open_question().map(|q| q.id) {
            let yes = yes.unwrap_or_else(|| panic!("{tool} frågade: {:?}", ui.app().ai.conv.open_question()));
            let ctx = ui.h.ctx.clone();
            ui.app_mut().ai_decide(&ctx, id, yes);
        }
        match rx.try_recv() {
            Ok(r) => return r,
            Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("{e}"),
        }
    }
    panic!("{tool} svarade aldrig");
}

/// Ett anrop som ska lyckas utan att fråga.
fn ok(ui: &mut Ui, tool: &str, args: Value) -> String {
    let (text, failed) = call_with(ui, None, tool, args);
    assert!(!failed, "{tool}: {text}");
    text
}

/// Ett anrop som ska nekas utan att fråga.
fn no(ui: &mut Ui, tool: &str, args: Value) -> String {
    let (text, failed) = call_with(ui, None, tool, args);
    assert!(failed, "{tool}: {text}");
    text
}

/// Ett anrop som ska fråga, och få ja.
fn asked(ui: &mut Ui, tool: &str, args: Value) -> String {
    let before = questions(ui);
    let (text, failed) = call_with(ui, Some(true), tool, args);
    assert!(!failed, "{tool}: {text}");
    assert_eq!(questions(ui), before + 1, "{tool} skulle ha frågat");
    text
}

fn questions(ui: &Ui) -> usize {
    ui.app().ai.conv.entries.iter().filter(|e| matches!(e, Entry::Question(_))).count()
}

fn text(ui: &Ui) -> &str {
    let app = ui.app();
    &app.docs[app.active].text
}

fn new(ui: &mut Ui, kind: &str, text: Option<&str>) -> u64 {
    let args = match text {
        Some(t) => json!({"kind": kind, "text": t}),
        None => json!({"kind": kind}),
    };
    let v: Value = serde_json::from_str(&ok(ui, "kladd_new", args)).unwrap();
    v["tab"].as_u64().unwrap()
}

#[test]
fn av_fran_borjan_och_helt_borta_nar_den_ar_av() {
    let mut ui = Ui::new();
    assert!(!ui.app().settings.ai);
    let ctx = ui.h.ctx.clone();
    ui.app_mut().ai_toggle_panel();
    ui.h.run_steps(2);
    assert!(!ui.has(t("Skicka")) && ui.app().ai.engine.is_none());
    ui.app_mut().ai_set(true);
    ui.h.run_steps(2);
    assert!(ui.has(t("Skicka")));
    // En fråga som väntar när den slås av får svaret att den avbröts.
    drop(ui);
    let mut ui = start();
    ok(&mut ui, "kladd_new", json!({"kind": "text", "text": "hej"}));
    let dir = ui.dir.path().to_owned();
    let tools = Tools::new(host(ui.app().ai.tx.clone(), ui.app().ai.generation, ctx));
    let (tx, rx) = channel();
    let file = dir.join("x.txt");
    let path = file.clone();
    std::thread::spawn(move || tx.send(tools.call("kladd_save", json!({"path": path}))));
    while ui.app().ai.conv.open_question().is_none() {
        ui.h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    ui.app_mut().ai_set(false);
    let (answer, failed) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(failed && answer == CANCELLED, "{answer}");
    ui.h.run_steps(2);
    assert!(!file.exists() && !ui.has(t("Skicka")));
}

#[test]
fn text_andras_ett_steg_i_taget_och_gar_att_angra() {
    let mut ui = start();
    new(&mut ui, "text", Some("ett\ntvå\ntvå\n"));
    assert!(no(&mut ui, "kladd_edit", json!({"old": "två", "new": "2"})).contains("2 gånger"));
    ok(&mut ui, "kladd_edit", json!({"old": "två", "new": "2", "all": true}));
    assert_eq!(text(&ui), "ett\n2\n2\n");
    ok(&mut ui, "kladd_select", json!({"line": 1}));
    ok(&mut ui, "kladd_write", json!({"text": "1"}));
    ok(&mut ui, "kladd_write", json!({"text": "slut", "where": "end"}));
    assert_eq!(text(&ui), "1\n2\n2\nslut");
    assert!(ok(&mut ui, "kladd_read", json!({"from_line": 2, "lines": 1})).ends_with("\n2\n"));
    // Kortens Ångra går bakåt i tur och ordning.
    let cards: Vec<u64> = ui.app().ai.conv.entries.iter().filter_map(|e| if let Entry::Changes { id, undo: true, .. } = e { Some(*id) } else { None }).collect();
    assert_eq!(cards.len(), 3);
    let ctx = ui.h.ctx.clone();
    ui.app_mut().ai_undo(&ctx, cards[0]);
    assert_eq!(text(&ui), "1\n2\n2\nslut", "texten har ändrats sedan det första kortet");
    for id in cards.into_iter().rev() {
        ui.app_mut().ai_undo(&ctx, id);
    }
    assert_eq!(text(&ui), "ett\ntvå\ntvå\n");
}

#[test]
fn ctrl_z_angrar_det_assistenten_skrev() {
    let mut ui = start();
    new(&mut ui, "text", Some("före"));
    ok(&mut ui, "kladd_write", json!({"text": "efter", "where": "all"}));
    assert_eq!(text(&ui), "efter");
    ui.app_mut().focus_editor = true;
    ui.h.run_steps(3);
    ui.key(egui::Modifiers::COMMAND, egui::Key::Z);
    assert_eq!(text(&ui), "före");
}

#[test]
fn lagena_styr_vad_som_fragas() {
    let mut ui = start();
    new(&mut ui, "text", Some("a"));
    let edit = json!({"old": "a", "new": "b"});
    ui.app_mut().settings.ai_mode = Mode::Read;
    assert!(no(&mut ui, "kladd_edit", edit.clone()).contains("Bara läsa"));
    assert!(no(&mut ui, "kladd_run", json!({"command": "file.save"})).contains("Bara läsa"));
    ok(&mut ui, "kladd_read", json!({}));
    ui.app_mut().settings.ai_mode = Mode::Ask;
    assert_eq!(call_with(&mut ui, Some(false), "kladd_edit", edit.clone()), ("Användaren sa nej.".into(), true));
    assert_eq!(text(&ui), "a");
    asked(&mut ui, "kladd_edit", edit);
    assert_eq!(text(&ui), "b");
}

#[test]
fn filer_sparas_bara_efter_ja_och_aldrig_over_nagot_osagt() {
    let mut ui = start();
    let root = ui.dir.path().to_owned();
    ui.app_mut().settings.workspace = Some(root.clone());
    let id = new(&mut ui, "document", Some("# Rubrik\n\nText\n"));
    assert!(no(&mut ui, "kladd_save", json!({})).contains("path"));
    asked(&mut ui, "kladd_save", json!({"path": "brev.docx"}));
    assert!(root.join("brev.docx").is_file());
    asked(&mut ui, "kladd_save", json!({"path": "brev.pdf", "copy": true}));
    assert!(std::fs::read(root.join("brev.pdf")).unwrap().starts_with(b"%PDF"));
    // Kopian ändrade inte fliken.
    let d = &ui.app().docs[ui.app().index_of(id).unwrap()];
    assert!(d.docx && d.path.as_deref() == Some(&root.join("brev.docx")));
    assert!(no(&mut ui, "kladd_save", json!({"path": "brev.pdf", "copy": true})).contains("redan en fil"));
    // Osparat kastas bara när det sägs, och efter en fråga.
    ok(&mut ui, "kladd_write", json!({"text": "mer", "where": "end"}));
    asked(&mut ui, "kladd_save", json!({}));
    ok(&mut ui, "kladd_write", json!({"text": "ännu mer", "where": "end"}));
    assert!(no(&mut ui, "kladd_tab", json!({"tab": id, "action": "close"})).contains("osparade"));
    asked(&mut ui, "kladd_tab", json!({"tab": id, "action": "close", "discard": true}));
    assert!(ui.app().index_of(id).is_none());
}

#[test]
fn undantagna_filer_och_frammande_mappar() {
    let mut ui = start();
    let inside = ui.dir.write("mapp/a.md", "# Hej\n");
    let outside = ui.dir.write("annat/b.txt", "utanför");
    let key = ui.dir.write("mapp/id_ed25519", "nyckel");
    ui.app_mut().settings.workspace = Some(ui.dir.join("mapp"));
    ok(&mut ui, "kladd_open", json!({"path": "a.md"}));
    assert_eq!(ui.app().docs[ui.app().active].path.as_deref(), Some(&*inside));
    asked(&mut ui, "kladd_open", json!({"path": outside}));
    assert!(ok(&mut ui, "kladd_read", json!({})).contains("utanför"));
    // `..` och länkar tar en inte förbi frågan.
    assert_eq!(call_with(&mut ui, Some(false), "kladd_files", json!({"action": "list", "path": "../annat"})).0, "Användaren sa nej.");
    assert!(no(&mut ui, "kladd_open", json!({"path": key})).contains("undantagen"));
    assert!(!ok(&mut ui, "kladd_files", json!({"action": "list"})).contains("id_ed25519"));
    // Användaren kan själv öppna nyckeln, men assistenten får inte läsa fliken.
    ui.open(&key);
    assert!(no(&mut ui, "kladd_read", json!({})).contains("undantagen"));
    assert!(!ok(&mut ui, "kladd_search", json!({"query": "nyckel"})).contains("rad 1"));
    assert!(ok(&mut ui, "kladd_state", json!({})).contains("undantagen"));
}

#[test]
fn hemligheter_syns_inte_i_nagot_svar() {
    let mut ui = start();
    new(&mut ui, "text", Some("namn: a\npassword=hunter2\n-----BEGIN RSA PRIVATE KEY-----\nQUJDREVGR0hJSktMTU5PUA\n-----END RSA PRIVATE KEY-----\nslut\n"));
    ok(&mut ui, "kladd_select", json!({"all": true}));
    for (tool, args) in [
        ("kladd_read", json!({})),
        ("kladd_read", json!({"selection": true})),
        ("kladd_state", json!({})),
        ("kladd_search", json!({"query": "hunter|QUJD|namn|slut", "regex": true})),
        ("kladd_select", json!({"line": 4})),
    ] {
        let out = ok(&mut ui, tool, args);
        assert!(!out.contains("hunter2") && !out.contains("QUJDREV"), "{tool}: {out}");
    }
    assert!(ok(&mut ui, "kladd_search", json!({"query": "slut"})).contains("rad"));
}

#[test]
fn kommandon_verkar_pa_markeringen() {
    let mut ui = start();
    new(&mut ui, "document", Some("Hej du\n"));
    ok(&mut ui, "kladd_select", json!({"text": "du"}));
    ok(&mut ui, "kladd_run", json!({"command": "format.bold"}));
    assert_eq!(text(&ui), "Hej **du**\n");
    assert!(ok(&mut ui, "kladd_commands", json!({"search": "bold"})).contains("format.bold"));
    assert!(ok(&mut ui, "kladd_run", json!({"command": "review.track"})).contains("på"));
    ok(&mut ui, "kladd_edit", json!({"old": "Hej", "new": "Hallå"}));
    assert!(text(&ui).contains("<del") && text(&ui).contains("<ins"), "spårat: {}", text(&ui));
    assert!(ok(&mut ui, "kladd_run", json!({"command": "format.page_setup"})).contains("Sidinställningar"));
    assert!(ui.app().settings.recent_commands.is_empty());
    assert!(no(&mut ui, "kladd_run", json!({"command": "view.ai"})).contains("användaren"));
    assert!(no(&mut ui, "kladd_run", json!({"command": "pdf.ocr"})).contains("går inte"));
}

#[test]
fn pmd_dokumentets_uppdelning_skyddas() {
    let mut ui = start();
    new(&mut ui, "pmd", None);
    ok(&mut ui, "kladd_write", json!({"text": "# Ny\n\nText", "where": "all"}));
    assert_eq!(crate::pmd::body(text(&ui)).unwrap().1, "# Ny\n\nText\n");
    let before = text(&ui).to_owned();
    no(&mut ui, "kladd_write", json!({"text": "a\n%PMD:layout\nb\n", "where": "end"}));
    assert_eq!(text(&ui), before);
    let read = ok(&mut ui, "kladd_read", json!({}));
    assert!(read.contains("# Ny") && !read.contains("%PMD"), "{read}");
}

#[test]
fn arbetsbok_och_presentation() {
    let mut ui = start();
    new(&mut ui, "workbook", None);
    ok(&mut ui, "kladd_set_cells", json!({"cells": {"A1": "Hyra", "B1": 5000, "B2": "=SUM(B1:B1)"}}));
    let cells = ok(&mut ui, "kladd_read_cells", json!({"range": "A1:B2"}));
    assert!(cells.contains("Hyra") && cells.contains("=SUM(B1:B1)"), "{cells}");
    assert!(ui.app().docs[ui.app().active].dirty);
    assert!(no(&mut ui, "kladd_edit", json!({"old": "a", "new": "b"})).contains("kladd_set_cells"));
    new(&mut ui, "presentation", None);
    ok(&mut ui, "kladd_edit_slides", json!({"edits": [{"op": "new_slide", "slide": 1}, {"op": "set_notes", "slide": 2, "text": "Kom ihåg"}]}));
    assert!(ok(&mut ui, "kladd_read_slide", json!({"slide": 2})).contains("Kom ihåg"));
    assert!(ui.app().docs[ui.app().active].dirty);
}

#[test]
fn pdf_sidor() {
    let mut ui = start();
    let root = ui.dir.path().to_owned();
    ui.app_mut().settings.workspace = Some(root.clone());
    let pdf = crate::pdf_write::write("Ett\n\n<!-- sidbrytning -->\n\n\\newpage\n\nTvå", "t", &|_| None).unwrap().bytes;
    let file = ui.dir.write("a.pdf", pdf);
    ok(&mut ui, "kladd_open", json!({"path": file}));
    ok(&mut ui, "kladd_pdf", json!({"action": "insert", "path": file}));
    let count = |ui: &Ui| ui.app().docs[ui.app().active].pdfv.as_ref().unwrap().view.page_count();
    let n = count(&ui);
    assert!(n >= 2);
    ok(&mut ui, "kladd_pdf", json!({"action": "delete", "pages": [n]}));
    assert_eq!(count(&ui), n - 1);
    assert!(no(&mut ui, "kladd_pdf", json!({"action": "rotate", "pages": [99]})).contains("ingen sida"));
    asked(&mut ui, "kladd_pdf", json!({"action": "extract", "pages": [1], "path": "ut.pdf"}));
    assert!(root.join("ut.pdf").is_file());
    assert!(ok(&mut ui, "kladd_read", json!({})).contains("Ett"));
}

#[test]
fn installningar_filer_och_anteckningar() {
    let mut ui = start();
    ui.app_mut().settings.workspace = Some(ui.dir.path().to_owned());
    let all = ok(&mut ui, "kladd_settings", json!({}));
    assert!(all.contains("font_size") && !all.contains("\"ai") && !all.contains("lsp_commands"));
    asked(&mut ui, "kladd_settings", json!({"set": {"font_size": 90, "wrap": false}}));
    assert_eq!((ui.app().settings.font_size, ui.app().settings.wrap), (32.0, false));
    for key in ["ai", "ai_mode", "lsp_commands", "grammar_server"] {
        let mut set = serde_json::Map::new();
        set.insert(key.into(), json!(true));
        no(&mut ui, "kladd_settings", json!({"set": set}));
    }
    asked(&mut ui, "kladd_files", json!({"action": "create", "path": "ny.md"}));
    asked(&mut ui, "kladd_files", json!({"action": "rename", "path": "ny.md", "new_name": "bytt.md"}));
    assert!(ui.dir.join("bytt.md").is_file());
    assert_eq!(ui.app().docs[ui.app().active].title(), "bytt.md");
    asked(&mut ui, "kladd_files", json!({"action": "trash", "path": "bytt.md"}));
    assert!(!ui.dir.join("bytt.md").exists());
    assert!(call_with(&mut ui, Some(true), "kladd_files", json!({"action": "trash", "path": "."})).1);
    ui.app_mut().settings.notes_dir = Some(ui.dir.join("anteckningar"));
    new(&mut ui, "note", Some("# Handla\n\nmjölk\n"));
    assert!(ok(&mut ui, "kladd_notes", json!({"search": "mjölk"})).contains("Handla"));
}

#[test]
fn stopp_avbryter_och_sent_anrop_gors_inte() {
    let mut ui = start();
    new(&mut ui, "text", Some("a"));
    ui.app_mut().ai_stop();
    assert_eq!(call_with(&mut ui, None, "kladd_edit", json!({"old": "a", "new": "b"})), (CANCELLED.into(), true));
    assert_eq!(text(&ui), "a");
}

#[test]
fn varje_verktyg_har_en_plan_och_ett_utforande() {
    let mut ui = start();
    new(&mut ui, "text", Some("a"));
    ui.app_mut().ai_load_private().unwrap();
    for name in tools::names() {
        let e = ui.app_mut().ai_plan(name, &mut json!({})).err().unwrap_or_default();
        assert!(!e.contains("Okänt verktyg"), "{name}: {e}");
        assert!(tools::label(name, &json!({})) != name, "{name} saknar text i panelen");
    }
    let private = Arc::clone(ui.app().ai.private.as_ref().unwrap());
    assert!(private.hides(std::path::Path::new("/etc/shadow")));
}

/// Ctrl+Alt+I får inte också bli Ctrl+I (kursiv i dokumentläget).
#[test]
fn genvagen_vaxlar_bara_panelen() {
    let mut ui = start();
    new(&mut ui, "document", Some("Hej du\n"));
    ok(&mut ui, "kladd_select", json!({"text": "du"}));
    ui.app_mut().focus_editor = true;
    ui.h.run_steps(3);
    let shown = ui.app().settings.ai_panel;
    ui.key(egui::Modifiers::COMMAND | egui::Modifiers::ALT, egui::Key::I);
    assert_eq!((ui.app().settings.ai_panel, text(&ui)), (!shown, "Hej du\n"));
    ui.key(egui::Modifiers::COMMAND, egui::Key::I);
    assert_eq!((ui.app().settings.ai_panel, text(&ui)), (!shown, "Hej *du*\n"));
}

#[test]
fn git_fragar_fore_incheckning() {
    use crate::git::run_text;
    let mut ui = start();
    let dir = ui.dir.path().to_owned();
    ui.dir.write("a.txt", "ett\n");
    ui.dir.write("id_rsa", "nyckel\n");
    for args in [&["init", "-q"][..], &["config", "user.name", "Test"], &["config", "user.email", "test@example.com"], &["config", "commit.gpgsign", "false"], &["add", "."], &["commit", "-q", "-m", "första"]] {
        run_text(&dir, args).unwrap();
    }
    let head = || run_text(&dir, &["log", "-1", "--format=%s"]).unwrap().trim().to_owned();
    let ctx = ui.h.ctx.clone();
    ui.app_mut().set_workspace(&ctx, &dir);
    ui.wait_until("git-arkivet", |a| a.git.repo().is_some());
    ui.dir.write("a.txt", "två\n");
    ui.dir.write("id_rsa", "annan nyckel\n");
    let diff = ok(&mut ui, "kladd_git", json!({"action": "diff"}));
    assert!(diff.contains("+två") && !diff.contains("nyckel"), "{diff}");
    ok(&mut ui, "kladd_git", json!({"action": "stage", "paths": ["a.txt"]}));
    let commit = json!({"action": "commit", "message": "andra"});
    assert!(call_with(&mut ui, Some(false), "kladd_git", commit.clone()).1);
    assert_eq!(head(), "första");
    asked(&mut ui, "kladd_git", commit);
    assert_eq!(head(), "andra");
    ui.app_mut().settings.ai_mode = Mode::Read;
    assert!(no(&mut ui, "kladd_git", json!({"action": "push"})).contains("Bara läsa"));
}
