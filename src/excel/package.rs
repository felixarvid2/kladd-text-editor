//! XLSX är ett OPC-paket. Utgå från relationerna (bladnamn och
//! sheetN.xml behöver inte ha samma ordning). Byt bara berörda XML-intervall.
use super::{Pos, Result, Sheet, address, number, position};
use crate::i18n::t;
use roxmltree::{Document, Node};
use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::ops::Range;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const BOOK: &str = "xl/workbook.xml";
const RELS: &str = "xl/_rels/workbook.xml.rels";
const TYPES: &str = "[Content_Types].xml";
const NS: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
pub(super) const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const LIMIT: u64 = 256 << 20;
pub(super) type Archive<'a> = ZipArchive<Cursor<&'a [u8]>>;

pub(super) fn blank() -> Result<Vec<u8>> {
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, xml) in [
        (TYPES, r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
<Default Extension="xml" ContentType="application/xml"/>
<Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
<Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#.to_string()),
        ("_rels/.rels", format!(r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="rId1" Type="{OFFICE}/officeDocument" Target="xl/workbook.xml"/></Relationships>"#)),
        (BOOK,format!(r#"<workbook xmlns="{NS}" xmlns:r="{OFFICE}"><sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets><calcPr calcId="0" fullCalcOnLoad="1"/></workbook>"#, t("Blad1"))),
        (RELS,format!(r#"<Relationships xmlns="{PACKAGE}"><Relationship Id="rId1" Type="{OFFICE}/worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#)),
        ("xl/worksheets/sheet1.xml",format!(r#"<worksheet xmlns="{NS}"><sheetData/></worksheet>"#)),
    ] {
        out.start_file(name,SimpleFileOptions::default())?;
        out.write_all(xml.as_bytes())?;
    }
    Ok(out.finish()?.into_inner())
}

pub(super) fn check_size(bytes: &[u8]) -> Result<()> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut left = LIMIT;
    for i in 0..zip.len() {
        left = left.checked_sub(zip.by_index_raw(i)?.size()).ok_or(t("Arbetsboken är för stor."))?;
    }
    Ok(())
}

pub(super) fn read(zip: &mut Archive<'_>, part: &str) -> Result<String> {
    let mut xml = String::new();
    zip.by_name(part)?.take(LIMIT + 1).read_to_string(&mut xml)?;
    if xml.len() as u64 > LIMIT {
        return Err(t("Arbetsboken är för stor.").into());
    }
    Ok(xml)
}

pub(super) fn paths(zip: &mut Archive<'_>, owner: &str, kind: &str) -> Result<BTreeMap<String, String>> {
    let (dir, file) = owner.rsplit_once('/').ok_or(t("Ogiltigt kalkylblad."))?;
    let rels = read(zip, &format!("{dir}/_rels/{file}.rels"))?;
    let rels = Document::parse(&rels)?;
    let mut parts = BTreeMap::new();
    for rel in rels.root_element().children().filter(Node::is_element) {
        if rel.attribute("Type").is_some_and(|s| s.ends_with(kind))
            && rel.attribute("TargetMode") != Some("External")
            && let (Some(id), Some(path)) = (rel.attribute("Id"), rel.attribute("Target"))
        {
            let mut segments: Vec<_> = if path.starts_with('/') { vec![] } else { dir.split('/').collect() };
            for segment in path.split('/') {
                match segment {
                    "" | "." => (),
                    ".." => {
                        segments.pop();
                    }
                    name => segments.push(name),
                }
            }
            parts.insert(id.to_owned(), segments.join("/"));
        }
    }
    Ok(parts)
}

pub(super) fn bounds(range: &str) -> Option<(Pos, Pos)> {
    let (a, b) = range.split_once(':').unwrap_or((range, range));
    Some((position(a)?, position(b)?))
}

pub(super) fn map_parts(
    bytes: &[u8],
    sheets: &mut [Sheet],
    styles: &mut super::styles::Styles,
    editable: bool,
) -> Result<()> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let editable =
        editable && !zip.file_names().any(|n| n.starts_with("_xmlsignatures/") || n.ends_with("vbaProject.bin"));
    if let Some(path) = paths(&mut zip, BOOK, "/theme")?.values().next()
        && let Ok(xml) = read(&mut zip, path)
        && let Some(root) = crate::pptx::xml::parse(xml.as_bytes())
    {
        styles.theme = crate::pptx::model::parse_theme(&root);
    }
    styles.complete_theme();
    if let Some(path) = paths(&mut zip, BOOK, "/styles")?.values().next()
        && let Ok(xml) = read(&mut zip, path)
    {
        styles.read(&xml);
    }
    let parts = paths(&mut zip, BOOK, "/worksheet")?;
    let xml = read(&mut zip, BOOK)?;
    let book = Document::parse(&xml)?;
    let editable = editable && book.root_element().default_namespace() == Some(NS);
    for node in book.descendants().filter(|n| n.has_tag_name((NS, "sheet"))) {
        let Some(sheet) = sheets.iter_mut().find(|s| Some(s.name.as_str()) == node.attribute("name")) else { continue };
        let Some(part) = node.attribute((OFFICE, "id")).and_then(|id| parts.get(id)) else { continue };
        let xml = read(&mut zip, part)?;
        let doc = Document::parse(&xml)?;
        let root = doc.root_element();
        let layout = super::layout::Layout::read(root);
        for &pos in layout.styles.keys() {
            sheet.include(pos);
        }
        for &((r, c), (last, right)) in &layout.merges {
            sheet.include((last, right));
            // Bara det övre vänstra hörnet kan lagra ett värde.
            if c < right {
                sheet.locked.push(((r, c + 1), (r, right)));
            }
            if r < last {
                sheet.locked.push(((r + 1, c), (last, right)));
            }
        }
        sheet.layout = layout;
        sheet.rules = super::conditional::Rule::read(root, &styles.theme);
        sheet.selected = sheet.layout.step((0, 0), 0, 0);
        if let Some(id) = root.children().find(|n| n.has_tag_name("drawing")).and_then(|n| n.attribute((OFFICE, "id")))
        {
            super::charts::load(&mut zip, sheet, part, id);
        }
        if !editable
            || doc.root_element().default_namespace() != Some(NS)
            || doc.root_element().children().any(|n| n.has_tag_name((NS, "sheetProtection")))
        {
            continue;
        }
        for n in doc.descendants().filter(Node::is_element) {
            // Delade formler och matrisformler måste ändras som en enhet.
            if n.has_tag_name((NS, "f")) && n.attribute("t").is_some_and(|s| s != "normal") {
                if let Some(area) = n.attribute("ref").or_else(|| n.parent()?.attribute("r")).and_then(bounds) {
                    sheet.locked.push(area);
                }
            }
        }
        // En tabellrubrik måste stämma med kolumnnamnet i tabellens egen XML.
        if doc.root_element().children().any(|n| n.has_tag_name((NS, "tableParts"))) {
            for table in paths(&mut zip, part, "/table")?.values() {
                let table_xml = read(&mut zip, table)?;
                let table_doc = Document::parse(&table_xml)?;
                let table = table_doc.root_element();
                if table.attribute("headerRowCount") != Some("0")
                    && let Some((start, (_, right))) = table.attribute("ref").and_then(bounds)
                {
                    sheet.locked.push((start, (start.0, right)));
                }
            }
        }
        sheet.part = Some(part.clone());
    }
    Ok(())
}

fn cell(pos: Pos, input: &str, style: Option<&str>) -> Result<String> {
    let addr = address(pos);
    let style = match style {
        Some(id) => format!(r#" s="{}""#, id.parse::<u32>()?),
        None => String::new(),
    };
    let start = format!(r#"<c r="{addr}"{style}"#);
    if input.encode_utf16().count() > 32767
        || input
            .chars()
            .any(|ch| ch < ' ' && !matches!(ch, '\n' | '\r' | '\t') || matches!(ch, '\u{fffe}' | '\u{ffff}'))
    {
        return Err(format!("{addr} – {}", t("Ogiltig eller för lång celltext.")).into());
    }
    let escape = quick_xml::escape::escape;
    Ok(if input.is_empty() {
        format!("{start}/>")
    } else if let Some(f) = input.strip_prefix('=').filter(|s| !s.trim().is_empty()) {
        format!("{start}><f>{}</f></c>", escape(f))
    } else if let Some(n) = number(input) {
        format!("{start}><v>{n}</v></c>")
    } else if input.eq_ignore_ascii_case("true") || input.eq_ignore_ascii_case("false") {
        format!(r#"{start} t="b"><v>{}</v></c>"#, u8::from(input.eq_ignore_ascii_case("true")))
    } else {
        let s = input.strip_prefix('\'').unwrap_or(input);
        // Excel tolkar _xHHHH_ som ett kodat tecken.
        let mut literal = String::new();
        for (i, c) in s.char_indices() {
            if c == '_'
                && s.as_bytes()
                    .get(i..i + 7)
                    .is_some_and(|b| b[1] == b'x' && b[6] == b'_' && b[2..6].iter().all(u8::is_ascii_hexdigit))
            {
                literal.push_str("_x005F_");
            } else {
                literal.push(c);
            }
        }
        format!(
            r#"{start} t="inlineStr"><is><t xml:space="preserve">{}</t></is></c>"#,
            escape(&literal).replace('\r', "&#13;")
        )
    })
}

type Patch = (Range<usize>, String);

fn apply(xml: &str, mut changes: Vec<Patch>) -> Result<String> {
    changes.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::new();
    let mut at = 0;
    for (range, s) in changes {
        out.push_str(xml.get(at..range.start).ok_or(t("Ogiltigt kalkylblad."))?);
        out.push_str(&s);
        at = range.end;
    }
    out.push_str(&xml[at..]);
    Ok(out)
}

// Lägg till barn även i ett självstängande <row/> eller <sheetData/>.
fn append(xml: &str, node: Node<'_, '_>, body: String) -> Result<Patch> {
    let range = node.range();
    let raw = &xml[range.clone()];
    if raw.ends_with("/>") {
        let tag = raw[1..].split([' ', '/', '\t', '\n', '\r']).next().unwrap_or_default();
        Ok((range.end - 2..range.end, format!(">{body}</{tag}>")))
    } else {
        let at = range.start + raw.rfind("</").ok_or(t("Ogiltigt kalkylblad."))?;
        Ok((at..at, body))
    }
}

fn patch_sheet(xml: &str, edits: Option<&BTreeMap<Pos, String>>) -> Result<String> {
    let doc = Document::parse(xml)?;
    let root = doc.root_element();
    let data = root.children().find(|n| n.has_tag_name((NS, "sheetData"))).ok_or(t("Ogiltigt kalkylblad."))?;
    let mut changes = vec![];
    let mut pending = BTreeMap::<u32, BTreeMap<u32, &str>>::new();
    if let Some(edits) = edits.filter(|e| !e.is_empty()) {
        for (&(r, c), v) in edits {
            pending.entry(r).or_default().insert(c, v);
        }
        // dimension och spans är valfria optimeringar som kan ha blivit inaktuella.
        if let Some(dim) = root.children().find(|n| n.has_tag_name((NS, "dimension"))) {
            changes.push((dim.range(), String::new()));
        }
    }
    let new_rows = |rows: BTreeMap<u32, BTreeMap<u32, &str>>| -> Result<String> {
        let mut out = String::new();
        for (r, cols) in rows {
            out.push_str(&format!(r#"<row r="{}">"#, r + 1));
            for (c, v) in cols {
                out.push_str(&cell((r, c), v, None)?);
            }
            out.push_str("</row>");
        }
        Ok(out)
    };
    let mut next_row = 0;
    for row in data.children().filter(|n| n.has_tag_name((NS, "row"))) {
        let r = index(row, next_row, super::ROWS)?;
        next_row = r + 1;
        if pending.first_key_value().is_some_and(|(&first, _)| first < r) {
            let rest = pending.split_off(&r);
            let at = row.range().start;
            changes.push((at..at, new_rows(pending)?));
            pending = rest;
        }
        let mut cols = pending.remove(&r).unwrap_or_default();
        if !cols.is_empty()
            && let Some(a) = row.attribute_node("spans")
        {
            changes.push((a.range(), String::new()));
        }
        let mut next_col = 0;
        for old in row.children().filter(|n| n.has_tag_name((NS, "c"))) {
            let c = match old.attribute("r") {
                Some(addr) => {
                    position(addr).filter(|&(y, x)| y == r && x >= next_col).ok_or(t("Ogiltig celladress."))?.1
                }
                None => next_col,
            };
            next_col = c + 1;
            let at = old.range().start;
            while cols.first_key_value().is_some_and(|(&x, _)| x < c) {
                let (x, v) = cols.pop_first().unwrap();
                changes.push((at..at, cell((r, x), v, None)?));
            }
            if let Some(v) = cols.remove(&c) {
                changes.push((old.range(), cell((r, c), v, old.attribute("s"))?));
            } else if old.children().any(|n| n.has_tag_name((NS, "f"))) {
                // Även andra blad kan bero på en ändrad cell. Lämna aldrig gamla svar.
                if let Some(v) = old.children().find(|n| n.has_tag_name((NS, "v"))) {
                    changes.push((v.range(), String::new()));
                }
                if let Some(a) = old.attribute_node("t") {
                    changes.push((a.range(), String::new()));
                }
            }
        }
        if !cols.is_empty() {
            let mut body = String::new();
            for (c, v) in cols {
                body.push_str(&cell((r, c), v, None)?);
            }
            if let Some(ext) = row.children().find(|n| n.has_tag_name((NS, "extLst"))) {
                let at = ext.range().start;
                changes.push((at..at, body));
            } else {
                changes.push(append(xml, row, body)?);
            }
        }
    }
    if !pending.is_empty() {
        changes.push(append(xml, data, new_rows(pending)?)?);
    }
    apply(xml, changes)
}

fn index(row: Node<'_, '_>, next: u32, limit: u32) -> Result<u32> {
    let Some(s) = row.attribute("r") else {
        return Ok(next);
    };
    s.parse::<u32>()?.checked_sub(1).filter(|&i| i >= next && i < limit).ok_or_else(|| t("Ogiltigt kalkylblad.").into())
}

fn metadata(xml: &str, part: &str) -> Result<String> {
    let doc = Document::parse(xml)?;
    let mut changes = vec![];
    for n in doc.root_element().children().filter(Node::is_element) {
        if part == BOOK && n.has_tag_name((NS, "calcPr")) {
            for (key, value) in [("fullCalcOnLoad", "1"), ("calcId", "0")] {
                if let Some(attr) = n.attribute_node(key) {
                    changes.push((attr.range_value(), value.to_string()));
                } else {
                    let at = n.range().start
                        + 1
                        + xml[n.range()][1..]
                            .find([' ', '\t', '\n', '\r', '/', '>'])
                            .ok_or(t("Ogiltigt kalkylblad."))?;
                    changes.push((at..at, format!(r#" {key}="{value}""#)));
                }
            }
        } else if part == RELS && n.attribute("Type").is_some_and(|s| s.ends_with("/calcChain"))
            || part == TYPES && n.attribute("PartName") == Some("/xl/calcChain.xml")
        {
            changes.push((n.range(), String::new()));
        }
    }
    apply(xml, changes)
}

pub(super) fn save(source: &[u8], sheets: &[Sheet]) -> Result<Vec<u8>> {
    let mut zip = ZipArchive::new(Cursor::new(source))?;
    let parts = paths(&mut zip, BOOK, "/worksheet")?;
    let mut out = ZipWriter::new(Cursor::new(Vec::new()));
    for i in 0..zip.len() {
        let file = zip.by_index(i)?;
        let name = file.name().to_owned();
        if name == "xl/calcChain.xml" {
            continue;
        }
        let worksheet = parts.values().any(|part| part == &name);
        if !worksheet && !matches!(name.as_str(), BOOK | RELS | TYPES) {
            out.raw_copy_file(file)?;
            continue;
        }
        let mut xml = String::new();
        file.take(LIMIT + 1).read_to_string(&mut xml)?;
        if xml.len() as u64 > LIMIT {
            return Err(t("Arbetsboken är för stor.").into());
        }
        let written = if worksheet {
            let edits = sheets.iter().find(|s| s.part.as_ref() == Some(&name)).map(|s| &s.edits);
            patch_sheet(&xml, edits)?
        } else {
            metadata(&xml, &name)?
        };
        out.start_file(name, SimpleFileOptions::default())?;
        out.write_all(written.as_bytes())?;
    }
    Ok(out.finish()?.into_inner())
}
