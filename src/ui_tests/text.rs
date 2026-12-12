//! Textläget: öppna, skriva, ångra, spara, flikar, sök, delad vy m.m.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable;

use super::Ui;

const CTRL: Modifiers = Modifiers::COMMAND;

#[test]
fn open_type_undo_save_txt() {
    let mut ui = Ui::new();
    let file = ui.dir.write("anteckning.txt", "hej\n");
    ui.open(&file);
    assert_eq!(ui.text(), "hej\n");
    assert!(ui.has_contains("anteckning.txt"));

    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("världen");
    assert_eq!(ui.text(), "världen");
    assert!(ui.app().docs[0].dirty);

    ui.key(CTRL, Key::Z);
    assert_eq!(ui.text(), "hej\n", "ångra tar tillbaka det som skrevs över");

    ui.key(CTRL, Key::A);
    ui.type_text("igen");
    ui.key(CTRL, Key::S);
    assert!(!ui.app().docs[0].dirty);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "igen");
}

#[test]
fn markdown_opens_in_reading_view() {
    let mut ui = Ui::new();
    let file = ui.dir.write("rubrik.md", "# Unik rubrik\n\ntext\n");
    ui.open(&file);
    // En öppnad .md-fil visas färdigritad i hela fönstret, utan delad skärm.
    assert!(ui.app().md_read_mode());
    assert!(!ui.app().settings.side_preview);
    assert!(ui.h.query_all_by_label("Unik rubrik").count() >= 1, "rubriken syns färdigritad");
    assert!(ui.has("Redigera (Ctrl+Shift+M)"));

    // Redigera byter till textredigeraren, och förhandsvisningen försvinner.
    ui.click_last("Redigera");
    assert!(!ui.app().md_read_mode());
    assert_eq!(ui.h.query_all_by_label("Unik rubrik").count(), 0, "ingen förhandsvisning bredvid");
    ui.focus_editor();
    ui.type_text("mer");
    assert!(ui.text().contains("mer"), "texten går att redigera");
    assert!(ui.app().docs[0].dirty);

    // Knappen i namnlisten (och Ctrl+Skift+M) går tillbaka till läsläget.
    ui.click("Visa förhandsvisning (Ctrl+Shift+M)");
    assert!(ui.app().md_read_mode());
    ui.key(CTRL | Modifiers::SHIFT, Key::M);
    assert!(!ui.app().md_read_mode());
}

/// En längre fil så att rullning och sökning har något att göra.
fn long_markdown() -> String {
    let mut s = String::from("# Överst\n\nBörjan med nyckelordet ananas här.\n\n- [ ] köp mjölk\n- [x] köp bröd\n\n");
    for i in 0..40 {
        s.push_str(&format!("## Avsnitt {i}\n\nStycke {i} med fyllnadstext som tar plats på sidan.\n\n"));
    }
    s.push_str("## Slutet\n\nSist finns också ananas.\n");
    s
}

#[test]
fn markdown_reading_search_stays_in_reading_view() {
    let mut ui = Ui::new();
    let file = ui.dir.write("lang.md", long_markdown());
    ui.open(&file);
    assert!(ui.app().md_read_mode());

    ui.key(CTRL, Key::F);
    assert!(ui.app().find.open);
    assert!(ui.app().md_read_mode(), "sökfältet öppnas utan att byta till redigeraren");
    ui.focus_nth_input(0);
    ui.type_text("ananas");
    ui.wait_until("två träffar", |a| a.md.count == 2);
    assert!(ui.app().md_read_mode());
    assert_eq!(ui.app().md.current, Some(0), "första träffen är aktiv");

    // F3 går till nästa träff (längst ned) och Skift+F3 tillbaka, båda utan att byta läge.
    ui.key(Modifiers::NONE, Key::F3);
    ui.wait_until("andra träffen", |a| a.md.current == Some(1));
    assert!(ui.app().md_read_mode());
    assert!(ui.app().md.top_byte > 500, "läsvyn rullade ned mot den sista träffen");
    ui.key(Modifiers::SHIFT, Key::F3);
    ui.wait_until("första träffen", |a| a.md.current == Some(0));

    // Esc stänger sökfältet; träffarna släcks.
    ui.key(Modifiers::NONE, Key::Escape);
    assert!(!ui.app().find.open);
    assert!(ui.app().md_read_mode());
    ui.wait_until("inga träffar kvar", |a| a.md.count == 0 || !a.find.open);
}

