//! Skriver en [`Doc`] som ett .docx i minnet. Resultatet läses sedan av Kladds vanliga docx-läsare,
//! så paketet behöver bara vara giltig WordprocessingML (det sparas aldrig som det är: *Spara*
//! skriver ett nytt .docx från dokumentläget).

use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use super::model::*;

const W_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;
const REL_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// Delar som byggs upp medan dokumentet skrivs (relationer, bilder, sidhuvuden).
struct Pkg {
    /// (rId, typ, mål, extern)
    rels: Vec<(String, &'static str, String, bool)>,
    /// (sökväg i paketet, innehåll)
    parts: Vec<(String, Vec<u8>)>,
    /// (sökväg, innehållstyp) för `Override`.
    overrides: Vec<(String, &'static str)>,
    images: usize,
    headers: usize,
    footers: usize,
    /// Löpnummer för `wp:docPr`.
    drawing_id: u32,
    /// Fotnoter (id i filen per index i `Doc::notes`).
    note_ids: Vec<u32>,
}

impl Pkg {
    fn rel(&mut self, kind: &'static str, target: String, external: bool) -> String {
        let id = format!("rId{}", self.rels.len() + 10);
        self.rels.push((id.clone(), kind, target, external));
        id
    }
}

/// Gör om dokumentet till .docx-byte.
pub fn write(doc: &Doc) -> Result<Vec<u8>, String> {
    let mut pkg = Pkg { rels: Vec::new(), parts: Vec::new(), overrides: Vec::new(), images: 0, headers: 0, footers: 0, drawing_id: 1, note_ids: Vec::new() };
    // Fotnoter och slutnoter numreras var för sig från 1 (0 och -1 är avskiljare i Word, 1 här är första riktiga).
    let (mut f, mut e) = (1u32, 1u32);
    for n in &doc.notes {
        if n.endnote {
            pkg.note_ids.push(e);
            e += 1;
        } else {
            pkg.note_ids.push(f);
            f += 1;
        }
    }

    let mut body = String::new();
    blocks(&doc.body, doc, &mut pkg, &mut body, true);
    sect_pr(&doc.last_section, doc, &mut pkg, &mut body);
    let document = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document {W_NS}><w:body>{body}</w:body></w:document>"#);

    // Fotnoter och slutnoter.
    let mut foot = String::new();
    let mut end = String::new();
    for (i, n) in doc.notes.iter().enumerate() {
        let (tag, style) = if n.endnote { ("endnote", "EndnoteReference") } else { ("footnote", "FootnoteReference") };
        let out = if n.endnote { &mut end } else { &mut foot };
        let _ = write!(out, r#"<w:{tag} w:id="{}">"#, pkg.note_ids[i]);
        let mut inner = String::new();
        let mut blocks_v = n.blocks.clone();
        if blocks_v.is_empty() {
            blocks_v.push(Block::Para(Para::default()));
        }
        // Referensmärket först i första stycket, som Word skriver.
        if let Some(Block::Para(p)) = blocks_v.first_mut() {
            p.content.insert(0, Inline::Text(String::new(), RunProps::default()));
        }
        let mut first = true;
        for b in &blocks_v {
            if let (true, Block::Para(p)) = (first, b) {
                first = false;
                let mark = if n.endnote { "endnoteRef" } else { "footnoteRef" };
                para_with_prefix(p, doc, &mut pkg, &mut inner, &format!(r#"<w:r><w:rPr><w:rStyle w:val="{style}"/></w:rPr><w:{mark}/></w:r>"#));
            } else {
                blocks(std::slice::from_ref(b), doc, &mut pkg, &mut inner, false);
            }
        }
        out.push_str(&inner);
        let _ = write!(out, "</w:{tag}>");
    }
    let sep = |tag: &str| format!(r#"<w:{tag} w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:{tag}><w:{tag} w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:{tag}>"#);
    if !foot.is_empty() {
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:footnotes {W_NS}>{}{foot}</w:footnotes>"#, sep("footnote"));
        pkg.parts.push(("word/footnotes.xml".into(), xml.into_bytes()));
        pkg.overrides.push(("/word/footnotes.xml".into(), "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml"));
        pkg.rel("footnotes", "footnotes.xml".into(), false);
    }
    if !end.is_empty() {
        let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:endnotes {W_NS}>{}{end}</w:endnotes>"#, sep("endnote"));
        pkg.parts.push(("word/endnotes.xml".into(), xml.into_bytes()));
        pkg.overrides.push(("/word/endnotes.xml".into(), "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml"));
        pkg.rel("endnotes", "endnotes.xml".into(), false);
    }

    pkg.rel("styles", "styles.xml".into(), false);
    if !doc.lists.is_empty() {
        pkg.parts.push(("word/numbering.xml".into(), numbering(&doc.lists).into_bytes()));
        pkg.overrides.push(("/word/numbering.xml".into(), "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml"));
        pkg.rel("numbering", "numbering.xml".into(), false);
    }

    let mut rels = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#);
    for (id, kind, target, external) in &pkg.rels {
        let mode = if *external { r#" TargetMode="External""# } else { "" };
        let _ = write!(rels, r#"<Relationship Id="{id}" Type="{REL_NS}/{kind}" Target="{}"{mode}/>"#, attr(target));
    }
    rels.push_str("</Relationships>");

    let mut types = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Default Extension="jpeg" ContentType="image/jpeg"/><Default Extension="gif" ContentType="image/gif"/><Default Extension="bmp" ContentType="image/bmp"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/>"#);
    for (p, t) in &pkg.overrides {
        let _ = write!(types, r#"<Override PartName="{p}" ContentType="{t}"/>"#);
    }
    types.push_str("</Types>");

    let mut core = String::from(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">"#);
    if let Some(t) = &doc.title {
        let _ = write!(core, "<dc:title>{}</dc:title>", text(t));
    }
    if let Some(a) = &doc.author {
        let _ = write!(core, "<dc:creator>{}</dc:creator>", text(a));
    }
    core.push_str("</cp:coreProperties>");

    let mut parts: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".into(), types.into_bytes()),
        ("_rels/.rels".into(), br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/></Relationships>"#.to_vec()),
        ("docProps/core.xml".into(), core.into_bytes()),
        ("word/document.xml".into(), document.into_bytes()),
        ("word/_rels/document.xml.rels".into(), rels.into_bytes()),
        ("word/styles.xml".into(), styles(doc).into_bytes()),
    ];
    parts.append(&mut pkg.parts);
    zip(parts)
}

fn zip(parts: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let mut buf = Cursor::new(Vec::new());
    {
        let mut z = zip::ZipWriter::new(&mut buf);
        let deflate = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated).compression_level(Some(1));
        let stored = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in parts {
            let opts = if name.starts_with("word/media/") { stored } else { deflate };
            z.start_file(name, opts).map_err(|e| e.to_string())?;
            z.write_all(&bytes).map_err(|e| e.to_string())?;
        }
        z.finish().map_err(|e| e.to_string())?;
    }
    Ok(buf.into_inner())
}

// ------------------------------------------------------------------ format

fn styles(doc: &Doc) -> String {
    let mut s = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles {W_NS}><w:docDefaults><w:rPrDefault><w:rPr>"#);
    if let Some(f) = &doc.default_font {
        let f = attr(f);
        let _ = write!(s, r#"<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}" w:eastAsia="{f}"/>"#);
    }
    let sz = doc.default_size.unwrap_or(24);
    let _ = write!(s, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/><w:lang w:val="sv-SE"/></w:rPr></w:rPrDefault><w:pPrDefault><w:pPr/></w:pPrDefault></w:docDefaults>"#);
    s.push_str(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:qFormat/></w:style><w:style w:type="character" w:default="1" w:styleId="DefaultParagraphFont"><w:name w:val="Default Paragraph Font"/></w:style>"#);
    for n in 1..=9u8 {
        let size = match n {
            1 => 32,
            2 => 28,
            3 => 26,
            _ => 24,
        };
        let _ = write!(s, r#"<w:style w:type="paragraph" w:styleId="Heading{n}"><w:name w:val="heading {n}"/><w:basedOn w:val="Normal"/><w:next w:val="Normal"/><w:qFormat/><w:pPr><w:keepNext/><w:spacing w:before="240" w:after="60"/><w:outlineLvl w:val="{}"/></w:pPr><w:rPr><w:b/><w:bCs/><w:sz w:val="{size}"/><w:szCs w:val="{size}"/></w:rPr></w:style>"#, n - 1);
    }
    s.push_str(r#"<w:style w:type="character" w:styleId="FootnoteReference"><w:name w:val="footnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style><w:style w:type="character" w:styleId="EndnoteReference"><w:name w:val="endnote reference"/><w:rPr><w:vertAlign w:val="superscript"/></w:rPr></w:style><w:style w:type="paragraph" w:styleId="FootnoteText"><w:name w:val="footnote text"/><w:basedOn w:val="Normal"/><w:rPr><w:sz w:val="20"/><w:szCs w:val="20"/></w:rPr></w:style><w:style w:type="character" w:styleId="Hyperlink"><w:name w:val="Hyperlink"/><w:rPr><w:color w:val="0563C1"/><w:u w:val="single"/></w:rPr></w:style></w:styles>"#);
    s
}

fn numbering(lists: &[ListDef]) -> String {
    let mut s = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:numbering {W_NS}>"#);
    for (i, l) in lists.iter().enumerate() {
        let _ = write!(s, r#"<w:abstractNum w:abstractNumId="{i}"><w:multiLevelType w:val="hybridMultilevel"/>"#);
        for lvl in 0..9usize {
            let def = l.levels.get(lvl).cloned().unwrap_or_else(|| ListLevel {
                kind: NumKind::Bullet,
                text: "•".into(),
                start: 1,
                indent: 720 * (lvl as i32 + 1),
                hanging: 360,
            });
            let fmt = match def.kind {
                NumKind::Bullet => "bullet",
                NumKind::Decimal => "decimal",
                NumKind::LowerLetter => "lowerLetter",
                NumKind::UpperLetter => "upperLetter",
                NumKind::LowerRoman => "lowerRoman",
                NumKind::UpperRoman => "upperRoman",
            };
            let _ = write!(
                s,
                r#"<w:lvl w:ilvl="{lvl}"><w:start w:val="{}"/><w:numFmt w:val="{fmt}"/><w:lvlText w:val="{}"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="{}" w:hanging="{}"/></w:pPr></w:lvl>"#,
                def.start.max(0),
                attr(&def.text),
                def.indent,
                def.hanging.max(0)
            );
        }
        s.push_str("</w:abstractNum>");
    }
    for i in 0..lists.len() {
        let _ = write!(s, r#"<w:num w:numId="{}"><w:abstractNumId w:val="{i}"/></w:num>"#, i + 1);
    }
    s.push_str("</w:numbering>");
    s
}

fn blocks(bs: &[Block], doc: &Doc, pkg: &mut Pkg, out: &mut String, in_body: bool) {
    for (i, b) in bs.iter().enumerate() {
        match b {
            Block::Para(p) => para_with_prefix(p, doc, pkg, out, ""),
            Block::Table(t) => {
                table(t, doc, pkg, out);
                // Två tabeller i rad blir annars en enda i Word, och sidhuvuden, noter och celler ska
                // sluta med ett stycke. Annars behövs inget tomt stycke efter tabellen.
                if matches!(bs.get(i + 1), None | Some(Block::Table(_))) {
                    out.push_str("<w:p/>");
                }
            }
            Block::Section(s) => {
                if in_body {
                    out.push_str("<w:p><w:pPr>");
                    sect_pr(s, doc, pkg, out);
                    out.push_str("</w:pPr></w:p>");
                }
            }
        }
    }
}

fn para_with_prefix(p: &Para, doc: &Doc, pkg: &mut Pkg, out: &mut String, prefix: &str) {
    out.push_str("<w:p>");
    ppr(&p.props, doc, out);
    out.push_str(prefix);
    inlines(&p.content, doc, pkg, out);
    out.push_str("</w:p>");
}

fn ppr(pp: &ParaProps, doc: &Doc, out: &mut String) {
    let mut s = String::new();
    if let Some(h) = pp.heading.filter(|h| (1..=9).contains(h)) {
        let _ = write!(s, r#"<w:pStyle w:val="Heading{h}"/>"#);
    }
    if pp.keep_next {
        s.push_str("<w:keepNext/>");
    }
    if pp.keep_lines {
        s.push_str("<w:keepLines/>");
    }
    if pp.page_break_before {
        s.push_str("<w:pageBreakBefore/>");
    }
    if let Some((l, lvl)) = pp.list.filter(|(l, _)| *l < doc.lists.len()) {
        let _ = write!(s, r#"<w:numPr><w:ilvl w:val="{}"/><w:numId w:val="{}"/></w:numPr>"#, lvl.min(8), l + 1);
    }
    if let Some(b) = pp.border {
        let side = border_xml(&b);
        let _ = write!(s, "<w:pBdr><w:top {side}/><w:left {side}/><w:bottom {side}/><w:right {side}/></w:pBdr>");
    }
    if let Some(c) = pp.shading {
        let _ = write!(s, r#"<w:shd w:val="clear" w:color="auto" w:fill="{}"/>"#, hex(c));
    }
    if !pp.tabs.is_empty() {
        s.push_str("<w:tabs>");
        for t in &pp.tabs {
            let kind = match t.kind {
                TabKind::Left => "left",
                TabKind::Center => "center",
                TabKind::Right => "right",
                TabKind::Decimal => "decimal",
            };
            let leader = match t.leader {
                TabLeader::None => "",
                TabLeader::Dot => r#" w:leader="dot""#,
                TabLeader::Hyphen => r#" w:leader="hyphen""#,
                TabLeader::Underscore => r#" w:leader="underscore""#,
            };
            let _ = write!(s, r#"<w:tab w:val="{kind}" w:pos="{}"{leader}/>"#, t.pos);
        }
        s.push_str("</w:tabs>");
    }
    if pp.space_before.is_some() || pp.space_after.is_some() || pp.line.is_some() {
        s.push_str("<w:spacing");
        if let Some(b) = pp.space_before {
            let _ = write!(s, r#" w:before="{b}""#);
        }
        if let Some(a) = pp.space_after {
            let _ = write!(s, r#" w:after="{a}""#);
        }
        match pp.line {
            Some(LineSpacing::Auto(v)) => {
                let _ = write!(s, r#" w:line="{v}" w:lineRule="auto""#);
            }
            Some(LineSpacing::Exact(v)) => {
                let _ = write!(s, r#" w:line="{v}" w:lineRule="exact""#);
            }
            Some(LineSpacing::AtLeast(v)) => {
                let _ = write!(s, r#" w:line="{v}" w:lineRule="atLeast""#);
            }
            None => {}
        }
        s.push_str("/>");
    }
    if pp.indent_left != 0 || pp.indent_right != 0 || pp.first_line != 0 {
        s.push_str("<w:ind");
        if pp.indent_left != 0 {
            let _ = write!(s, r#" w:left="{}""#, pp.indent_left);
        }
        if pp.indent_right != 0 {
            let _ = write!(s, r#" w:right="{}""#, pp.indent_right);
        }
        if pp.first_line > 0 {
            let _ = write!(s, r#" w:firstLine="{}""#, pp.first_line);
        } else if pp.first_line < 0 {
            let _ = write!(s, r#" w:hanging="{}""#, -pp.first_line);
        }
        s.push_str("/>");
    }
    match pp.align {
        Align::Left => {}
        Align::Center => s.push_str(r#"<w:jc w:val="center"/>"#),
        Align::Right => s.push_str(r#"<w:jc w:val="right"/>"#),
        Align::Justify => s.push_str(r#"<w:jc w:val="both"/>"#),
    }
    let mark = rpr_inner(&pp.mark);
    if !mark.is_empty() {
        let _ = write!(s, "<w:rPr>{mark}</w:rPr>");
    }
    if !s.is_empty() {
        let _ = write!(out, "<w:pPr>{s}</w:pPr>");
    }
}

fn border_xml(b: &Border) -> String {
    let val = if b.double { "double" } else { "single" };
    let color = b.color.map(hex).unwrap_or_else(|| "auto".into());
    format!(r#"w:val="{val}" w:sz="{}" w:space="1" w:color="{color}""#, b.width.clamp(2, 96))
}

fn rpr_inner(rp: &RunProps) -> String {
    let mut s = String::new();
    if let Some(f) = &rp.font {
        let f = attr(f);
        let _ = write!(s, r#"<w:rFonts w:ascii="{f}" w:hAnsi="{f}" w:cs="{f}" w:eastAsia="{f}"/>"#);
    }
    if rp.bold {
        s.push_str("<w:b/><w:bCs/>");
    }
    if rp.italic {
        s.push_str("<w:i/><w:iCs/>");
    }
    if rp.caps {
        s.push_str("<w:caps/>");
    }
    if rp.small_caps {
        s.push_str("<w:smallCaps/>");
    }
    if rp.strike {
        s.push_str("<w:strike/>");
    }
    if rp.hidden {
        s.push_str("<w:vanish/>");
    }
    if let Some(c) = rp.color {
        let _ = write!(s, r#"<w:color w:val="{}"/>"#, hex(c));
    }
    if let Some(sz) = rp.size.filter(|s| *s > 0) {
        let _ = write!(s, r#"<w:sz w:val="{sz}"/><w:szCs w:val="{sz}"/>"#);
    }
    if let Some(c) = rp.highlight {
        let _ = write!(s, r#"<w:shd w:val="clear" w:color="auto" w:fill="{}"/>"#, hex(c));
    }
    if rp.double_underline {
        s.push_str(r#"<w:u w:val="double"/>"#);
    } else if rp.underline {
        s.push_str(r#"<w:u w:val="single"/>"#);
    }
    if rp.superscript {
        s.push_str(r#"<w:vertAlign w:val="superscript"/>"#);
    } else if rp.subscript {
        s.push_str(r#"<w:vertAlign w:val="subscript"/>"#);
    }
    s
}

fn run_open(rp: &RunProps, out: &mut String) {
    let inner = rpr_inner(rp);
    if inner.is_empty() {
        out.push_str("<w:r>");
    } else {
        let _ = write!(out, "<w:r><w:rPr>{inner}</w:rPr>");
    }
}

fn inlines(content: &[Inline], doc: &Doc, pkg: &mut Pkg, out: &mut String) {
    for i in content {
        match i {
            Inline::Text(t, rp) => {
                let t = clean(t);
                if t.is_empty() {
                    continue;
                }
                run_open(rp, out);
                let _ = write!(out, r#"<w:t xml:space="preserve">{}</w:t></w:r>"#, text(&t));
            }
            Inline::Tab(rp) => {
                run_open(rp, out);
                out.push_str("<w:tab/></w:r>");
            }
            Inline::Break => out.push_str("<w:r><w:br/></w:r>"),
            Inline::PageBreak => out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#),
            Inline::ColumnBreak => out.push_str(r#"<w:r><w:br w:type="column"/></w:r>"#),
            Inline::Link { target, content } => {
                if let Some(anchor) = target.strip_prefix('#') {
                    let _ = write!(out, r#"<w:hyperlink w:anchor="{}">"#, attr(anchor));
                } else {
                    let id = pkg.rel("hyperlink", target.clone(), true);
                    let _ = write!(out, r#"<w:hyperlink r:id="{id}">"#);
                }
                // Länkens körningar får formatmallen Hyperlink om de saknar egen färg.
                let styled: Vec<Inline> = content
                    .iter()
                    .map(|c| match c {
                        Inline::Text(t, rp) if rp.color.is_none() && !rp.underline => {
                            Inline::Text(t.clone(), RunProps { color: Some(Rgb(0x05, 0x63, 0xC1)), underline: true, ..rp.clone() })
                        }
                        other => other.clone(),
                    })
                    .collect();
                inlines(&styled, doc, pkg, out);
                out.push_str("</w:hyperlink>");
            }
            Inline::Image(img) => image(img, pkg, out),
            Inline::NoteRef(i, rp) => {
                let Some(id) = pkg.note_ids.get(*i).copied() else { continue };
                let end = doc.notes.get(*i).is_some_and(|n| n.endnote);
                let (style, tag) = if end { ("EndnoteReference", "endnoteReference") } else { ("FootnoteReference", "footnoteReference") };
                let inner = rpr_inner(rp);
                let _ = write!(out, r#"<w:r><w:rPr><w:rStyle w:val="{style}"/>{inner}</w:rPr><w:{tag} w:id="{id}"/></w:r>"#);
            }
            Inline::Field(kind, value, rp) => {
                let instr = match kind {
                    FieldKind::Page => "PAGE",
                    FieldKind::NumPages => "NUMPAGES",
                    FieldKind::Date => "DATE",
                };
                let _ = write!(out, r#"<w:fldSimple w:instr=" {instr} ">"#);
                run_open(rp, out);
                let _ = write!(out, r#"<w:t xml:space="preserve">{}</w:t></w:r></w:fldSimple>"#, text(&clean(value)));
            }
            Inline::Bookmark(name) => {
                let id = pkg.drawing_id;
                pkg.drawing_id += 1;
                let _ = write!(out, r#"<w:bookmarkStart w:id="{id}" w:name="{}"/><w:bookmarkEnd w:id="{id}"/>"#, attr(name));
            }
        }
    }
}

fn image(img: &Image, pkg: &mut Pkg, out: &mut String) {
    if img.data.is_empty() {
        return;
    }
    pkg.images += 1;
    let name = format!("image{}.{}", pkg.images, img.ext);
    pkg.parts.push((format!("word/media/{name}"), img.data.clone()));
    let rid = pkg.rel("image", format!("media/{name}"), false);
    let id = pkg.drawing_id;
    pkg.drawing_id += 1;
    // twips → EMU (1 twip = 635 EMU).
    let cx = u64::from(img.width.max(1)) * 635;
    let cy = u64::from(img.height.max(1)) * 635;
    let descr = img.alt.as_deref().map(|a| format!(r#" descr="{}""#, attr(a))).unwrap_or_default();
    let _ = write!(
        out,
        r#"<w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{id}" name="Bild {id}"{descr}/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="{name}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
}

fn table(t: &Table, doc: &Doc, pkg: &mut Pkg, out: &mut String) {
    if t.rows.is_empty() {
        return;
    }
    // Rutnätet: angivet, annars så många kolumner som bredaste raden, jämnt fördelat.
    let cols = t.rows.iter().map(|r| r.cells.iter().map(|c| usize::from(c.span.max(1))).sum::<usize>()).max().unwrap_or(1).max(1);
    let grid: Vec<u32> = if t.grid.is_empty() { vec![9000 / cols as u32; cols] } else { t.grid.clone() };
    out.push_str("<w:tbl><w:tblPr>");
    let total: u32 = grid.iter().sum();
    let _ = write!(out, r#"<w:tblW w:w="{total}" w:type="dxa"/>"#);
    match t.align {
        Align::Center => out.push_str(r#"<w:jc w:val="center"/>"#),
        Align::Right => out.push_str(r#"<w:jc w:val="right"/>"#),
        _ => {}
    }
    if t.indent != 0 {
        let _ = write!(out, r#"<w:tblInd w:w="{}" w:type="dxa"/>"#, t.indent);
    }
    if t.borders {
        let b = r#"w:val="single" w:sz="4" w:space="0" w:color="auto""#;
        let _ = write!(out, "<w:tblBorders><w:top {b}/><w:left {b}/><w:bottom {b}/><w:right {b}/><w:insideH {b}/><w:insideV {b}/></w:tblBorders>");
    }
    out.push_str(r#"<w:tblLayout w:type="fixed"/><w:tblLook w:val="0000"/></w:tblPr><w:tblGrid>"#);
    for w in &grid {
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");
    for r in &t.rows {
        out.push_str("<w:tr>");
        if r.height.is_some() || r.header {
            out.push_str("<w:trPr>");
            if let Some(h) = r.height {
                let _ = write!(out, r#"<w:trHeight w:val="{h}"/>"#);
            }
            if r.header {
                out.push_str("<w:tblHeader/>");
            }
            out.push_str("</w:trPr>");
        }
        let mut col = 0usize;
        for c in &r.cells {
            let span = usize::from(c.span.max(1));
            let width = c.width.unwrap_or_else(|| grid.iter().skip(col).take(span).sum());
            col += span;
            let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{width}" w:type="dxa"/>"#);
            if span > 1 {
                let _ = write!(out, r#"<w:gridSpan w:val="{span}"/>"#);
            }
            match c.vmerge {
                Some(VMerge::Start) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
                Some(VMerge::Continue) => out.push_str("<w:vMerge/>"),
                None => {}
            }
            if let Some(s) = c.shading {
                let _ = write!(out, r#"<w:shd w:val="clear" w:color="auto" w:fill="{}"/>"#, hex(s));
            }
            match c.valign {
                VAlign::Top => {}
                VAlign::Center => out.push_str(r#"<w:vAlign w:val="center"/>"#),
                VAlign::Bottom => out.push_str(r#"<w:vAlign w:val="bottom"/>"#),
            }
            out.push_str("</w:tcPr>");
            // En cell måste sluta med ett stycke.
            let mut inner = c.blocks.clone();
            if !matches!(inner.last(), Some(Block::Para(_))) {
                inner.push(Block::Para(Para::default()));
            }
            blocks(&inner, doc, pkg, out, false);
            out.push_str("</w:tc>");
        }
        out.push_str("</w:tr>");
    }
    out.push_str("</w:tbl>");
}

fn hf_part(blocks_v: &[Block], footer: bool, doc: &Doc, pkg: &mut Pkg) -> String {
    let mut inner = String::new();
    blocks(blocks_v, doc, pkg, &mut inner, false);
    if inner.is_empty() {
        inner.push_str("<w:p/>");
    }
    let (tag, n) = if footer {
        pkg.footers += 1;
        ("ftr", pkg.footers)
    } else {
        pkg.headers += 1;
        ("hdr", pkg.headers)
    };
    let name = if footer { format!("footer{n}.xml") } else { format!("header{n}.xml") };
    let xml = format!(r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:{tag} {W_NS}>{inner}</w:{tag}>"#);
    pkg.parts.push((format!("word/{name}"), xml.into_bytes()));
    let kind = if footer { "footer" } else { "header" };
    pkg.overrides.push((format!("/word/{name}"), if footer { "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml" } else { "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml" }));
    pkg.rel(kind, name, false)
}

fn sect_pr(s: &Section, doc: &Doc, pkg: &mut Pkg, out: &mut String) {
    let mut refs = String::new();
    let parts: [(&[Block], bool, &str); 2] = [(&s.header, false, "default"), (&s.footer, true, "default")];
    for (b, footer, kind) in parts {
        if !b.is_empty() {
            let id = hf_part(b, footer, doc, pkg);
            let tag = if footer { "footerReference" } else { "headerReference" };
            let _ = write!(refs, r#"<w:{tag} w:type="{kind}" r:id="{id}"/>"#);
        }
    }
    let mut title_pg = false;
    if let Some(b) = &s.first_header {
        let id = hf_part(b, false, doc, pkg);
        let _ = write!(refs, r#"<w:headerReference w:type="first" r:id="{id}"/>"#);
        title_pg = true;
    }
    if let Some(b) = &s.first_footer {
        let id = hf_part(b, true, doc, pkg);
        let _ = write!(refs, r#"<w:footerReference w:type="first" r:id="{id}"/>"#);
        title_pg = true;
    }
    let _ = write!(out, "<w:sectPr>{refs}");
    if !s.new_page {
        out.push_str(r#"<w:type w:val="continuous"/>"#);
    }
    let orient = if s.landscape { r#" w:orient="landscape""# } else { "" };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="708" w:footer="708" w:gutter="0"/>"#,
        s.page_width.clamp(1440, 31680),
        s.page_height.clamp(1440, 31680),
        s.margin_top.min(15840),
        s.margin_right.min(15840),
        s.margin_bottom.min(15840),
        s.margin_left.min(15840)
    );
    if s.columns > 1 {
        let _ = write!(out, r#"<w:cols w:num="{}" w:space="{}"/>"#, s.columns.min(10), s.column_gap);
    }
    if title_pg {
        out.push_str("<w:titlePg/>");
    }
    out.push_str("</w:sectPr>");
}

// ------------------------------------------------------------------ hjälp

fn hex(c: Rgb) -> String {
    format!("{:02X}{:02X}{:02X}", c.0, c.1, c.2)
}

/// Tar bort tecken som inte får finnas i XML 1.0 (och som läsarna inte ska skicka hit).
fn clean(s: &str) -> String {
    s.chars().filter(|&c| matches!(c, '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..)).collect()
}

fn text(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            _ => o.push(c),
        }
    }
    o
}

fn attr(s: &str) -> String {
    text(&clean(s)).replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Doc {
        let bold = RunProps { bold: true, ..Default::default() };
        let mut d = Doc::default();
        d.lists.push(ListDef { levels: vec![ListLevel { kind: NumKind::Decimal, text: "%1.".into(), start: 1, indent: 720, hanging: 360 }] });
        d.notes.push(Note { endnote: false, blocks: vec![Block::Para(Para::text("Fotnotstext", RunProps::default()))] });
        let mut h = Para::text("Rubrik", RunProps::default());
        h.props.heading = Some(1);
        d.body.push(Block::Para(h));
        d.body.push(Block::Para(Para {
            props: ParaProps { align: Align::Center, ..Default::default() },
            content: vec![
                Inline::Text("Fet & <fin>".into(), bold),
                Inline::NoteRef(0, RunProps::default()),
                Inline::Link { target: "https://example.com".into(), content: vec![Inline::Text("länk".into(), RunProps::default())] },
            ],
        }));
        let mut li = Para::text("Punkt ett", RunProps::default());
        li.props.list = Some((0, 0));
        d.body.push(Block::Para(li));
        d.body.push(Block::Table(Table {
            rows: vec![Row { cells: vec![Cell { blocks: vec![Block::Para(Para::text("A1", RunProps::default()))], span: 1, ..Default::default() }, Cell { blocks: vec![], span: 1, ..Default::default() }], ..Default::default() }],
            borders: true,
            ..Default::default()
        }));
        d.last_section.footer = vec![Block::Para(Para { props: ParaProps::default(), content: vec![Inline::Field(FieldKind::Page, "1".into(), RunProps::default())] })];
        d
    }

    #[test]
    fn skriver_ett_docx_som_kladd_kan_lasa() {
        let bytes = write(&sample()).unwrap();
        let loaded = crate::docx::read(&bytes).expect("docx-läsaren ska kunna läsa paketet");
        let md = &loaded.markdown;
        assert!(md.contains("Rubrik"), "{md}");
        assert!(md.contains("Punkt ett"), "{md}");
        assert!(md.contains("A1"), "{md}");
        assert!(md.contains("Fotnotstext"), "{md}");
        assert!(md.contains("example.com"), "{md}");
    }

    #[test]
    fn styrtecken_filtreras_bort() {
        let mut d = Doc::default();
        d.body.push(Block::Para(Para::text("a\u{1}b\u{7}c", RunProps::default())));
        let bytes = write(&d).unwrap();
        assert!(crate::docx::read(&bytes).unwrap().markdown.contains("abc"));
    }
}
