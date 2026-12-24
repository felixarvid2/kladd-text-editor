//! Excel-flikar. Originalpaketet är oföränderligt. Bladen lagrar bara använda
//! celler och de ändringar som ska skrivas tillbaka vid nästa sparning.
mod charts;
mod conditional;
mod layout;
mod package;
mod styles;
#[cfg(test)]
mod tests;
mod view;

use crate::i18n::t;
use calamine::{Data, Reader, SheetType, SheetVisible, Xls, Xlsb, Xlsx};
use std::collections::BTreeMap;
use std::io::Cursor;

pub const EXTENSIONS: &[&str] = &["xlsx", "xlsm", "xlsb", "xls"];
const ROWS: u32 = 1_048_576;
const COLS: u32 = 16_384;
type Pos = (u32, u32);
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn column(mut col: u32) -> String {
    let mut name = String::new();
    loop {
        name.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            return name;
        }
        col = col / 26 - 1;
    }
}

fn address((r, c): Pos) -> String {
    format!("{}{}", column(c), r + 1)
}

fn position(s: &str) -> Option<Pos> {
    let i = s.find(|c: char| c.is_ascii_digit())?;
    let mut col = 0;
    for b in s[..i].bytes() {
        if !b.is_ascii_alphabetic() {
            return None;
        }
        col = col * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1;
        if col > COLS {
            return None;
        }
    }
    let row: u32 = s[i..].parse().ok()?;
    if row == 0 || row > ROWS || col == 0 {
        return None;
    }
    Some((row - 1, col - 1))
}

struct Cell {
    value: String,
    formula: Option<String>,
    number: bool,
    serial: Option<f64>,
}

impl Cell {
    fn new(data: Data, formula: Option<String>) -> Self {
        let serial = match &data {
            Data::DateTime(d) => Some(d.as_f64()),
            _ => None,
        };
        let number = matches!(data, Data::Float(_) | Data::Int(_) | Data::DateTime(_));
        let value = match data {
            Data::String(s) => s,
            Data::DateTime(d) if d.is_duration() => {
                d.as_duration().map(|v| format!("{} s", v.num_seconds())).unwrap_or_else(|| d.to_string())
            }
            Data::DateTime(d) => d
                .as_datetime()
                .map(|dt| {
                    if dt.time() == chrono::NaiveTime::MIN {
                        dt.date().to_string()
                    } else if (0.0..1.0).contains(&d.as_f64()) {
                        dt.time().to_string()
                    } else {
                        dt.to_string()
                    }
                })
                .unwrap_or_else(|| d.to_string()),
            Data::Bool(true) => "TRUE".into(),
            Data::Bool(false) => "FALSE".into(),
            other => other.to_string(),
        };
        Self { value, number, serial, formula: formula.map(|s| format!("={s}")) }
    }
}

#[derive(Default)]
struct Sheet {
    name: String,
    cells: BTreeMap<Pos, Cell>,
    edits: BTreeMap<Pos, String>,
    extent: Pos,
    // Sökväg bara när det går att skriva tillbaka till bladet.
    part: Option<String>,
    locked: Vec<(Pos, Pos)>,
    selected: Pos,
    layout: layout::Layout,
    charts: Vec<charts::Chart>,
    rules: Vec<conditional::Rule>,
}

impl Sheet {
    fn include(&mut self, pos: Pos) {
        self.extent.0 = self.extent.0.max(pos.0);
        self.extent.1 = self.extent.1.max(pos.1);
    }

    fn editable(&self) -> bool {
        self.writable(self.selected)
    }

    fn writable(&self, (r, c): Pos) -> bool {
        self.part.is_some()
            && !self.locked.iter().any(|&((y, x), (yy, xx))| (y..=yy).contains(&r) && (x..=xx).contains(&c))
    }

    fn input(&self, pos: Pos) -> &str {
        if let Some(s) = self.edits.get(&pos) {
            return s;
        }
        self.cells.get(&pos).map_or("", |v| v.formula.as_ref().unwrap_or(&v.value))
    }

    fn display(&self, pos: Pos, changed: bool) -> (&str, bool) {
        if let Some(s) = self.edits.get(&pos) {
            return (s.strip_prefix('\'').unwrap_or(s), number(s).is_some());
        }
        let Some(v) = self.cells.get(&pos) else { return ("", false) };
        if let Some(f) = &v.formula
            && (changed || v.value.is_empty())
        {
            return (f, false);
        }
        (&v.value, v.number)
    }
}

