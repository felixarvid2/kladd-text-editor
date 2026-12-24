//! Vad assistenten får göra. Varje anrop beskrivs av en `Plan` innan något händer: vilket slags åtgärd det är och vad
//! användaren ska få läsa om hen tillfrågas. `verdict` avgör sedan, på ett enda ställe.
//!
//! Verktygen körs med användarens egna rättigheter, utanför systemagentens sandlåda, och agenten läser text som någon
//! annan kan ha skrivit. Därför frågar Kladd alltid innan något skrivs till disk eller lämnar appen, och innan något
//! läses utanför den öppna mappen.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{KladdApp, b, n, s};
use crate::app::truncate;
use crate::assistant::{endpoint, tools};
use crate::i18n::t;
use crate::tf;

/// Hur mycket assistenten får göra utan att fråga.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Direct,
    Ask,
    Read,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Direct, Mode::Ask, Mode::Read];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Direct => t("Gör direkt"),
            Mode::Ask => t("Fråga först"),
            Mode::Read => t("Bara läsa"),
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Mode::Direct => t("Ändringar som går att ångra görs direkt. Innan något sparas eller lämnar Kladd kommer en fråga."),
            Mode::Ask => t("Assistenten frågar före varje ändring."),
            Mode::Read => t("Assistenten får läsa och förklara men inte ändra något."),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Läser det som är öppet, eller visar något.
    Read,
    /// Går att ångra eller gör ingen skada.
    Change,
    /// Skriver till disk, lämnar appen eller går inte att ångra.
    Outside,
}

#[derive(Debug)]
pub struct Plan {
    pub class: Class,
    /// Fråga även om läget inte kräver det (filer utanför den öppna mappen).
    pub ask: bool,
    pub title: String,
    pub detail: Vec<String>,
}

impl Plan {
    fn new(class: Class, title: impl Into<String>) -> Plan {
        Plan { class, ask: false, title: title.into(), detail: Vec::new() }
    }

    fn line(mut self, l: impl Into<String>) -> Plan {
        self.detail.push(l.into());
        self
    }

