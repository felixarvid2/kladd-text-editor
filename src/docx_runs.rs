//! Körningsbevarande ändring av ett stycke.
//!
//! Skriver Kladd om ett ändrat stycke från Markdown förloras allt Markdown saknar: språk (`w:lang`), typsnittsdetaljer
//! (`w:rFonts`), teckenformatmallar, interna länkar (`w:hyperlink w:anchor`) och ritningsdetaljer. Därför lagas i
//! stället originalstycket: texten i `w:t` ändras där den ändrats, resten av XML:en lämnas orörd, och ny text hamnar i
//! körningen den skrevs i och ärver dess format.
//!
//! Metoden: ur originalets XML och ur det nyskrivna stycket tas samma "platta text" (texten i `w:t`, med en
//! platshållare för varje tabb, radbrytning, ritning, fotnotsreferens och Kladds markörer; ett enkelt fält
//! `w:fldSimple` räknas som start- och slutmarkör runt resultatet). Skillnaden mellan dem är ett enda stycke
//! (gemensamt före och efter); det måste ligga i vanlig text i båda Markdown-raderna. Text i spårade ändringar
//! (`w:ins`, `w:del`) rörs aldrig. Efteråt kontrolleras att den lagade XML:ens plana text är exakt den nya; annars
//! faller anroparen tillbaka på att skriva om stycket.
//!
//! Teckenformat (fetstil, kursiv, understrykning, genomstrykning, kod): Markdown-ändringen får innehålla `**`, `*`,
//! `~~`, `<u>` och backticks. Det gamla stycket skrivs då ur sin Markdown av samma skrivare (`old_made`), och skillnaden
//! mellan det och det nya stycket per tecken avgör vilka format som ska växlas; körningen delas vid områdets gränser
//! och bara `w:rPr`-elementen för formatet byts (övriga egenskaper består). Det som Markdown säger gäller, inte
//! körningens mallar (`Strong`): ett avslaget format skrivs som uttryckligt `val="0"`.
//!
//! Tabeller lagas cell för cell ([`patch_table`]): ändras bara en cells text lagas dess enda stycke.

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
    /// Körningens direkta teckenformat (`B`, `I`, `U`, `S`, `C`) för text, tabb och radbrytning; annars `None`.
    fl: Option<u8>,
    /// Körningen (index i `Ex::runs`) som delen ligger i.
    run: usize,
    /// Delens byteintervall i XML:en (`w:t` med taggar, `w:tab`, `w:br`).
    span: Range<usize>,
    /// Delen ligger i en spårad ändring (`w:ins`, `w:del`, `w:moveFrom`, `w:moveTo`): den ändras aldrig här.
    tracked: bool,
}

/// En körning (`w:r`) i originalet: startaggen och dess `w:rPr`.
struct RunInfo {
    open: Range<usize>,
    /// Hela `<w:rPr>…</w:rPr>` (eller `<w:rPr/>`).
    rpr: Option<Range<usize>>,
    /// `w:rPr` innehåller spårad formatändring: format ska inte ändras här.
    bad: bool,
    /// Körningens direkta teckenformat.
    fl: u8,
}

struct Ex {
    plain: Vec<char>,
    pieces: Vec<Piece>,
    runs: Vec<RunInfo>,
}

/// Teckenformat som Markdown uttrycker (direkta egenskaper i körningen).
const B: u8 = 1;
const I: u8 = 2;
const U: u8 = 4;
const S: u8 = 8;
const C: u8 = 16;
const FMT: u8 = B | I | U | S | C;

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
    let mut ex = Ex { plain: Vec::new(), pieces: Vec::new(), runs: Vec::new() };
    let mut tok_i = 0usize;
    let mut i = 0usize;
    let mut cur_run = usize::MAX;
    let mut simple_open = 0usize;
    // Djup i spårade ändringar (`w:ins`/`w:del`/…): text där ändras inte, och ny text får inte hamna där.
    let mut tracked = 0usize;
    let fixed = |ex: &mut Ex, c: char, token: bool| {
        let at = ex.plain.len();
        ex.plain.push(c);
        ex.pieces.push(Piece { chars: at..at + 1, kind: Kind::Fixed, token, fl: None, run: usize::MAX, span: 0..0, tracked: false });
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
                return None; // en referens utanför sin tagg: inte det Kladd skriver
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
                let end = open_end + c + "</w:t>".len();
                let fl = ex.runs.get(cur_run).map(|r| r.fl);
                ex.pieces.push(Piece { chars: at..ex.plain.len(), kind: Kind::Text { text: open_end..open_end + c, tag: i..open_end }, token: false, fl, run: cur_run, span: i..end, tracked: tracked > 0 });
                i = end;
            }
            "w:r" if !selfclosing => {
                // Blanktecken mellan taggarna (formaterad XML) hör till det som sitter före `w:rPr`.
                let at = open_end + (xml.len() - open_end - xml[open_end..].trim_start().len());
                let after = &xml[at..];
                let rpr = if after.starts_with("<w:rPr>") {
                    Some(at..at + after.find("</w:rPr>")? + "</w:rPr>".len())
                } else if after.starts_with("<w:rPr/>") {
                    Some(at..at + "<w:rPr/>".len())
                } else {
                    None
                };
                let chunk = rpr.as_ref().map_or("", |r| &xml[r.clone()]);
                let bad = chunk.contains("<w:rPrChange");
                let fl = if bad { 0 } else { rpr_flags(chunk) };
                ex.runs.push(RunInfo { open: i..open_end, rpr, bad, fl });
                cur_run = ex.runs.len() - 1;
                i = open_end;
            }
            "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent" => {
                fixed(&mut ex, FIXED, false);
                i = if selfclosing { open_end } else { after_close(xml, open_end, name)? };
            }
            "w:tab" | "w:br" | "w:cr" => {
                fixed(&mut ex, if name == "w:tab" { '\t' } else { '\n' }, false);
                if let (Some(r), Some(p)) = (ex.runs.get(cur_run), ex.pieces.last_mut()) {
                    (p.fl, p.run, p.span, p.tracked) = (Some(r.fl), cur_run, i..open_end, tracked > 0);
                }
                i = open_end;
            }
            "w:sym" | "w:noBreakHyphen" | "w:softHyphen" | "w:ptab" => {
                fixed(&mut ex, FIXED, false);
                i = open_end;
            }
            // Sådant som skrivs om av andra delar av skrivaren: lämna stycket åt den.
            // Enkelt fält: Kladd läser det som en startmarkör, resultatet och en slutmarkör. Markörerna räknas här in
            // vid fältets start- och sluttagg; resultatets text går att ändra som annan text.
            "w:fldSimple" if !made && !selfclosing => {
                let t = tokens.get(tok_i)?;
                if !t.starts_with("<w:r><w:fldChar w:fldCharType=\"begin\"/>") || !t.ends_with("<w:fldChar w:fldCharType=\"separate\"/></w:r>") {
                    return None;
                }
                fixed(&mut ex, FIXED, true);
                tok_i += 1;
                simple_open += 1;
                i = open_end;
            }
            // (Sluttaggar har tomt namn här.)
            "" if head == "/w:fldSimple" && !made && simple_open > 0 => {
                if *tokens.get(tok_i)? != "<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>" {
                    return None;
                }
                fixed(&mut ex, FIXED, true);
                tok_i += 1;
                simple_open -= 1;
                i = open_end;
            }
            // Fotnots- och slutnotsreferenser är oredigerbara platshållare (som ritningar); noterna själva hör till
            // `footnotes.xml`.
            "w:footnoteReference" | "w:endnoteReference" => {
                fixed(&mut ex, FIXED, false);
                i = open_end;
            }
            // Spårade ändringar (både i styckemarkeringen och runt körningar): genomskinliga, men text i dem rörs inte.
            "w:ins" | "w:del" | "w:moveFrom" | "w:moveTo" => {
                if !selfclosing {
                    tracked += 1;
                }
                i = open_end;
            }
            "" if matches!(head, "/w:ins" | "/w:del" | "/w:moveFrom" | "/w:moveTo") => {
                tracked = tracked.saturating_sub(1);
                i = open_end;
            }
            "w:fldSimple" | "w:fldChar" => return None,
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

