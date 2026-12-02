//! Prov för RTF-läsaren.

use super::*;

fn doc(rtf: &str) -> Doc {
    read(rtf.as_bytes()).expect("RTF ska kunna läsas")
}

fn paras(d: &Doc) -> Vec<&Para> {
    d.body.iter().filter_map(|b| if let Block::Para(p) = b { Some(p) } else { None }).collect()
}

#[test]
fn text_format_och_stycken() {
    let d = doc(r"{\rtf1\ansi\deff0{\fonttbl{\f0 Arial;}}{\colortbl;\red255\green0\blue0;}{\*\generator Hej;}\pard Hej \b v\'e4rlden\b0  och \i kursivt\i0 .\par Andra stycket med \u246?l.\par}");
    assert_eq!(d.plain(), "Hej världen och kursivt.\nAndra stycket med öl.\n");
    let p = paras(&d);
    assert!(p[0].content.iter().any(|i| matches!(i, Inline::Text(t, rp) if t == "världen" && rp.bold)));
    assert!(read(b"inte rtf").is_err());
}


fn md(d: &Doc) -> String {
    let bytes = super::super::ooxml::write(d).expect("docx");
    crate::docx::read(&bytes).expect("docx-läsaren").markdown
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn tiny_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([200, 30, 30, 255]));
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).unwrap();
    out.into_inner()
}