// Låt inledande nollor och långa id-nummer förbli text.
fn number(s: &str) -> Option<f64> {
    let digits = s.trim_start_matches(['+', '-']);
    if digits.starts_with('0') && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit)
        || digits.bytes().filter(u8::is_ascii_digit).count() > 15
    {
        return None;
    }
    s.replace(',', ".").parse::<f64>().ok().filter(|n| n.is_finite())
}

struct Change {
    sheet: usize,
    pos: Pos,
    previous: Option<String>,
    revision: u64,
    // Ändringar med samma batch (inte 0) ångras och görs om som ett steg.
    batch: u64,
}

pub struct Workbook {
    source: Vec<u8>,
    styles: styles::Styles,
    sheets: Vec<Sheet>,
    active: usize,
    undo: Vec<Change>,
    redo: Vec<Change>,
    revision: u64,
    saved: u64,
    serial: u64,
    view: view::State,
}

impl Workbook {
    pub fn open(bytes: Vec<u8>, ext: &str) -> std::result::Result<Self, String> {
        Self::read(bytes, ext).map_err(|e| format!("{} {e}", t("Kunde inte öppna Excel-filen.")))
    }

    pub fn blank() -> std::result::Result<Self, String> {
        Self::open(package::blank().map_err(|e| e.to_string())?, "xlsx")
    }

    fn read(bytes: Vec<u8>, ext: &str) -> Result<Self> {
        let mut sheets = Vec::new();
        let mut styles = styles::Styles::default();
        let mut remaining = 1_000_000usize;
        let mut budget = 128 * 1024 * 1024usize;
        let mut add = |sheet: &mut Sheet, pos: Pos, data: Data, formula: Option<String>| -> Result<()> {
            if pos.0 >= ROWS || pos.1 >= COLS {
                return Err(t("Ogiltig celladress.").into());
            }
            if data == Data::Empty && formula.is_none() {
                return Ok(());
            }
            let cell = Cell::new(data, formula);
            let len = cell.value.len() + cell.formula.as_ref().map_or(0, String::len);
            if remaining == 0 || len > budget {
                return Err(t("Arbetsboken är för stor.").into());
            }
            remaining -= 1;
            budget -= len;
            sheet.include(pos);
            sheet.cells.insert(pos, cell);
            Ok(())
        };
        let visible =
            |meta: &calamine::Sheet| meta.typ == SheetType::WorkSheet && meta.visible == SheetVisible::Visible;
        let input = Cursor::new(bytes.as_slice());
        if ext != "xls" {
            package::check_size(&bytes)?;
        }
        match ext {
            "xlsx" | "xlsm" => {
                let mut book = Xlsx::new(input)?;
                for meta in book.sheets_metadata().to_vec().into_iter().filter(visible) {
                    let mut sheet = Sheet { name: meta.name, ..Default::default() };
                    let mut reader = book.worksheet_cells_reader(&sheet.name)?;
                    while let Some(cell) = reader.next_cell_with_formula()? {
                        add(&mut sheet, cell.pos, cell.value.into(), cell.formula)?;
                    }
                    sheets.push(sheet);
                }
                styles.epoch1904 = book.has_1904_epoch();
                package::map_parts(&bytes, &mut sheets, &mut styles, ext == "xlsx")?;
            }
            "xlsb" => {
                let mut book = Xlsb::new(input)?;
                for meta in book.sheets_metadata().to_vec().into_iter().filter(visible) {
                    let mut sheet = Sheet { name: meta.name, ..Default::default() };
                    let mut reader = book.worksheet_cells_reader(&sheet.name)?;
                    while let Some(cell) = reader.next_cell()? {
                        add(&mut sheet, cell.get_position(), cell.get_value().clone().into(), None)?;
                    }
                    sheets.push(sheet);
                }
            }
            "xls" => {
                let mut book = Xls::new(input)?;
                for meta in book.sheets_metadata().to_vec().into_iter().filter(visible) {
                    let mut sheet = Sheet { name: meta.name, ..Default::default() };
                    let range = book.worksheet_range(&sheet.name)?;
                    let (r, c) = range.start().unwrap_or_default();
                    for (y, x, data) in range.used_cells() {
                        add(&mut sheet, (r + y as u32, c + x as u32), data.clone(), None)?;
                    }
                    sheets.push(sheet);
                }
            }
            _ => return Err(t("Okänt Excel-format.").into()),
        }
        if sheets.is_empty() {
            return Err(t("Inga synliga kalkylblad.").into());
        }
        Ok(Self {
            source: bytes,
            styles,
            sheets,
            active: 0,
            undo: vec![],
            redo: vec![],
            revision: 0,
            saved: 0,
            serial: 0,
            view: Default::default(),
        })
    }

