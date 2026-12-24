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

// Diagrammet saknar helt cachade serievärden. En absolut relation och två
// relativa länkar testar att kalkylblad, ritning och diagram kopplas ihop.
fn formatted_workbook() -> Vec<u8> {
    let source = package::blank().unwrap();
    let mut zip = ZipArchive::new(Cursor::new(source)).unwrap();
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    let mut put = |name: &str, data: &str| {
        out.start_file(name, SimpleFileOptions::default()).unwrap();
        out.write_all(data.as_bytes()).unwrap();
    };
    let ns = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = |kind: &str, target: &str| {
        format!(
            r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rel" Type="{ns}/{kind}" Target="{target}"/></Relationships>"#
        )
    };
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).unwrap();
        let mut xml = String::new();
        f.read_to_string(&mut xml).unwrap();
        match f.name(){
            "xl/workbook.xml"=> {
                xml=xml.replace(crate::i18n::t("Blad1"),"Mitt blad");
            }
            "xl/_rels/workbook.xml.rels"=>xml=xml.replace("</Relationships>",&format!(r#"<Relationship Id="s" Type="{ns}/styles" Target="/xl/styles.xml"/><Relationship Id="t" Type="{ns}/theme" Target="theme/theme1.xml"/></Relationships>"#)),
            "xl/worksheets/sheet1.xml"=>xml=xml.replace("<sheetData/>",&format!(r#"
                <cols><col min="1" max="2" width="16"/><col min="3" max="3" hidden="1"/></cols>
                <sheetData>
                <row r="1" ht="30"><c r="A1" s="1" t="inlineStr"><is><t>Intäkter</t></is></c></row>
                <row r="2"><c r="A2" t="inlineStr"><is><t>Maj</t></is></c><c r="B2" s="2"><v>0.45</v></c></row>
                <row r="3"><c r="A3" t="inlineStr"><is><t>Juni</t></is></c><c r="B3" s="2"><v>0.7</v></c></row>
                <row r="4" hidden="1"/></sheetData>
                <mergeCells count="1"><mergeCell ref="A1:B1"/></mergeCells>
                <conditionalFormatting sqref="B2:B3"><cfRule type="cellIs" dxfId="0" priority="1" operator="greaterThan"><formula>0.5</formula></cfRule></conditionalFormatting>
                <drawing xmlns:r="{ns}" r:id="rel"/>"#)),
            _=>()
        }
        put(f.name(), &xml);
    }
    put(
        "xl/theme/theme1.xml",
        r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:themeElements><a:clrScheme name="Test"><a:accent1><a:srgbClr val="124578"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"#,
    );
    put(
        "xl/styles.xml",
        r#"<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
    <fonts count="2"><font/><font><b/><color rgb="FFFFFFFF"/><sz val="16"/></font></fonts>
    <fills count="2"><fill/><fill><patternFill patternType="solid"><fgColor theme="4"/></patternFill></fill></fills>
    <borders count="2"><border/><border><bottom style="medium"><color rgb="FFE44134"/></bottom></border></borders>
    <cellXfs count="3"><xf numFmtId="0"/><xf numFmtId="0" fontId="1" fillId="1" borderId="1"><alignment horizontal="center" wrapText="1"/></xf><xf numFmtId="10"/></cellXfs>
    <dxfs count="1"><dxf><fill><patternFill><bgColor rgb="FFDDFFCC"/></patternFill></fill></dxf></dxfs></styleSheet>"#,
    );
    put("xl/worksheets/_rels/sheet1.xml.rels", &rels("drawing", "../drawings/drawing2.xml"));
    put("xl/drawings/_rels/drawing2.xml.rels", &rels("chart", "../charts/plot.xml"));
    put(
        "xl/drawings/drawing2.xml",
        &format!(
            r#"<x:wsDr xmlns:x="http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing" xmlns:r="{ns}" xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart">
        <x:twoCellAnchor><x:from><x:col>3</x:col><x:colOff>9525</x:colOff><x:row>1</x:row></x:from>
        <x:to><x:col>9</x:col><x:row>14</x:row></x:to><x:graphicFrame><c:chart r:id="rel"/></x:graphicFrame></x:twoCellAnchor></x:wsDr>"#
        ),
    );
    put(
        "xl/charts/plot.xml",
        r#"<chartSpace xmlns="http://schemas.openxmlformats.org/drawingml/2006/chart">
        <chart><plotArea><barChart><barDir val="col"/><grouping val="clustered"/><ser><idx val="0"/><order val="0"/>
        <cat><strRef><f>'Mitt blad'!$A$2:$A$3</f></strRef></cat><val><numRef><f>'Mitt blad'!$B$2:$B$3</f></numRef></val>
        </ser></barChart></plotArea></chart></chartSpace>"#,
    );
    out.finish().unwrap().into_inner()
}

#[test]
fn excel_formats_layout_and_protection() {
    let bytes = formatted_workbook();
    for ext in ["xlsx", "xlsm"] {
        let mut book = Workbook::open(bytes.clone(), ext).unwrap();
        let sheet = &book.sheets[0];
        let f = book.styles.at(sheet, (0, 0), false);
        assert!(f.bold && f.wrap);
        assert_eq!(f.fill, Some(egui::Color32::from_rgb(0x12, 0x45, 0x78)));
        assert_eq!(f.ink, Some(egui::Color32::WHITE));
        assert_eq!(f.horizontal, Some(egui::Align::Center));
        assert_eq!(f.borders[3].unwrap().width, 2.);
        assert_eq!(sheet.layout.offset((1, 3)), egui::vec2(224., 40.));
        assert_eq!(sheet.layout.step((0, 0), 0, 1), (0, 3));
        assert_eq!(sheet.layout.step((2, 0), 1, 0), (4, 0));
        assert_eq!(sheet.layout.merged((0, 1)).0, (0, 0));
        assert_eq!(sheet.layout.cols.visible(100., 310., 10), vec![0, 1, 3, 4]);
        let percent = book.styles.at(sheet, (1, 1), false);
        assert_eq!(percent.text(sheet, (1, 1), false, false), "45,00%");
        assert_eq!(sheet.input((1, 1)), "0.45");
        assert_eq!(percent.fill, None);
        assert!(book.styles.at(sheet, (2, 1), false).fill.is_some());
        assert_eq!(sheet.charts.len(), 1);
        assert_eq!(book.writable(), ext == "xlsx");
        if ext == "xlsx" {
            assert_eq!(book.bytes().unwrap(), bytes);
            book.sheets[0].selected = (1, 1);
            book.edit("0,8".into());
            let reopened = Workbook::open(book.bytes().unwrap(), "xlsx").unwrap();
            let sheet = &reopened.sheets[0];
            let f = reopened.styles.at(sheet, (1, 1), false);
            assert!(f.fill.is_some());
            assert_eq!(f.text(sheet, (1, 1), false, false), "80,00%");
            assert_eq!(sheet.charts.len(), 1);
        }
    }
}

#[test]
fn excel_chart_tracks_cell_edits() {
    let mut book = Workbook::open(formatted_workbook(), "xlsx").unwrap();
    let chart = &book.sheets[0].charts[0];
    assert_eq!(chart.rect.min, egui::pos2(225., 40.));
    assert_eq!(chart.rect.size(), egui::vec2(383., 240.));
    let render = |book: &Workbook| {
        let scene = book.sheets[0].charts[0].scene(&book.sheets, &book.styles).unwrap();
        let pixels = crate::pptx::raster::render(&scene, 383, 240).unwrap();
        assert!(pixels.data().chunks_exact(4).filter(|p| p[..3] == [0x12, 0x45, 0x78]).count() > 100);
        pixels.data().to_vec()
    };
    let before = render(&book);
    book.sheets[0].selected = (1, 1);
    book.edit("0,14".into());
    assert_ne!(before, render(&book));
    book.undo(false);
    assert_eq!(before, render(&book));
}

#[test]
fn excel_grid_paints_and_toggles_chart() {
    let mut ui = crate::app::ui_tests::Ui::new();
    let file = ui.dir.write("Diagramtest.xlsx", formatted_workbook());
    ui.open(&file);
    let chart_visible = |ui: &crate::app::ui_tests::Ui| {
        ui.h.output()
            .shapes
            .iter()
            .any(|s| matches!(&s.shape,egui::Shape::Mesh(mesh) if mesh.calc_bounds().size()==egui::vec2(383.,240.)))
    };
    assert!(chart_visible(&ui));
    assert!(
        ui.h.output().shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(txt) if txt.galley.text()=="45,00%"))
    );
    ui.click("Diagram");
    assert!(!chart_visible(&ui));
    assert!(!ui.app().docs[0].dirty);
}