#[test]
fn markdown_reading_replace_switches_to_editor() {
    let mut ui = Ui::new();
    let file = ui.dir.write("ers.md", "# Titel\n\nett ord\n");
    ui.open(&file);
    assert!(ui.app().md_read_mode());
    ui.key(CTRL, Key::H);
    assert!(!ui.app().md_read_mode(), "Ersätt kräver redigeraren");
    assert!(ui.app().find.open && ui.app().find.replace);
}

#[test]
fn markdown_nav_pane_scrolls_reading_view() {
    let mut ui = Ui::new();
    let file = ui.dir.write("nav.md", long_markdown());
    ui.open(&file);
    ui.key(CTRL | Modifiers::SHIFT, Key::O);
    assert!(ui.app().settings.nav_pane);
    // Ett klick på en rad i navigeringsfönstret slutar i `goto_byte` med rubrikens början.
    let want = ui.text().find("## Avsnitt 20\n").unwrap();
    let ctx = ui.h.ctx.clone();
    ui.app_mut().goto_byte(&ctx, want);
    ui.settle();
    assert!(ui.app().md_read_mode(), "hoppet i navigeringsfönstret byter inte läge");
    ui.settle();
    let top = ui.app().md.top_byte;
    assert!(ui.app().md_read_mode());
    assert!(top + 100 >= want && top <= want + 100, "rubriken ligger överst ({top} mot {want})");
}

#[test]
fn markdown_checkbox_toggles_text_and_undo_works() {
    let mut ui = Ui::new();
    let file = ui.dir.write("lista.md", "# Att göra\n\n- [ ] köp mjölk\n- [x] köp bröd\n");
    ui.open(&file);
    assert!(ui.app().md_read_mode());
    assert!(!ui.app().docs[0].dirty);

    ui.click_nth_role(egui::accesskit::Role::CheckBox, 0);
    assert_eq!(ui.text(), "# Att göra\n\n- [x] köp mjölk\n- [x] köp bröd\n", "bara tecknet i hakparentesen ändras");
    assert!(ui.app().docs[0].dirty, "fliken är ändrad");
    assert!(ui.app().md_read_mode());

    ui.click_nth_role(egui::accesskit::Role::CheckBox, 1);
    assert_eq!(ui.text(), "# Att göra\n\n- [x] köp mjölk\n- [ ] köp bröd\n");

    // Ångra tar tillbaka klicken i tur och ordning, även om editorn aldrig visats.
    ui.key(CTRL, Key::Z);
    assert_eq!(ui.text(), "# Att göra\n\n- [x] köp mjölk\n- [x] köp bröd\n");
    ui.key(CTRL, Key::Z);
    assert_eq!(ui.text(), "# Att göra\n\n- [ ] köp mjölk\n- [x] köp bröd\n");
    assert!(!ui.app().docs[0].dirty, "tillbaka till den sparade texten");
    assert!(ui.app().md_read_mode());
}

#[test]
fn markdown_double_click_opens_editor_at_paragraph() {
    let mut ui = Ui::new();
    let file = ui.dir.write("dubbel.md", &long_markdown());
    ui.open(&file);
    assert!(ui.app().md_read_mode());
    let node = ui.h.get_all_by_label_contains("Början med nyckelordet").next().expect("stycket syns");
    let pos = {
        use egui_kittest::kittest::NodeT;
        let r = node.accesskit_node().raw_bounds().expect("läge");
        egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32)
    };
    // Alla fyra händelserna i samma bild: testmiljön ger varje köad händelse en egen bild på en
    // kvarts sekund, och då hinner dubbelklicket inte registreras.
    {
        let inp = ui.h.input_mut();
        inp.events.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false, true, false] {
            inp.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
    }
    ui.h.step();
    ui.settle();
    assert!(!ui.app().md_read_mode(), "dubbelklicket öppnar redigeraren");
    let at = ui.text().find("Början med").unwrap();
    let state = egui::text_edit::TextEditState::load(&ui.h.ctx, crate::app::editor_id(ui.app().docs[0].id)).unwrap();
    let caret = state.cursor.char_range().unwrap().primary.index.0;
    assert_eq!(caret, ui.text()[..at].chars().count(), "markören står i början av stycket");
}

