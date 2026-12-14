//! Portable Markdown 0.1. Källtexten är originalet, inklusive formatering,
//! kommentarer, formulär och resurser. En genererad PDF används bara som sidvy.
use crate::i18n::t;
use pmd_parser::Document;
use std::borrow::Cow;
use std::path::Path;
use std::sync::OnceLock;

pub const FILTER: &str = "Portable Markdown (.pmd)";
pub const MAGIC: &str = "%PMD-";
const MAX_IMAGE: u64 = 32 << 20;
const MAX_IMAGES: u64 = 64 << 20;

fn error(e: pmd_parser::Error) -> String {
    format!("PMD · {} {e}", t("Rad"))
}

pub fn decode(bytes: Vec<u8>) -> Result<String, String> {
    let source = String::from_utf8(bytes).map_err(|_| t("PMD kräver UTF-8 utan BOM och radslut med LF."))?;
    if !source.starts_with(MAGIC) || source.contains('\0') {
        return Err(t("Filen saknar en giltig PMD-rubrik.").into());
    }
    // Visa även en ofullständig text så att den går att rätta i källvyn.
    Ok(source)
}

fn checked(src: &str) -> Result<Document<'_>, String> {
    let doc = pmd_parser::parse(src).map_err(error)?;
    if let Some(e) = pmd_parser::check(&doc).into_iter().next() {
        return Err(error(e));
    }
    Ok(doc)
}

/// Avgränsa brödtexten med markörerna enligt §2, utan att leta i tillgångarna.
pub fn body(src: &str) -> Option<(usize, &str)> {
    let marker = "\n%PMD:body\n";
    let offset = src.find(marker)? + marker.len();
    let rest = &src[offset..];
    let len = if rest.starts_with("%PMD:") { 0 } else { rest.find("\n%PMD:")? + 1 };
    Some((offset, &rest[..len]))
}

/// Vid ändring ska sidkoordinaterna räknas om, aldrig återanvändas.
/// En oförändrad fil bevaras däremot byte för byte.
pub fn for_save(src: &str, changed: bool) -> Result<Cow<'_, str>, String> {
    let doc = checked(src)?;
    if !changed {
        return Ok(Cow::Borrowed(src));
    }
    if doc.signature.is_some() {
        return Err(
            t("PMD innehåller en signatur. Ta bort signaturavsnittet i källtexten innan du sparar ändringar.").into()
        );
    }
    if doc.layout.is_some() {
        let layout = pmd_layout::layout(&doc).map_err(error)?;
        return pmd_parser::with_layout(src, Some(&layout.record())).map(Cow::Owned).map_err(error);
    }
    if doc.style.is_some() {
        pmd_layout::layout(&doc).map_err(error)?;
    }
    Ok(Cow::Borrowed(src))
}

/// Standardstilen och samtliga fem typsnittsvarianter från referenskompilatorn.
/// Används för nya dokument och endast för visning av filer utan stilavsnitt.
fn default_style() -> Result<&'static str, String> {
    static DEFAULT: OnceLock<Result<String, String>> = OnceLock::new();
    DEFAULT
        .get_or_init(|| {
            let sources = pmd_compile::Sources { style: None, load: &|_, _| Err(String::new()) };
            let seed = pmd_compile::compile("# A\n\n*A* **A** ***A*** `A`", &sources).map_err(|e| e.to_string())?;
            let i = seed.text.find("%PMD:style\n").ok_or_else(|| t("Kunde inte skapa PMD-stilen.").to_owned())?;
            let j = seed.text.rfind("%PMD:end").ok_or_else(|| t("Kunde inte skapa PMD-stilen.").to_owned())?;
            Ok(seed.text[i..j].to_owned())
        })
        .as_deref()
        .map_err(Clone::clone)
}

pub fn new_source(title: &str) -> Result<String, String> {
    Ok(format!("%PMD-0.1\n%PMD:meta\ntitle: {title}\n%PMD:body\n# {title}\n\n{}%PMD:end\n", default_style()?))
}

pub struct Field {
    pub name: String,
    pub value: String,
    pub options: Vec<String>,
    pub check: bool,
}

pub struct Pages {
    pub pdf: Vec<u8>,
    pub fields: Vec<Field>,
    pub warning: Option<String>,
    pub signed: bool,
}