    pub fn writable(&self) -> bool {
        self.sheets.iter().any(|s| s.part.is_some())
    }
    pub fn dirty(&self) -> bool {
        self.revision != self.saved
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn mark_saved(&mut self) {
        self.saved = self.revision;
        self.view.typing = false;
    }
    pub fn mark_recovered(&mut self) {
        self.saved = u64::MAX;
    }

    pub fn bytes(&self) -> std::result::Result<Vec<u8>, String> {
        if !self.writable() {
            return Err(t("Arbetsboken är skrivskyddad.").into());
        }
        if self.sheets.iter().all(|s| s.edits.is_empty()) {
            return Ok(self.source.clone());
        }
        package::save(&self.source, &self.sheets).map_err(|e| format!("{} {e}", t("Kunde inte spara Excel-filen.")))
    }

    fn edit(&mut self, text: String) {
        let sheet = &self.sheets[self.active];
        if sheet.editable() {
            self.put(self.active, sheet.selected, text, 0);
        }
    }

    // Skriver en cell och för in den i ångrahistoriken. Returnerar om något ändrades.
    fn put(&mut self, sheet: usize, pos: Pos, text: String, batch: u64) -> bool {
        let s = &mut self.sheets[sheet];
        if s.input(pos) == text {
            return false;
        }
        for rule in &mut s.rules {
            rule.invalidate(pos);
        }
        let previous = s.edits.insert(pos, text);
        if batch != 0 || !self.view.typing {
            self.undo.push(Change { sheet, pos, previous, revision: self.revision, batch });
        }
        self.redo.clear();
        self.serial += 1;
        self.revision = self.serial;
        s.include(pos);
        true
    }

    fn undo(&mut self, redo: bool) {
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        while let Some(mut change) = from.pop() {
            self.active = change.sheet;
            let sheet = &mut self.sheets[self.active];
            sheet.selected = change.pos;
            for rule in &mut sheet.rules {
                rule.invalidate(change.pos);
            }
            change.previous = match change.previous {
                Some(s) => sheet.edits.insert(change.pos, s),
                None => sheet.edits.remove(&change.pos),
            };
            std::mem::swap(&mut change.revision, &mut self.revision);
            let batch = change.batch;
            to.push(change);
            self.view.typing = false;
            self.view.reveal = true;
            if batch == 0 || from.last().is_none_or(|c| c.batch != batch) {
                break;
            }
        }
    }
}

impl Workbook {
    pub(crate) fn location(&self) -> (String, u32, u32) {
        let s = &self.sheets[self.active];
        (s.name.clone(), s.selected.0, s.selected.1)
    }
    pub(crate) fn restore_location(&mut self, (name, r, c): (String, u32, u32)) {
        if let Some(i) = self.sheets.iter().position(|s| s.name == name) {
            self.active = i;
            let pos = self.sheets[i].layout.step((r.min(ROWS - 1), c.min(COLS - 1)), 0, 0);
            self.select(pos);
        }
    }
}

impl Workbook {
    pub(crate) fn search_parts(&self) -> Vec<crate::document_text::Part> {
        use crate::document_text::{Location, Part};
        self.sheets
            .iter()
            .map(|s| {
                let mut cells = Vec::new();
                let mut text = String::new();
                // Båda kartorna är redan sorterade. Läs en ändrad cell en gång.
                let mut edits = s.edits.keys().copied().peekable();
                let mut original = s.cells.keys().copied().peekable();
                while let Some(pos) = match (original.peek(), edits.peek()) {
                    (Some(a), Some(b)) if a < b => original.next(),
                    (Some(a), Some(b)) if a == b => {
                        original.next();
                        edits.next()
                    }
                    (_, Some(_)) => edits.next(),
                    _ => original.next(),
                } {
                    let (value, _) = s.display(pos, self.revision != 0);
                    if value.is_empty() {
                        continue;
                    }
                    cells.push((text.len(), pos.0, pos.1));
                    text.push_str(&address(pos));
                    text.push('\t');
                    text.push_str(value);
                    text.push('\n');
                }
                Part { label: s.name.clone(), text, location: Location::Sheet(s.name.clone(), cells.into()) }
            })
            .collect()
    }
}

// Verktygsfunktioner för assistenten. Felen är korta meningar riktade till modellen.
const TOOL_CELLS: usize = 2000;
const TOOL_CHARS: usize = 40_000;
const CELL_CHARS: usize = 32_767;

impl Workbook {
    fn tool_sheet(&self, name: Option<&str>) -> std::result::Result<usize, String> {
        let Some(name) = name else { return Ok(self.active) };
        let found = self.sheets.iter().position(|s| s.name == name);
        let found = found.or_else(|| self.sheets.iter().position(|s| s.name.to_lowercase() == name.to_lowercase()));
        found.ok_or_else(|| {
            let names: Vec<_> = self.sheets.iter().map(|s| s.name.as_str()).collect();
            format!("Bladet ”{name}” finns inte. Blad: {}.", names.join(", "))
        })
    }

