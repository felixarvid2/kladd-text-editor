use super::*;
use crate::doc::Document;
use std::io::{Read, Write};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

// Två blad, omkastade relations-id:n, formelcache, format och en okänd del.
fn example() -> Vec<u8> {
    let source = package::blank().unwrap();
    let mut zip = ZipArchive::new(Cursor::new(source)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut write = |name: &str, data: &str| {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(data.as_bytes()).unwrap();
    };
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut xml = String::new();
        f.read_to_string(&mut xml).unwrap();
        let xml = match f.name() {
            "xl/workbook.xml" => xml.replace("<sheets>",r#"<sheets><sheet name="År &amp; pris" sheetId="2" r:id="rId3"/>"#),
            "xl/_rels/workbook.xml.rels" => xml.replace("</Relationships>",r#"<Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="/xl/worksheets/other.xml"/></Relationships>"#),
            "xl/worksheets/sheet1.xml" => xml.replace("<sheetData/>",r#"<sheetData><row r="2"><c r="B2" t="n"><f>2+3</f><v>5</v></c></row></sheetData><sheetProtection sheet="1"/>"#),
            _ => xml,
        };
        write(f.name(), &xml);
    }
    write(
        "xl/worksheets/other.xml",
        r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><dimension ref="B2:D4"/><sheetData>
    <row r="2" spans="2:4"><c r="B2" s="0"><v>99</v></c><c r="D2" t="inlineStr"><is><t>Hej</t></is></c></row>
    <row r="4"/></sheetData><mergeCells count="1"><mergeCell ref="A7:B7"/></mergeCells></worksheet>"#,
    );
    write("customXml/item1.xml", "<extra/>");
    out.finish().unwrap().into_inner()
}

#[test]
fn excel_addresses() {
    for s in ["A1", "Z1", "AA12", "AZ21", "BA1", "XFD1048576"] {
        assert_eq!(address(position(s).unwrap()), s);
    }
    for s in ["", "A0", "XFE1", "A1048577", "1", "AB", "A 5"] {
        assert_eq!(position(s), None);
    }
}

#[test]
fn excel_edits_preserve_structure() {
    let source = example();
    let mut book = Workbook::open(source.clone(), "xlsx").unwrap();
    assert_eq!(book.bytes().unwrap(), source);
    assert_eq!(book.sheets[0].name, "År & pris");
    assert_eq!(book.sheets[0].input((1, 1)), "99");
    assert_eq!(book.sheets[1].input((1, 1)), "=2+3");
    assert_eq!(book.sheets[1].display((1, 1), false).0, "5");
    assert!(!book.sheets[1].editable());
    book.sheets[0].selected = (6, 1);
    assert!(!book.sheets[0].editable());
    book.sheets[0].selected = (6, 0);
    assert!(book.sheets[0].editable());
    for (addr, v) in [
        ("A1", "typ"),
        ("A2", "0123"),
        ("B2", "3,5"),
        ("C2", "TRUE"),
        ("F2", "=B2*2"),
        ("B3", " Å & <ö> "),
        ("C4", "'=test"),
        ("AB500", "slut"),
    ] {
        book.sheets[0].selected = position(addr).unwrap();
        book.edit(v.into());
    }
    let bytes = book.bytes().unwrap();
    let reopened = Workbook::open(bytes.clone(), "xlsx").unwrap();
    let s = &reopened.sheets[0];
    for (addr, v) in [
        ("A1", "typ"),
        ("A2", "0123"),
        ("B2", "3.5"),
        ("C2", "TRUE"),
        ("D2", "Hej"),
        ("F2", "=B2*2"),
        ("B3", " Å & <ö> "),
        ("C4", "=test"),
        ("AB500", "slut"),
    ] {
        assert_eq!(s.input(position(addr).unwrap()), v, "{addr}");
    }
    assert!(s.cells[&(3, 2)].formula.is_none());
    assert_eq!(reopened.sheets[1].display((1, 1), false).0, "=2+3");
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let xml = std::io::read_to_string(zip.by_name("xl/worksheets/other.xml").unwrap()).unwrap();
    assert!(xml.contains(r#"<c r="B2" s="0"><v>3.5</v>"#));
    assert!(xml.contains(r#"<mergeCell ref="A7:B7"/>"#));
    assert_eq!(std::io::read_to_string(zip.by_name("customXml/item1.xml").unwrap()).unwrap(), "<extra/>");
}

#[test]
fn excel_undo_across_save_and_readonly() {
    let mut book = Workbook::blank().unwrap();
    book.edit("Värde".into());
    book.mark_saved();
    book.edit("".into());
    assert!(book.dirty());
    book.undo(false);
    assert!(!book.dirty());
    assert_eq!(book.sheets[0].input((0, 0)), "Värde");
    book.undo(true);
    assert!(book.dirty());
    let mut readonly = Workbook::open(example(), "xlsm").unwrap();
    readonly.edit("X".into());
    assert!(!readonly.dirty());
    assert!(readonly.bytes().is_err());
    for ext in EXTENSIONS {
        assert!(Workbook::open(b"wrong".to_vec(), ext).is_err());
    }
}

#[test]
fn excel_ui_edit_save_and_reopen() {
    let mut ui = crate::app::ui_tests::Ui::new();
    let path = ui.dir.write("kalkyl.XLSX", Workbook::blank().unwrap().bytes().unwrap());
    ui.open(&path);
    assert!(ui.app().docs[0].excel.is_some());
    ui.type_text("H");
    ui.type_text("ej");
    ui.key(egui::Modifiers::NONE, egui::Key::Enter);
    ui.type_text("42");
    ui.key(egui::Modifiers::NONE, egui::Key::Enter);
    ui.key(egui::Modifiers::COMMAND, egui::Key::Z);
    assert_eq!(ui.app().docs[0].excel.as_ref().unwrap().sheets[0].input((1, 0)), "");
    ui.key(egui::Modifiers::COMMAND, egui::Key::Y);
    assert!(ui.app().docs[0].dirty);
    ui.key(egui::Modifiers::COMMAND, egui::Key::S);
    assert!(!ui.app().docs[0].dirty);
    let mut doc = Document::load(2, &path).unwrap();
    let s = &doc.excel.as_ref().unwrap().sheets[0];
    assert_eq!(s.input((0, 0)), "Hej");
    assert_eq!(s.input((1, 0)), "42");
    assert!(doc.save_to(&ui.dir.join("fel.csv")).is_err());
    assert!(Document::new_untitled(3, 3).save_to(&path).is_err());
}

#[test]
fn excel_recovery_and_autosave() {
    use crate::{
        autosave::Autosave,
        recovery::{Recovery, find_orphans},
    };
    let ui = crate::app::ui_tests::Ui::new();
    let path = ui.dir.write("test.xlsx", Workbook::blank().unwrap().bytes().unwrap());
    let mut docs = [Document::load(4, &path).unwrap()];
    let mut autosave = Autosave::default();
    autosave.record_stamp(4, &path);
    for (time, text) in [(0.0, "start"), (1.0, "slut")] {
        docs[0].excel.as_mut().unwrap().edit(text.to_string());
        docs[0].on_edited();
        assert!(autosave.poll(&docs, 0, time, true, true).is_empty());
    }
    assert!(autosave.poll(&docs, 0, 2.5, true, true).is_empty());
    assert_eq!(autosave.poll(&docs, 0, 3.5, true, true).len(), 1);
    let mut recovery = Recovery::with_dir(ui.dir.path().to_owned());
    assert!(recovery.sync(&docs, true));
    recovery.shutdown(&docs);
    let found = find_orphans(ui.dir.path(), &|_| false);
    assert_eq!(found.len(), 1);
    let restored = found[0].into_document(7, 1);
    assert!(restored.dirty);
    assert_eq!(restored.excel.unwrap().sheets[0].input((0, 0)), "slut");
    assert_eq!(Document::load(8, &path).unwrap().excel.unwrap().sheets[0].input((0, 0)), "");
    found[0].discard();
    assert_eq!(std::fs::read_dir(ui.dir.path()).unwrap().count(), 1);
}
