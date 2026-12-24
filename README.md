<p align="center">
  <img src="packaging/icons/128/kladd.png" width="96" alt="Kladd">
</p>

<h1 align="center">Kladd</h1>

<p align="center">
  <strong>En lugn och snygg texteditor för Linux, Windows och macOS.</strong><br>
  För anteckningar, Markdown, Portable Markdown, Word-dokument, Excel, PDF och kod.
</p>

<p align="center">
  <img src="https://img.shields.io/badge/plattform-Linux%20%7C%20Windows%20%7C%20macOS-4c6ef5" alt="Linux, Windows, macOS">
  <img src="https://img.shields.io/badge/licens-MIT-2f9e44" alt="MIT">
</p>

| Mörkt tema | Ljust tema |
|---|---|
| ![Kladd i mörkt tema med Markdown](docs/markdown-morkt.png) | ![Kladd i ljust tema med sök och ersätt](docs/sok-ljust.png) |

Kladd har flikar, syntaxfärgning, sök och ersätt, delad vy, Git, språkservrar och ett Vim-läge för kod. Word- och
LibreOffice-dokument visas med riktiga sidor i ett dokumentläge, PDF:er i en egen visare och e-böcker (`.epub`) i ett läsläge. Gränssnittet finns på
svenska och engelska. Allt beskrivs i [handboken](docs/handbok.md).

