//! Engelska texter för gamla dokumentformat (.doc, .rtf) och bildformat (svensk källtext, engelsk text).

pub const EN: &[(&str, &str)] = &[
    ("Äldre dokument", "Older documents"),
    ("Kunde inte skapa en temporär katalog: {e}", "Could not create a temporary folder: {e}"),
    ("Kunde inte starta LibreOffice: {e}", "Could not start LibreOffice: {e}"),
    ("LibreOffice svarade inte inom {s} sekunder. Konverteringen avbröts.", "LibreOffice did not respond within {s} seconds. The conversion was cancelled."),
    ("LibreOffice kunde inte konvertera filen.", "LibreOffice could not convert the file."),
    ("{name} konverterades med LibreOffice. Originalet ändras inte: Spara som skapar en .docx.", "{name} was converted with LibreOffice. The original is left unchanged: Save as creates a .docx."),
    ("Konverteringen avbröts.", "The conversion was cancelled."),
    ("Konverterar {name} med LibreOffice … {s} s", "Converting {name} with LibreOffice … {s} s"),
    ("Kladd kunde inte läsa {name}: formatet stöds inte eller filen är skadad. Med LibreOffice installerat (libreoffice.org) öppnar Kladd fler äldre format; annars kan du öppna filen i Word och spara som .docx.", "Kladd could not read {name}: the format is not supported or the file is damaged. With LibreOffice installed (libreoffice.org) Kladd opens more older formats; otherwise you can open the file in Word and save it as .docx."),
    ("{name} är lösenordsskyddad. Kladd kan inte öppna krypterade dokument: ta bort lösenordet i Word och öppna filen igen.", "{name} is password protected. Kladd cannot open encrypted documents: remove the password in Word and open the file again."),
    ("{name} lästes av Kladd. Originalet ändras inte: Spara som skapar en .docx.", "{name} was read by Kladd. The original is left unchanged: Save as creates a .docx."),
    ("Läser {name} … {s} s", "Reading {name} … {s} s"),
    ("Kunde inte läsa {name}: {e}", "Could not read {name}: {e}"),
];