#[test]
fn excel_color_scale_and_data_bar_follow_edits() {
    let mut book = Workbook::open(formatted_workbook(), "xlsx").unwrap();
    let xml = roxmltree::Document::parse(
        r#"<worksheet>
       <conditionalFormatting sqref="B2:B1048576"><cfRule type="colorScale">
         <colorScale><cfvo type="min"/><cfvo type="percentile" val="50"/><cfvo type="max"/>
         <color rgb="FFFF0000"/><color rgb="FFFFFF00"/><color rgb="FF00FF00"/></colorScale>
       </cfRule></conditionalFormatting>
       <conditionalFormatting sqref="C2:C100"><cfRule type="dataBar">
         <dataBar><cfvo type="min"/><cfvo type="max"/><color theme="4"/></dataBar>
       </cfRule></conditionalFormatting></worksheet>"#,
    )
    .unwrap();
    book.sheets[0].rules = conditional::Rule::read(xml.root_element(), &book.styles.theme);
    let at = |book: &Workbook, p| book.styles.at(&book.sheets[0], p, book.revision != 0);
    assert_eq!(at(&book, (1, 1)).fill, Some(egui::Color32::RED));
    assert_eq!(at(&book, (2, 1)).fill, Some(egui::Color32::GREEN));
    book.sheets[0].selected = (3, 1);
    book.edit("1".into());
    assert_eq!(at(&book, (2, 1)).fill, Some(egui::Color32::YELLOW));
    book.undo(false);
    assert_eq!(at(&book, (2, 1)).fill, Some(egui::Color32::GREEN));
    book.sheets[0].selected = (1, 2);
    book.edit("10".into());
    assert_eq!(at(&book, (1, 2)).bar.unwrap().1, 1.);
    book.sheets[0].selected = (2, 2);
    book.edit("40".into());
    assert_eq!(at(&book, (1, 2)).bar.unwrap().1, 0.25);
}