/// Ett dokument som Word skriver det: typsnitt, färger, formatmallar, rubriker, listor, tabell,
/// fotnot, sidhuvud och sidfot, fält och bild.
fn word_like() -> String {
    let png = hex(&tiny_png());
    format!(
        r#"{{\rtf1\ansi\ansicpg1252\deff0\deflang1053{{\fonttbl{{\f0\froman\fcharset0 Times New Roman;}}{{\f1\fswiss\fcharset0 Arial;}}{{\f3\fbidi \froman\fcharset2\fprq2 Symbol;}}}}
{{\colortbl;\red0\green0\blue0;\red255\green0\blue0;\red0\green0\blue255;\red255\green255\blue0;}}
{{\stylesheet{{\ql \li0\ri0\widctlpar\fs24 \snext0 Normal;}}{{\s1\ql \keepn\outlinelevel0\b\f1\fs32 \sbasedon0 \snext0 heading 1;}}{{\s2\ql \keepn\b\f1\fs28 \sbasedon0 \snext0 Rubrik 2;}}{{\*\cs10 \additive Default Paragraph Font;}}}}
{{\*\listtable{{\list\listtemplateid1\listhybrid{{\listlevel\levelnfc23\levelstartat1{{\leveltext\'01\u-3913 ?;}}{{\levelnumbers;}}\f3\fi-360\li720}}{{\listname ;}}\listid100}}{{\list\listtemplateid2{{\listlevel\levelnfc0\levelstartat1{{\leveltext\'02\'00.;}}{{\levelnumbers\'01;}}\fi-360\li720}}{{\listlevel\levelnfc4\levelstartat1{{\leveltext\'02\'01);}}{{\levelnumbers\'01;}}\fi-360\li1440}}\listid200}}}}
{{\*\listoverridetable{{\listoverride\listid100\listoverridecount0\ls1}}{{\listoverride\listid200\listoverridecount0\ls2}}}}
{{\info{{\title Provdokument}}{{\author Åsa}}}}
\paperw11906\paperh16838\margl1417\margr1417\margt1417\margb1417
\sectd\titlepg{{\header \pard\plain\qr Sidhuvud\par}}{{\footer \pard\plain\qc Sida {{\field{{\*\fldinst {{ PAGE }}}}{{\fldrslt {{1}}}}}} av {{\field{{\*\fldinst NUMPAGES}}{{\fldrslt 3}}}}\par}}{{\headerf \pard\plain Första sidan\par}}
\pard\plain\s1\keepn\outlinelevel0\b\f1\fs32 Inledning\par
\pard\plain\s2\b\f1\fs28 Bakgrund\par
\pard\plain\qj\sb120\sa120\sl360\slmult1\fs24 Text med {{\b fet}}, {{\i kursiv}}, {{\ul understruken}}, {{\strike struken}}, {{\cf2 röd}}, {{\highlight4 markerad}}, H{{\sub 2}}O och x{{\super 2}}. En fotnot{{\super\chftn}}{{\footnote\pard\plain\fs20{{\super\chftn}} Fotnotens text.}} och en {{\field{{\*\fldinst {{HYPERLINK "https://example.com/sida"}}}}{{\fldrslt {{\ul\cf3 länk}}}}}}.\par
\pard\plain\ls1\ilvl0\fi-360\li720 Punkt ett\par
\pard\plain\ls1\ilvl0\fi-360\li720 Punkt två\par
\pard\plain\ls2\ilvl0\fi-360\li720 Steg ett\par
\pard\plain\ls2\ilvl1\fi-360\li1440 Delsteg\par
\trowd\trgaph108\trleft-108\trbrdrt\brdrs\brdrw10 \clbrdrt\brdrs\brdrw10 \clcbpat4\cellx3000\clbrdrt\brdrs\brdrw10 \cellx6000\clbrdrt\brdrs\brdrw10 \cellx9000
\pard\plain\intbl A1\cell B1\cell C1\cell\row
\trowd\trgaph108\trleft-108\clmgf\cellx3000\clmrg\cellx6000\cellx9000
\pard\plain\intbl Sammanslagen\cell\cell C2\cell\row
\pard\plain Bild: {{\*\shppict{{\pict\pngblip\picw4\pich2\picwgoal1440\pichgoal720 {png}}}}}{{\nonshppict{{\pict\wmetafile8 0102}}}}\par
\pard\plain\tqr\tldot\tx9000 Innehåll\tab 5\par
\sect\sectd\sbknone\cols2 \pard\plain Andra avsnittet\par
}}"#
    )
}

#[test]
fn word_dokument_med_det_vanligaste() {
    let d = doc(&word_like());
    assert_eq!(d.title.as_deref(), Some("Provdokument"));
    assert_eq!(d.author.as_deref(), Some("Åsa"));
    assert_eq!(d.default_font.as_deref(), Some("Times New Roman"));
    let p = paras(&d);
    assert_eq!(p[0].props.heading, Some(1), "{:?}", p[0]);
    assert_eq!(p[0].plain(), "Inledning");
    assert_eq!(p[1].props.heading, Some(2), "namnet Rubrik 2 ger nivå 2");
    let body = p[2];
    assert_eq!(body.props.align, Align::Justify);
    assert_eq!(body.props.space_before, Some(120));
    assert_eq!(body.props.line, Some(LineSpacing::Auto(360)));
    let has = |pred: &dyn Fn(&str, &RunProps) -> bool| body.content.iter().any(|i| matches!(i, Inline::Text(t, rp) if pred(t, rp)));
    assert!(has(&|t, rp| t == "fet" && rp.bold));
    assert!(has(&|t, rp| t == "kursiv" && rp.italic));
    assert!(has(&|t, rp| t == "understruken" && rp.underline));
    assert!(has(&|t, rp| t == "struken" && rp.strike));
    assert!(has(&|t, rp| t == "röd" && rp.color == Some(Rgb(255, 0, 0))));
    assert!(has(&|t, rp| t == "markerad" && rp.highlight == Some(Rgb(255, 255, 0))));
    assert!(has(&|t, rp| t == "2" && rp.subscript));
    assert!(body.content.iter().any(|i| matches!(i, Inline::NoteRef(0, _))));
    assert!(body.content.iter().any(|i| matches!(i, Inline::Link { target, content } if target == "https://example.com/sida" && content.len() == 1)));
    assert_eq!(d.notes.len(), 1);
    assert!(Doc { body: d.notes[0].blocks.clone(), ..Default::default() }.plain().contains("Fotnotens text."));
    // Listor: punktlista med Symbol-punkten översatt, numrerad lista med två nivåer.
    assert_eq!(d.lists.len(), 2);
    assert_eq!(d.lists[0].levels[0].kind, NumKind::Bullet);
    assert_eq!(d.lists[0].levels[0].text, "•");
    assert_eq!(d.lists[1].levels[0].text, "%1.");
    assert_eq!(d.lists[1].levels[1].text, "%2)");
    assert_eq!(d.lists[1].levels[1].kind, NumKind::LowerLetter);
    assert_eq!(p[3].props.list, Some((0, 0)));
    assert_eq!(p[6].props.list, Some((1, 1)));
    // Tabellen: rutnät ur \cellx, sammanslagning, ramar och skuggning.
    let t = d.body.iter().find_map(|b| if let Block::Table(t) = b { Some(t) } else { None }).expect("tabell");
    assert_eq!(t.rows.len(), 2);
    assert_eq!(t.grid.len(), 3, "{:?}", t.grid);
    assert!(t.borders);
    assert_eq!(t.rows[0].cells[0].shading, Some(Rgb(255, 255, 0)));
    assert_eq!(t.rows[1].cells.len(), 2);
    assert_eq!(t.rows[1].cells[0].span, 2);
    // Bilden (PNG, storlek ur \picwgoal) och tabbstoppet.
    let img = p.iter().find_map(|p| p.content.iter().find_map(|i| if let Inline::Image(img) = i { Some(img) } else { None })).expect("bild");
    assert_eq!((img.ext, img.width, img.height), ("png", 1440, 720));
    assert!(p.iter().any(|p| p.props.tabs == vec![TabStop { pos: 9000, kind: TabKind::Right, leader: TabLeader::Dot }]));
    // Avsnitt: första har sidhuvud, sidfot med fält och egen första sida; andra är löpande med två spalter.
    let s = d.body.iter().find_map(|b| if let Block::Section(s) = b { Some(s) } else { None }).expect("avsnitt");
    assert!(Doc { body: s.header.clone(), ..Default::default() }.plain().contains("Sidhuvud"));
    assert!(s.first_header.is_some());
    let footer = paras(&Doc { body: s.footer.clone(), ..Default::default() })[0].clone();
    assert!(footer.content.iter().any(|i| matches!(i, Inline::Field(FieldKind::Page, v, _) if v == "1")));
    assert!(footer.content.iter().any(|i| matches!(i, Inline::Field(FieldKind::NumPages, _, _))));
    assert!(!d.last_section.new_page && d.last_section.columns == 2);
    assert_eq!(d.plain().lines().last(), Some("Andra avsnittet"));
}

/// Det användaren ser: dokumentet genom docx-skrivaren och Kladds docx-läsare.
#[test]
fn word_dokument_syns_i_kladd() {
    let m = md(&doc(&word_like()));
    for want in ["# ", "Inledning", "## ", "**fet**", "*kursiv*", "Punkt ett", "Steg ett", "| A1", "Sammanslagen", "](https://example.com/sida)", "Fotnotens text.", "Andra avsnittet"] {
        assert!(m.contains(want), "saknar {want:?} i\n{m}");
    }
    let bytes = super::super::ooxml::write(&doc(&word_like())).unwrap();
    assert_eq!(crate::docx::read(&bytes).unwrap().images.len(), 1, "bilden ska följa med");
}

#[test]
fn nastlade_tabeller() {
    let d = doc(r"{\rtf1\ansi\trowd\cellx3000\cellx6000\pard\intbl Yttre A\cell\pard\intbl\itap2 Inre 1\nestcell Inre 2\nestcell{\*\nesttableprops\trowd\cellx1000\cellx2000\nestrow}{\nonesttables\par}\pard\intbl\itap1 efter\cell\row\pard Slut\par}");
    let Block::Table(t) = &d.body[0] else { panic!("{:?}", d.body) };
    assert_eq!(t.rows.len(), 1);
    let cell = &t.rows[0].cells[1];
    let Block::Table(inner) = &cell.blocks[0] else { panic!("{:?}", cell.blocks) };
    assert_eq!(inner.rows[0].cells.len(), 2);
    assert_eq!(Doc { body: cell.blocks.clone(), ..Default::default() }.plain(), "Inre 1\tInre 2\nefter\n");
    assert_eq!(paras(&d).last().unwrap().plain(), "Slut");
}

#[test]
fn lodratt_sammanslagna_celler() {
    let d = doc(r"{\rtf1\trowd\clvmgf\cellx2000\cellx4000\pard\intbl A\cell B\cell\row\trowd\clvmrg\cellx2000\cellx4000\pard\intbl\cell D\cell\row\pard\par}");
    let Block::Table(t) = &d.body[0] else { panic!() };
    assert_eq!(t.rows[0].cells[0].vmerge, Some(VMerge::Start));
    assert_eq!(t.rows[1].cells[0].vmerge, Some(VMerge::Continue));
}

#[test]
fn teckentabeller_och_unicode() {
    // Ryska med \fcharset204, japanska med \ansicpg932 (två byte), Unicode med \uc2 och surrogatpar.
    let d = doc(r"{\rtf1\ansi\ansicpg1252{\fonttbl{\f0 Arial;}{\f1\fcharset204 Arial Cyr;}}\f1 \'cf\'f0\'e8\'e2\'e5\'f2\f0  {\uc2\u8364\'80\'80} \u-10179?\u-8704? \'e9\par}");
    assert_eq!(d.plain(), "Привет € 😀 é\n");
    let d = doc(r"{\rtf1\ansi\ansicpg932\deff0{\fonttbl{\f0\fcharset128 MS Mincho;}}\'93\'fa\'96\'7b\'82a\par}");
    assert_eq!(d.plain(), "日本Ｂ\n");
    let d = doc("{\\rtf1\\mac \\'8a\\par}");
    assert_eq!(d.plain(), "ä\n");
    // DOS-teckentabellerna (\pc = 437, \pca = 850).
    assert_eq!(doc("{\\rtf1\\pca \\'f1\\'f2\\'f3 \\'84\\par}").plain(), "±‗¾ ä\n");
    assert_eq!(doc("{\\rtf1\\pc \\'e0\\'94\\par}").plain(), "αö\n");
    // Symbol-typsnittet: grekiska bokstäver.
    let d = doc(r"{\rtf1{\fonttbl{\f0 Times;}{\f2\fcharset2 Symbol;}}{\f2 abg}\par}");
    assert_eq!(d.plain(), "αβγ\n");
}

#[test]
fn bin_och_okanda_destinationer() {
    // \bin hoppar över rå byte (även `}`), \* hoppar över okända grupper, \upr tar Unicode-versionen.
    let d = doc("{\\rtf1 A{\\*\\okand hemligt}B{\\*\\generator x}{\\pict\\pngblip\\bin3 }}}}C{\\upr{ansi}{\\*\\ud{uni}}}\\par}");
    assert_eq!(d.plain(), "ABCuni\n");
    assert!(read(b"{\\rtf1 \\bin999999999").is_ok());
}

#[test]
fn gamla_pn_listor_fran_wordpad() {
    let d = doc(r"{\rtf1\ansi{\fonttbl{\f0 Calibri;}{\f1\fcharset2 Symbol;}}\viewkind4\uc1\pard{\pntext\f1\'B7\tab}{\*\pn\pnlvlblt\pnf1\pnindent0{\pntxtb\'B7}}\fi-360\li720\sa200\f0 Mjölk\par{\pntext\f1\'B7\tab}Ägg\par\pard{\pntext 1.\tab}{\*\pn\pnlvlbody\pnf0\pnindent0\pnstart1\pndec{\pntxta.}}\fi-360\li720 Först\par}");
    let p = paras(&d);
    assert_eq!(d.plain(), "Mjölk\nÄgg\nFörst\n", "listtexten (\\pntext) ska inte bli text");
    assert_eq!(p[0].props.list, p[1].props.list);
    let (l, _) = p[0].props.list.expect("punktlista");
    assert_eq!(d.lists[l].levels[0].text, "•");
    let (n, _) = p[2].props.list.expect("numrerad lista");
    assert_eq!(d.lists[n].levels[0].text, "%1.");
    assert_eq!(d.lists[n].levels[0].kind, NumKind::Decimal);
}

#[test]
fn faltresultat_och_bokmarken() {
    let d = doc(r#"{\rtf1{\*\bkmkstart mal}{\*\bkmkend mal}Rubrik\par{\field{\*\fldinst HYPERLINK \\l "mal"}{\fldrslt Gå dit}} {\field{\*\fldinst DATE \\@ "yyyy-MM-dd"}{\fldrslt 2024-01-02}} {\field{\*\fldinst MERGEFIELD Namn}{\fldrslt Anna}} {\field{\*\fldinst EQ \\s\\do5(\fs16 1)}{\fldrslt }}\par}"#);
    let p = paras(&d);
    assert!(matches!(&p[0].content[0], Inline::Bookmark(n) if n == "mal"));
    assert!(matches!(&p[1].content[0], Inline::Link { target, .. } if target == "#mal"));
    assert!(p[1].content.iter().any(|i| matches!(i, Inline::Field(FieldKind::Date, v, _) if v == "2024-01-02")));
    assert_eq!(p[1].plain(), "Gå dit 2024-01-02 Anna 1");
}

#[test]
fn textrutor_och_flytande_bilder() {
    let png = hex(&tiny_png());
    let rtf = format!(r"{{\rtf1 Före{{\shp{{\*\shpinst\shpleft0\shptop0\shpright2880\shpbottom1440{{\sp{{\sn pib}}{{\sv {{\pict\pngblip {png}}}}}}}}}{{\shprslt {{\pict\wmetafile8 0000}}}}}} efter{{\shp{{\*\shpinst{{\shptxt \pard Text i ruta\par}}}}}}\par Nästa\par}}");
    let d = doc(&rtf);
    let p = paras(&d);
    let img = p[0].content.iter().find_map(|i| if let Inline::Image(img) = i { Some(img) } else { None }).expect("bilden ur pib");
    assert_eq!((img.width, img.height), (2880, 1440));
    assert_eq!(d.plain(), "Före efter\nText i ruta\nNästa\n");
}

#[test]
fn hexstyckeslut_strukna_andringar_och_dold_text() {
    assert_eq!(doc(r"{\rtf1 synlig{\v  dold} text\par}").plain(), "synlig text\n");
    assert_eq!(doc(r"{\rtf1 a\'0db\'0d\'0ac\par}").plain(), "a\nb\nc\n");
    let d = doc(r"{\rtf1 a{\deleted b}c\par}");
    assert!(paras(&d)[0].content.iter().any(|i| matches!(i, Inline::Text(t, rp) if t == "b" && rp.strike)));
}

#[test]
fn wmf_bild_blir_png() {
    let wmf = hex(&super::super::pict::tests::tiny_wmf());
    let d = doc(&format!(r"{{\rtf1{{\pict\wmetafile8\picw2540\pich2540\picwgoal1440\pichgoal1440 {wmf}}}\par}}"));
    let img = paras(&d)[0].content.iter().find_map(|i| if let Inline::Image(img) = i { Some(img.clone()) } else { None }).expect("WMF-bilden");
    assert_eq!(img.ext, "png");
    assert!(img.data.starts_with(b"\x89PNG"));
    assert_eq!((img.width, img.height), (1440, 1440));
}

#[test]
fn trasiga_och_elaka_filer_ger_ingen_panik() {
    for bad in [
        "{\\rtf1".to_owned(),
        "{\\rtf1 }}}}}}}".to_owned(),
        format!("{{\\rtf1 {}x{}", "{".repeat(100_000), "}".repeat(10)),
        "{\\rtf1\\trowd\\cellx-2147483648\\cellx2147483647\\intbl a\\cell\\row\\nestrow\\nestcell\\itap999 b\\nestcell\\row}".to_owned(),
        "{\\rtf1\\u-2147483648\\u2147483647\\uc999 x\\'zz\\'4\\li-2147483648\\fi-2147483648 a\\par\\fs99999999 b\\par}".to_owned(),
        "{\\rtf1{\\footnote{\\header{\\field{\\*\\fldinst HYPERLINK}{\\fldrslt{\\footnote x}}}}}}".to_owned(),
        "{\\rtf1{\\pict\\wmetafile8\\picwgoal-5\\pichgoal99999999\\picscalex2147483647 0100090000}\\par}".to_owned(),
        "{\\rtf1{\\*\\listtable{\\list{\\listlevel{\\leveltext\\'ff;}}\\listid1}}{\\*\\listoverridetable{\\listoverride\\listid1\\ls1}}\\ls1\\ilvl99 x\\par}".to_owned(),
    ] {
        let d = read(bad.as_bytes()).unwrap_or_else(|e| panic!("{e}: {bad:.60}"));
        super::super::ooxml::write(&d).expect("docx");
    }
}

/// Slumpprov: tusentals muterade RTF-filer (byte byts, tas bort, dupliceras och skarvas) ger inga
/// paniker och inga hängningar. `KLADD_RTF_FUZZ=<antal>` ger fler.
#[test]
fn slumpprov_inga_paniker() {
    let n: usize = std::env::var("KLADD_RTF_FUZZ").ok().and_then(|v| v.parse().ok()).unwrap_or(3000);
    let mut seeds: Vec<Vec<u8>> = vec![word_like().into_bytes()];
    if let Ok(b) = std::fs::read(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/aldre-brev.rtf")) {
        seeds.push(b);
    }
    // Lokalt: alla filer i KLADD_RTF_SAMPLES som frön också.
    if let Some(dir) = std::env::var_os("KLADD_RTF_SAMPLES") {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if let Ok(b) = std::fs::read(e.path())
                && b.starts_with(b"{\\rtf")
                && b.len() < 200_000
            {
                seeds.push(b);
            }
        }
    }
    seeds.push(br"{\rtf1\trowd\cellx3000\cellx6000\pard\intbl A\cell\pard\intbl\itap2 B\nestcell{\*\nesttableprops\trowd\cellx1000\nestrow}{\nonesttables\par}\cell\row}".to_vec());
    let tokens: [&[u8]; 16] = [b"{", b"}", b"\\par ", b"\\cell ", b"\\row ", b"\\trowd\\cellx100 ", b"\\intbl ", b"\\itap3 ", b"\\nestrow ", b"\\'8", b"\\u-1?", b"\\bin5 ", b"{\\*\\x ", b"{\\field{\\*\\fldinst ", b"{\\footnote ", b"{\\pict\\wmetafile8 0100"];
    let mut rng = 0x2545_F491_4F6C_DD1Du64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng
    };
    let t0 = std::time::Instant::now();
    for i in 0..n {
        let mut b = seeds[i % seeds.len()].clone();
        for _ in 0..1 + next() % 8 {
            if b.is_empty() {
                break;
            }
            let at = (next() as usize) % b.len();
            match next() % 5 {
                0 => b[at] = next() as u8,
                1 => {
                    let end = (at + (next() as usize) % 64).min(b.len());
                    b.drain(at..end);
                }
                2 => {
                    let end = (at + (next() as usize) % 64).min(b.len());
                    let piece = b[at..end].to_vec();
                    b.splice(at..at, piece);
                }
                _ => {
                    let t = tokens[(next() as usize) % tokens.len()];
                    b.splice(at..at, t.iter().copied());
                }
            }
        }
        if !b.starts_with(b"{\\rtf") {
            b.splice(0..0, b"{\\rtf1 ".iter().copied());
        }
        let d = read(&b).expect("RTF");
        super::super::ooxml::write(&d).expect("docx");
    }
    assert!(t0.elapsed() < std::time::Duration::from_secs(120 + n as u64 / 50), "för långsamt: {:?}", t0.elapsed());
}

/// Mäter läsaren mot LibreOffice på en katalog med RTF-filer:
/// `KLADD_RTF_SAMPLES=katalog KLADD_LEGACY_CACHE=cache KLADD_RTF_REPORT=ut.tsv cargo test rtf_mot_libreoffice -- --ignored`.
/// Varje fil läses i en egen tråd med tidsgräns (hängningar och paniker rapporteras).
#[test]
#[ignore = "kräver provmaterial och LibreOffice (eller cache)"]
fn rtf_mot_libreoffice() {
    let Some(dir) = std::env::var_os("KLADD_RTF_SAMPLES") else {
        eprintln!("KLADD_RTF_SAMPLES saknas: hoppar över");
        return;
    };
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rtf"))).collect();
    files.sort();
    let mut out = String::from("fil\tstatus\trecall\tprecision\tms\ttabeller_lo\ttabeller_kladd\tbilder_lo\tbilder_kladd\n");
    let (mut sum_r, mut sum_p, mut n) = (0.0, 0.0, 0usize);
    for f in &files {
        let (tx, rx) = std::sync::mpsc::channel();
        let path = f.clone();
        let t0 = std::time::Instant::now();
        std::thread::spawn(move || {
            let r = std::panic::catch_unwind(|| super::super::oracle::compare(&path));
            let _ = tx.send(r);
        });
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let line = match rx.recv_timeout(std::time::Duration::from_secs(30)) {
            Err(_) => format!("{name}\tHÄNGER\t\t\t\t\t\n"),
            Ok(Err(_)) => format!("{name}\tPANIK\t\t\t\t\t\n"),
            Ok(Ok(c)) => {
                let ms = t0.elapsed().as_millis();
                // Tabeller (avgränsarrader i Markdown) och bilder.
                let tables = |s: &str| s.lines().filter(|l| l.starts_with("| ---") || l.starts_with("|---")).count();
                let images = |s: &str| s.matches("bild:").count();
                match (&c.native, &c.libreoffice) {
                    (Err(e), _) => format!("{name}\tFEL: {e}\t\t\t{ms}\t\t\n"),
                    (Ok(_), None) => format!("{name}\tINGET_LO\t\t\t{ms}\t\t\n"),
                    (Ok(nat), Some(lo)) => {
                        sum_r += c.recall;
                        sum_p += c.precision;
                        n += 1;
                        format!("{name}\tok\t{:.3}\t{:.3}\t{ms}\t{}\t{}\t{}\t{}\n", c.recall, c.precision, tables(lo), tables(nat), images(lo), images(nat))
                    }
                }
            }
        };
        out.push_str(&line);
    }
    let summary = format!("# {} filer jämförda, medel recall {:.3}, precision {:.3}\n", n, sum_r / n.max(1) as f64, sum_p / n.max(1) as f64);
    out.push_str(&summary);
    eprint!("{summary}");
    if let Some(p) = std::env::var_os("KLADD_RTF_REPORT") {
        std::fs::write(p, &out).unwrap();
    }
}

/// Skriver den inbyggda och LibreOffices Markdown för en fil: `KLADD_RTF_ONE=fil cargo test rtf_en_fil -- --ignored --nocapture`.
#[test]
#[ignore = "felsökning"]
fn rtf_en_fil() {
    let Some(f) = std::env::var_os("KLADD_RTF_ONE") else { return };
    let c = super::super::oracle::compare(std::path::Path::new(&f));
    println!("===== KLADD =====\n{}\n===== LIBREOFFICE =====\n{}\n===== recall {:.3} precision {:.3}", c.native.unwrap_or_else(|e| format!("FEL: {e}")), c.libreoffice.unwrap_or_default(), c.recall, c.precision);
}

#[test]
fn utan_typsnittstabell() {
    let d = doc("{\\rtf1\n{\\*\\revtbl Unknown;}\na\n{\\deleted b}\nc\n\\par\n}");
    assert_eq!(d.plain(), "abc\n");
}