    pub(crate) fn tool_read(&self, sheet: Option<&str>, range: Option<&str>) -> std::result::Result<serde_json::Value, String> {
        let i = self.tool_sheet(sheet)?;
        let s = &self.sheets[i];
        let ((r0, c0), (r1, c1)) = match range {
            Some(range) => {
                let (a, b) = package::bounds(range.trim()).ok_or_else(|| format!("Ogiltigt område ”{range}”. Använd t.ex. A1:D20."))?;
                ((a.0.min(b.0), a.1.min(b.1)), (a.0.max(b.0), a.1.max(b.1)))
            }
            None => ((0, 0), s.extent),
        };
        // Båda kartorna är sorterade: de första gränserna räcker för de första cellerna.
        let rows = (r0, 0)..=(r1, COLS);
        let mut found = std::collections::BTreeSet::new();
        for pos in s.cells.range(rows.clone()).map(|(p, _)| p).chain(s.edits.range(rows).map(|(p, _)| p)) {
            if (c0..=c1).contains(&pos.1) && !s.input(*pos).is_empty() {
                found.insert(*pos);
            }
            if found.len() > TOOL_CELLS * 2 {
                break;
            }
        }
        let (mut cells, mut values) = (serde_json::Map::new(), serde_json::Map::new());
        let (mut chars, mut truncated) = (0, false);
        for pos in found {
            let input = s.input(pos);
            let value = s.cells.get(&pos).filter(|v| v.formula.is_some() && !s.edits.contains_key(&pos) && !v.value.is_empty());
            chars += input.chars().count() + value.map_or(0, |v| v.value.chars().count()) + 10;
            if cells.len() >= TOOL_CELLS || chars > TOOL_CHARS {
                truncated = true;
                break;
            }
            cells.insert(address(pos), input.into());
            if let Some(v) = value {
                values.insert(address(pos), v.value.as_str().into());
            }
        }
        Ok(serde_json::json!({
            "sheet": s.name,
            "sheets": self.sheets.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            "editable": s.part.is_some(),
            "selected": address(s.selected),
            "cells": cells,
            "values": values,
            "truncated": truncated,
        }))
    }

    // Allt kontrolleras först så att inget ändras vid fel. Alla celler blir ett ångrasteg.
    pub(crate) fn tool_set(&mut self, sheet: Option<&str>, cells: &serde_json::Map<String, serde_json::Value>) -> std::result::Result<String, String> {
        use serde_json::Value;
        let i = self.tool_sheet(sheet)?;
        if cells.is_empty() {
            return Err("Inga celler angavs.".into());
        }
        if cells.len() > TOOL_CELLS {
            return Err(format!("För många celler: högst {TOOL_CELLS} per anrop."));
        }
        let s = &self.sheets[i];
        let mut writes = Vec::with_capacity(cells.len());
        for (name, value) in cells {
            let pos = position(name.trim()).ok_or_else(|| format!("Ogiltig celladress ”{name}”."))?;
            let text = match value {
                Value::Null => String::new(),
                Value::String(t) => t.clone(),
                Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
                Value::Number(n) => match n.as_f64() {
                    Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => (f as i64).to_string(),
                    _ => n.to_string(),
                },
                _ => return Err(format!("Cell {name}: värdet måste vara text, tal, sant/falskt eller null.")),
            };
            if text.chars().count() > CELL_CHARS {
                return Err(format!("Cell {name}: texten är längre än {CELL_CHARS} tecken."));
            }
            if s.part.is_none() {
                return Err(format!("Bladet ”{}” är skrivskyddat.", s.name));
            }
            if !s.writable(pos) {
                return Err(format!("Cell {name} är skyddad och kan inte ändras."));
            }
            if s.layout.merged(pos).0 != pos {
                return Err(format!("Cell {name} ingår i en sammanslagen cell. Skriv i {} i stället.", address(s.layout.merged(pos).0)));
            }
            writes.push((pos, text));
        }
        self.active = i;
        self.view.typing = false;
        let batch = self.serial + 1;
        let changed = writes.iter().filter(|(pos, text)| self.put(i, *pos, text.clone(), batch)).count();
        let sheet = &mut self.sheets[i];
        sheet.selected = writes[0].0;
        self.view.reveal = true;
        Ok(format!("Ändrade {changed} celler i {}.", sheet.name))
    }
}
