//! Prov för assistentens verktyg: läsa, ändra flera saker som ett ångra-steg, allt-eller-inget och
//! sparning.

use serde_json::{Value, json};

use super::edit_tests::validate;
use super::new_deck::{build, Variant};
use super::view::PptxTab;
use super::Deck;

fn tab() -> PptxTab {
    let bytes = build(Variant::Kladd);
    PptxTab::with_source(Deck::open(&bytes).unwrap(), bytes)
}

fn edits(v: Value) -> Vec<Value> {
    v.as_array().unwrap().clone()
}

fn text_of(tab: &mut PptxTab, slide: usize, id: u64) -> String {
    let r = tab.tool_read(Some(slide)).unwrap();
    let s = r["shapes"].as_array().unwrap().iter().find(|s| s["id"] == id).unwrap().clone();
    s["text"].as_str().unwrap().to_owned()
}

#[test]
fn verktyg_laser_bilden() {
    let mut t = tab();
    let r = t.tool_read(None).unwrap();
    assert_eq!(r["slide"], 1);
    assert_eq!(r["slides"], 1);
    assert_eq!(r["size"], json!([960.0, 540.0]));
    assert_eq!(r["hidden"], false);
    assert_eq!(r["layouts"].as_array().unwrap().len(), 7);
    assert_eq!(r["layouts"][0]["layout"], 1);
    let shapes = r["shapes"].as_array().unwrap();
    assert!(shapes.iter().any(|s| s["placeholder"] == "ctrTitle" && s["editable_text"] == true && s["text"] == ""));
    assert!(t.tool_read(Some(2)).unwrap_err().contains("Bild 2 finns inte"));
    assert!(t.tool_read(Some(0)).is_err());
}

#[test]
fn verktyg_flera_andringar_ar_ett_angrasteg() {
    let mut t = tab();
    let msg = t
        .tool_edit(&edits(json!([
            {"op": "new_slide", "slide": 1},
            {"op": "set_notes", "slide": 2, "text": "Anteckning"},
            {"op": "add_text", "slide": 2, "text": "Hej\nvärlden", "x": 50, "y": 60, "width": 300, "height": 40},
            {"op": "hide_slide", "slide": 1},
            {"op": "move_slide", "slide": 2, "to": 1},
        ])))
        .unwrap();
    assert!(msg.starts_with("Gjorde 5 ändringar."), "{msg}");
    assert!(msg.contains("Ny bild 2 med former: 2 (title)"), "{msg}");
    assert!(msg.contains("Textruta med id"), "{msg}");
    assert!(msg.ends_with("Bild 1 visas."), "{msg}");
    assert!(t.editing() && t.unsaved());
    assert_eq!(t.count(), 2);
    // Den nya bilden är nu först; ursprungsbilden är dold.
    let first = t.tool_read(Some(1)).unwrap();
    assert_eq!(first["notes"], "Anteckning");
    assert_eq!(first["hidden"], false);
    let tb = first["shapes"].as_array().unwrap().iter().find(|s| s["text"] == "Hej\nvärlden").unwrap().clone();
    assert_eq!((tb["x"].as_f64(), tb["y"].as_f64(), tb["width"].as_f64(), tb["height"].as_f64()), (Some(50.0), Some(60.0), Some(300.0), Some(40.0)));
    assert_eq!(t.tool_read(Some(2)).unwrap()["hidden"], true);
    // Ett enda ångra-steg tar bort allt.
    t.undo(false);
    assert_eq!(t.count(), 1);
    assert!(!t.unsaved());
    assert_eq!(t.tool_read(Some(1)).unwrap()["hidden"], false);
    t.undo(true);
    assert_eq!(t.count(), 2);
    assert!(t.unsaved());
}

#[test]
fn verktyg_senare_andringar_ser_tidigare() {
    let mut t = tab();
    let r = t.tool_read(None).unwrap();
    let title = r["shapes"].as_array().unwrap().iter().find(|s| s["placeholder"] == "ctrTitle").unwrap()["id"].as_u64().unwrap();
    t.tool_edit(&edits(json!([
        {"op": "new_slide", "slide": 1, "layout": 2},
        {"op": "set_text", "slide": 2, "shape": 2, "text": "Rubrik\nandra stycket"},
        {"op": "set_text", "slide": 1, "shape": title, "text": "Titel"},
        {"op": "move_shape", "slide": 1, "shape": title, "x": 10, "y": 20.5},
    ])))
    .unwrap();
    assert_eq!(text_of(&mut t, 2, 2), "Rubrik\nandra stycket");
    assert_eq!(text_of(&mut t, 1, title), "Titel");
    let r = t.tool_read(Some(1)).unwrap();
    let s = r["shapes"].as_array().unwrap().iter().find(|s| s["id"] == title).unwrap().clone();
    assert_eq!((s["x"].as_f64(), s["y"].as_f64()), (Some(10.0), Some(20.5)));
    assert_eq!(t.current, 0);
    // Ta bort formen och bilden.
    t.tool_edit(&edits(json!([{"op": "delete_shape", "slide": 1, "shape": title}, {"op": "delete_slide", "slide": 2}]))).unwrap();
    assert_eq!(t.count(), 1);
    assert!(t.tool_read(None).unwrap()["shapes"].as_array().unwrap().iter().all(|s| s["id"] != title));
}

