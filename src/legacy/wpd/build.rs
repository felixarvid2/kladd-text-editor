//! Bygger en [`Doc`] tecken för tecken. Används av WordPerfect- och Works-läsarna, som båda går
//! igenom en ström av tecken och koder där formatet slås på och av mitt i texten.
//!
//! Byggaren håller reda på aktuellt teckenformat och styckeformat, samlar text i körningar och
//! avslutar stycken. Tabeller byggs cell för cell (`table_row`/`table_cell`/`table_off`).

use crate::legacy::model::*;

/// Största antal stycken och tabellceller vi bygger (skydd mot fientliga filer; varje stycke kräver
/// ändå minst en byte i filen, så gränsen nås bara av enorma dokument).
const MAX_BLOCKS: usize = 2_000_000;

struct TableState {
    table: Table,
    row: Option<Row>,
    /// Styckena i cellen som är öppen just nu.
    cell: Option<Vec<Block>>,
}

pub(crate) struct Builder {
    pub doc: Doc,
    /// Teckenformat för det som skrivs härnäst.
    pub rp: RunProps,
    /// Styckeformat som gäller tills det ändras (WordPerfects "öppna koder").
    pub pp: ParaProps,
    /// Tillfälligt format för bara det här stycket (t.ex. centrera, högerjustera via tabbkod).
    pub temp_align: Option<Align>,
    pub temp_indent: i32,
    pub temp_first: i32,
    /// Nästa stycke börjar på ny sida.
    pub page_break_pending: bool,
    /// Teckenstorlek som satts med en storlekskod (halvpunkter) och WordPerfects relativa
    /// storlek (0 = extra stor … 4 = fin stil) som gäller ovanpå den.
    base_size: Option<u16>,
    rel_size: Option<u8>,
    content: Vec<Inline>,
    text: String,
    text_rp: RunProps,
    table: Option<TableState>,
    blocks: usize,
}

impl Builder {
    pub fn new() -> Self {
        Builder {
            doc: Doc::default(),
            rp: RunProps::default(),
            pp: ParaProps::default(),
            temp_align: None,
            temp_indent: 0,
            temp_first: 0,
            page_break_pending: false,
            base_size: None,
            rel_size: None,
            content: Vec::new(),
            text: String::new(),
            text_rp: RunProps::default(),
            table: None,
            blocks: 0,
        }
    }

    fn flush_text(&mut self) {
        if !self.text.is_empty() {
            let t = std::mem::take(&mut self.text);
            self.content.push(Inline::Text(t, self.text_rp.clone()));
        }
    }

    /// Lägger till ett tecken med aktuellt format. Styrtecken hoppas över.
    pub fn ch(&mut self, c: char) {
        if c.is_control() || c == '\u{FFFE}' || c == '\u{FFFF}' {
            return;
        }
        if self.text.is_empty() {
            self.text_rp = self.rp.clone();
        } else if self.text_rp != self.rp {
            self.flush_text();
            self.text_rp = self.rp.clone();
        }
        self.text.push(c);
    }

    #[cfg(test)]
    pub fn str(&mut self, s: &str) {
        for c in s.chars() {
            self.ch(c);
        }
    }

    pub fn tab(&mut self) {
        self.flush_text();
        self.content.push(Inline::Tab(self.rp.clone()));
    }

    /// Ny teckenstorlek (halvpunkter) från en storlekskod.
    pub fn set_size(&mut self, size: Option<u16>) {
        self.base_size = size;
        self.apply_size();
    }

    /// WordPerfects relativa storlek på/av: 0 extra stor, 1 mycket stor, 2 stor, 3 liten, 4 fin.
    pub fn relative_size(&mut self, a: u8, on: bool) {
        if on {
            self.rel_size = Some(a);
        } else if self.rel_size == Some(a) {
            self.rel_size = None;
        }
        self.apply_size();
    }