#[test]
fn excel_number_separators_and_date_systems() {
    use crate::pptx::chart_fmt::format_cell;
    let code = r#"#,##0.00 "kr.""#;
    assert_eq!(format_cell(1234.5, code, true, false), "1\u{a0}234,50 kr.");
    assert_eq!(format_cell(1234.5, code, false, false), "1,234.50 kr.");
    assert_eq!(format_cell(0., "yyyy.mm.dd", true, true), "1904.01.01");
    assert_eq!(format_cell(1462., "yyyy.mm.dd", false, false), "1904.01.01");
}

#[test]
fn excel_search_uses_unsaved_cells_and_locations() {
    use crate::document_text::Location;
    let mut book = Workbook::open(example(), "xlsx").unwrap();
    book.sheets[0].selected = (1, 1);
    book.edit("Osparat".into());
    let parts = book.search_parts();
    assert_eq!(parts.len(), 2);
    let Location::Sheet(name, cells) = &parts[0].location else { panic!() };
    assert_eq!(name, "År & pris");
    assert_eq!(cells.len(), 2);
    assert_eq!(parts[0].text, "B2\tOsparat\nD2\tHej\n");
    let (offset, row, col) = cells[1];
    assert_eq!(&parts[0].text[offset..], "D2\tHej\n");
    book.restore_location((name.clone(), row, col));
    assert_eq!(book.location(), (name.clone(), 1, 3));
}

fn karta(v: serde_json::Value) -> serde_json::Map<String, serde_json::Value> {
    v.as_object().unwrap().clone()
}