Fäst viktiga flikar med högerklick och fortsätt med samma filer och delade vy nästa gång du startar Kladd.
Välj *Även dokument* i `Ctrl+Shift+F` för att söka i text, PMD, Word, ODT, PDF, EPUB, PowerPoint och Excel.
Under *Verktyg → Jämför dokument…* visas texten i två filer sida vid sida.
[Anteckningsläget](docs/handbok.md#anteckningar) (`Ctrl+Shift+A`) visar en mapp med Markdown-filer som sökbara anteckningar som sparas av sig själva.
I Linuxbygget [LFS](https://github.com/felixarvid2/LFS) kan systemets [AI-assistent](docs/handbok.md#ai-assistent) göra nästan allt i Kladd åt dig. Den är av tills du slår på den i inställningarna.

## Android

[Kladd för Android](android/README.md) finns som APK under [Releases](https://github.com/felixarvid2/kladd-text-editor/releases/tag/v2.29.0).
Mobilappen har stöd för UTF-8-text, sök och ersätt samt lokala utkast från Android 8.
Markdown och kod visas som ren text. Övriga funktioner på den här sidan gäller skrivbordsappen.

## Filformat

| Format | Filändelser | Öppna | Spara | Så visas filen |
|---|---|:-:|:-:|---|
| Text | `.txt`, `.log` m.fl. | ✓ | ✓ | Textredigerare |
| Markdown | `.md`, `.markdown` | ✓ | ✓ | Läsläge, *Redigera* byter till texten |
| [Portable Markdown](https://portablemarkdown.com/) | `.pmd` | ✓ | ✓ | [Sidvy med inbäddade typsnitt, bilder och formulär. Växla till källtext med `Ctrl+Shift+M`.](docs/handbok.md#portable-markdown) |
| Word | `.docx` | ✓ | ✓ | Dokumentläge med sidor |
| Word-mallar och makrofiler | `.dotx`, `.docm`, `.dotm` | ✓ | som `.docx` | Dokumentläge |
| Äldre dokument | `.doc`, `.rtf`, `.wpd`, `.wps` | ✓ (egen läsare, LibreOffice som reserv) | *Spara som* `.docx` | Läses vid öppning, sedan dokumentläge |
| OpenDocument-text (LibreOffice) | `.odt` | ✓ | ✓ | Dokumentläge med sidor |
| OpenDocument-mall | `.ott` | ✓ | som `.odt` | Dokumentläge |
| PDF | `.pdf` | ✓ | ✓ | PDF-visare; *Redigera* gör om den till ett dokument |
| Excel | `.xlsx` | ✓ | ✓ | [Arbetsbok med bladflikar, cellredigering, diagram och formatering](docs/handbok.md#excel). Excel räknar om formlerna. |
| Övriga Excel-format | `.xls`, `.xlsb`, `.xlsm` | ✓ | | Skrivskyddad arbetsbok. Även diagram och formatering i `.xlsm`. |
| CSV och TSV | `.csv`, `.tsv` | ✓ | ✓ | Tabellvy |
| Kod och konfiguration | `.rs`, `.py`, `.js`, `.ts`, `.go`, `.c`, `.cpp`, `.java`, `.html`, `.css`, `.json`, `.toml`, `.yaml`, `.xml`, `.sh`, `.sql` m.fl. | ✓ | ✓ | Textredigerare med färgning |
| Webbsida | `.html` | | export | Från Markdown och dokument |
| E-bok | `.epub` | ✓ läsläge | export | Läsläge (bara läsning), *Redigera en kopia* ger ett nytt dokument; export från Markdown och dokument |
| PowerPoint | `.pptx`, `.ppsx`, `.potx`, `.pptm`, `.ppt` (via LibreOffice) | ✓ | `.pptx`, `.ppsx`, `.potx`, PDF | Redigering av former, text, bilder och anteckningar; källbevarande sparning; miniatyrer, bildspel och sök |

- **Word och OpenDocument** sparas förlustfritt: det Kladd inte ändrat skrivs tillbaka som det var. Formatmallar,
  tabeller, bilder, spalter, textrutor, sidhuvud och sidfot, fotnoter, slutnoter, kommentarer och spårade
  ändringar följer med.
- **EPUB**: e-böcker öppnas bara för läsning, med innehållsförteckning, sök i hela boken, fotnoter i en ruta, framstegslinje och typografi (storlek, typsnitt, radavstånd, spaltbredd, ljus, sepia eller mörk sida). Kopieringsskyddade (DRM) böcker öppnas inte.
- **PowerPoint**: presentationer visas bild för bild med Kladds egen ritmotor (former, bilder, text med PowerPoints
  radavstånd och autoanpassning, tabeller och SmartArt), med miniatyrlist, rullande lista, zoom, talaranteckningar,
  sök i bildtext och anteckningar (träffarna markeras på bilden), bildspel i helskärm (`F5`/`Skift+F5`) med
  övergångar, animeringar och föredragsvy (`Alt+F5`), export till PDF och utskrift. I redigeringsläget (`Ctrl+E`)
  flyttas, ändras och vrids former, text skrivs direkt i formerna, bilder läggs till, dupliceras, döljs och flyttas,
  och anteckningar redigeras; sparningen skriver bara om det som ändrats. *Redigera en kopia* gör presentationens
  text till ett nytt dokument. Läget sparas per fil.
- **PDF**: sidor kan ordnas, roteras och slås ihop, formulär fyllas i och anteckningar läggas till. Sparningen ändrar
  inte resten av filen.
- **`.doc`, `.rtf`, `.wpd` och `.wps`** läses av Kladds egna läsare när du öppnar dem, utan LibreOffice, och visas i dokumentläget. RTF från Word, WordPad och LibreOffice visas med format, rubriker, listor, tabeller (även sammanslagna och nästlade celler), bilder (PNG, JPEG, och WMF/EMF som ritas om till PNG), länkar, fotnoter, sidhuvud och sidfot; kommentarer, flytande placering av bilder och ritobjekt visas inte. Word 97–2003 (`.doc`) visas med i stort sett samma delar (Word 6 och 95 med text och vanligt format), och WordPerfect 5.x och 6+ och Microsoft Works 2–8 med text, teckenformat och stycken (WordPerfect även tabeller, sidhuvud, sidfot och fotnoter). Lösenordsskyddade `.doc` kan inte öppnas. Kan Kladd inte läsa en fil (okänt eller trasigt format) och LibreOffice är installerat konverterar LibreOffice den i stället. Originalet skrivs aldrig över: *Spara* frågar efter ett nytt `.docx`-namn.
- **Teckenkodning**: UTF-8, UTF-16 och Windows-1252. Radsluten (LF eller CRLF) bevaras.
- **Bilder** (`.png`, `.jpg`, `.gif`, `.bmp`, `.webp`, `.svg`) kan infogas i dokument. WebP sparas som PNG i `.docx`, `.odt` och PDF; SVG behåller vektorn (SVG-del med PNG-reserv i `.docx` och `.odt`, vektor i PDF, SVG-fil i HTML/EPUB).

## Installera

Hämta paketet för ditt system från [Releases](https://github.com/felixarvid2/kladd-text-editor/releases/latest):

- **Linux**: `sudo apt install ./kladd_*.deb`, eller kör AppImagen efter `chmod +x Kladd-*-x86_64.AppImage`.
- **Windows**: kör `Kladd-<version>-windows-x64-setup.exe`, eller packa upp zip-filen. SmartScreen varnar eftersom
  programmet inte är signerat: välj *Mer information* och *Kör ändå*.
- **macOS 11+**: den senaste Mac-versionen är [2.30.0](https://github.com/felixarvid2/kladd-text-editor/releases/tag/v2.30.0). Öppna dmg-filen och dra Kladd till Program. Första gången: högerklicka på Kladd och välj *Öppna*.

På Ubuntu och Debian kan du [uppdatera en befintlig `.deb`-installation](docs/handbok.md#kom-igång) direkt från Kladd. Klicka på *Hämta och installera* och godkänn uppdateringen i systemets lösenordsdialog.

Bygg från källkoden med `cargo build --release`. Nyheterna står i [CHANGELOG.md](CHANGELOG.md).

## Vanliga kortkommandon

På Mac används ⌘ i stället för Ctrl. `Ctrl+Shift+P` öppnar kommandopaletten, där alla kommandon finns. Hela listan
står i [handboken](docs/handbok.md#kortkommandon).

| Kommando | Funktion |
|---|---|
| `Ctrl+N` / `Ctrl+O` / `Ctrl+S` | Ny flik / öppna / spara |
| `Ctrl+Shift+T` | Öppna senast stängda fil igen |
| `Ctrl+F` / `Ctrl+H` | Sök / ersätt |
| `Ctrl+Shift+M` | Byt mellan läsläge och redigering för Markdown och PMD |
| `Ctrl+\` | Dela vyn |
| `Ctrl+E` / `Ctrl+Shift+F` | Snabböppna / sök i filer |
| `Ctrl+Shift+A` | Anteckningar |
| `Ctrl+P` | Skriv ut |
| `Ctrl+,` | Inställningar |

## Licens

Kladd är licensierat under MIT, se [LICENSE](LICENSE). Typsnitten IBM Plex Sans och IBM Plex Mono används under SIL Open Font License.

Typsnitten Carlito (metriskt lika Calibri) och Caladea (metriskt lika Cambria) används för dokumentläget och PDF-exporten under SIL Open Font License; licenserna ligger i `assets/fonts`.

WordPerfects teckentabeller i `src/legacy/wpd/chars.rs` bygger på libwpd och den filen är licensierad under MPL-2.0 (se `src/legacy/wpd/NOTICE.md`).