/// Toppnivåelementen i en `w:rPr` (namn och byteintervall i `inner`); `None` om den inte går att tolka.
fn rpr_children(inner: &str) -> Option<Vec<(&str, Range<usize>)>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    loop {
        let rest = &inner[i..];
        let skip = rest.len() - rest.trim_start().len();
        i += skip;
        let rest = &inner[i..];
        if rest.is_empty() {
            return Some(out);
        }
        if !rest.starts_with('<') || rest.starts_with("</") {
            return None;
        }
        let end = rest.find('>')?;
        let head = &rest[1..end];
        let name_end = head.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(head.len());
        let name = &head[..name_end];
        let stop = if head.ends_with('/') { i + end + 1 } else { after_close(inner, i + end + 1, name)? };
        out.push((name, i..stop));
        i = stop;
    }
}

/// Värdet i `w:val="…"` i ett element.
fn val_of(el: &str) -> Option<&str> {
    let i = el.find("w:val=\"")? + "w:val=\"".len();
    Some(&el[i..i + el[i..].find('"')?])
}

/// Elementen som sätter ett format: Kladds läsare låter det sista av dem gälla (`w:b` och `w:bCs`, `w:i` och `w:iCs`,
/// `w:strike` och `w:dstrike`).
const FLAG_ELS: [(u8, &[&str]); 4] = [(B, &["w:b", "w:bCs"]), (I, &["w:i", "w:iCs"]), (S, &["w:strike", "w:dstrike"]), (U, &["w:u"])];