    fn asking(mut self, ask: bool) -> Plan {
        self.ask |= ask;
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Go,
    Ask,
    Refuse,
}

pub fn verdict(mode: Mode, class: Class, ask: bool) -> Verdict {
    match (class, mode) {
        (Class::Read, _) if ask => Verdict::Ask,
        (Class::Read, _) => Verdict::Go,
        (_, Mode::Read) => Verdict::Refuse,
        (Class::Outside, _) | (_, Mode::Ask) => Verdict::Ask,
        (Class::Change, Mode::Direct) if ask => Verdict::Ask,
        (Class::Change, Mode::Direct) => Verdict::Go,
    }
}

/// Kommandona i registret. `None`: bara för användaren (`file.reopen` skulle öppna en fil utan frågan om var den ligger;
/// det gör `kladd_open`). Ett nytt kommando måste få en rad här (testet nedan).
pub fn command_class(id: &str) -> Option<Class> {
    Some(match id {
        // Lämnar appen, skriver till disk, skickar text till en tjänst eller tar bort ett skydd.
        "file.save" | "file.quit" | "view.pdf_reload" | "pdf.external" | "help.update" | "setting.auto_update"
        | "setting.autosave" | "setting.recovery" | "tools.grammar" => Class::Outside,
        // Visar bara något annat, eller öppnar ett fönster som användaren själv svarar i.
        "file.history" | "file.quick_open" | "edit.find" | "edit.replace" | "edit.find_next" | "edit.find_prev"
        | "edit.find_files" | "view.split_v" | "view.split_h" | "view.other_pane" | "view.nav_pane" | "view.preview"
        | "view.side_preview" | "view.workspace" | "view.notes" | "view.zoom_in" | "view.zoom_out" | "view.zoom_reset"
        | "view.pdf_sidebar" | "view.pdf_present" | "view.pdf_goto" | "view.pptx_thumbs" | "view.pptx_notes"
        | "view.pptx_single" | "view.pptx_scroll" | "view.pptx_fit_window" | "view.pptx_fit_width" | "view.pptx_show"
        | "view.pptx_show_here" | "tools.compare" | "tools.settings" | "tools.palette" | "tools.lsp_panel"
        | "git.compare" | "git.blame" | "git.scm" | "review.prev" | "review.next" | "review.show_comments"
        | "help.about" => Class::Read,
        "file.new" | "file.new_note" | "file.new_template" | "file.new_pmd" | "file.new_workbook"
        | "file.new_presentation" | "file.new_presentation_template" | "file.open" | "file.save_as"
        | "file.save_template" | "file.save_copy" | "file.export_pmd" | "file.export_html" | "file.export_epub"
        | "file.export_notes" | "file.pptx_export_pdf" | "file.pptx_edit" | "file.pptx_edit_copy" | "file.print"
        | "file.open_folder" | "file.close_folder" | "file.close_tab" | "edit.undo" | "edit.redo"
        | "edit.pdf_undo" | "edit.pdf_redo" | "view.wrap" | "view.line_numbers" | "view.vim" | "view.document"
        | "view.white_paper" | "view.theme" | "insert.image" | "insert.toc" | "insert.table" | "insert.footnote"
        | "insert.equation" | "insert.header" | "insert.footer" | "insert.section_break" | "insert.landscape"
        | "insert.portrait" | "insert.columns" | "insert.column_break" | "insert.page_break" | "format.bold"
        | "format.italic" | "format.underline" | "format.strike" | "format.font_bigger" | "format.font_smaller"
        | "format.align_left" | "format.align_center" | "format.align_right" | "format.align_justify"
        | "format.normal" | "format.h1" | "format.h2" | "format.h3" | "format.bullets" | "format.numbered"
        | "format.quote" | "format.styles" | "format.page_setup" | "tools.spell" | "tools.grammar_settings"
        | "tools.autocorrect" | "tools.lsp_settings" | "review.track" | "review.accept" | "review.reject"
        | "review.accept_all" | "review.reject_all" | "review.comment" | "review.reply" | "review.delete_comment"
        | "review.your_name" | "pdf.ocr" | "pdf.edit" | "pdf.rotate_cw" | "pdf.rotate_ccw" | "pdf.append"
        | "pdf.copy_page" | "setting.lang_auto" | "setting.lang_sv" | "setting.lang_en" => Class::Change,
        _ => return None,
    })
}

/// Inställningar som assistenten kan ändra efter en fråga. Det som styr assistenten själv, startar program eller
/// skickar text till en tjänst finns inte med.
pub const SETTABLE: [&str; 27] = [
    "dark", "font_size", "wrap", "side_preview", "line_numbers", "restore_tabs", "group_tabs", "word_zoom", "spell",
    "spell_lang", "autosave_recovery", "nav_pane", "author_name", "word_comments", "epub", "pptx", "auto_update_check",
    "autosave", "split_ratio", "workspace_panel", "workspace_hidden", "notes_panel", "notes_pinned", "lang",
    "autocorrect", "vim", "white_paper",
];

impl KladdApp {
    /// Hela, verkliga sökvägen (länkar följda) till en fil eller mapp som agenten nämner. Den byts in i argumenten, så
    /// att det användaren godkänner är det som används.
    fn ai_path(&self, raw: &str) -> Result<PathBuf, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("Argumentet path saknas.".into());
        }
        let typed = match raw.strip_prefix("~/").and_then(|r| Some(crate::platform::home_dir()?.join(r))) {
            Some(p) => p,
            None => PathBuf::from(raw),
        };
        let full = match &self.settings.workspace {
            _ if typed.is_absolute() => typed,
            Some(root) => root.join(typed),
            None => return Err("Ange hela sökvägen: ingen mapp är öppen.".into()),
        };
        let real = full.canonicalize().or_else(|_| {
            let name = full.file_name().ok_or("Sökvägen saknar ett namn.")?;
            let dir = full.parent().and_then(|p| p.canonicalize().ok()).ok_or("Mappen finns inte.")?;
            Ok::<_, String>(dir.join(name))
        })?;
        if self.ai.private.as_ref().is_none_or(|p| p.hides(&full) || p.hides(&real)) {
            return Err("Filen är undantagen från AI:n (never_read, eller en nyckelfil).".into());
        }
        Ok(real)
    }

    /// I den öppna mappen eller anteckningarna: där får assistenten läsa utan att fråga.
    fn ai_inside(&self, path: &Path) -> bool {
        let notes = self.notes.dir();
        self.settings.workspace.as_ref().is_some_and(|w| path.starts_with(w.canonicalize().as_ref().unwrap_or(w)))
            || (!notes.as_os_str().is_empty() && path.starts_with(notes))
    }

    /// Prövar anropet och beskriver det. Fyller i fliken och hela sökvägar i `args`. Ett fel går till agenten.
    pub(super) fn ai_plan(&mut self, tool: &str, args: &mut Value) -> Result<Plan, String> {
        self.notes.sync_dir(&self.settings.notes_dir);
        if tools::takes_tab(tool) {
            // Fliken bestäms nu, så att en fråga som väntar inte byter mål när användaren byter flik.
            let id = match n(args, "tab") {
                Some(id) => id as u64,
                None => self.docs.get(self.active).map_or(0, |d| d.id),
            };
            match self.index_of(id) {
                Some(i) => {
                    let hidden = |p: &Path| self.ai.private.as_ref().is_none_or(|r| r.hides(p));
                    if tool != "kladd_tab" && self.docs[i].path.as_deref().is_some_and(hidden) {
                        return Err("Flikens fil är undantagen från AI:n (never_read, eller en nyckelfil).".into());
                    }
                    args["tab"] = json!(id);
                }
                None if tool == "kladd_run" && args.get("tab").is_none() => {}
                None => return Err("Ingen sådan flik är öppen. Se kladd_state.".into()),
            }
        }
        let mut place = None;
        if args.get("path").is_some() {
            let p = self.ai_path(s(args, "path"))?;
            args["path"] = json!(p.to_string_lossy());
            place = Some(p);
        }
        let path = || place.as_deref().ok_or("Argumentet path saknas.");
        let shown = place.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let outside = place.as_ref().is_some_and(|p| !self.ai_inside(p));
        let doc = n(args, "tab").and_then(|id| self.index_of(id as u64)).map(|i| &self.docs[i]);
        let title = doc.map(|d| d.title()).unwrap_or_default();
        let change = || tf!("Ändra i {title}?", title = title);
        use Class::{Change, Outside, Read};
        Ok(match tool {
            "kladd_edit" => Plan::new(Change, change())
                .line(tf!("Byt: {text}", text = truncate(s(args, "old"), 600)))
                .line(tf!("mot: {text}", text = truncate(s(args, "new"), 1500))),
            "kladd_write" => Plan::new(Change, change()).line(truncate(s(args, "text"), 2000)),
            "kladd_set_cells" => {
                let cells = args["cells"].as_object().into_iter().flatten();
                let mut plan = Plan::new(Change, change());
                for (cell, v) in cells.take(40) {
                    plan = plan.line(format!("{cell}: {}", truncate(&super::shown(v), 200)));
                }
                plan
            }
            "kladd_edit_slides" => {
                let edits = args["edits"].as_array().into_iter().flatten();
                edits.take(40).fold(Plan::new(Change, change()), |p, e| p.line(truncate(&e.to_string(), 300)))
            }
            "kladd_insert_image" => Plan::new(Change, change()).line(path().map(|_| shown)?).asking(outside),
            "kladd_run" => {
                let id = s(args, "command");
                let cmd = super::commands::find(id).ok_or("Okänt kommando. Se kladd_commands.")?;
                let class = command_class(id).ok_or("Det kommandot är bara för användaren.")?;
                let plan = Plan::new(class, tf!("Köra {command}?", command = cmd.label()));
                if title.is_empty() { plan } else { plan.line(title) }
            }
            "kladd_new" => match s(args, "kind") {
                k @ ("workbook" | "presentation" | "pmd") if args.get("text").is_some() => {
                    return Err(format!("text går inte att ange för {k}. Skapa fliken först och fyll den sedan."));
                }
                "text" | "document" | "workbook" | "presentation" | "pmd" => Plan::new(Change, t("Skapa en ny flik?")),
                "note" => Plan::new(Change, t("Skapa en ny anteckning?")),
                _ => return Err("kind ska vara text, document, workbook, presentation, pmd eller note.".into()),
            }
            .line(truncate(s(args, "text"), 1000)),
            "kladd_open" => {
                let p = path()?;
                if !p.is_file() {
                    return Err("Filen finns inte.".into());
                }
                let open = self.docs.iter().any(|d| d.path.as_deref() == Some(p));
                Plan::new(Read, t("Låta assistenten läsa en fil utanför mappen?")).line(shown).asking(outside && !open)
            }
            "kladd_save" => match &place {
                None if doc.is_some_and(|d| d.path.is_none()) => {
                    return Err("Fliken har ingen fil än. Ange path.".into());
                }
                None if b(args, "copy") => return Err("Ange path för kopian.".into()),
                None if doc.is_some_and(|d| d.needs_save_as()) => {
                    return Err("Filen går inte att spara i sitt eget format. Ange path med en annan ändelse, t.ex. .docx eller .pptx.".into());
                }
                None => {
                    let path = doc.and_then(|d| d.path.as_ref()).map(|p| p.display().to_string()).unwrap_or_default();
                    Plan::new(Outside, tf!("Spara {title}?", title = title)).line(path)
                }
                Some(p) => {
                    if p.is_dir() {
                        return Err("Sökvägen är en mapp. Ange också filens namn.".into());
                    }
                    if p.extension().is_none() && doc.is_some_and(|d| d.pptx.is_some() || d.excel.is_some() || d.pdfv.is_some()) {
                        return Err("Ange filens ändelse i path.".into());
                    }
                    if p.exists() && !b(args, "overwrite") {
                        return Err("Det finns redan en fil där. Välj ett annat namn, eller sätt overwrite om användaren vill skriva över den.".into());
                    }
                    let q = if b(args, "copy") {
                        tf!("Spara en kopia av {title}?", title = title)
                    } else {
                        tf!("Spara {title} som en ny fil?", title = title)
                    };
                    let plan = Plan::new(Outside, q).line(shown);
                    if p.exists() { plan.line(t("Skriver över filen som finns där.")) } else { plan }
                }
            },
            "kladd_tab" => match s(args, "action") {
                "show" => Plan::new(Read, ""),
                "close" if doc.is_some_and(|d| d.dirty && !self.is_note(d)) => {
                    if !b(args, "discard") {
                        return Err("Fliken har osparade ändringar. Spara den först, eller sätt discard om användaren vill kasta dem.".into());
                    }
                    Plan::new(Outside, tf!("Stänga {title} utan att spara?", title = title)).line(t("Osparade ändringar går förlorade."))
                }
                "close" => Plan::new(Change, tf!("Stänga {title}?", title = title)),
                _ => return Err("action ska vara show eller close.".into()),
            },
            "kladd_files" => {
                let q = match s(args, "action") {
                    "list" if place.is_none() && self.settings.workspace.is_none() => return Err("Ingen mapp är öppen.".into()),
                    "list" => return Ok(Plan::new(Read, t("Låta assistenten se innehållet i en annan mapp?")).line(shown).asking(outside)),
                    "open_folder" if !path()?.is_dir() => return Err("Mappen finns inte.".into()),
                    "open_folder" => {
                        return Ok(Plan::new(Read, t("Öppna mappen?")).line(shown).line(t("Assistenten får sedan läsa filerna i den.")).asking(true));
                    }
                    "create" => t("Skapa en fil?"),
                    "create_folder" => t("Skapa en mapp?"),
                    "rename" => {
                        // Det nya namnet får inte heller vara en undantagen plats.
                        let new = path()?.with_file_name(crate::workspace::valid_name(s(args, "new_name"))?);
                        self.ai_path(&new.to_string_lossy())?;
                        t("Byta namn?")
                    }
                    "trash" => t("Flytta till papperskorgen?"),
                    _ => return Err("action ska vara list, create, create_folder, rename, trash eller open_folder.".into()),
                };
                path()?;
                let plan = Plan::new(Outside, q).line(shown);
                if s(args, "new_name").is_empty() { plan } else { plan.line(tf!("Nytt namn: {name}", name = s(args, "new_name"))) }
            }
            "kladd_settings" => {
                let Some(set) = args.get("set").and_then(Value::as_object).filter(|m| !m.is_empty()) else {
                    return Ok(Plan::new(Read, ""));
                };
                let now = serde_json::to_value(&self.settings).unwrap_or_default();
                let mut plan = Plan::new(Outside, t("Ändra inställningar?"));
                for (key, v) in set {
                    if !SETTABLE.contains(&key.as_str()) {
                        return Err(format!("{key} går inte att ändra härifrån. Användaren kan göra det i Inställningar."));
                    }
                    plan = plan.line(format!("{key}: {} → {}", truncate(&now[key].to_string(), 200), truncate(&v.to_string(), 400)));
                }
                plan
            }
            "kladd_git" => {
                if self.git.repo().is_none() {
                    return Err("Den öppna mappen är inget git-arkiv (eller så är git inte installerat).".into());
                }
                let action = s(args, "action");
                let what = match action {
                    "status" | "log" | "diff" => return Ok(Plan::new(Read, "")),
                    "commit" if s(args, "message").trim().is_empty() => return Err("Argumentet message saknas.".into()),
                    "commit" => s(args, "message").to_owned(),
                    "switch" | "new_branch" if !branch_ok(s(args, "branch")) => return Err("Ange en giltig gren i branch.".into()),
                    "switch" | "new_branch" => s(args, "branch").to_owned(),
                    "stage" | "unstage" => super::strings(&args["paths"]).join("\n"),
                    "fetch" | "pull" | "push" => self.settings.workspace.as_ref().map(|w| w.display().to_string()).unwrap_or_default(),
                    _ => return Err("Okänd action.".into()),
                };
                let class = if matches!(action, "stage" | "unstage") { Change } else { Outside };
                Plan::new(class, tf!("Köra git {action}?", action = action)).line(what)
            }
            "kladd_history" => {
                if doc.is_some_and(|d| d.path.is_none()) {
                    return Err("Fliken är inte sparad, så den har ingen historik.".into());
                }
                match s(args, "action") {
                    "list" | "read" => Plan::new(Read, ""),
                    "restore" => Plan::new(Change, tf!("Lägga tillbaka en äldre version av {title}?", title = title)),
                    _ => return Err("action ska vara list, read eller restore.".into()),
                }
            }
            "kladd_pdf" => match s(args, "action") {
                "goto" | "fields" => Plan::new(Read, ""),
                a @ ("rotate" | "delete" | "move") => {
                    Plan::new(Change, change()).line(format!("{a} {}", args["pages"]))
                }
                "fill" => {
                    let values = args["values"].as_object().ok_or("Argumentet values saknas.")?;
                    values.iter().take(60).fold(Plan::new(Change, change()), |p, (k, v)| p.line(format!("{k}: {}", truncate(&super::shown(v), 200))))
                }
                "insert" => Plan::new(Change, change()).line(path().map(|_| shown)?).asking(outside),
                "extract" => {
                    if path()?.exists() {
                        return Err("Det finns redan en fil där. Välj ett annat namn.".into());
                    }
                    Plan::new(Outside, t("Spara sidorna i en ny fil?")).line(shown).line(args["pages"].to_string())
                }
                _ => return Err("Okänd action.".into()),
            },
            "kladd_search" if s(args, "where") == "folder" && self.settings.workspace.is_none() => {
                return Err("Ingen mapp är öppen.".into());
            }
            "kladd_state" | "kladd_read" | "kladd_search" | "kladd_select" | "kladd_commands" | "kladd_notes"
            | "kladd_read_cells" | "kladd_read_slide" => Plan::new(Read, ""),
            _ => return Err("Okänt verktyg.".into()),
        })
    }

    /// Reglerna för undantagna filer, lästa på nytt för varje anrop. Går de inte att läsa görs ingenting.
    pub(super) fn ai_load_private(&mut self) -> Result<(), String> {
        self.ai.private = None;
        self.ai.private = Some(std::sync::Arc::new(endpoint::Private::load()?));
        Ok(())
    }
}