    fn apply_size(&mut self) {
        // Samma faktorer som LibreOffice använder för WordPerfects storlekar.
        let factor = match self.rel_size {
            Some(0) => 2.0,
            Some(1) => 1.5,
            Some(2) => 1.2,
            Some(3) => 0.8,
            Some(4) => 0.6,
            _ => {
                self.rp.size = self.base_size;
                return;
            }
        };
        let base = self.base_size.or(self.doc.default_size).unwrap_or(24);
        self.rp.size = Some(((f64::from(base) * factor).round() as u16).max(2));
    }

    pub fn field(&mut self, kind: FieldKind, value: &str, rp: RunProps) {
        self.flush_text();
        self.content.push(Inline::Field(kind, value.to_owned(), rp));
    }

    pub fn note_ref(&mut self, idx: usize, rp: RunProps) {
        self.flush_text();
        self.content.push(Inline::NoteRef(idx, rp));
    }

    pub fn line_break(&mut self) {
        self.flush_text();
        self.content.push(Inline::Break);
    }

    /// Är stycket som byggs tomt hittills?
    pub fn para_empty(&self) -> bool {
        self.text.is_empty() && self.content.is_empty()
    }

    /// Avslutar stycket (även om det är tomt).
    pub fn end_para(&mut self) {
        self.flush_text();
        if self.blocks >= MAX_BLOCKS {
            self.content.clear();
            return;
        }
        self.blocks += 1;
        let mut props = self.pp.clone();
        if let Some(a) = self.temp_align.take() {
            props.align = a;
        }
        props.indent_left = props.indent_left.saturating_add(self.temp_indent);
        props.first_line = props.first_line.saturating_add(self.temp_first);
        self.temp_indent = 0;
        self.temp_first = 0;
        props.page_break_before = std::mem::take(&mut self.page_break_pending);
        props.mark = self.rp.clone();
        let p = Para { props, content: std::mem::take(&mut self.content) };
        match self.table.as_mut().and_then(|t| t.cell.as_mut()) {
            Some(cell) => cell.push(Block::Para(p)),
            None => self.doc.body.push(Block::Para(p)),
        }
    }

    /// Sidbrytning: avslutar stycket och låter nästa börja på ny sida.
    /// Sidbrytning: avslutar ett påbörjat stycke och låter nästa stycke börja på ny sida.
    pub fn page_break(&mut self) {
        if !self.para_empty() {
            self.end_para();
        }
        if self.table.is_none() {
            self.page_break_pending = true;
        }
    }

    fn close_cell(&mut self) {
        if !self.para_empty() {
            self.end_para();
        }
        if let Some(t) = self.table.as_mut()
            && let Some(blocks) = t.cell.take()
        {
            let row = t.row.get_or_insert_with(Row::default);
            row.cells.push(Cell { blocks, span: 1, ..Default::default() });
        }
    }

    fn close_row(&mut self) {
        self.close_cell();
        if let Some(t) = self.table.as_mut()
            && let Some(r) = t.row.take()
            && !r.cells.is_empty()
        {
            t.table.rows.push(r);
        }
    }

    /// Ny tabellrad (och första cellen i den). Startar en tabell om ingen är öppen.
    pub fn table_row(&mut self) {
        if self.table.is_none() {
            if !self.para_empty() {
                self.end_para();
            }
            self.table = Some(TableState { table: Table { borders: true, ..Default::default() }, row: None, cell: None });
        } else {
            self.close_row();
        }
        if self.blocks >= MAX_BLOCKS {
            return;
        }
        self.blocks += 1;
        if let Some(t) = self.table.as_mut() {
            t.row = Some(Row::default());
            t.cell = Some(Vec::new());
        }
    }

    /// Ny cell i raden.
    pub fn table_cell(&mut self) {
        if self.table.is_none() {
            self.table_row();
            return;
        }
        self.close_cell();
        if self.blocks >= MAX_BLOCKS {
            return;
        }
        self.blocks += 1;
        if let Some(t) = self.table.as_mut() {
            t.row.get_or_insert_with(Row::default);
            t.cell = Some(Vec::new());
        }
    }

