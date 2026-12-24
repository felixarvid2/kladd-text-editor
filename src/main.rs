//! Kladd – en lugn och snygg texteditor.

// Ingen konsol på Windows i release (i debug behålls den så att stderr syns).
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod assistant;
mod autocorrect;
mod autocorrect_ui;
mod csv;
mod autosave;
mod bigfiles;
mod bigtext;
mod cli;
mod codehl;
mod doc;
mod pmd;
mod document_text;
mod epub;
mod excel;
mod docx;
mod dragscroll;
mod docx_notes;
mod docx_runs;
mod docx_para;
mod docx_styles;
mod docx_tables;
mod docx_tbox;
mod export;
mod grammar;
mod grammar_ui;
mod hf;
mod hf_inline;
mod imgfmt;
mod legacy;
mod ocr;
mod odt;
mod pdf_read;
mod pdf_write;
mod pdfview;
mod pptx;
mod search;
mod settings_ui;
mod preview;
mod print;
mod recovery;
mod review;
mod highlight;
mod history;
mod history_ui;
mod i18n;
mod icons;
mod keys;
mod lsp;
mod mdread;
mod mdwin;
mod macopen;
mod menubar;
mod mermaid;
mod math;
mod multicursor;
mod notes;
mod palette;
mod vim;
mod vim_ui;
mod paste;
mod panes;
mod platform;
mod single;
mod spell;
mod style;
mod templates;
mod templates_ui;
mod theme;
mod timing;
mod undo;
mod update;
mod word;
mod workspace;
mod find_files;
mod git;
mod git_ui;
#[cfg(test)]
mod code_export_tests;
#[cfg(test)]
mod corpus_tests;
#[cfg(test)]
mod word_fuzz_tests;
#[cfg(test)]
mod brk_tests;
#[cfg(test)]
mod svg_tests;

fn main() -> eframe::Result {
    timing::init();
    let cli = cli::parse(std::env::args_os().skip(1));
    if cli.version {
        println!("kladd {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if cli.help {
        i18n::set_lang(i18n::LangSetting::Auto.resolve());
        println!("{}", i18n::t(
            "Användning: kladd [--new-window] [--notes | --new-note] [FIL ...]\n\n\
             Öppnar filerna i varsin flik. Om Kladd redan är öppet läggs\n\
             filerna till som nya flikar där.\n\n\
             -n, --new-window   öppna ett separat fönster\n    \
             --notes        visa anteckningarna (även --anteckningar)\n    \
             --new-note     börja på en ny anteckning\n    \
             --ai-check     prova anslutningen till AI-agenten (Linuxbygget LFS)"
        ));
        return Ok(());
    }
    if cli.ai_check {
        i18n::set_lang(i18n::LangSetting::Auto.resolve());
        match app::assistant_ui::try_agent() {
            Ok(()) => println!("{}", i18n::t("Anslutningen till agenten fungerar.")),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return Ok(());
    }
    let cli::Cli { new_window, notes, files: wanted, .. } = cli;
    let mut files = Vec::new();
    for path in wanted {
        if !path.exists() {
            // Skapa filen så att `kladd ny.md` fungerar som i andra editorer.
            if let Err(e) = std::fs::write(&path, "") {
                i18n::set_lang(i18n::LangSetting::Auto.resolve());
                eprintln!("{}", crate::tf!("kladd: kunde inte skapa {path}: {e}", path = path.display(), e = e));
                continue;
            }
        }
        files.push(path);
    }

    // Kör Kladd redan? Skicka då filerna (och önskan om anteckningar) dit och avsluta.
    if !new_window && single::hand_over(&files, notes) {
        return Ok(());
    }

    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../packaging/icons/256/kladd.png"))
        .expect("giltig ikon");

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Kladd")
            .with_app_id("kladd")
            .with_inner_size([1120.0, 740.0])
            .with_min_inner_size([560.0, 360.0])
            .with_icon(icon)
            .with_drag_and_drop(true)
            // Kladd ritar sin egen titelrad med stäng, minimera och maximera.
            .with_decorations(false),
        persist_window: true,
        ..Default::default()
    };

    // Syntaxerna läses medan fönstret skapas, så att de är klara när de behövs.
    highlight::preload();
    timing::mark("fönster och inställningar klara, run_native");
    eframe::run_native(
        "kladd",
        options,
        Box::new(move |cc| {
            let mut app = app::KladdApp::new(cc, files, !new_window);
            app.notes.start = notes;
            Ok(Box::new(app))
        }),
    )
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod bigbench;
#[cfg(test)]
mod pdf_bench;