/// Dubbelklickar en gång (musen vilar först, sedan ett klick per bild) mitt på texten `part`.
fn dbl_click_on(ui: &mut Ui, part: &str) {
    use egui_kittest::kittest::NodeT;
    let node = ui.h.get_all_by_label_contains(part).next().unwrap_or_else(|| panic!("'{part}' syns"));
    let r = node.accesskit_node().raw_bounds().expect("läge");
    let pos = egui::pos2(((r.x0 + r.x1) / 2.0) as f32, ((r.y0 + r.y1) / 2.0) as f32);
    ui.h.input_mut().events.push(egui::Event::PointerMoved(pos));
    ui.h.step();
    for _ in 0..2 {
        let inp = ui.h.input_mut();
        for pressed in [true, false] {
            inp.events.push(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        }
        ui.h.step();
    }
    ui.settle();
}

fn caret_of(ui: &Ui) -> usize {
    let state = egui::text_edit::TextEditState::load(&ui.h.ctx, crate::app::editor_id(ui.app().docs[0].id)).unwrap();
    state.cursor.char_range().unwrap().primary.index.0
}

#[test]
fn markdown_double_click_opens_editor_on_first_try_even_after_html_block() {
    // Rapporterat: första dubbelklicket markerade bara ett ord. Orsak: ett dokument som börjar med ett HTML-block
    // (`<p align="center">`, som många README-filer) hade ingen blockposition före första stycket, så ingen rad hittades.
    let mut ui = Ui::new();
    let doc = "<p align=\"center\">\n  <strong>En lugn texteditor</strong>\n</p>\n\nFörsta stycket med ananas.\n\n---\n\nSista stycket med banan.\n";
    let file = ui.dir.write("readme.md", doc);
    ui.open(&file);
    assert!(ui.app().md_read_mode());
    dbl_click_on(&mut ui, "En lugn texteditor");
    assert!(!ui.app().md_read_mode(), "ett dubbelklick på HTML-blocket öppnar redigeraren");
    assert!(caret_of(&ui) <= doc.find("</p>").unwrap(), "markören står i HTML-blocket (rad 1-3)");

    // Och på ett vanligt stycke efter blocket, utan att musen fått vila över det först.
    ui.key(CTRL | Modifiers::SHIFT, Key::M);
    assert!(ui.app().md_read_mode());
    dbl_click_on(&mut ui, "Sista stycket");
    assert!(!ui.app().md_read_mode(), "ett dubbelklick räcker");
    assert_eq!(caret_of(&ui), doc[..doc.find("Sista").unwrap()].chars().count(), "markören står i början av stycket");
}

#[test]
fn markdown_toggle_keeps_scroll_roughly() {
    let mut ui = Ui::new();
    let file = ui.dir.write("rull.md", long_markdown());
    ui.open(&file);
    let want = ui.text().find("## Avsnitt 30\n").unwrap();
    let ctx = ui.h.ctx.clone();
    ui.app_mut().goto_byte(&ctx, want);
    ui.wait_until("rullat", |a| a.md.top_byte + 100 >= want);
    // Läsvyn -> redigeraren: den ska rulla till ungefär samma ställe.
    ui.key(CTRL | Modifiers::SHIFT, Key::M);
    assert!(!ui.app().md_read_mode());
    ui.wait_until("redigeraren rullad", |a| a.md.editor_frac > 0.5);
    // Och tillbaka.
    ui.key(CTRL | Modifiers::SHIFT, Key::M);
    assert!(ui.app().md_read_mode());
    ui.wait_until("läsvyn rullad", |a| a.md.top_byte + 600 >= want);
}

#[test]
fn new_markdown_tab_is_edited_directly() {
    let mut ui = Ui::new();
    ui.key(CTRL, Key::N);
    assert!(!ui.app().md_read_mode(), "en namnlös flik öppnas i redigeraren");
}

#[test]
fn find_and_replace_with_regex() {
    let mut ui = Ui::new();
    let file = ui.dir.write("siffror.txt", "rad 12 och rad 345\nrad 6\n");
    ui.open(&file);

    ui.key(CTRL, Key::H);
    assert!(ui.app().find.open && ui.app().find.replace);
    ui.click_contains("Reguljära uttryck");
    assert!(ui.app().find.regex);
    ui.focus_nth_input(0);
    ui.type_text(r"(\d+)");
    ui.focus_nth_input(1);
    ui.type_text("<$1>");
    assert_eq!(ui.app().find.query, r"(\d+)");
    assert_eq!(ui.app().find.replacement, "<$1>");

    ui.click("Ersätt alla");
    assert_eq!(ui.text(), "rad <12> och rad <345>\nrad <6>\n");
}

#[test]
fn tabs_new_switch_and_close_with_discard() {
    let mut ui = Ui::new();
    let file = ui.dir.write("a.txt", "första");
    ui.open(&file);
    assert_eq!(ui.app().docs.len(), 1);

    ui.click("Ny flik (Ctrl+T)");
    assert_eq!(ui.app().docs.len(), 2);
    assert_eq!(ui.app().active, 1);
    ui.focus_editor();
    ui.type_text("osparat");
    assert_eq!(ui.text(), "osparat");

    // Växla till den första fliken genom att klicka på den.
    ui.click_contains("a.txt");
    assert_eq!(ui.app().active, 0);
    assert_eq!(ui.text(), "första");

    // Stäng den osparade fliken: frågan visas och "Släng ändringar" stänger utan att spara.
    // Flikar har eget namn och roll. "Inte sparad än" är verktygstipset.
    assert_eq!(ui.h.query_all_by_role(egui::accesskit::Role::Tab).count(), 2);
    ui.click_nth_role(egui::accesskit::Role::Tab, 1);
    assert_eq!(ui.app().active, 1);
    ui.key(CTRL, Key::W);
    assert!(ui.has("Släng ändringar"), "frågan om osparade ändringar visas");
    assert_eq!(ui.app().docs.len(), 2);
    ui.click("Släng ändringar");
    assert_eq!(ui.app().docs.len(), 1);
    assert_eq!(ui.text(), "första");
}

#[test]
fn split_view_toggle() {
    let mut ui = Ui::new();
    let file = ui.dir.write("delad.txt", "samma text");
    ui.open(&file);
    assert!(!ui.app().panes.is_split());

    ui.key(CTRL, Key::Backslash);
    assert!(ui.app().panes.is_split());
    assert!(ui.app().panes.same_doc(), "båda rutorna visar samma flik först");
    assert_eq!(ui.h.query_all_by_role(egui::accesskit::Role::MultilineTextInput).count(), 2);

    ui.key(CTRL, Key::Backslash);
    assert!(!ui.app().panes.is_split());
    assert_eq!(ui.h.query_all_by_role(egui::accesskit::Role::MultilineTextInput).count(), 1);
}

#[test]
fn folder_tree_opens_file() {
    let mut ui = Ui::new();
    ui.dir.write("rot.txt", "i roten");
    ui.dir.write("under/inne.txt", "inne i mappen");
    let root = ui.dir.path().to_path_buf();
    ui.app_mut().settings.workspace = Some(root);
    ui.app_mut().settings.workspace_panel = true;
    ui.settle();
    ui.wait_for("under");

    ui.click("under");
    assert!(ui.has("inne.txt"), "mappen expanderas");
    ui.click("inne.txt");
    assert_eq!(ui.app().docs.len(), 1);
    assert_eq!(ui.text(), "inne i mappen");
}

#[test]
fn quick_open_picks_file() {
    let mut ui = Ui::new();
    ui.dir.write("alfa.txt", "A");
    ui.dir.write("sub/beta-unik.txt", "B");
    let root = ui.dir.path().to_path_buf();
    ui.app_mut().settings.workspace = Some(root);
    ui.settle();

    ui.key(CTRL, Key::E);
    ui.type_text("beta");
    // Mappen läses i en bakgrundstråd; vänta tills träffen dyker upp.
    ui.wait_for("sub/beta-unik.txt");
    ui.click("sub/beta-unik.txt");
    assert_eq!(ui.app().docs.len(), 1);
    assert_eq!(ui.text(), "B");
}

#[test]
fn switch_language_to_english() {
    let mut ui = Ui::new();
    assert!(ui.has("Ny flik (Ctrl+T)"));
    assert!(!ui.has("New Tab (Ctrl+T)"));

    // Kommandopaletten: skriv språket och tryck Enter.
    ui.key(CTRL | Modifiers::SHIFT, Key::P);
    ui.type_text("Språk: English");
    ui.key(Modifiers::NONE, Key::Enter);
    assert_eq!(ui.app().settings.lang, crate::i18n::LangSetting::En);
    assert!(ui.has("New Tab (Ctrl+T)"), "knapparnas etiketter är översatta");
    assert!(!ui.has("Ny flik (Ctrl+T)"));
}

#[test]
fn multicursor_ctrl_d_typing() {
    let mut ui = Ui::new();
    let file = ui.dir.write("flera.txt", "foo bar foo baz foo");
    ui.open(&file);
    ui.focus_editor();
    ui.key(Modifiers::NONE, Key::Home);
    // Första Ctrl+D väljer ordet, de följande lägger till nästa förekomst.
    ui.key(CTRL, Key::D);
    ui.key(CTRL, Key::D);
    ui.key(CTRL, Key::D);
    ui.type_text("x");
    assert_eq!(ui.text(), "x bar x baz x");
}

#[test]
fn history_restore() {
    let mut ui = Ui::new();
    let file = ui.dir.write("hist.txt", "ett");
    ui.open(&file);
    ui.focus_editor();
    ui.key(CTRL, Key::A);
    ui.type_text("två");
    ui.key(CTRL, Key::S);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "två");

    ui.key(CTRL, Key::A);
    ui.type_text("tre");
    assert_eq!(ui.text(), "tre");

    ui.click("Arkiv");
    ui.click("Versionshistorik…");
    assert!(ui.has_contains("Versionshistorik för"));
    ui.click("Återställ");
    assert_eq!(ui.text(), "två", "den sparade versionen är tillbaka i fliken");
}