/// De teckenformat (`B`, `I`, `U`, `S`, `C`) en `w:rPr` sätter direkt, som Kladds läsare tolkar dem.
fn rpr_flags(rpr: &str) -> u8 {
    let inner = rpr.strip_prefix("<w:rPr>").and_then(|r| r.strip_suffix("</w:rPr>")).unwrap_or("");
    let Some(ch) = rpr_children(inner) else { return 0 };
    let mut f = 0u8;
    for (name, r) in ch {
        let el = &inner[r];
        let on = !matches!(val_of(el), Some("0" | "false" | "off" | "none"));
        if let Some((bit, _)) = FLAG_ELS.iter().find(|(_, ns)| ns.contains(&name)) {
            f = if on { f | bit } else { f & !bit };
        } else if name == "w:rStyle" {
            f = if val_of(el) == Some("CodeChar") { f | C } else { f & !C };
        }
    }
    f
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

/// Provens strömbrytare (jämförelse med och utan lagning): `KLADD_NO_PATCH=1`.
fn disabled() -> bool {
    #[cfg(test)]
    if std::env::var_os("KLADD_NO_PATCH").is_some() || NO_PATCH.load(std::sync::atomic::Ordering::Relaxed) {
        return true;
    }
    false
}

/// Lagar originalstycket `orig` till det nyskrivna `made`. `old_key`/`new_key` är styckets Markdown före och efter
/// ändringen; `tokens` är XML:en för markörerna i `old_key`, i ordning. `None` om ändringen inte är en ren textändring.
pub fn patch(orig: &str, made: &str, old_made: Option<&str>, old_key: &str, new_key: &str, tokens: &[&str]) -> Option<String> {
    if disabled() {
        return None;
    }
    let r = patch_inner(orig, made, old_made, old_key, new_key, tokens, false);
    if r.is_some() && ["<w:fldSimple", "<w:footnoteReference", "<w:endnoteReference"].iter().any(|k| orig.contains(k)) {
        count(Count::Field);
    }
    if r.is_some() && ["</w:ins>", "</w:del>", "</w:moveFrom>", "</w:moveTo>"].iter().any(|k| orig.contains(k)) {
        count(Count::Tracked);
    }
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

/// Lagar originaltabellen `orig` till den nyskrivna `made` när bara texten i en enda cell ändrats. `old_key`/`new_key`
/// är tabellens Markdown före och efter; `tok` ger markörernas XML. Övriga celler, radernas och tabellens egenskaper
/// lämnas orörda. `None` om ändringen rör mer än en cell, tabellens form eller något annat än cellens enda stycke.
pub fn patch_table(orig: &str, made: &str, old_made: Option<&str>, old_key: &str, new_key: &str, tok: &dyn Fn(usize) -> Option<String>) -> Option<String> {
    if disabled() {
        return None;
    }
    let r = table_inner(orig, made, old_made, old_key, new_key, tok);
    if std::env::var_os("KLADD_PATCH_DEBUG").is_some() && r.is_none() {
        eprintln!("TABELLAGNING AVSLAG\n  gammal: {old_key:?}\n  ny: {new_key:?}");
    }
    if r.is_some() {
        count(Count::Cell);
    }
    r
}

/// Barnen `name` direkt under en förälder (inre intervallet `from..to`) och namnen på alla barn.
fn kids<'a>(xml: &'a str, from: usize, to: usize, name: &str) -> Option<(Vec<Range<usize>>, Vec<&'a str>)> {
    let (mut found, mut names) = (Vec::new(), Vec::new());
    let mut i = from;
    while i < to {
        let Some(lt) = xml[i..to].find('<') else { break };
        i += lt;
        let rest = &xml[i..to];
        if rest.starts_with("</") || rest.starts_with("<!") || rest.starts_with("<?") {
            return None;
        }
        let end = rest.find('>')?;
        let head = &rest[1..end];
        let nm = &head[..head.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(head.len())];
        let stop = if head.ends_with('/') { i + end + 1 } else { after_close(xml, i + end + 1, nm)? };
        if nm == name {
            found.push(i..stop);
        }
        names.push(nm);
        i = stop;
    }
    Some((found, names))
}

/// Cellernas stycken i en tabell: per rad och cell byteintervallet för cellens enda `w:p`.
fn table_paras(xml: &str) -> Option<Vec<Vec<Range<usize>>>> {
    let st = xml.find("<w:tbl")?;
    let open_end = st + xml[st..].find('>')? + 1;
    let close = xml.rfind("</w:tbl>")?;
    let (rows, _) = kids(xml, open_end, close, "w:tr")?;
    let mut out = Vec::new();
    for r in rows {
        let ro = r.start + xml[r.start..].find('>')? + 1;
        let (cells, names) = kids(xml, ro, r.end - "</w:tr>".len(), "w:tc")?;
        if names.iter().any(|n| !matches!(*n, "w:trPr" | "w:tc" | "w:tblPrEx")) {
            return None;
        }
        let mut row = Vec::new();
        for c in cells {
            let co = c.start + xml[c.start..].find('>')? + 1;
            let (ps, names) = kids(xml, co, c.end - "</w:tc>".len(), "w:p")?;
            if ps.len() != 1 || names.iter().any(|n| !matches!(*n, "w:tcPr" | "w:p")) {
                return None;
            }
            row.push(ps[0].clone());
        }
        out.push(row);
    }
    Some(out)
}

/// Tabellens Markdown som celltexter per rad (avgränsarraden utanför) och avgränsarraden.
fn table_cells(key: &str) -> Option<(Vec<Vec<String>>, String)> {
    let lines: Vec<&str> = key.split('\n').collect();
    if lines.len() < 2 || lines.iter().any(|l| !l.starts_with('|') || !l.ends_with('|') || l.contains("\\|") || l.contains("||")) {
        return None;
    }
    let rows = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != 1)
        .map(|(_, l)| l[1..l.len() - 1].split('|').map(|c| c.trim().to_owned()).collect())
        .collect();
    Some((rows, lines[1].to_owned()))
}

fn table_inner(orig: &str, made: &str, old_made: Option<&str>, old_key: &str, new_key: &str, tok: &dyn Fn(usize) -> Option<String>) -> Option<String> {
    let is_tbl = |x: &str| x.trim_start().starts_with("<w:tbl>") || x.trim_start().starts_with("<w:tbl ");
    let one = |x: &str| x.matches("<w:tbl>").count() + x.matches("<w:tbl ").count() == 1;
    let old_made = old_made?;
    // Bara en enkel tabell: ingen nästlad, inga sammanslagna celler, inga spårade ändringar eller innehållskontroller.
    if ![orig, made, old_made].iter().all(|x| is_tbl(x) && one(x)) || ["gridSpan", "vMerge", "hMerge", "<w:sdt", "<w:ins ", "<w:del "].iter().any(|k| orig.contains(k)) {
        bail!("inte en enkel tabell");
    }
    let ((oc, osep), (nc, nsep)) = (table_cells(old_key)?, table_cells(new_key)?);
    if osep != nsep || oc.len() != nc.len() || oc.iter().zip(&nc).any(|(a, b)| a.len() != b.len()) {
        bail!("tabellens form ändras");
    }
    let (go, gm, gw) = (table_paras(orig)?, table_paras(made)?, table_paras(old_made)?);
    let shape = |g: &Vec<Vec<Range<usize>>>| g.iter().map(Vec::len).collect::<Vec<_>>();
    if shape(&go) != shape(&gm) || shape(&go) != shape(&gw) || shape(&go) != oc.iter().map(Vec::len).collect::<Vec<_>>() {
        bail!("cellerna stämmer inte med Markdown");
    }
    let diff: Vec<(usize, usize)> = (0..oc.len()).flat_map(|r| (0..oc[r].len()).map(move |c| (r, c))).filter(|(r, c)| oc[*r][*c] != nc[*r][*c]).collect();
    let [(r, c)] = diff[..] else { bail!("inte exakt en cell ändrad") };
    let (old_cell, new_cell) = (&oc[r][c], &nc[r][c]);
    // Markörerna i cellen (`<!--k:N-->`), i ordning.
    let mut toks: Vec<String> = Vec::new();
    for part in old_cell.split("<!--k:").skip(1) {
        let id: usize = part.split("-->").next()?.parse().ok()?;
        toks.push(tok(id)?);
    }
    let toks: Vec<&str> = toks.iter().map(String::as_str).collect();
    let (po, pm, pw) = (&go[r][c], &gm[r][c], &gw[r][c]);
    let p = patch_inner(&orig[po.clone()], &made[pm.clone()], Some(&old_made[pw.clone()]), old_cell, new_cell, &toks, r == 0)?;
    Some(format!("{}{p}{}", &orig[..po.start], &orig[po.end..]))
}

