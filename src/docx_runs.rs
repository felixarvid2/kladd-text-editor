//! Körningsbevarande ändring av ett stycke.
//!
//! Skriver Kladd om ett ändrat stycke från Markdown förloras allt Markdown saknar: språk (`w:lang`), typsnittsdetaljer
//! (`w:rFonts`), teckenformatmallar, interna länkar (`w:hyperlink w:anchor`) och ritningsdetaljer. Är ändringen bara
//! text (inget nytt formateringstecken i Markdown) lagas i stället originalstycket: texten i `w:t` ändras där den
//! ändrats, resten av XML:en lämnas orörd, och ny text hamnar i körningen den skrevs i och ärver därmed dess format.
//!
//! Metoden: ur originalets XML och ur det nyskrivna stycket tas samma "platta text" (texten i `w:t`, med en
//! platshållare för varje tabb, radbrytning, ritning och Kladds markörer). Skillnaden mellan dem är ett enda stycke
//! (gemensamt före och efter); det måste ligga i vanlig text i båda Markdown-raderna. Efteråt kontrolleras att den
//! lagade XML:ens plana text är exakt den nya; annars faller anroparen tillbaka på att skriva om stycket.

use std::ops::Range;

/// Platshållare för det som inte är redigerbar text (ritning, tabb, markör …).
const FIXED: char = '\u{FFFC}';

enum Kind {
    /// `w:t`: byteintervallet för tecknen och för hela startelementet (`<w:t ...>`).
    Text { text: Range<usize>, tag: Range<usize> },
    Fixed,
}

struct Piece {
    /// Intervallet i den plana texten.
    chars: Range<usize>,
    kind: Kind,
    /// Kladds markör (bokmärke, styckemarkering …): ny text får hoppa över den till närmaste text bredvid.
    token: bool,
}

struct Ex {
    plain: Vec<char>,
    pieces: Vec<Piece>,
}

fn unescape(s: &str) -> Vec<char> {
    let mut out = Vec::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.extend(rest[..i].chars());
        let r = &rest[i + 1..];
        let Some(e) = r.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = r;
            continue;
        };
        let name = &r[..e];
        let c = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
            n if n.starts_with('#') => n[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match c {
            Some(c) => out.push(c),
            None => {
                out.push('&');
                out.extend(name.chars());
                out.push(';');
            }
        }
        rest = &r[e + 1..];
    }
    out.extend(rest.chars());
    out
}

fn escape(chars: &[char]) -> String {
    let mut s = String::with_capacity(chars.len());
    for &c in chars {
        match c {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            c if (c as u32) < 0x20 && c != '\t' && c != '\n' && c != '\r' => {}
            c => s.push(c),
        }
    }
    s
}

/// Index efter sluttaggen som hör till elementet som börjar med startaggen vid `open_end` (efter dess `>`).
fn after_close(xml: &str, open_end: usize, name: &str) -> Option<usize> {
    let (open, close) = (format!("<{name}"), format!("</{name}>"));
    let mut depth = 1usize;
    let mut i = open_end;
    while depth > 0 {
        let rest = &xml[i..];
        let c = rest.find(&close)?;
        // Nästlade starttaggar (inte självstängda) före sluttaggen.
        let mut seg = &rest[..c];
        while let Some(o) = seg.find(&open) {
            let after = &seg[o + open.len()..];
            if after.starts_with([' ', '>', '/']) {
                let end = after.find('>').unwrap_or(0);
                if !after[..end].ends_with('/') {
                    depth += 1;
                }
            }
            seg = after;
        }
        depth -= 1;
        i += c + close.len();
    }
    Some(i)
}