#[test]
fn verktyg_fel_ar_allt_eller_inget() {
    let mut t = tab();
    t.tool_edit(&edits(json!([{"op": "add_text", "slide": 1, "text": "Först"}]))).unwrap();
    t.undo(false);
    // Gör-om-listan ska överleva ett misslyckat anrop.
    let before = t.tool_read(None).unwrap();
    let rev = t.edit.session.rev();
    for bad in [
        json!([{"op": "new_slide", "slide": 1}, {"op": "set_text", "slide": 2, "shape": 99, "text": "x"}]),
        json!([{"op": "new_slide", "slide": 1}, {"op": "ta_bort", "slide": 1}]),
        json!([{"op": "new_slide", "slide": 1}, {"op": "hide_slide", "slide": 1, "dold": true}]),
        json!([{"op": "add_text", "slide": 1, "text": "x"}, {"op": "move_slide", "slide": 1, "to": 5}]),
        json!([{"op": "add_text", "slide": 1, "text": "x", "width": -3}]),
        json!([{"op": "add_text", "slide": 1, "text": 5}]),
        json!([{"op": "delete_slide", "slide": 1}]),
        json!([5]),
        json!([{"op": "new_slide", "slide": 7}]),
    ] {
        let err = t.tool_edit(&edits(bad)).unwrap_err();
        assert!(err.starts_with("Ändring "), "{err}");
        assert!(err.contains("Ingen ändring gjordes"), "{err}");
        assert_eq!(t.count(), 1);
        assert_eq!(t.tool_read(None).unwrap(), before);
        assert_eq!(t.edit.session.rev(), rev);
        assert!(!t.unsaved());
        assert!(t.edit.session.can_redo(), "gör-om-listan bevaras");
        assert!(t.poll_edit().is_empty(), "inga notiser");
    }
    assert!(t.tool_edit(&[]).is_err());
    assert!(t.tool_edit(&vec![json!({"op": "hide_slide", "slide": 1}); 101]).is_err());
    let err = t.tool_edit(&edits(json!([{"op": "hide_slide", "slide": 1}, {"op": "set_text", "slide": 1, "shape": 99, "text": "x"}]))).unwrap_err();
    assert!(err.starts_with("Ändring 2:") && err.contains("Former:"), "{err}");
}

#[test]
fn verktyg_sparas_och_oppnas_igen() {
    let mut t = tab();
    t.tool_edit(&edits(json!([
        {"op": "new_slide", "slide": 1},
        {"op": "set_text", "slide": 2, "shape": 2, "text": "Sparad rubrik"},
        {"op": "duplicate_slide", "slide": 2},
        {"op": "set_notes", "slide": 3, "text": "Not"},
    ])))
    .unwrap();
    let png = {
        let img = image::RgbaImage::from_pixel(8, 8, image::Rgba([1, 2, 3, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    };
    t.go_to(0);
    assert!(t.tool_insert_picture(b"inte en bild".to_vec(), "x").is_err());
    assert!(t.poll_edit().is_empty());
    let msg = t.tool_insert_picture(png, "Prov").unwrap();
    assert!(msg.starts_with("Infogade bilden på bild 1 med id"), "{msg}");
    let bytes = t.save_bytes("pptx", "pptx").unwrap();
    let errs = validate(&bytes);
    assert!(errs.is_empty(), "{errs:#?}");
    let mut again = PptxTab::with_source(Deck::open(&bytes).unwrap(), bytes);
    assert_eq!(again.count(), 3);
    assert_eq!(text_of(&mut again, 2, 2), "Sparad rubrik");
    assert_eq!(text_of(&mut again, 3, 2), "Sparad rubrik");
    assert_eq!(again.tool_read(Some(3)).unwrap()["notes"], "Not");
    let r = again.tool_read(Some(1)).unwrap();
    assert!(r["shapes"].as_array().unwrap().iter().any(|s| s["kind"] == "picture"));
}