pub fn pages(src: &str, changed: bool) -> Result<Pages, String> {
    let mut doc = checked(src)?;
    let styled;
    if doc.style.is_none() && doc.layout.is_none() {
        let (start, body) = body(src).ok_or_else(|| t("Filen saknar en giltig PMD-rubrik.").to_owned())?;
        let pos = start + body.len();
        styled = format!("{}{}{}", &src[..pos], default_style()?, &src[pos..]);
        doc = checked(&styled)?;
    }
    let layout = if doc.layout.is_some() && !changed { pmd_layout::paint(&doc) } else { pmd_layout::layout(&doc) }
        .map_err(error)?;
    let mut fields = Vec::<Field>::new();
    for field in doc.field_list() {
        let index = fields.iter().position(|f| f.name == field.name).unwrap_or_else(|| {
            fields.push(Field {
                name: field.name.into(),
                value: doc.form_value(field.name).unwrap_or_default().into(),
                options: Vec::new(),
                check: field.kind == "check",
            });
            fields.len() - 1
        });
        if let Some(option) = field.option {
            fields[index].options.push(option.into());
        }
    }
    Ok(Pages {
        pdf: layout.pdf(&doc).map_err(error)?,
        fields,
        warning: layout.warnings.first().map(ToString::to_string),
        signed: doc.signature.is_some(),
    })
}

pub fn fill(src: &str, fields: &[Field]) -> Result<String, String> {
    let doc = checked(src)?;
    let mut out = src.to_owned();
    for field in fields {
        let value = field.value.trim();
        if value == doc.form_value(&field.name).unwrap_or_default() {
            continue;
        }
        if value.contains(['\n', '\r']) {
            return Err(t("Ett PMD-fält får bara ha en rad.").into());
        }
        out = pmd_parser::with_field(&out, &field.name, (!value.is_empty()).then_some(value)).map_err(error)?;
    }
    for_save(&out, out != src).map(Cow::into_owned)
}

pub fn recalculate(src: &str) -> Result<String, String> {
    let out = pmd_parser::recalculated(src).map_err(error)?;
    for_save(&out, out != src).map(Cow::into_owned)
}

/// Bädda in den valda bilden. Om markören står i en annan sektion
/// placeras bilden sist i brödtexten.
pub fn insert_image(src: &str, at: usize, bytes: Vec<u8>) -> Result<String, String> {
    let doc = checked(src)?;
    let (begin, text) = body(src).ok_or_else(|| t("Filen saknar en giltig PMD-rubrik.").to_owned())?;
    let end = begin + text.len();
    let at = if (begin..=end).contains(&at) && src.is_char_boundary(at) { at } else { end };
    let (media, data) = match crate::docx::image_ext(&bytes) {
        Some("png") => ("image/png", bytes),
        Some("jpeg") => ("image/jpeg", bytes),
        _ if crate::imgfmt::is_svg(&bytes) => ("image/svg+xml", bytes),
        _ => {
            let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
            let mut png = std::io::Cursor::new(Vec::new());
            img.write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
            ("image/png", png.into_inner())
        }
    };
    if data.len() as u64 > MAX_IMAGE {
        return Err(t("Bilderna är för stora för PMD-export.").into());
    }
    let mut i = 1;
    while doc.asset(&format!("image-{i}")).is_some() {
        i += 1;
    }
    let id = format!("image-{i}");
    let marker = ["layout", "form", "comments", "signature", "end"]
        .iter()
        .filter_map(|name| src.find(&format!("\n%PMD:{name}")).map(|pos| pos + 1))
        .min()
        .ok_or_else(|| t("Filen saknar en giltig PMD-rubrik.").to_owned())?;
    let mut asset = format!("%PMD:asset {id} {media} base64\n");
    for line in crate::export::base64(&data).as_bytes().chunks(76) {
        asset.push_str(std::str::from_utf8(line).expect("base64"));
        asset.push('\n');
    }
    let mut out = src.to_owned();
    out.insert_str(marker, &asset);
    out.insert_str(at, &format!("\n\n![{}](asset:{id})\n\n", t("Bild")));
    for_save(&out, true).map(Cow::into_owned)
}