/// Plan text och delar. `made` = ett nyskrivet stycke (Kladds markörer `E002 n E003` är platshållare);
/// annars originalet, där `tokens` är markörernas XML i den ordning de står.
fn extract(xml: &str, tokens: &[&str], made: bool) -> Option<Ex> {
    let mut ex = Ex { plain: Vec::new(), pieces: Vec::new() };
    let mut tok_i = 0usize;
    let mut i = 0usize;
    let fixed = |ex: &mut Ex, c: char, token: bool| {
        let at = ex.plain.len();
        ex.plain.push(c);
        ex.pieces.push(Piece { chars: at..at + 1, kind: Kind::Fixed, token });
    };
    while i < xml.len() {
        let rest = &xml[i..];
        if made {
            if rest.starts_with('\u{E002}') {
                let e = rest.find('\u{E003}')?;
                fixed(&mut ex, FIXED, true);
                i += e + '\u{E003}'.len_utf8();
                continue;
            }
            if rest.starts_with('\u{E004}') {
                return None; // fotnotsreferens: skrivs om som förut
            }
        } else if tok_i < tokens.len() && rest.starts_with(tokens[tok_i]) && !tokens[tok_i].is_empty() {
            fixed(&mut ex, FIXED, true);
            i += tokens[tok_i].len();
            tok_i += 1;
            continue;
        }
        let Some(j) = rest.find(|c| c == '<' || (made && (c == '\u{E002}' || c == '\u{E004}'))) else { break };
        if j > 0 {
            i += j;
            continue;
        }
        if !rest.starts_with('<') {
            i += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let end = rest.find('>')?;
        let head = &rest[1..end];
        let selfclosing = head.ends_with('/');
        let name_end = head.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(head.len());
        let name = &head[..name_end];
        let open_end = i + end + 1;
        match name {
            "w:t" => {
                if selfclosing {
                    i = open_end;
                    continue;
                }
                let c = xml[open_end..].find("</w:t>")?;
                let chars = unescape(&xml[open_end..open_end + c]);
                let at = ex.plain.len();
                ex.plain.extend(chars.iter());
                ex.pieces.push(Piece { chars: at..ex.plain.len(), kind: Kind::Text { text: open_end..open_end + c, tag: i..open_end }, token: false });
                i = open_end + c + "</w:t>".len();
            }
            "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent" => {
                fixed(&mut ex, FIXED, false);
                i = if selfclosing { open_end } else { after_close(xml, open_end, name)? };
            }
            "w:tab" => {
                fixed(&mut ex, '\t', false);
                i = open_end;
            }
            "w:br" | "w:cr" => {
                fixed(&mut ex, '\n', false);
                i = open_end;
            }
            "w:sym" | "w:noBreakHyphen" | "w:softHyphen" | "w:ptab" => {
                fixed(&mut ex, FIXED, false);
                i = open_end;
            }
            // Sådant som skrivs om av andra delar av skrivaren: lämna stycket åt den.
            "w:fldSimple" | "w:fldChar" | "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" | "w:footnoteReference" | "w:endnoteReference" => return None,
            // Kommentarsområden och -hänvisningar: som markörer (ny text får hoppa över dem), de hör ihop med kommentarsdelen.
            "w:commentReference" | "w:commentRangeStart" | "w:commentRangeEnd" => {
                fixed(&mut ex, FIXED, true);
                i = open_end;
            }
            "w:delText" | "w:instrText" => {
                i = if selfclosing { open_end } else { after_close(xml, open_end, name)? };
            }
            _ => i = open_end,
        }
    }
    if !made && tok_i != tokens.len() {
        return None;
    }
    Some(ex)
}

/// Tecken som inte betyder något i Markdown: en ändring med bara sådana är en ren textändring.
fn plain_md_char(c: char) -> bool {
    !matches!(c, '*' | '_' | '~' | '`' | '<' | '>' | '[' | ']' | '\\' | '&' | '|' | '!' | '#' | '\n' | '\r' | '\u{E002}' | '\u{E003}' | '\u{E004}' | '\u{E005}')
}

/// Gemensamt prefix och suffix (i tecken) mellan två sekvenser; ger (prefixlängd, suffixlängd).
fn common<T: PartialEq>(a: &[T], b: &[T]) -> (usize, usize) {
    let p = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let max_s = a.len().min(b.len()) - p;
    let s = a.iter().rev().zip(b.iter().rev()).take(max_s).take_while(|(x, y)| x == y).count();
    (p, s)
}

/// Provens strömbrytare i processen (slumpprovet jämför med och utan lagning).
#[cfg(test)]
pub static NO_PATCH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lagar originalstycket `orig` till det nyskrivna `made`. `old_key`/`new_key` är styckets Markdown före och efter
/// ändringen; `tokens` är XML:en för markörerna i `old_key`, i ordning. `None` om ändringen inte är en ren textändring.
pub fn patch(orig: &str, made: &str, old_key: &str, new_key: &str, tokens: &[&str]) -> Option<String> {
    // Provens strömbrytare (jämförelse med och utan lagning): `KLADD_NO_PATCH=1`.
    #[cfg(test)]
    if std::env::var_os("KLADD_NO_PATCH").is_some() || NO_PATCH.load(std::sync::atomic::Ordering::Relaxed) {
        return None;
    }
    let r = patch_inner(orig, made, old_key, new_key, tokens);
    if std::env::var_os("KLADD_PATCH_DEBUG").is_some() && r.is_none() {
        eprintln!("LAGNING AVSLAG\n  gammal: {old_key:?}\n  ny: {new_key:?}\n  orig: {}\n  made: {}", orig.chars().take(500).collect::<String>(), made.chars().take(400).collect::<String>());
    }
    r
}

macro_rules! bail {
    ($l:expr) => {{
        if std::env::var_os("KLADD_PATCH_DEBUG").is_some() {
            eprintln!("  avslag vid rad {}", $l);
        }
        return None;
    }};
}

fn patch_inner(orig: &str, made: &str, old_key: &str, new_key: &str, tokens: &[&str]) -> Option<String> {
    // Bara ett enda stycke: i en tabell kunde ny text vid en cellgräns hamna i fel cell (platta texten har inga
    // cellgränser), så tabeller skrivs om som förut.
    let is_para = |x: &str| x.starts_with("<w:p>") || x.starts_with("<w:p ");
    if !is_para(orig.trim_start()) || !is_para(made.trim_start()) || orig.contains("<w:tc>") || orig.contains("<w:tc ") || orig.contains("<w:tbl") {
        bail!("inget stycke");
    }
    let (ok, nk): (Vec<char>, Vec<char>) = (old_key.chars().collect(), new_key.chars().collect());
    let (mp, ms) = common(&ok, &nk);
    if !ok[mp..ok.len() - ms].iter().chain(&nk[mp..nk.len() - ms]).all(|c| plain_md_char(*c)) {
        bail!(line!());
    }
    let Some(eo) = extract(orig, tokens, false) else { bail!("extract orig") };
    let Some(en) = extract(made, &[], true) else { bail!("extract made") };
    if eo.plain == en.plain {
        bail!(line!());
    }
    let (p, s) = common(&eo.plain, &en.plain);
    let (a, b_old) = (p, eo.plain.len() - s);
    let ins: Vec<char> = en.plain[p..en.plain.len() - s].to_vec();
    // Den plana skillnaden ska vara exakt det som skrevs i Markdown (annars skiljer sig originalets och det nyskrivna
    // styckets text åt på fler ställen, t.ex. sammanslagna körningar, och lagningen skulle slå ihop och tappa format).
    let (md_old, md_new): (&[char], &[char]) = (&ok[mp..ok.len() - ms], &nk[mp..nk.len() - ms]);
    if eo.plain[a..b_old] != *md_old || ins != md_new {
        bail!("plan skillnad skiljer sig från Markdown-ändringen");
    }
    if ins.iter().any(|c| matches!(*c, '\t' | '\n' | FIXED)) {
        bail!(line!());
    }
    let piece_of = |c: usize| eo.pieces.iter().position(|pc| pc.chars.contains(&c));
    // Borttagna tecken måste vara text; var den nya texten hamnar avgör formatet den ärver.
    for c in a..b_old {
        if !matches!(eo.pieces[piece_of(c)?].kind, Kind::Text { .. }) {
            bail!(line!());
        }
    }
    let is_text = |pi: usize| matches!(eo.pieces[pi].kind, Kind::Text { .. });
    // (del, tecken före infogningen i delen)
    let anchor: Option<(usize, usize)> = if b_old > a {
        piece_of(a).map(|pi| (pi, a - eo.pieces[pi].chars.start))
    } else {
        // Ren infogning: i texten till vänster (annars till höger), förbi Kladds markörer.
        let mut pi = piece_of(a.wrapping_sub(1)).filter(|_| a > 0);
        while let Some(i) = pi {
            if is_text(i) || !eo.pieces[i].token {
                break;
            }
            pi = i.checked_sub(1);
        }
        match pi.filter(|i| is_text(*i)) {
            Some(i) => Some((i, eo.pieces[i].chars.len())),
            None => {
                let mut ni = piece_of(a).filter(|_| a < eo.plain.len());
                while let Some(i) = ni {
                    if is_text(i) || !eo.pieces[i].token {
                        break;
                    }
                    ni = (i + 1 < eo.pieces.len()).then_some(i + 1);
                }
                ni.filter(|i| is_text(*i)).map(|i| (i, 0))
            }
        }
    };
    if !ins.is_empty() {
        anchor?;
    }
    // Nya tecken per del.
    let mut edits: Vec<(usize, Vec<char>)> = Vec::new();
    for (pi, pc) in eo.pieces.iter().enumerate() {
        let Kind::Text { .. } = pc.kind else { continue };
        let mut chars: Vec<char> = eo.plain[pc.chars.clone()].to_vec();
        let mut changed = false;
        // Borttagning: tecknen i [a, b_old) som ligger i delen.
        let (lo, hi) = (a.max(pc.chars.start), b_old.min(pc.chars.end));
        let mut at = anchor.filter(|(api, _)| *api == pi).map(|(_, off)| off);
        if lo < hi {
            chars.drain(lo - pc.chars.start..hi - pc.chars.start);
            changed = true;
            // Infogningen hamnar där de borttagna tecknen började (positionen räknas före borttagningen).
        }
        if let Some(off) = at.take() {
            if !ins.is_empty() {
                let off = off.min(chars.len());
                for (k, c) in ins.iter().enumerate() {
                    chars.insert(off + k, *c);
                }
                changed = true;
            }
        }
        if changed {
            edits.push((pi, chars));
        }
    }
    // Skriv in ändringarna bakifrån så att byteintervallen gäller.
    let mut out = orig.to_owned();
    edits.sort_by_key(|(pi, _)| std::cmp::Reverse(*pi));
    for (pi, chars) in edits {
        let Kind::Text { text, tag } = &eo.pieces[pi].kind else { continue };
        let needs_space = chars.first().is_some_and(|c| c.is_whitespace()) || chars.last().is_some_and(|c| c.is_whitespace());
        let tag_txt = &orig[tag.clone()];
        let new_tag = if needs_space && !tag_txt.contains("xml:space") { format!("{} xml:space=\"preserve\">", tag_txt.trim_end_matches('>')) } else { tag_txt.to_owned() };
        out.replace_range(text.clone(), &escape(&chars));
        out.replace_range(tag.clone(), &new_tag);
    }
    // Kontroll: den lagade XML:ens plana text är exakt den nya.
    let Some(check) = extract(&out, tokens, false) else { bail!("extract efter") };
    // Ny text kan ha hamnat före en markör i stället för efter den: markörernas läge mot texten räknas inte.
    let without_tokens = |e: &Ex| -> Vec<char> { e.pieces.iter().filter(|p| !p.token).flat_map(|p| e.plain[p.chars.clone()].iter().copied()).collect() };
    if without_tokens(&check) != without_tokens(&en) {
        bail!("plan text efter");
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const P: &str = r#"<w:p><w:pPr><w:pStyle w:val="X"/></w:pPr><w:r><w:rPr><w:lang w:val="sv-SE"/></w:rPr><w:t xml:space="preserve">Hej </w:t></w:r><w:hyperlink w:anchor="mål"><w:r><w:rPr><w:rFonts w:eastAsiaTheme="minorEastAsia"/></w:rPr><w:t>länk</w:t></w:r></w:hyperlink><w:r><w:t xml:space="preserve"> slut</w:t></w:r></w:p>"#;

    fn made(text: &str) -> String {
        format!("<w:p><w:r><w:t xml:space=\"preserve\">{text}</w:t></w:r></w:p>")
    }

    #[test]
    fn text_i_lank_och_vanlig_text_andras_utan_att_formatet_tappas() {
        let out = patch(P, &made("Hej kära länk slut"), "Hej länk slut", "Hej kära länk slut", &[]).unwrap();
        assert!(out.contains("<w:lang w:val=\"sv-SE\"/>") && out.contains("w:anchor=\"mål\"") && out.contains("w:eastAsiaTheme"), "{out}");
        assert!(out.contains(">Hej kära </w:t>"), "{out}");
        // Ny text i länken stannar i länken och ärver dess körning.
        let out = patch(P, &made("Hej länkar slut"), "Hej länk slut", "Hej länkar slut", &[]).unwrap();
        assert!(out.contains("<w:t>länkar</w:t></w:r></w:hyperlink>"), "{out}");
        // Borttagning över flera körningar.
        let out = patch(P, &made("Hej ut"), "Hej länk slut", "Hej ut", &[]).unwrap();
        assert!(out.contains("w:anchor") && out.contains("<w:t></w:t>") && out.contains(">ut</w:t>"), "{out}");
    }

    #[test]
    fn formatandring_och_andring_av_markorer_ger_ingen_lagning() {
        // Fetstil (ny `**` i Markdown) är inte en ren textändring.
        assert!(patch(P, &made("Hej länk slut"), "Hej länk slut", "Hej **länk** slut", &[]).is_none());
        // Samma text men annan Markdown.
        assert!(patch(P, &made("Hej länk slut"), "Hej länk slut", "Hej länk slut ", &[]).is_none());
    }

    /// Slumpprov: skiljer sig det nyskrivna styckets text från originalets på fler ställen än den skrivna ändringen
    /// (sammanslagna körningar, ett tecken som saknas) ska stycket skrivas om, inte lagas (annars slås körningarna
    /// ihop och formatet tappas).
    #[test]
    fn skillnad_utover_det_skrivna_ger_ingen_lagning() {
        let orig = r#"<w:p><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>röd</w:t></w:r><w:r><w:t xml:space="preserve"> text</w:t></w:r></w:p>"#;
        // Mellanslaget saknas i det nyskrivna stycket men inte i Markdown-ändringen.
        assert!(patch(orig, &made("rödZtext"), "röd text", "rödZ text", &[]).is_none());
        // Den rena ändringen lagas och behåller färgen.
        let ok = patch(orig, &made("rödZ text"), "röd text", "rödZ text", &[]).unwrap();
        assert!(ok.contains("FF0000") && ok.contains("rödZ"), "{ok}");
    }

    #[test]
    fn markorer_och_tabbar_hanterar_platshallare() {
        let orig = "<w:p><w:r><w:t>A</w:t></w:r><w:bookmarkStart w:id=\"1\" w:name=\"b\"/><w:r><w:t>B</w:t></w:r></w:p>";
        let made = "<w:p><w:r><w:t>AX</w:t></w:r>\u{E002}0\u{E003}<w:r><w:t>B</w:t></w:r></w:p>";
        let out = patch(orig, made, "A<!--k:0-->B", "AX<!--k:0-->B", &["<w:bookmarkStart w:id=\"1\" w:name=\"b\"/>"]).unwrap();
        assert!(out.contains("<w:t>AX</w:t>") && out.contains("w:bookmarkStart"), "{out}");
    }
}