/// En lång Markdown-fil (flera hundra kilobyte) med ett unikt ord i början och ett i slutet.
fn huge_markdown(paragraphs: usize) -> String {
    let mut s = String::from("# Överst\n\nBörjan med nyckelordet ananas här.\n\n");
    for i in 0..paragraphs {
        if i % 10 == 0 {
            s.push_str(&format!("## Avsnitt {}\n\n", i / 10));
        }
        s.push_str(&format!("Stycke {i}. {}\n\n", "Fyllnadstext som tar plats på sidan och fortsätter. ".repeat(4)));
    }
    s.push_str("## Slutet\n\nSist finns också ananas.\n");
    s
}

#[test]
fn markdown_large_file_reads_with_jumps_and_search() {
    let mut ui = Ui::new();
    let text = huge_markdown(3000);
    assert!(text.len() > 600_000, "{}", text.len());
    let file = ui.dir.write("stor.md", &text);
    ui.open(&file);
    ui.settle();
    assert!(ui.app().md_read_mode(), "en stor .md öppnas i läsläget");
    assert!(ui.h.query_all_by_label_contains("Början med nyckelordet").count() >= 1);
    // Navigeringsfönstret hoppar långt ner: rubriken hamnar överst.
    ui.key(CTRL | Modifiers::SHIFT, Key::O);
    let want = text.find("## Avsnitt 250\n").unwrap();
    let ctx = ui.h.ctx.clone();
    ui.app_mut().goto_byte(&ctx, want);
    ui.settle();
    ui.settle();
    let top = ui.app().md.top_byte;
    assert!(ui.app().md_read_mode());
    assert!(top + 2000 >= want && top <= want + 2000, "rubriken ligger överst ({top} mot {want})");
    assert!(ui.h.query_all_by_label_contains("Avsnitt 250").count() >= 1, "rubriken syns");
    // Sök från mitten av texten: första träffen efter det som syns är den längst ned, och den rullas fram.
    ui.key(CTRL | Modifiers::SHIFT, Key::O);
    ui.key(CTRL, Key::F);
    ui.focus_nth_input(0);
    ui.type_text("ananas");
    ui.wait_until("två träffar", |a| a.md.count == 2);
    assert_eq!(ui.app().md.current, Some(1));
    ui.wait_until("rullat till slutet", |a| a.md.top_byte + 20_000 >= text.len() - 2000);
    assert!(ui.h.query_all_by_label_contains("Sist finns också").count() >= 1, "träffen syns");
    // F3 går runt till första träffen (överst), Skift+F3 tillbaka till den längst ned.
    ui.key(Modifiers::NONE, Key::F3);
    ui.wait_until("första träffen", |a| a.md.current == Some(0));
    ui.wait_until("rullat till början", |a| a.md.top_byte < 2000);
    assert!(ui.h.query_all_by_label_contains("Början med nyckelordet").count() >= 1);
    ui.key(Modifiers::SHIFT, Key::F3);
    ui.wait_until("sista träffen igen", |a| a.md.current == Some(1));
    ui.wait_until("rullat till slutet igen", |a| a.md.top_byte + 20_000 >= text.len() - 2000);
}

