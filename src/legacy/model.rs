//! Gemensam dokumentmodell för de inbyggda läsarna av äldre format (.rtf, .doc, .wpd, .wps).
//!
//! Varje läsare bygger en [`Doc`] och `ooxml::write` gör om den till ett .docx i minnet, som sedan
//! öppnas precis som ett vanligt Word-dokument (`Document::from_converted`). Modellen tar bara med
//! det som Kladds docx-läsare kan visa; allt annat i originalet hoppas över.
//!
//! Mått är i twips (1/20 punkt) om inget annat står, som i både RTF, .doc och WordprocessingML.

/// Ett helt dokument.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Doc {
    /// Brödtexten, i ordning. Ett [`Block::Section`] avslutar ett avsnitt; sista avsnittets
    /// inställningar ligger i `last_section`.
    pub body: Vec<Block>,
    /// Sidformat för sista (eller enda) avsnittet.
    pub last_section: Section,
    /// Fotnoter och slutnoter; [`Inline::NoteRef`] pekar in i listan med index.
    pub notes: Vec<Note>,
    /// Listdefinitioner; [`ParaProps::list`] pekar in i listan med index.
    pub lists: Vec<ListDef>,
    /// Standardteckensnitt och storlek (halvpunkter) för dokumentet.
    pub default_font: Option<String>,
    pub default_size: Option<u16>,
    /// Dokumentegenskaper.
    pub title: Option<String>,
    pub author: Option<String>,
}