    /// Avslutar tabellen.
    pub fn table_off(&mut self) {
        if self.table.is_none() {
            return;
        }
        self.close_row();
        if let Some(t) = self.table.take() {
            let mut table = t.table;
            // Jämna ut raderna så att alla har lika många celler.
            let cols = table.rows.iter().map(|r| r.cells.len()).max().unwrap_or(0);
            for r in &mut table.rows {
                while r.cells.len() < cols {
                    r.cells.push(Cell { span: 1, ..Default::default() });
                }
            }
            if !table.rows.is_empty() {
                self.doc.body.push(Block::Table(table));
            }
        }
    }

    /// Avslutar allt öppet och lämnar dokumentet. Ett tomt dokument får ett tomt stycke.
    pub fn finish(mut self) -> Doc {
        self.table_off();
        if !self.para_empty() {
            self.end_para();
        }
        // Avsluta med det sista stycket bara om det har innehåll; tomma avslutande stycken
        // (filens sista styckeslut) behålls som i originalet.
        if self.doc.body.is_empty() {
            self.doc.body.push(Block::Para(Para::default()));
        }
        self.doc
    }

    /// Styckena som byggts (för sidhuvud, sidfot och fotnoter).
    pub fn finish_blocks(self) -> Vec<Block> {
        let d = self.finish();
        d.body
    }
}

/// Läsare av små heltal ur en bytesträng; alla läsningar ger `None` utanför slutet.
#[derive(Clone)]
pub(crate) struct Cur<'a> {
    pub d: &'a [u8],
    pub pos: usize,
}

impl<'a> Cur<'a> {
    pub fn new(d: &'a [u8], pos: usize) -> Self {
        Cur { d, pos }
    }
    pub fn eof(&self) -> bool {
        self.pos >= self.d.len()
    }
    pub fn u8(&mut self) -> Option<u8> {
        let v = *self.d.get(self.pos)?;
        self.pos += 1;
        Some(v)
    }
    pub fn u16(&mut self) -> Option<u16> {
        let b = self.d.get(self.pos..self.pos.checked_add(2)?)?;
        self.pos += 2;
        Some(u16::from_le_bytes([b[0], b[1]]))
    }
    pub fn u32(&mut self) -> Option<u32> {
        let b = self.d.get(self.pos..self.pos.checked_add(4)?)?;
        self.pos += 4;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    pub fn skip(&mut self, n: usize) -> Option<()> {
        let p = self.pos.checked_add(n)?;
        if p > self.d.len() {
            return None;
        }
        self.pos = p;
        Some(())
    }
}

pub(crate) fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    Cur::new(d, o).u16()
}

pub(crate) fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    Cur::new(d, o).u32()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bygger_stycken_och_korningar() {
        let mut b = Builder::new();
        b.str("Hej ");
        b.rp.bold = true;
        b.str("fet");
        b.rp.bold = false;
        b.end_para();
        b.str("två");
        let d = b.finish();
        assert_eq!(d.plain(), "Hej fet\ntvå\n");
        let Block::Para(p) = &d.body[0] else { panic!() };
        assert_eq!(p.content.len(), 2);
        let Inline::Text(t, rp) = &p.content[1] else { panic!() };
        assert_eq!(t, "fet");
        assert!(rp.bold);
    }

    #[test]
    fn bygger_tabell() {
        let mut b = Builder::new();
        b.str("före");
        b.table_row();
        b.str("A1");
        b.table_cell();
        b.str("B1");
        b.table_row();
        b.str("A2");
        b.table_off();
        b.str("efter");
        let d = b.finish();
        assert_eq!(d.plain(), "före\nA1\tB1\nA2\t\nefter\n");
    }

    #[test]
    fn tomt_dokument_ger_ett_stycke() {
        let d = Builder::new().finish();
        assert_eq!(d.body.len(), 1);
    }
}