/// Markdown på ungefär `kb` kilobyte: rubriker, stycken med formatering, listor, kodblock, tabeller och uppgiftslistor.
fn bench_markdown(kb: usize) -> String {
    let mut s = String::from("# Stor fil\n\n");
    let mut i = 0;
    while s.len() < kb * 1024 {
        if i % 12 == 0 {
            s.push_str(&format!("## Avsnitt {}\n\n", i / 12));
        }
        match i % 6 {
            0 => s.push_str(&format!(
                "Stycke {i}. Det var en gång en mycket lång berättelse som aldrig tycktes ta slut, med *kursiv* och **fet** text samt en [länk](https://exempel.se/{i}) och `kod`. \
                 Vi fortsätter att skriva för att fylla ut raderna ordentligt så att varje stycke blir flera rader långt.\n\n"
            )),
            1 => s.push_str(&format!("- punkt {i} med lite text\n- punkt två\n  - under {i}\n- punkt tre\n\n")),
            2 => s.push_str(&format!("```rust\nfn rad_{i}() {{\n    println!(\"hej {i}\");\n}}\n```\n\n")),
            3 => s.push_str(&format!("| Namn | Värde |\n|---|---|\n| a{i} | 1 |\n| b | 2 |\n\n")),
            4 => s.push_str(&format!("- [ ] att göra {i}\n- [x] gjort\n\n")),
            _ => s.push_str(&format!("> Ett citat nummer {i} som löper över\n> två rader.\n\n")),
        }
        i += 1;
    }
    s
}

