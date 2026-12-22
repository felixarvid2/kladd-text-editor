//! Titel, förhandsrad, filnamn, sökning och datum för anteckningar. Rena funktioner utan disk och fönster.

use std::time::SystemTime;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use crate::i18n::{self, Lang, t};
use crate::palette::fold;

/// Så mycket av texten läses för titel och förhandsrad.
const HEAD_BYTES: usize = 16 * 1024;
const TITLE_CHARS: usize = 120;
const PREVIEW_CHARS: usize = 160;
/// Längsta filnamnet (utan ändelse) som görs av en titel: tecken, och byte (filsystemens gräns är 255).
const STEM_CHARS: usize = 80;
const STEM_BYTES: usize = 200;

/// Titeln och raden under den i listan.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Outline {
    /// Första rubriken, annars första raden med text. `None` om det inte finns någon text.
    pub title: Option<String>,
    pub preview: String,
}

/// Texten utan inledande YAML-huvud (`---` … `---`). Ett `---` utan avslut, eller utan något som liknar
/// `nyckel: värde`, är en vanlig linje och lämnas.
pub fn strip_front_matter(text: &str) -> &str {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines = text.split_inclusive('\n');
    let Some(first) = lines.next().filter(|l| l.trim_end() == "---") else { return text };
    let mut at = first.len();
    let mut yaml = true;
    for (i, line) in lines.enumerate() {
        at += line.len();
        let l = line.trim_end();
        if l == "---" || l == "..." {
            return if yaml { &text[at..] } else { text };
        }
        if i == 0 {
            yaml = l.contains(':') || l.starts_with('#');
        }
    }
    text
}

