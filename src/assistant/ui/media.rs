//! Verktygen för arbetsböcker, presentationer, PDF:er och bilder.

use std::path::Path;

use serde_json::{Map, Value};

use super::{KladdApp, n, s};
use crate::app::PdfOrgOp;
use crate::assistant::tools::Answer;

/// Sidnummer från 1 blir index från 0, i ordning och utan dubbletter.
fn pages(args: &Value, count: usize) -> Result<Vec<usize>, String> {
    let list = args["pages"].as_array().filter(|a| !a.is_empty()).ok_or("Ange sidorna i pages.")?;
    let mut out = Vec::new();
    for v in list {
        let page = v.as_u64().and_then(|p| usize::try_from(p).ok()).filter(|p| (1..=count).contains(p));
        out.push(page.ok_or_else(|| format!("{v} är ingen sida. PDF:en har {count} sidor."))? - 1);
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

impl KladdApp {
    pub(super) fn ai_media(&mut self, ctx: &egui::Context, tool: &str, idx: usize, args: &Value) -> Answer {
        if self.docs.get(idx).is_none() {
            return Err("Ingen flik är öppen.".into());
        }
        self.active = idx;
        self.sync_panes();
        ctx.request_repaint();
        let doc = &mut self.docs[idx];
        let sheet = Some(s(args, "sheet")).filter(|x| !x.is_empty());
        let said = match tool {
            "kladd_read_cells" | "kladd_set_cells" => {
                let book = doc.excel.as_deref_mut().ok_or("Fliken är ingen arbetsbok.")?;
                if tool == "kladd_read_cells" {
                    return book.tool_read(sheet, Some(s(args, "range")).filter(|x| !x.is_empty()));
                }
                let said = book.tool_set(sheet, args["cells"].as_object().unwrap_or(&Map::new()))?;
                doc.on_edited();
                said
            }
            "kladd_read_slide" | "kladd_edit_slides" => {
                let tab = doc.pptx.as_deref_mut().ok_or("Fliken är ingen presentation.")?;
                if tool == "kladd_read_slide" {
                    return tab.tool_read(n(args, "slide"));
                }
                let said = tab.tool_edit(args["edits"].as_array().map_or(&[], Vec::as_slice))?;
                doc.on_edited();
                said
            }
            "kladd_insert_image" => return self.ai_image(ctx, idx, Path::new(s(args, "path"))),
            "kladd_pdf" => return self.ai_pdf(ctx, idx, args),
            _ => return Err("Okänt verktyg.".into()),
        };
        Ok(Value::String(said))
    }

    fn ai_image(&mut self, ctx: &egui::Context, idx: usize, path: &Path) -> Answer {
        let doc = &mut self.docs[idx];
        if let Some(tab) = doc.pptx.as_deref_mut() {
            let bytes = std::fs::read(path).map_err(|e| crate::doc::describe_io_error(&e, path))?;
            let name = path.file_name().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            let said = tab.tool_insert_picture(bytes, &name)?;
            doc.on_edited();
            return Ok(Value::String(said));
        }
        if doc.pdfv.is_some() || doc.epub.is_some() || doc.excel.is_some() {
            return Err("En bild går bara att infoga i text, dokument och presentationer.".into());
        }
        let before = doc.text.clone();
        let said = self.ai_said(|a| a.insert_image(ctx, path))?;
        if self.docs[idx].text == before {
            return Err("Bilden infogades inte.".into());
        }
        Ok(Value::String(said))
    }

    fn ai_pdf(&mut self, ctx: &egui::Context, idx: usize, args: &Value) -> Answer {
        let doc = &mut self.docs[idx];
        let id = doc.id;
        let tab = doc.pdfv.as_deref_mut().ok_or("Fliken är ingen PDF.")?;
        let count = tab.view.page_count();
        // Platsen före sidan `to`; utan `to` hamnar det sist.
        let to = n(args, "to").unwrap_or(count + 1);
        if !(1..=count + 1).contains(&to) {
            return Err(format!("to ska vara 1 till {}.", count + 1));
        }
        let path = Path::new(s(args, "path"));
        let op = match s(args, "action") {
            "goto" => {
                let page = pages(args, count)?[0];
                tab.view.go_to_page(page);
                return Ok(Value::String(format!("Visar sida {}.", page + 1)));
            }
            "fields" => return Ok(tab.view.forms.tool_fields()),
            "fill" => {
                let said = tab.view.forms.tool_fill(args["values"].as_object().unwrap_or(&Map::new()))?;
                doc.dirty = tab.unsaved();
                return Ok(Value::String(said));
            }
            "extract" => {
                let list = pages(args, count)?;
                return self.ai_said(|a| a.write_pdf_extract(ctx, id, path, &list)).map(Value::String);
            }
            "insert" => {
                if tab.signature_count() > 0 {
                    return Err("PDF:en är signerad. Att infoga sidor tar bort signaturen, så det får användaren göra själv.".into());
                }
                return self.ai_said(|a| a.insert_pdf_file(ctx, id, path, to - 1)).map(Value::String);
            }
            "rotate" => PdfOrgOp::Rotate { pages: pages(args, count)?, clockwise: args.get("clockwise").and_then(Value::as_bool).unwrap_or(true) },
            "delete" => {
                let list = pages(args, count)?;
                if list.len() == count {
                    return Err("Alla sidor går inte att ta bort.".into());
                }
                PdfOrgOp::Delete(list)
            }
            "move" => PdfOrgOp::Move { pages: pages(args, count)?.into_iter().collect(), before: to - 1 },
            _ => return Err("Okänd action.".into()),
        };
        self.ai_said(|a| a.pdf_organize(ctx, op)).map(Value::String)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn sidnummer() {
        let p = |v| super::pages(&json!({"pages": v}), 5);
        assert_eq!(p(json!([3, 1, 3])).unwrap(), [0, 2]);
        assert!(p(json!([0])).is_err() && p(json!([6])).is_err() && p(json!(["2"])).is_err() && p(json!([])).is_err());
    }
}