/// Ett stycke, en tabell eller en avsnittsbrytning.
#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Para(Para),
    Table(Table),
    /// Avsnittsbrytning: inställningarna gäller avsnittet som slutar här.
    Section(Section),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Para {
    pub props: ParaProps,
    pub content: Vec<Inline>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ParaProps {
    /// Rubriknivå 1–9 (blir `Heading{n}`), annars vanligt stycke.
    pub heading: Option<u8>,
    pub align: Align,
    /// Indrag i twips; `first_line` är negativt för hängande indrag.
    pub indent_left: i32,
    pub indent_right: i32,
    pub first_line: i32,
    /// Avstånd före/efter i twips.
    pub space_before: Option<u32>,
    pub space_after: Option<u32>,
    /// Radavstånd: `Auto(240)` = enkelt, `Auto(480)` = dubbelt; `Exact`/`AtLeast` i twips.
    pub line: Option<LineSpacing>,
    /// Listtillhörighet: (index i `Doc::lists`, nivå 0–8).
    pub list: Option<(usize, u8)>,
    pub page_break_before: bool,
    pub keep_next: bool,
    pub keep_lines: bool,
    /// Skuggning bakom stycket.
    pub shading: Option<Rgb>,
    /// Ram runt stycket (samma på alla sidor).
    pub border: Option<Border>,
    /// Tabbstopp i twips från vänstermarginalen.
    pub tabs: Vec<TabStop>,
    /// Standardformat för stycketecknet (påverkar tomma stycken).
    pub mark: RunProps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSpacing {
    Auto(u32),
    Exact(u32),
    AtLeast(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TabStop {
    pub pos: i32,
    pub kind: TabKind,
    pub leader: TabLeader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabKind {
    #[default]
    Left,
    Center,
    Right,
    Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabLeader {
    #[default]
    None,
    Dot,
    Hyphen,
    Underscore,
}

/// Färg som RGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Border {
    /// Linjebredd i åttondels punkt (som `w:sz`).
    pub width: u16,
    pub color: Option<Rgb>,
    pub double: bool,
}

/// Innehåll i ett stycke.
#[derive(Debug, Clone, PartialEq)]
pub enum Inline {
    /// Text med format. Får inte innehålla `\n`, `\t` eller kontrolltecken (använd `Tab`/`Break`).
    Text(String, RunProps),
    Tab(RunProps),
    /// Radbrytning inom stycket (`w:br`).
    Break,
    /// Sidbrytning (`w:br w:type="page"`).
    PageBreak,
    /// Spaltbrytning.
    ColumnBreak,
    /// Länk runt innehåll (webbadress, `mailto:` eller `#bokmärke`).
    Link { target: String, content: Vec<Inline> },
    /// Bild i texten.
    Image(Image),
    /// Fotnots- eller slutnotsreferens: index i `Doc::notes`.
    NoteRef(usize, RunProps),
    /// Fält som Kladd förstår: sidnummer, antal sidor, datum. Text = senast beräknade värdet.
    Field(FieldKind, String, RunProps),
    /// Bokmärkets namn (start och slut på samma ställe räcker för länkmål).
    Bookmark(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Page,
    NumPages,
    Date,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunProps {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub double_underline: bool,
    pub strike: bool,
    pub superscript: bool,
    pub subscript: bool,
    pub small_caps: bool,
    pub caps: bool,
    pub hidden: bool,
    /// Teckensnittets namn.
    pub font: Option<String>,
    /// Storlek i halvpunkter (som `w:sz`).
    pub size: Option<u16>,
    pub color: Option<Rgb>,
    /// Överstrykningspennans färg (`w:highlight` närmaste / `w:shd`).
    pub highlight: Option<Rgb>,
}

/// En bild, redan omgjord till PNG eller JPEG (WMF/EMF/PICT/BMP görs om av läsaren).
#[derive(Debug, Clone, PartialEq)]
pub struct Image {
    pub data: Vec<u8>,
    /// "png" eller "jpeg" (eller "gif"/"bmp").
    pub ext: &'static str,
    /// Visad storlek i twips.
    pub width: u32,
    pub height: u32,
    pub alt: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Table {
    pub rows: Vec<Row>,
    /// Kolumnbredder i twips (rutnätet); tomt = jämnt fördelat.
    pub grid: Vec<u32>,
    /// Ramar runt alla celler.
    pub borders: bool,
    /// Tabellens indrag från vänstermarginalen.
    pub indent: i32,
    pub align: Align,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    /// Radhöjd i twips (minst).
    pub height: Option<u32>,
    pub header: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cell {
    /// Cellens innehåll; minst ett stycke skrivs alltid.
    pub blocks: Vec<Block>,
    /// Antal rutnätskolumner cellen täcker (1 = vanlig).
    pub span: u16,
    /// Lodrät sammanslagning: `Start` för första cellen, `Continue` för cellerna under.
    pub vmerge: Option<VMerge>,
    pub width: Option<u32>,
    pub shading: Option<Rgb>,
    pub valign: VAlign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VMerge {
    Start,
    Continue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VAlign {
    #[default]
    Top,
    Center,
    Bottom,
}

/// Sidformat och sidhuvud/sidfot för ett avsnitt.
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub page_width: u32,
    pub page_height: u32,
    pub margin_top: u32,
    pub margin_bottom: u32,
    pub margin_left: u32,
    pub margin_right: u32,
    pub landscape: bool,
    pub columns: u16,
    pub column_gap: u32,
    pub header: Vec<Block>,
    pub footer: Vec<Block>,
    pub first_header: Option<Vec<Block>>,
    pub first_footer: Option<Vec<Block>>,
    /// Avsnittet börjar på ny sida (annars löpande).
    pub new_page: bool,
}

impl Default for Section {
    /// A4 med 2,5 cm marginaler.
    fn default() -> Self {
        Section {
            page_width: 11906,
            page_height: 16838,
            margin_top: 1417,
            margin_bottom: 1417,
            margin_left: 1417,
            margin_right: 1417,
            landscape: false,
            columns: 1,
            column_gap: 720,
            header: Vec::new(),
            footer: Vec::new(),
            first_header: None,
            first_footer: None,
            new_page: true,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Note {
    pub endnote: bool,
    pub blocks: Vec<Block>,
}

/// En lista (`w:abstractNum` + `w:num`): en nivådefinition per nivå (upp till 9).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ListDef {
    pub levels: Vec<ListLevel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ListLevel {
    pub kind: NumKind,
    /// Nummertext med `%1`…`%9` för nivåernas nummer (som `w:lvlText`), eller punkttecknet.
    pub text: String,
    pub start: u32,
    /// Indrag för nivån i twips (vänster och hängande).
    pub indent: i32,
    pub hanging: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumKind {
    Bullet,
    Decimal,
    LowerLetter,
    UpperLetter,
    LowerRoman,
    UpperRoman,
}

impl Para {
    /// Stycke med bara text i ett format.
    #[cfg(test)]
    pub fn text(s: &str, rp: RunProps) -> Self {
        Para { props: ParaProps::default(), content: vec![Inline::Text(s.to_owned(), rp)] }
    }

    /// Stycket som ren text (för prov och jämförelser).
    pub fn plain(&self) -> String {
        let mut s = String::new();
        inline_plain(&self.content, &mut s);
        s
    }
}

fn inline_plain(content: &[Inline], s: &mut String) {
    for i in content {
        match i {
            Inline::Text(t, _) | Inline::Field(_, t, _) => s.push_str(t),
            Inline::Tab(_) => s.push('\t'),
            Inline::Break => s.push('\n'),
            Inline::Link { content, .. } => inline_plain(content, s),
            _ => {}
        }
    }
}

impl Doc {
    /// Hela brödtextens text, ett stycke per rad (tabellceller avskilda med tabb). För prov.
    #[cfg(test)]
    pub fn plain(&self) -> String {
        let mut out = String::new();
        blocks_plain(&self.body, &mut out);
        out
    }
}

#[cfg(test)]
fn blocks_plain(blocks: &[Block], out: &mut String) {
    for b in blocks {
        match b {
            Block::Para(p) => {
                out.push_str(&p.plain());
                out.push('\n');
            }
            Block::Table(t) => {
                for r in &t.rows {
                    let cells: Vec<String> = r
                        .cells
                        .iter()
                        .map(|c| {
                            let mut s = String::new();
                            blocks_plain(&c.blocks, &mut s);
                            s.trim_end_matches('\n').replace('\n', " ")
                        })
                        .collect();
                    out.push_str(&cells.join("\t"));
                    out.push('\n');
                }
            }
            Block::Section(_) => {}
        }
    }
}