/// Ett grennamn som inte kan tas för en flagga.
fn branch_ok(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-') && !name.contains(|c: char| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn besluten_per_lage() {
        use Class::*;
        for mode in Mode::ALL {
            assert_eq!(verdict(mode, Read, false), Verdict::Go);
            // Utanför mappen: alltid en fråga, även när agenten bara läser.
            assert_eq!(verdict(mode, Read, true), Verdict::Ask);
        }
        assert_eq!(verdict(Mode::Direct, Change, false), Verdict::Go);
        assert_eq!(verdict(Mode::Direct, Change, true), Verdict::Ask);
        assert_eq!(verdict(Mode::Ask, Change, false), Verdict::Ask);
        assert_eq!(verdict(Mode::Direct, Outside, false), Verdict::Ask);
        assert_eq!(verdict(Mode::Ask, Outside, false), Verdict::Ask);
        assert_eq!(verdict(Mode::Read, Change, false), Verdict::Refuse);
        assert_eq!(verdict(Mode::Read, Outside, true), Verdict::Refuse);
    }

    #[test]
    fn alla_kommandon_ar_bedomda() {
        for c in super::super::commands::ALL {
            let own = ["view.ai", "file.reopen"].contains(&c.id);
            assert_eq!(command_class(c.id).is_none(), own, "{} saknar klass i command_class", c.id);
        }
        assert_eq!(command_class("file.save"), Some(Class::Outside));
    }

    #[test]
    fn installningarna_finns_och_ror_inte_assistenten() {
        let all = serde_json::to_value(crate::app::Settings::default()).unwrap();
        for key in SETTABLE {
            assert!(all.get(key).is_some(), "{key}");
            assert!(!key.starts_with("ai") && !["lsp_commands", "grammar_server", "workspace", "notes_dir"].contains(&key));
        }
    }

    /// Inställningar från en äldre version behålls, och assistenten är av tills den slås på.
    #[test]
    fn aldre_installningar() {
        let mut old = serde_json::to_value(crate::app::Settings { font_size: 21.0, ai: true, ..Default::default() }).unwrap();
        let again: crate::app::Settings = serde_json::from_value(old.clone()).unwrap();
        assert!(again.ai);
        for key in ["ai", "ai_panel", "ai_mode"] {
            old.as_object_mut().unwrap().remove(key).unwrap();
        }
        let s: crate::app::Settings = serde_json::from_value(old).unwrap();
        assert!(!s.ai && s.ai_mode == Mode::Direct && s.font_size == 21.0);
    }

    #[test]
    fn grennamn() {
        assert!(branch_ok("claude/ny-gren") && !branch_ok("--upload-pack=x") && !branch_ok("a b") && !branch_ok(""));
    }
}