#[test]
fn excel_verktyg_laser_celler() {
    let book = Workbook::open(example(), "xlsx").unwrap();
    let all = book.tool_read(None, None).unwrap();
    assert_eq!(all["sheet"], "År & pris");
    assert_eq!(all["sheets"][1], "Blad1");
    assert_eq!(all["cells"]["B2"], "99");
    assert_eq!(all["cells"]["D2"], "Hej");
    assert_eq!(all["editable"], true);
    let other = book.tool_read(Some("blad1"), Some("C1:A3")).unwrap();
    assert_eq!(other["cells"]["B2"], "=2+3");
    assert_eq!(other["values"]["B2"], "5");
    assert_eq!(other["editable"], false);
    let part = book.tool_read(None, Some("C1:D3")).unwrap();
    assert!(part["cells"].get("B2").is_none() && part["cells"]["D2"] == "Hej");
    let err = book.tool_read(Some("Nej"), None).unwrap_err();
    assert!(err.contains("Blad1") && err.contains("År & pris"));
    assert!(book.tool_read(None, Some("A1:??")).is_err());
}

#[test]
fn excel_verktyg_skriver_ett_ångrasteg() {
    let mut book = Workbook::blank().unwrap();
    let msg = book.tool_set(None, &karta(serde_json::json!({"A1": "Namn", "B1": 2.5, "C1": true, "A2": 3, "B2": "=B1*2"}))).unwrap();
    assert!(msg.starts_with("Ändrade 5 celler"));
    assert_eq!(book.sheets[0].input((0, 1)), "2.5");
    assert_eq!(book.sheets[0].input((0, 2)), "TRUE");
    assert_eq!(book.sheets[0].input((1, 0)), "3");
    assert!(book.dirty());
    book.undo(false);
    assert!(!book.dirty());
    assert_eq!(book.sheets[0].input((0, 0)), "");
    book.undo(true);
    assert!(book.dirty());
    assert_eq!(book.sheets[0].input((1, 1)), "=B1*2");
    assert_eq!(book.sheets[0].input((0, 0)), "Namn");
    // Tom sträng och null tömmer.
    book.tool_set(None, &karta(serde_json::json!({"A1": null, "A2": ""}))).unwrap();
    assert_eq!(book.sheets[0].input((0, 0)), "");
    book.undo(false);
    assert_eq!(book.sheets[0].input((0, 0)), "Namn");
    assert_eq!(book.sheets[0].input((1, 0)), "3");
}

#[test]
fn excel_verktyg_ogiltigt_ändrar_inget() {
    let mut book = Workbook::open(example(), "xlsx").unwrap();
    let before = book.bytes().unwrap();
    for cells in [
        serde_json::json!({"A1": "x", "ZZZZ9": "y"}),
        serde_json::json!({"A1": "x", "B1": [1]}),
        serde_json::json!({"A1": "x", "B7": "y"}),
        serde_json::json!({"A1": "x", "B1": "a".repeat(40_000)}),
        serde_json::json!({}),
    ] {
        assert!(book.tool_set(None, &karta(cells)).is_err());
        assert!(!book.dirty() && book.undo.is_empty());
    }
    assert!(book.tool_set(Some("Blad1"), &karta(serde_json::json!({"A1": "x"}))).is_err());
    assert!(book.tool_set(Some("Saknas"), &karta(serde_json::json!({"A1": "x"}))).is_err());
    let many: serde_json::Map<_, _> = (1..=2001).map(|i| (format!("A{i}"), "x".into())).collect();
    assert!(book.tool_set(None, &many).is_err());
    assert_eq!(book.bytes().unwrap(), before);
}

#[test]
fn excel_verktyg_sparas_och_laddas_om() {
    let mut book = Workbook::open(example(), "xlsx").unwrap();
    book.tool_set(Some("År & pris"), &karta(serde_json::json!({"E5": "Ny", "B2": 100}))).unwrap();
    assert_eq!(book.location().0, "År & pris");
    let again = Workbook::open(book.bytes().unwrap(), "xlsx").unwrap();
    assert_eq!(again.sheets[0].input((4, 4)), "Ny");
    assert_eq!(again.sheets[0].input((1, 1)), "100");
}