/// Konvertering sker på uttrycklig begäran. En fil får bara bädda in
/// lokala bilder från sin egen mapp eller dess undermappar, även via länkar.
pub fn compile(markdown: &str, base: Option<&Path>) -> Result<(String, Vec<String>), String> {
    let root = base.and_then(|p| p.canonicalize().ok());
    let remaining = std::cell::Cell::new(MAX_IMAGES);
    let load = |_: pmd_compile::Origin, name: &str| {
        let denied = t("Bilden måste ligga i Markdown-filens mapp eller en undermapp.");
        let root = root.as_ref().ok_or(denied)?;
        if Path::new(name).is_absolute() || name.contains("://") {
            return Err(denied.to_owned());
        }
        let path = root.join(name).canonicalize().map_err(|e| e.to_string())?;
        if !path.starts_with(root) || !path.is_file() {
            return Err(denied.to_owned());
        }
        let len = path.metadata().map_err(|e| e.to_string())?.len();
        if len > MAX_IMAGE || len > remaining.get() {
            return Err(t("Bilderna är för stora för PMD-export.").into());
        }
        remaining.set(remaining.get() - len);
        std::fs::read(path).map_err(|e| e.to_string())
    };
    let sources = pmd_compile::Sources { style: None, load: &load };
    let compiled = pmd_compile::compile(markdown, &sources).map_err(|e| e.to_string())?;
    let doc = checked(&compiled.text)?;
    let layout = pmd_layout::layout(&doc).map_err(error)?;
    let text = pmd_parser::with_layout(&compiled.text, Some(&layout.record())).map_err(error)?;
    let notes = compiled.notes.iter().map(|n| format!("{} {} · {}", t("Rad"), n.line, n.text)).collect();
    Ok((text, notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{app::ui_tests::TempDir, doc::Document};
    use std::fs;

    const SIMPLE: &str = "%PMD-0.1\n%PMD:meta\ntitle: Prov\n%PMD:body\n# Prov\n\nÅäö.\n%PMD:end\n";

    #[test]
    fn pmd_styled_and_unstyled_render_as_pdf() {
        for src in [SIMPLE.to_owned(), new_source("Äpple").unwrap()] {
            let pages = pages(&src, false).unwrap();
            assert!(pages.pdf.starts_with(b"%PDF-"));
            let pdf = lopdf::Document::load_mem(&pages.pdf).unwrap();
            assert_eq!(pdf.get_pages().len(), 1);
        }
    }

    #[test]
    fn pmd_validates_before_replacing_file() {
        let temp = TempDir::new();
        let path = temp.write("a.PMD", SIMPLE);
        let mut d = Document::load(1, &path).unwrap();
        assert!(d.pmd);
        d.save_to(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), SIMPLE);
        for bad in [SIMPLE.replace("%PMD:end\n", ""), SIMPLE.replace('\n', "\r\n"), SIMPLE.replace("0.1", "7.0")] {
            d.text = bad;
            d.on_edited();
            assert!(d.save_to(&path).is_err());
            assert!(d.dirty);
            assert_eq!(fs::read_to_string(&path).unwrap(), SIMPLE);
        }
        assert!(Document::load(2, &temp.write("page.pmd", [0, 0xff, 0])).is_err());
    }

    #[test]
    fn pmd_compile_edit_and_export() {
        let dir = TempDir::new();
        let md = dir.write("a.md", "# Äpple\n\nHej **världen**.\n");
        let pmd = dir.join("a.pmd");
        let mut d = Document::load(1, &md).unwrap();
        d.save_to(&pmd).unwrap();
        assert_eq!(d.path.as_ref(), Some(&md));
        let mut d = Document::load(2, &pmd).unwrap();
        let initial = d.text.clone();
        let copy = dir.join("b.pmd");
        d.save_to(&copy).unwrap();
        assert_eq!(fs::read_to_string(&copy).unwrap(), initial);
        assert!(checked(&initial).unwrap().layout.is_some());
        d.text = d.text.replacen("världen", "Kladd", 1);
        d.on_edited();
        d.save_to(&copy).unwrap();
        let written = fs::read_to_string(&copy).unwrap();
        assert_eq!(written, d.text);
        let doc = checked(&written).unwrap();
        pmd_layout::layout(&doc).unwrap().confirm(doc.layout.as_ref().unwrap()).unwrap();
        assert_eq!(doc.assets, checked(&initial).unwrap().assets);
        let pdf = dir.join("b.pdf");
        d.save_to(&pdf).unwrap();
        assert!(fs::read(pdf).unwrap().starts_with(b"%PDF-"));
        let body = dir.join("b.md");
        d.save_to(&body).unwrap();
        assert_eq!(d.path.as_ref(), Some(&copy));
        let md = fs::read_to_string(body).unwrap();
        assert!(md.contains("Kladd") && !md.contains("%PMD:"));
        assert!(!crate::document_text::Input::Disk(copy).comparison().unwrap().contains("%PMD:"));
    }

    #[test]
    fn pmd_form_and_signature() {
        let src = SIMPLE.replace("Åäö.", ":field{name=namn}\n\n:check{name=ok}");
        let mut f = pages(&src, false).unwrap().fields;
        assert_eq!(f.len(), 2);
        f[0].value = "Åsa".into();
        f[1].value = "yes".into();
        let filled = fill(&src, &f).unwrap();
        let doc = checked(&filled).unwrap();
        assert_eq!(doc.form_value("namn"), Some("Åsa"));
        assert_eq!(doc.form_value("ok"), Some("yes"));
        let signed = filled.replace("%PMD:end", "%PMD:signature example\nabc\n%PMD:end");
        assert_eq!(for_save(&signed, false).unwrap(), signed);
        assert!(for_save(&signed, true).is_err());
    }

    #[test]
    fn pmd_embedded_image_is_self_contained() {
        let png = include_bytes!("../packaging/icons/48/kladd.png");
        let text = insert_image(SIMPLE, 0, png.to_vec()).unwrap();
        let doc = checked(&text).unwrap();
        assert_eq!(doc.assets.len(), 1);
        assert!(body(&text).unwrap().1.contains("(asset:image-1)"));
        assert!(pages(&text, true).unwrap().pdf.starts_with(b"%PDF-"));

        let tmp = TempDir::new();
        tmp.write("bild.png", png);
        let (source, _) = compile("# Prov\n\n![Bild](bild.png)", Some(tmp.path())).unwrap();
        assert!(checked(&source).unwrap().assets.iter().any(|a| a.media_type == "image/png"));
        assert!(pages(&source, false).is_ok());
    }

    #[test]
    fn pmd_no_external_reads() {
        let temp = TempDir::new();
        let base = temp.join("folder");
        fs::create_dir(&base).unwrap();
        temp.write("outside.svg", b"<svg xmlns='http://www.w3.org/2000/svg'/>");
        assert!(compile("![x](../outside.svg)", Some(&base)).is_err());
        assert!(compile("![x](a.png)", None).is_err());
    }

    /// Kör mot spec/samples i pmd-rs med PMD_SAMPLES satt till katalogen.
    #[test]
    #[ignore]
    fn pmd_reference_samples() {
        let dir = std::path::PathBuf::from(std::env::var_os("PMD_SAMPLES").unwrap());
        for name in ["minimal", "article", "report", "form", "invoice"] {
            let src = fs::read_to_string(dir.join(format!("{name}.pmd"))).unwrap();
            let rendered = pages(&src, false).unwrap();
            assert!(!lopdf::Document::load_mem(&rendered.pdf).unwrap().get_pages().is_empty());
            assert_eq!(for_save(&src, false).unwrap(), src);
            if name == "form" {
                let mut fields = rendered.fields;
                let field = fields.iter_mut().find(|f| f.name == "full-name").unwrap();
                field.value = "Ada Test".into();
                let filled = fill(&src, &fields).unwrap();
                assert_eq!(checked(&filled).unwrap().form_value("full-name"), Some("Ada Test"));
            } else if name == "invoice" {
                let bad = src.replacen("8127.64", "8127.65", 1);
                assert!(checked(&bad).is_err());
                assert_eq!(recalculate(&bad).unwrap(), src);
            }
        }
        for f in fs::read_dir(dir.join("invalid")).unwrap().flatten() {
            if f.path().extension().is_some_and(|ext| ext == "pmd") {
                assert!(!fs::read_to_string(f.path()).is_ok_and(|s| checked(&s).is_ok()), "{:?}", f.path());
            }
        }
    }
}