fn head(text: &str) -> &str {
    let mut end = text.len().min(HEAD_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn clip(s: &str, max: usize) -> String {
    crate::app::truncate(s, max)
}

/// En rad synlig text ur Markdown-källan.
struct Line {
    text: String,
    heading: bool,
    /// Ligger i en lista.
    item: bool,
}

/// De synliga raderna i texten, utan formateringstecken och HTML.
fn lines(md: &str) -> Vec<Line> {
    #[derive(Default)]
    struct Out {
        lines: Vec<Line>,
        cur: String,
        lists: usize,
    }
    impl Out {
        fn flush(&mut self, heading: bool) {
            let text = self.cur.split_whitespace().collect::<Vec<_>>().join(" ");
            if !text.is_empty() {
                self.lines.push(Line { text, heading, item: self.lists > 0 });
            }
            self.cur.clear();
        }
    }
    let mut out = Out::default();
    let mut in_code = false;
    let opts = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    for ev in Parser::new_ext(md, opts) {
        match ev {
            Event::Text(s) if in_code => {
                for l in s.lines() {
                    out.cur.push_str(l);
                    out.flush(false);
                }
            }
            Event::Text(s) | Event::Code(s) => out.cur.push_str(&s),
            // Varje rad för sig: är det ingen rubrik är första raden titeln.
            Event::SoftBreak | Event::HardBreak => out.flush(false),
            Event::End(TagEnd::Heading(_)) => out.flush(true),
            Event::End(TagEnd::TableCell) => out.cur.push(' '),
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. } | Tag::TableCell)
            | Event::End(TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image) => {}
            Event::Start(tag) => {
                out.flush(false);
                match tag {
                    Tag::CodeBlock(_) => in_code = true,
                    Tag::List(_) => out.lists += 1,
                    _ => {}
                }
            }
            Event::End(tag) => {
                out.flush(false);
                match tag {
                    TagEnd::CodeBlock => in_code = false,
                    TagEnd::List(_) => out.lists -= 1,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    out.flush(false);
    out.lines
}

/// Titel och förhandsrad ur Markdown-text, utan formateringstecken, HTML-kommentarer och YAML-huvud.
pub fn outline(text: &str) -> Outline {
    let lines = lines(head(strip_front_matter(text)));
    if lines.is_empty() {
        return Outline::default();
    }
    let at = lines.iter().position(|l| l.heading).unwrap_or(0);
    let rest = if at + 1 < lines.len() { &lines[at + 1..] } else { &lines[..at] };
    let mut preview = String::new();
    let mut after_item = false;
    for l in rest {
        if preview.chars().count() >= PREVIEW_CHARS {
            break;
        }
        if !preview.is_empty() {
            // En lista läses som en uppräkning: "kaffe, mjölk, bröd".
            let list = after_item && l.item && preview.ends_with(char::is_alphanumeric);
            preview.push_str(if list { ", " } else { " " });
        }
        preview.push_str(&l.text);
        after_item = l.item;
    }
    Outline { title: Some(clip(&lines[at].text, TITLE_CHARS)), preview: clip(&preview, PREVIEW_CHARS) }
}

/// Har anteckningen något innehåll? En ensam rubrikmarkering (`# `) räknas inte.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || c == '#' || c == '\u{feff}')
}

/// Ett filnamn (utan ändelse) av en titel: utan tecken som något filsystem vägrar, inte dolt och inte för långt.
/// `None` om inget blir kvar.
pub fn stem_for(title: &str) -> Option<String> {
    let src: Vec<char> = title.chars().collect();
    let mut out = String::new();
    for (i, &c) in src.iter().enumerate() {
        match c {
            // Avskiljare mitt i ett ord (1/2, a:b) blir bindestreck; annars försvinner de.
            '/' | '\\' | ':' | '|' => {
                let solid = |j: Option<usize>| j.and_then(|j| src.get(j)).is_some_and(|c| c.is_alphanumeric());
                if solid(i.checked_sub(1)) && solid(Some(i + 1)) {
                    out.push('-');
                }
            }
            '*' | '?' | '"' | '<' | '>' => {}
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    let joined = out.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut stem: String = joined.trim_start_matches(['.', ' ']).chars().take(STEM_CHARS).collect();
    while stem.len() > STEM_BYTES {
        stem.pop();
    }
    let stem = stem.trim_end_matches(['.', ' ']).to_owned();
    if stem.is_empty() {
        return None;
    }
    // Reserverade enhetsnamn på Windows: mappen kan synkas dit.
    let base = stem.split('.').next().unwrap_or_default().trim_end().to_uppercase();
    let numbered = |p: &str| base.strip_prefix(p).is_some_and(|r| r.len() == 1 && r.chars().all(|c| c.is_ascii_digit() && c != '0'));
    if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || numbered("COM") || numbered("LPT") {
        return Some(format!("{stem}_"));
    }
    Some(stem)
}

/// Är `stem` namnet `wanted`, eventuellt med löpnumret som en krock ger ("Möte 2")?
pub fn is_named(stem: &str, wanted: &str) -> bool {
    stem.strip_prefix(wanted)
        .is_some_and(|r| r.is_empty() || r.strip_prefix(' ').and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 2))
}

/// Text för sökning: gemener och å/ä/ö utan prickar, som i kommandopaletten. Fristående accenttecken
/// (så lagras "å" av en del Mac-program) tas bort, så att båda skrivsätten hittas.
pub fn fold_text(s: &str) -> String {
    s.chars().filter(|c| !('\u{300}'..='\u{36f}').contains(c)).map(fold).collect()
}

/// Orden i en sökning, färdiga för `matches`.
pub fn words(query: &str) -> Vec<String> {
    fold_text(query).split_whitespace().map(str::to_owned).collect()
}

/// Finns alla orden någonstans i den vikta texten?
pub fn matches(folded: &str, words: &[String]) -> bool {
    words.iter().all(|w| folded.contains(w.as_str()))
}

/// Ändringsdatum i vänlig form: klockslag för i dag, sedan "i går", veckodag, datum och till sist även år.
pub fn friendly_date(at: SystemTime, now: SystemTime) -> String {
    use chrono::{DateTime, Datelike, Local, Timelike};
    let (a, n): (DateTime<Local>, DateTime<Local>) = (at.into(), now.into());
    let days = (n.date_naive() - a.date_naive()).num_days();
    match days {
        0 => i18n::clock(a.hour(), a.minute()),
        1 => t("i går").to_owned(),
        2..=6 => {
            const DAYS: [&str; 7] = ["måndag", "tisdag", "onsdag", "torsdag", "fredag", "lördag", "söndag"];
            t(DAYS[a.weekday().num_days_from_monday() as usize]).to_owned()
        }
        _ if a.year() == n.year() => {
            const SV: [&str; 12] = ["jan", "feb", "mars", "april", "maj", "juni", "juli", "aug", "sep", "okt", "nov", "dec"];
            match i18n::lang() {
                Lang::Sv => format!("{} {}", a.day(), SV[a.month0() as usize]),
                Lang::En => i18n::date(a.year(), a.month(), a.day()).split(',').next().unwrap_or_default().to_owned(),
            }
        }
        _ => i18n::date(a.year(), a.month(), a.day()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tp(text: &str) -> (String, String) {
        let o = outline(text);
        (o.title.unwrap_or_default(), o.preview)
    }

    #[test]
    fn title_is_first_heading_then_first_line() {
        assert_eq!(tp("# Möte\n\nTa med *kaffe* och `kod`.\n"), ("Möte".into(), "Ta med kaffe och kod.".into()));
        assert_eq!(tp("inledning\n\n## Rubriken\n\ntext"), ("Rubriken".into(), "text".into()));
        assert_eq!(tp("\n\nförsta raden\nandra raden\n"), ("första raden".into(), "andra raden".into()));
        assert_eq!(tp("- [ ] mjölk\n- [x] bröd\n"), ("mjölk".into(), "bröd".into()));
        assert_eq!(tp("# Köp\n\n- [ ] kaffe\n- mjölk!\n- te\n\nslut"), ("Köp".into(), "kaffe, mjölk! te slut".into()));
        assert_eq!(tp("Titel\n=====\n\ntext"), ("Titel".into(), "text".into()));
        assert_eq!(tp("text före\n\n# Sist"), ("Sist".into(), "text före".into()));
    }

    #[test]
    fn title_and_preview_hide_markup() {
        assert_eq!(tp("# **Fet** [länk](http://x) ![bild](a.png)\n\n> citat\n\n| a | b |\n|---|---|\n| c | d |\n"), ("Fet länk bild".into(), "citat a b c d".into()));
        assert_eq!(tp("<!-- kladd: sida -->\n\ntext"), ("text".into(), String::new()));
        // En kommentar i ett skalskript är ingen rubrik.
        assert_eq!(tp("```sh\n# inte rubrik\nls\n```\n").0, "# inte rubrik");
        assert_eq!(outline(""), Outline::default());
        assert_eq!(outline("# \n\n---\n"), Outline::default());
    }

    #[test]
    fn front_matter_is_never_title_or_preview() {
        assert_eq!(tp("---\ntitle: Hemligt\ntags: [a]\n---\n\n# Synlig\n\nrad"), ("Synlig".into(), "rad".into()));
        assert_eq!(tp("---\r\ntitle: X\r\n---\r\nrad"), ("rad".into(), String::new()));
        assert_eq!(tp("\u{feff}---\na: b\n...\nrad").0, "rad");
        assert_eq!(outline("---\na: b\n---\n"), Outline::default());
        // En linje överst är inget YAML-huvud, och ett huvud utan slut döljer inte texten.
        assert_eq!(strip_front_matter("---\n\ntext\n\n---\nmer"), "---\n\ntext\n\n---\nmer");
        assert_eq!(strip_front_matter("---\na: b\ntext"), "---\na: b\ntext");
    }

    #[test]
    fn long_and_multibyte_text_is_cut_safely() {
        let o = outline(&"å".repeat(HEAD_BYTES));
        assert_eq!(o.title.unwrap().chars().count(), TITLE_CHARS);
        assert!(tp(&format!("# T\n\n{}", "ord ".repeat(500))).1.chars().count() <= PREVIEW_CHARS);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(stem_for("Möte: budget 1/2?").as_deref(), Some("Möte budget 1-2"));
        assert_eq!(stem_for("  ..dold/\\  ").as_deref(), Some("dold"));
        assert_eq!(stem_for("../../etc/passwd").as_deref(), Some("etc-passwd"));
        assert_eq!(stem_for("a\tb\nc...").as_deref(), Some("a b c"));
        assert_eq!(stem_for("nul").as_deref(), Some("nul_"));
        assert_eq!(stem_for("com1.txt").as_deref(), Some("com1.txt_"));
        assert_eq!(stem_for("???"), None);
        assert!(stem_for(&"å".repeat(500)).unwrap().chars().count() <= STEM_CHARS);
        assert!(stem_for(&"😀".repeat(500)).unwrap().len() <= STEM_BYTES);
    }

    #[test]
    fn numbered_names_count_as_the_same() {
        assert!(is_named("Möte", "Möte") && is_named("Möte 2", "Möte") && is_named("Möte 13", "Möte"));
        assert!(!is_named("Möte 1", "Möte") && !is_named("Mötet", "Möte") && !is_named("Möte x", "Möte"));
    }

    #[test]
    fn search_folds_and_needs_every_word() {
        let f = fold_text("Köp Räksmörgås\ntill MÅNDAG");
        assert!(matches(&f, &words("raksmorgas mandag")));
        assert!(matches(&f, &words("RÄKSMÖRGÅS")));
        assert!(!matches(&f, &words("räksmörgås tisdag")));
        assert!(matches(&f, &words("  ")));
        // "å" som a + ring (NFD).
        assert!(matches(&fold_text("ma\u{30a}ndag"), &words("måndag")));
        assert!(matches(&f, &words("ma\u{30a}ndag")));
    }

    #[test]
    fn blank_text() {
        assert!(is_blank("") && is_blank("# \n\n"));
        assert!(!is_blank("# a") && !is_blank("-"));
    }

    #[test]
    fn dates_read_naturally() {
        use chrono::{Local, TimeZone};
        let at = |y, m, d, h| SystemTime::from(Local.with_ymd_and_hms(y, m, d, h, 5, 0).unwrap());
        let now = at(2026, 12, 22, 12); // en tisdag
        i18n::set_lang(Lang::Sv);
        assert_eq!(friendly_date(at(2026, 12, 22, 9), now), "09:05");
        assert_eq!(friendly_date(at(2026, 12, 21, 23), now), "i går");
        assert_eq!(friendly_date(at(2026, 12, 18, 9), now), "fredag");
        assert_eq!(friendly_date(at(2026, 3, 2, 9), now), "2 mars");
        assert_eq!(friendly_date(at(2025, 3, 2, 9), now), "2025-03-02");
        // En klocka som går fel (framtiden) ger ett datum, inte "i dag".
        assert_eq!(friendly_date(at(2026, 12, 24, 9), now), "24 dec");
        i18n::set_lang(Lang::En);
        assert_eq!(friendly_date(at(2026, 12, 21, 23), now), "yesterday");
        assert_eq!(friendly_date(at(2026, 12, 18, 9), now), "Friday");
        assert_eq!(friendly_date(at(2026, 3, 2, 9), now), "Mar 2");
        i18n::set_lang(Lang::Sv);
    }
}