/// `text_only`: ingen formatändring får lagas (rubrikceller, där Kladd lägger fetstil själv).
fn patch_inner(orig: &str, made: &str, old_made: Option<&str>, old_key: &str, new_key: &str, tokens: &[&str], text_only: bool) -> Option<String> {
    // Bara ett enda stycke: i en tabell kunde ny text vid en cellgräns hamna i fel cell (platta texten har inga
    // cellgränser), så tabeller lagas cell för cell i [`patch_table`].
    let is_para = |x: &str| x.starts_with("<w:p>") || x.starts_with("<w:p ");
    if !is_para(orig.trim_start()) || !is_para(made.trim_start()) || orig.contains("<w:tc>") || orig.contains("<w:tc ") || orig.contains("<w:tbl") {
        bail!("inget stycke");
    }
    let (ok, nk): (Vec<char>, Vec<char>) = (old_key.chars().collect(), new_key.chars().collect());
    let (mp, ms) = common(&ok, &nk);
    // Teckenformat (fetstil, kursiv, understrykning, genomstrykning, kod) ändras med tecken i Markdown-ändringen. Av
    // HTML duger bara hela `<u>` och `</u>` (annan HTML, länkar och bilder ger mer än ett formatbyte).
    let (mut fmt_md, mut md_ok) = (false, true);
    for h in [&ok[mp..ok.len() - ms], &nk[mp..nk.len() - ms]] {
        let s: String = h.iter().collect();
        let (stripped, tags) = (s.replace("<u>", "").replace("</u>", ""), s.contains("<u>") || s.contains("</u>"));
        fmt_md |= tags || stripped.contains(['*', '_', '~', '`']);
        md_ok &= stripped.chars().all(|c| plain_md_char(c) || matches!(c, '*' | '_' | '~' | '`'));
    }
    if !md_ok || (fmt_md && text_only) {
        bail!(line!());
    }
    let mut append_run = false;
    // Ren infogning: ny text hamnar i texten till vänster. Står Markdown-tecknet före en länk-, `ins`- eller `del`-gräns
    // (`)`, `]`, `>`) är det oklart om texten hör hemma i eller utanför den, och då skrivs stycket om.
    if ok.len() == mp + ms {
        let before: String = nk[..mp].iter().collect();
        let mut b = before.as_str();
        while b.ends_with("-->") {
            match b.rfind("<!--k:") {
                Some(i) if !b[i..b.len() - 3].contains("-->") => b = &b[..i],
                _ => break,
            }
        }
        let after = nk.get(nk.len() - ms).copied();
        let unclear = if b.is_empty() { after.is_some_and(|c| matches!(c, '[' | '<' | '(')) } else { b.ends_with([')', ']', '>']) && !b.ends_with("</u>") };
        if unclear {
            // Sist i stycket är det tydligt: texten hör utanför länken, spannet eller ändringen, i en egen körning.
            if ms != 0 || fmt_md {
                bail!("ny text vid en länk- eller ändringsgräns");
            }
            append_run = true;
        }
    }
    let Some(eo) = extract(orig, tokens, false) else { bail!("extract orig") };
    let Some(en) = extract(made, &[], true) else { bail!("extract made") };
    // Samma stycke före ändringen, ur Markdown: det Markdown säger att formatet var (inte originalets mallar).
    let om = old_made.and_then(|m| extract(m, &[], true));
    if fmt_md && om.is_none() {
        bail!("format utan gammal text");
    }
    if eo.plain == en.plain && !fmt_md {
        bail!(line!());
    }
    let (p, s) = common(&eo.plain, &en.plain);
    let (a, b_old) = (p, eo.plain.len() - s);
    let ins: Vec<char> = en.plain[p..en.plain.len() - s].to_vec();
    // Den plana skillnaden ska vara exakt det som skrevs i Markdown (annars skiljer sig originalets och det nyskrivna
    // styckets text åt på fler ställen, t.ex. sammanslagna körningar, och lagningen skulle slå ihop och tappa format).
    let (md_old, md_new): (&[char], &[char]) = (&ok[mp..ok.len() - ms], &nk[mp..nk.len() - ms]);
    if !fmt_md && (eo.plain[a..b_old] != *md_old || ins != md_new) {
        bail!("plan skillnad skiljer sig från Markdown-ändringen");
    }
    if ins.iter().any(|c| matches!(*c, '\t' | '\n' | FIXED)) {
        bail!(line!());
    }
    let piece_of = |c: usize| eo.pieces.iter().position(|pc| pc.chars.contains(&c));
    // Borttagna tecken måste vara text; var den nya texten hamnar avgör formatet den ärver.
    for c in a..b_old {
        let pc = &eo.pieces[piece_of(c)?];
        if !matches!(pc.kind, Kind::Text { .. }) || pc.tracked {
            bail!("tecken i spårad ändring eller som inte är text");
        }
    }
    let is_text = |pi: usize| matches!(eo.pieces[pi].kind, Kind::Text { .. }) && !eo.pieces[pi].tracked;
    // (del, tecken före infogningen i delen)
    let anchor: Option<(usize, usize)> = if b_old > a {
        piece_of(a).map(|pi| (pi, a - eo.pieces[pi].chars.start))
    } else {
        // Ren infogning: i texten till vänster (annars till höger), förbi Kladds markörer.
        let left = piece_of(a.wrapping_sub(1)).filter(|_| a > 0);
        let mut pi = left;
        while let Some(i) = pi {
            if is_text(i) || !eo.pieces[i].token {
                break;
            }
            pi = i.checked_sub(1);
        }
        // Ligger nya texten intill en spårad ändring hör den hemma i den eller utanför: oklart, så stycket skrivs om.
        if pi.is_some_and(|i| matches!(eo.pieces[i].kind, Kind::Text { .. }) && eo.pieces[i].tracked) {
            bail!("ny text intill spårad ändring");
        }
        match pi.filter(|i| is_text(*i)) {
            // Mitt i en del: där tecknet före slutar; efter förbihoppade markörer: sist i delen.
            Some(i) if Some(i) == left => Some((i, a - eo.pieces[i].chars.start)),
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
    // Nytt tillägg sist skrivs som en egen körning: den ärver inget.
    let anchor = if append_run { None } else { anchor };
    if !ins.is_empty() && !append_run {
        anchor?;
    }
    if append_run && (a != eo.plain.len() || b_old != a || ins.is_empty()) {
        bail!("tillägg sist men inte sist i texten");
    }
    // Tecknet i originalet vars körning den nya texten hamnar i (för att veta vilket format den ärver).
    let anchor_char = anchor.and_then(|(pi, off)| {
        let pc = &eo.pieces[pi];
        (!pc.chars.is_empty()).then(|| if off > 0 { pc.chars.start + off - 1 } else { pc.chars.start })
    });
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
    if append_run {
        let at = orig.rfind("</w:p>")?;
        out.insert_str(at, &format!("<w:r><w:t xml:space=\"preserve\">{}</w:t></w:r>", escape(&ins)));
    }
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
        if std::env::var_os("KLADD_PATCH_DEBUG").is_some() {
            eprintln!("  efter: {:?}\n  ny:    {:?}\n  ut: {out}", without_tokens(&check).iter().collect::<String>(), without_tokens(&en).iter().collect::<String>());
        }
        bail!("plan text efter");
    }
    // Teckenformatet: ny text i en körning med annat format, och ändrade formatmarkörer, jämnas mot det nya stycket.
    let hunk = Hunk { a, b_old, ins: ins.len(), anchor_char };
    match om.as_ref().map(|om| reconcile(&eo, om, &check, &en, &out, tokens, &hunk)) {
        Some(Ok(Some(o))) => {
            count(Count::Format);
            Some(o)
        }
        Some(Err(why)) if fmt_md => bail!(why),
        None if fmt_md => bail!("format utan gammal text"),
        _ => {
            count(Count::Text);
            Some(out)
        }
    }
}

/// Provens räknare över lagningar per slag (för träffsiffran i slumpprovet).
#[cfg(test)]
pub static STATS: [std::sync::atomic::AtomicUsize; 5] = [const { std::sync::atomic::AtomicUsize::new(0) }; 5];

#[derive(Clone, Copy)]
#[allow(dead_code)]
enum Count {
    Text,
    Format,
    Cell,
    Field,
    Tracked,
}

fn count(_k: Count) {
    #[cfg(test)]
    STATS[_k as usize].fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

/// Textändringen i den plana texten: tecknen `a..b_old` ersätts av `ins` nya.
struct Hunk {
    a: usize,
    b_old: usize,
    ins: usize,
    /// Originaltecknet vars körning nya tecken hamnar i.
    anchor_char: Option<usize>,
}

/// Teckenformatet per tecken (`None` för det som inte bär format: ritningar, markörer).
fn char_fl(ex: &Ex) -> Vec<Option<u8>> {
    let mut v = vec![None; ex.plain.len()];
    for p in &ex.pieces {
        if !p.token {
            for c in p.chars.clone() {
                v[c] = p.fl;
            }
        }
    }
    v
}

/// Index i den plana texten för tecknen som inte är Kladds markörer.
fn non_token(ex: &Ex) -> Vec<usize> {
    let mut tok = vec![false; ex.plain.len()];
    for p in ex.pieces.iter().filter(|p| p.token) {
        for c in p.chars.clone() {
            tok[c] = true;
        }
    }
    (0..ex.plain.len()).filter(|c| !tok[*c]).collect()
}

/// Schemaordningen för `w:rPr`-barn (de som kan stå i en körning Kladd skriver eller läser).
fn rpr_order(name: &str) -> usize {
    const ORDER: [&str; 36] = [
        "w:rStyle", "w:rFonts", "w:b", "w:bCs", "w:i", "w:iCs", "w:caps", "w:smallCaps", "w:strike", "w:dstrike", "w:outline", "w:shadow", "w:emboss", "w:imprint",
        "w:noProof", "w:snapToGrid", "w:vanish", "w:webHidden", "w:color", "w:spacing", "w:w", "w:kern", "w:position", "w:sz", "w:szCs", "w:highlight", "w:u", "w:effect",
        "w:bdr", "w:shd", "w:fitText", "w:vertAlign", "w:rtl", "w:cs", "w:em", "w:lang",
    ];
    ORDER.iter().position(|n| *n == name).unwrap_or(ORDER.len())
}

/// Ny `w:rPr` där formaten i `t` är satta till det `want` säger. Ett avslaget format skrivs som uttryckligt `…val="0"`
/// (det kan komma från en mall); `None` om `w:rPr` inte går att ändra säkert.
fn set_flags(rpr: Option<&str>, t: u8, want: u8) -> Option<String> {
    let inner = match rpr {
        None => "",
        Some("<w:rPr/>") => "",
        Some(r) => r.strip_prefix("<w:rPr>")?.strip_suffix("</w:rPr>")?,
    };
    let mut els: Vec<(String, String)> = rpr_children(inner)?.into_iter().map(|(n, r)| (n.to_owned(), inner[r].to_owned())).collect();
    for (bit, names) in FLAG_ELS {
        if t & bit == 0 {
            continue;
        }
        let on = want & bit != 0;
        let form = |n: &str| match (n, on) {
            ("w:u", true) => "<w:u w:val=\"single\"/>".to_owned(),
            ("w:u", false) => "<w:u w:val=\"none\"/>".to_owned(),
            (n, true) => format!("<{n}/>"),
            (n, false) => format!("<{n} w:val=\"0\"/>"),
        };
        // Alla element som sätter formatet får samma värde (det sista gäller annars).
        let mut seen = false;
        for (n, x) in els.iter_mut().filter(|(n, _)| names.contains(&n.as_str())) {
            *x = form(n);
            seen = true;
        }
        if !seen {
            let at = els.iter().position(|(n, _)| rpr_order(n) > rpr_order(names[0])).unwrap_or(els.len());
            els.insert(at, (names[0].to_owned(), form(names[0])));
        }
    }
    if t & C != 0 {
        // Kodtecken: bara `CodeChar` som enda teckenmall (en annan mall, t.ex. länk, skulle förloras).
        match els.iter().position(|(n, _)| n == "w:rStyle") {
            Some(k) if want & C == 0 && val_of(&els[k].1) == Some("CodeChar") => {
                els.remove(k);
            }
            None if want & C != 0 => els.insert(0, ("w:rStyle".to_owned(), "<w:rStyle w:val=\"CodeChar\"/>".to_owned())),
            _ => return None,
        }
    }
    if els.is_empty() {
        return Some(String::new());
    }
    Some(format!("<w:rPr>{}</w:rPr>", els.iter().map(|(_, x)| x.as_str()).collect::<String>()))
}

/// Jämnar teckenformatet i den textlagade XML:en `out` mot det nya stycket `en`. `om` är det gamla stycket skrivet
/// ur sin Markdown: skillnaden mellan det och `en` (och inte originalets mallar) avgör vad som ändras.
fn reconcile(eo: &Ex, om: &Ex, chk: &Ex, en: &Ex, out: &str, tokens: &[&str], h: &Hunk) -> Result<Option<String>, &'static str> {
    if eo.plain != om.plain {
        return Err("gammal text skiljer sig från originalet");
    }
    let (eo_nt, en_nt, ch_nt) = (non_token(eo), non_token(en), non_token(chk));
    let b_nt = eo_nt.partition_point(|p| *p < h.b_old);
    let a_nt = eo_nt.partition_point(|p| *p < h.a);
    if ch_nt.len() != en_nt.len() || ch_nt.len() + (b_nt - a_nt) != eo_nt.len() + h.ins {
        return Err("tecken räknas olika");
    }
    let (omf, enf, chf) = (char_fl(om), char_fl(en), char_fl(chk));
    // Per nytt tecken: (växlade format, önskat format).
    let mut tog: Vec<(u8, u8)> = vec![(0, 0); ch_nt.len()];
    for k in 0..ch_nt.len() {
        let inserted = k >= a_nt && k < a_nt + h.ins;
        let old = if k < a_nt {
            Some(eo_nt[k])
        } else if inserted {
            h.anchor_char
        } else {
            Some(eo_nt[k - h.ins + (b_nt - a_nt)])
        };
        let (Some(want), Some(_)) = (enf[en_nt[k]], chf[ch_nt[k]]) else { continue };
        let Some(was) = old.and_then(|o| omf[o]) else {
            if inserted {
                return Err("ny text utan körning att ärva från");
            }
            continue;
        };
        // Formatet kan komma från en teckenmall (`Strong`): det som Markdown säger avgör, inte körningens direkta egenskaper.
        let t = (want ^ was) & FMT;
        if t != 0 {
            tog[k] = (t, want & t);
        }
    }
    if tog.iter().all(|(t, _)| *t == 0) {
        return Ok(None);
    }
    // Per del i `chk`: de tecken som ska ändras, grupperade till körningar.
    let mut per_char: Vec<(u8, u8)> = vec![(0, 0); chk.plain.len()];
    for (k, t) in tog.iter().enumerate() {
        per_char[ch_nt[k]] = *t;
    }
    let mut runs: Vec<usize> = chk.pieces.iter().filter(|p| p.chars.clone().any(|c| per_char[c].0 != 0)).map(|p| p.run).collect();
    // Bakifrån så att byteintervallen gäller.
    runs.sort_unstable();
    runs.dedup();
    let mut res = out.to_owned();
    for r in runs.into_iter().rev() {
        if r == usize::MAX || chk.runs[r].bad || chk.pieces.iter().any(|p| p.run == r && p.tracked) {
            return Err("format i körning som inte går att ändra");
        }
        let info = &chk.runs[r];
        let end = after_close(out, info.open.end, "w:r").ok_or("körning utan slut")?;
        let (open_tag, rpr_txt) = (&out[info.open.clone()], info.rpr.as_ref().map(|x| &out[x.clone()]));
        let body_start = info.rpr.as_ref().map_or(info.open.end, |x| x.end);
        let close_start = end - "</w:r>".len();
        let mut new_runs = String::new();
        let mut cur = String::new();
        let mut pos = body_start;
        let flush = |cur: &mut String, new_runs: &mut String| {
            if !cur.is_empty() {
                new_runs.push_str(&format!("{open_tag}{}{cur}</w:r>", rpr_txt.unwrap_or("")));
                cur.clear();
            }
        };
        for p in chk.pieces.iter().filter(|p| p.run == r && p.fl.is_some() && !p.token) {
            cur.push_str(&out[pos..p.span.start]);
            pos = p.span.end;
            // Delar upp tecknen i sammanhängande bitar med samma växling.
            let mut segs: Vec<(Range<usize>, (u8, u8))> = Vec::new();
            for c in p.chars.clone() {
                match segs.last_mut() {
                    Some((rg, t)) if *t == per_char[c] => rg.end = c + 1,
                    _ => segs.push((c..c + 1, per_char[c])),
                }
            }
            if segs.iter().all(|(_, t)| t.0 == 0) {
                cur.push_str(&out[p.span.clone()]);
                continue;
            }
            for (rg, (t, want)) in segs {
                let el = match &p.kind {
                    Kind::Text { tag, .. } => {
                        let txt: Vec<char> = chk.plain[rg].to_vec();
                        let needs = txt.first().is_some_and(|c| c.is_whitespace()) || txt.last().is_some_and(|c| c.is_whitespace());
                        let tag_txt = &out[tag.clone()];
                        let tag_new = if needs && !tag_txt.contains("xml:space") { format!("{} xml:space=\"preserve\">", tag_txt.trim_end_matches('>')) } else { tag_txt.to_owned() };
                        format!("{tag_new}{}</w:t>", escape(&txt))
                    }
                    Kind::Fixed => out[p.span.clone()].to_owned(),
                };
                if t == 0 {
                    cur.push_str(&el);
                } else {
                    flush(&mut cur, &mut new_runs);
                    let rpr = set_flags(rpr_txt, t, want).ok_or("w:rPr går inte att ändra")?;
                    new_runs.push_str(&format!("{open_tag}{rpr}{el}</w:r>"));
                }
            }
        }
        cur.push_str(&out[pos..close_start]);
        flush(&mut cur, &mut new_runs);
        res.replace_range(info.open.start..end, &new_runs);
    }
    // Kontroll: samma text, och formaten är de önskade där de ändrats och orörda annars.
    let chk2 = extract(&res, tokens, false).ok_or("extract efter format")?;
    let ch2_nt = non_token(&chk2);
    if ch2_nt.len() != ch_nt.len() || ch2_nt.iter().zip(&ch_nt).any(|(a, b)| chk2.plain[*a] != chk.plain[*b]) {
        return Err("text ändrades vid format");
    }
    let ch2f = char_fl(&chk2);
    for k in 0..ch_nt.len() {
        let Some(before) = chf[ch_nt[k]] else { continue };
        let (t, want) = tog[k];
        // Ett format som slagits av är skrivet som uttryckligt `val="0"` och läses som av.
        if ch2f[ch2_nt[k]] != Some((before & !t) | want) {
            return Err("format efter lagning stämmer inte");
        }
    }
    Ok(Some(res))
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
        let out = patch(P, &made("Hej kära länk slut"), None, "Hej länk slut", "Hej kära länk slut", &[]).unwrap();
        assert!(out.contains("<w:lang w:val=\"sv-SE\"/>") && out.contains("w:anchor=\"mål\"") && out.contains("w:eastAsiaTheme"), "{out}");
        assert!(out.contains(">Hej kära </w:t>"), "{out}");
        // Ny text i länken stannar i länken och ärver dess körning.
        let out = patch(P, &made("Hej länkar slut"), None, "Hej länk slut", "Hej länkar slut", &[]).unwrap();
        assert!(out.contains("<w:t>länkar</w:t></w:r></w:hyperlink>"), "{out}");
        // Borttagning över flera körningar.
        let out = patch(P, &made("Hej ut"), None, "Hej länk slut", "Hej ut", &[]).unwrap();
        assert!(out.contains("w:anchor") && out.contains("<w:t></w:t>") && out.contains(">ut</w:t>"), "{out}");
    }

    #[test]
    fn formatandring_och_andring_av_markorer_ger_ingen_lagning() {
        // Fetstil (ny `**` i Markdown) är inte en ren textändring.
        assert!(patch(P, &made("Hej länk slut"), None, "Hej länk slut", "Hej **länk** slut", &[]).is_none());
        // Samma text men annan Markdown.
        assert!(patch(P, &made("Hej länk slut"), None, "Hej länk slut", "Hej länk slut ", &[]).is_none());
    }

    /// Slumpprov: skiljer sig det nyskrivna styckets text från originalets på fler ställen än den skrivna ändringen
    /// (sammanslagna körningar, ett tecken som saknas) ska stycket skrivas om, inte lagas (annars slås körningarna
    /// ihop och formatet tappas).
    #[test]
    fn skillnad_utover_det_skrivna_ger_ingen_lagning() {
        let orig = r#"<w:p><w:r><w:rPr><w:color w:val="FF0000"/></w:rPr><w:t>röd</w:t></w:r><w:r><w:t xml:space="preserve"> text</w:t></w:r></w:p>"#;
        // Mellanslaget saknas i det nyskrivna stycket men inte i Markdown-ändringen.
        assert!(patch(orig, &made("rödZtext"), None, "röd text", "rödZ text", &[]).is_none());
        // Den rena ändringen lagas och behåller färgen.
        let ok = patch(orig, &made("rödZ text"), None, "röd text", "rödZ text", &[]).unwrap();
        assert!(ok.contains("FF0000") && ok.contains("rödZ"), "{ok}");
    }

    #[test]
    fn markorer_och_tabbar_hanterar_platshallare() {
        let orig = "<w:p><w:r><w:t>A</w:t></w:r><w:bookmarkStart w:id=\"1\" w:name=\"b\"/><w:r><w:t>B</w:t></w:r></w:p>";
        let made = "<w:p><w:r><w:t>AX</w:t></w:r>\u{E002}0\u{E003}<w:r><w:t>B</w:t></w:r></w:p>";
        let out = patch(orig, made, None, "A<!--k:0-->B", "AX<!--k:0-->B", &["<w:bookmarkStart w:id=\"1\" w:name=\"b\"/>"]).unwrap();
        assert!(out.contains("<w:t>AX</w:t>") && out.contains("w:bookmarkStart"), "{out}");
    }

    /// Ett stycke ur sin Markdown, som Kladd skriver det (tillräckligt för formatproverna): `(rPr, text)` per körning.
    fn para(runs: &[(&str, &str)]) -> String {
        let body: String = runs.iter().map(|(rpr, t)| format!("<w:r>{}<w:t xml:space=\"preserve\">{t}</w:t></w:r>", if rpr.is_empty() { String::new() } else { format!("<w:rPr>{rpr}</w:rPr>") })).collect();
        format!("<w:p>{body}</w:p>")
    }

    #[test]
    fn fetstil_pa_ett_omrade_delar_kornningen_och_behaller_ovriga_egenskaper() {
        let l = "<w:lang w:val=\"sv-SE\"/>";
        let orig = para(&[(l, "Hej vanliga ord här")]);
        let old = para(&[("", "Hej vanliga ord här")]);
        let new = para(&[("", "Hej "), ("<w:b/>", "vanliga"), ("", " ord här")]);
        let out = patch(&orig, &new, Some(&old), "Hej vanliga ord här", "Hej **vanliga** ord här", &[]).unwrap();
        assert_eq!(out.matches("<w:lang w:val=\"sv-SE\"/>").count(), 3, "{out}");
        assert!(out.contains("<w:rPr><w:b/><w:lang w:val=\"sv-SE\"/></w:rPr><w:t xml:space=\"preserve\">vanliga</w:t>"), "{out}");
        assert!(out.starts_with("<w:p><w:r><w:rPr><w:lang w:val=\"sv-SE\"/></w:rPr><w:t xml:space=\"preserve\">Hej </w:t></w:r>"), "{out}");
        // Understrykning och genomstrykning hamnar i schemats ordning.
        let new = para(&[("", "Hej "), ("<w:strike/><w:u w:val=\"single\"/>", "vanliga"), ("", " ord här")]);
        let out = patch(&orig, &new, Some(&old), "Hej vanliga ord här", "Hej <u>~~vanliga~~</u> ord här", &[]).unwrap();
        assert!(out.contains("<w:rPr><w:strike/><w:u w:val=\"single\"/><w:lang w:val=\"sv-SE\"/></w:rPr>") || out.contains("<w:rPr><w:strike/><w:lang w:val=\"sv-SE\"/><w:u w:val=\"single\"/></w:rPr>"), "{out}");
    }

    #[test]
    fn format_som_kommer_ur_en_teckenmall_stangs_av_uttryckligt() {
        let orig = para(&[("", "Först "), ("<w:rStyle w:val=\"Strong\"/>", "stark")]);
        // Markdown säger att "stark" var fet (mallen), nu inte.
        let old = para(&[("", "Först "), ("<w:b/>", "stark")]);
        let new = para(&[("", "Först stark")]);
        let out = patch(&orig, &new, Some(&old), "Först **stark**", "Först stark", &[]).unwrap();
        assert!(out.contains("<w:rStyle w:val=\"Strong\"/><w:b w:val=\"0\"/>"), "{out}");
    }

    #[test]
    fn text_efter_fetstil_arver_inte_fetstilen() {
        let orig = para(&[("<w:b/>", "fet")]);
        let old = para(&[("<w:b/>", "fet")]);
        let new = para(&[("<w:b/>", "fet"), ("", "x")]);
        let out = patch(&orig, &new, Some(&old), "**fet**", "**fet**x", &[]).unwrap();
        assert!(out.contains("<w:b w:val=\"0\"/>") && out.contains(">x</w:t>"), "{out}");
    }

    #[test]
    fn kursiv_av_slar_av_bade_i_och_ics_som_lasaren_tolkar_dem() {
        let orig = para(&[("<w:i/><w:iCs/>", "snett")]);
        let old = para(&[("<w:i/>", "snett")]);
        let new = para(&[("", "snett")]);
        let out = patch(&orig, &new, Some(&old), "*snett*", "snett", &[]).unwrap();
        assert!(out.contains("<w:i w:val=\"0\"/><w:iCs w:val=\"0\"/>"), "{out}");
        assert_eq!(rpr_flags("<w:rPr><w:i/><w:iCs w:val=\"0\"/></w:rPr>"), 0);
        assert_eq!(rpr_flags("<w:rPr><w:b w:val=\"0\"/><w:bCs/></w:rPr>"), B);
    }

    #[test]
    fn enkelt_falt_och_fotnotsreferens_ar_platshallare_i_texten() {
        let begin = "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> PAGE </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>";
        let end = "<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>";
        let orig = "<w:p><w:r><w:rPr><w:lang w:val=\"sv-SE\"/></w:rPr><w:t xml:space=\"preserve\">Sida </w:t></w:r><w:fldSimple w:instr=\" PAGE \"><w:r><w:t>3</w:t></w:r></w:fldSimple><w:r><w:t xml:space=\"preserve\"> av nio</w:t></w:r></w:p>";
        let made = "<w:p><w:r><w:t xml:space=\"preserve\">Sidan </w:t></w:r>\u{E002}0\u{E003}<w:r><w:t xml:space=\"preserve\">3</w:t></w:r>\u{E002}1\u{E003}<w:r><w:t xml:space=\"preserve\"> av nio</w:t></w:r></w:p>";
        let out = patch(orig, made, None, "Sida <!--k:0-->3<!--k:1--> av nio", "Sidan <!--k:0-->3<!--k:1--> av nio", &[begin, end]).unwrap();
        assert!(out.contains("<w:fldSimple w:instr=\" PAGE \">") && out.contains(">Sidan </w:t>") && out.contains("w:lang"), "{out}");
        // Fotnotsreferens: en oredigerbar platshållare mitt i texten.
        let orig = "<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"7\"/></w:r><w:r><w:t xml:space=\"preserve\"> mer</w:t></w:r></w:p>";
        let made = "<w:p><w:r><w:t>Text</w:t></w:r><w:r><w:rPr><w:rStyle w:val=\"FootnoteReference\"/></w:rPr><w:footnoteReference w:id=\"\u{E004}0\u{E005}\"/></w:r><w:r><w:t xml:space=\"preserve\"> mera</w:t></w:r></w:p>";
        let out = patch(orig, made, None, "Text[^] mer", "Text[^] mera", &[]).unwrap();
        assert!(out.contains("<w:footnoteReference w:id=\"7\"/>") && out.contains("> mera</w:t>"), "{out}");
    }

    #[test]
    fn text_sist_efter_lank_eller_span_blir_en_egen_korning_utanfor() {
        let orig = "<w:p><w:r><w:t xml:space=\"preserve\">Se </w:t></w:r><w:hyperlink w:anchor=\"m\"><w:r><w:rPr><w:rStyle w:val=\"Hyperlink\"/></w:rPr><w:t>länk</w:t></w:r></w:hyperlink></w:p>";
        let made = "<w:p><w:r><w:t xml:space=\"preserve\">Se </w:t></w:r><w:hyperlink r:id=\"rId9\"><w:r><w:rPr><w:rStyle w:val=\"Hyperlink\"/></w:rPr><w:t>länk</w:t></w:r></w:hyperlink><w:r><w:t xml:space=\"preserve\"> nu</w:t></w:r></w:p>";
        let out = patch(orig, made, None, "Se [länk](http://x)", "Se [länk](http://x) nu", &[]).unwrap();
        assert!(out.ends_with("</w:hyperlink><w:r><w:t xml:space=\"preserve\"> nu</w:t></w:r></w:p>") && out.contains("w:anchor=\"m\""), "{out}");
        // Mitt i texten efter länken är gränsen oklar: stycket skrivs om.
        let made = "<w:p><w:r><w:t xml:space=\"preserve\">Se </w:t></w:r><w:hyperlink r:id=\"rId9\"><w:r><w:t>länk</w:t></w:r></w:hyperlink><w:r><w:t xml:space=\"preserve\"> nu och</w:t></w:r></w:p>";
        assert!(patch(orig, made, None, "Se [länk](http://x) och", "Se [länk](http://x) nu och", &[]).is_none());
    }

    #[test]
    fn format_utan_gammal_text_eller_med_okand_markdown_lagas_inte() {
        let orig = para(&[("", "Hej värld")]);
        let new = para(&[("<w:b/>", "Hej"), ("", " värld")]);
        assert!(patch(&orig, &new, None, "Hej värld", "**Hej** värld", &[]).is_none());
        // En ändring med länk i Markdown är inget formatbyte.
        assert!(patch(&orig, &new, Some(&orig), "Hej värld", "[Hej](http://x) värld", &[]).is_none());
    }
}
