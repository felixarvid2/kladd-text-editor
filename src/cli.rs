//! Kommandoraden: tolkas här, utan sidoeffekter, och utförs i `main.rs`.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::notes::Start;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Cli {
    pub version: bool,
    pub help: bool,
    /// Prova anslutningen till AI-agenten och skriv ut hur det gick.
    pub ai_check: bool,
    /// Ett separat fönster i stället för det som redan är öppet.
    pub new_window: bool,
    /// Anteckningsläget (`--notes`) eller en ny anteckning (`--new-note`).
    pub notes: Option<Start>,
    pub files: Vec<PathBuf>,
}

/// Okända flaggor hoppas över, så att ett program som skickar med något extra inte hindrar Kladd från att starta.
pub fn parse(args: impl IntoIterator<Item = OsString>) -> Cli {
    let mut cli = Cli::default();
    for arg in args {
        let s = arg.to_string_lossy();
        match &*s {
            "--version" | "-V" => cli.version = true,
            "--help" | "-h" => cli.help = true,
            "--ai-check" => cli.ai_check = true,
            "--new-window" | "-n" => cli.new_window = true,
            // En ny anteckning visar också panelen, så den vinner om båda anges.
            "--notes" | "--anteckningar" => cli.notes = cli.notes.or(Some(Start::Show)),
            "--new-note" | "--ny-anteckning" => cli.notes = Some(Start::New),
            _ if s.starts_with('-') => {}
            _ => cli.files.push(match s.strip_prefix("file://") {
                Some(rest) => PathBuf::from(crate::percent_decode(rest)),
                None => PathBuf::from(&arg),
            }),
        }
    }
    cli
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Cli {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn notes_flags() {
        assert_eq!(p(&["--notes"]).notes, Some(Start::Show));
        assert_eq!(p(&["--anteckningar"]).notes, Some(Start::Show));
        assert_eq!(p(&["--new-note"]).notes, Some(Start::New));
        assert_eq!(p(&["--ny-anteckning"]).notes, Some(Start::New));
        assert_eq!(p(&["--new-note", "--notes"]).notes, Some(Start::New));
        assert_eq!(p(&["--notes", "--new-note"]).notes, Some(Start::New));
        assert_eq!(p(&["a.md"]).notes, None);
    }

    #[test]
    fn files_and_other_flags() {
        let c = p(&["-n", "a b.md", "--okänd", "file:///tmp/%C3%A5.md", "--notes"]);
        assert!(c.new_window && !c.version && !c.help);
        assert_eq!(c.files, [PathBuf::from("a b.md"), PathBuf::from("/tmp/å.md")]);
        assert_eq!(c.notes, Some(Start::Show));
        assert!(p(&["--version"]).version && p(&["-h"]).help && p(&["--ai-check"]).ai_check);
        assert_eq!(p(&[]), Cli::default());
    }
}
