//! Engelska texter för anteckningsläget (`notes/`). Svensk källtext först, engelsk text sist.
//! *Anteckningar*, *Byt namn…* m.fl. finns redan i andra tabeller.

pub const EN: &[(&str, &str)] = &[
    // Kommandon och menyer
    ("Ny anteckning", "New Note"),
    ("Talaranteckningar", "Speaker Notes"),
    // Panelen
    ("Dölj anteckningarna (Ctrl+Shift+A)", "Hide the notes (Ctrl+Shift+A)"),
    ("Ny anteckning (Ctrl+N)", "New Note (Ctrl+N)"),
    ("Välj en annan mapp för anteckningarna", "Choose a different folder for the notes"),
    ("Sök i anteckningar", "Search notes"),
    ("Alla mappar", "All folders"),
    ("Visa anteckningar ur en mapp", "Show notes from one folder"),
    ("Inga anteckningar än", "No notes yet"),
    ("Sparas som Markdown-filer i {folder}", "Saved as Markdown files in {folder}"),
    ("Skriv den första", "Write the First One"),
    ("Fäst anteckning", "Pin Note"),
    ("Lossa anteckning", "Unpin Note"),
    ("Öppna i egen flik", "Open in Its Own Tab"),
    ("Ta bort…", "Delete…"),
    // Dialoger och besked
    ("Filen byter namn. Rubriken i anteckningen ändras inte.", "The file is renamed. The heading in the note stays the same."),
    ("Kunde inte skapa anteckningen: {e}", "Couldn't create the note: {e}"),
    ("Mapp för anteckningar", "Notes folder"),
    // Inställningar
    ("Visa anteckningarna i sidopanelen", "Show the notes in the side panel"),
    ("Välj mapp…", "Choose Folder…"),
    ("Standardmappen", "Default Folder"),
    // Datum i listan
    ("i går", "yesterday"),
    ("måndag", "Monday"),
    ("tisdag", "Tuesday"),
    ("onsdag", "Wednesday"),
    ("torsdag", "Thursday"),
    ("fredag", "Friday"),
    ("lördag", "Saturday"),
    ("söndag", "Sunday"),
];