/// Mäter hur lång en bildruta i Markdown-läsläget tar för stora filer (körs för hand:
/// `KLADD_BENCH_MD_KB=24,400,4900 cargo test markdown_large_frame_time -- --ignored --nocapture`).
#[test]
#[ignore]
fn markdown_large_frame_time() {
    let sizes: Vec<usize> = std::env::var("KLADD_BENCH_MD_KB").unwrap_or_else(|_| "24,100,400".into()).split(',').filter_map(|s| s.trim().parse().ok()).collect();
    for kb in sizes {
        let mut ui = Ui::new();
        let text = bench_markdown(kb);
        let file = ui.dir.write("stor.md", &text);
        ui.open(&file);
        ui.settle();
        let reading = ui.app().md_read_mode();
        let frames = if kb > 1000 { 3 } else if kb > 200 { 8 } else { 30 };
        let time = |ui: &mut Ui, n: usize| {
            let start = std::time::Instant::now();
            for _ in 0..n {
                ui.h.step();
            }
            start.elapsed() / n as u32
        };
        // Stillastående vid början.
        let still = time(&mut ui, frames);
        // Rullning: ett hjulsteg per bildruta.
        let start = std::time::Instant::now();
        for _ in 0..frames {
            ui.h.input_mut().events.push(egui::Event::MouseWheel { unit: egui::MouseWheelUnit::Point, delta: egui::vec2(0.0, -90.0), phase: egui::TouchPhase::Move, source: egui::MouseWheelSource::Wheel, modifiers: Modifiers::NONE });
            ui.h.step();
        }
        let scroll = start.elapsed() / frames as u32;
        // Stillastående mitt i filen.
        ui.app_mut().md.frac_in = Some(0.5);
        ui.h.step();
        ui.h.step();
        let mid = time(&mut ui, frames);
        println!("md {kb} kB ({} byte): läsläge={reading}, stilla överst {still:?}, rullning {scroll:?}, stilla mitt {mid:?}", text.len());
    }
}

#[test]
fn compare_dialog_keeps_both_files() {
    let mut ui = Ui::new();
    let a = ui.dir.write("a.txt", "ett\ntvå");
    let b = ui.dir.write("b.txt", "ett\ntre");
    ui.open(&a);
    ui.open(&b);
    ui.click("Verktyg");
    ui.click("Jämför dokument…");
    ui.click("Jämför");
    ui.wait_for("Skillnader  1");
    ui.click("Endast skillnader");
    ui.key(egui::Modifiers::NONE, Key::Escape);
    assert!(!ui.has("Jämför dokument"));
    assert_eq!(ui.text(), "ett\ntre");
    assert_eq!(std::fs::read_to_string(a).unwrap(), "ett\ntvå");
    assert_eq!(std::fs::read_to_string(b).unwrap(), "ett\ntre");
}
