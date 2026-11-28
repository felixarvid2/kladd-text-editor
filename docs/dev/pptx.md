# PowerPoint (.pptx) i Kladd

Första omgången: läsning, arv, ritmotor, jämförelse mot PowerPoint och en enkel visning. Allt ligger i
`src/pptx/`. Omgång 3 lade till redigering och källbevarande sparning, övergångar, animeringar och föredragsvy,
3D och SmartArt-layout (se avsnitten längre ned).

## Arkitektur

En ritväg för allt:

```
.pptx ──package.rs──▶ Package (råa delar + relationer)
        model.rs ───▶ Deck (bilder, layouter, mallar, teman, typsnitt; formträden som xml::Node)
        render.rs ──▶ Scene (visningslista)  ◀── inherit.rs, richtext.rs, text.rs, geom/, color.rs,
                         │                       tables.rs, smartart.rs, charts.rs, media.rs
                         ├─ raster.rs (tiny-skia): skärm, miniatyrer, bildspel, jämförelseprov
                         └─ pdf.rs (krilla): PDF med riktig text
```

- Ingen text läggs ut i egui och ingen SVG-`<text>` används: radbrytning, formning (rustybuzz) och placering
  görs en gång i `text.rs`, och `Scene` har färdigplacerade glyfer. Skärm och PDF ritar samma lista.
- `Scene` är i punkter, origo uppe till vänster. Banor och övertoningar ligger i bildkoordinater; bilder och
  glyfkörningar har en egen affin transform.
- XML läses till ett litet träd (`xml.rs`) med normaliserade prefix (`p:`, `a:`, `r:` … efter namnrymdens URI;
  SmartArts `dsp:` blir `p:` så att samma formritning används). `mc:AlternateContent` löses vid tolkningen:
  `mc:Choice` väljs bara för `p14`/`p15`, annars `mc:Fallback` (formler med `a14` ger reservbilden).

## Moduler och gränssnitt

| Modul | Gränssnitt |
|---|---|
| `package.rs` | `Package::open(&[u8])`, `read(part)`, `xml(part)`, `rels(part) -> Vec<Rel>`; `parts` behåller alla delar orörda (för källbevarande redigering). |
| `model.rs` | `Deck::open(&[u8]) -> Result<Deck, String>`; `slides`/`layouts`/`masters`/`themes`, `size_pt()`, `first_slide_num`, `default_text_style`, `color_ctx(..)`, `image(part)`, `svg(part)`, `drawing(part)` (SmartArt), `features(i)` (diagram/EMF/SmartArt/tabell), `slide_number(i)`. |
| `inherit.rs` | `Sheets::for_slide(deck, i)` (bild, layout, mall, tema, färger), `shape_chain` (form → layoutens → mallens platshållare, `type`/`idx`), `list_styles`/`level_chain` (nivåstilar i prioritetsordning), `style_fill`/`style_line`/`style_font` (`p:style`), `theme_font` (`+mj-lt` …), `background`. |
| `color.rs` | `resolve(node, &ColorCtx, phClr) -> Option<Rgba>`, `apply_mods`; alla färgtyper och modifierare i dokumentordning (tint/shade i linjärt RGB, lum/sat/hue i HSL, som POI). |
| `geom/` | `preset(name, avLst, w, h)`, `evaluate(custGeom, ..)` → `Geometry { paths: Vec<SubPath{path, fill, stroke}>, text_rect }`, `arc_to`. |
| `richtext.rs` | `body_props(chain)`, `TextEnv { sheets, lists, font_ref, font_color, font_scale, slide_no }.paragraphs(txBody)`, `frame(env, body, bp)`, `auto_number`. |
| `text.rs` | Textmotorn: `layout(&Frame, w, h, &FontBook) -> Laid { items, height }`, `transform_items`. Indata: `Frame { paras: Vec<Para>, insets, anchor, wrap, ln_spc_reduction, columns }`. |
| `fonts.rs` | `FontBook::resolve(family, bold, italic) -> Resolved { face, x_scale, fake_bold, fake_italic, symbol_map }`, `fallback(char, face)`, `decode_embedded`, `symbol_to_unicode`, `system_db()`. |
| `render.rs` | `slide_scene(deck, i) -> Scene`; `Builder` med `tree`, `shape`, `picture`, `graphic_frame`, `paint`, `place_text`, `draw_blip`, `placeholder_box`, `rels(owner)` (används av hookarna). |
| `tables.rs` / `smartart.rs` / `charts.rs` / `media.rs` | Hookar: `draw_table(b, tbl, frame, owner)`, `draw_diagram(..)`, `draw_chart(..)`, `metafile(b, part, frame)`. |
| `raster.rs` | `render(&Scene, w, h) -> Pixmap`, `draw(pixmap, scene, transform)`, `to_rgba`, `glyph_path`. |
| `pdf.rs` | `write(deck, &[slide]) -> Result<Vec<u8>, String>` (Exportera som PDF och utskrift, via `view::pdf_of`). |
| `view.rs` + `glue.rs` | `PptxTab` (flikvyn), `status`; `KladdApp::pptx_mode`/`pptx_page`. Se *Visningen* nedan. |
| `compare.rs` | Jämförelsemåttet och det ignorerade jämförelseprovet. |

## Det som stöds

- **Arv:** platshållare bild → layout (samma `idx`, annars samma typ) → mall (typ; `ctrTitle`→`title`,
  övriga→`body`); `xfrm`, geometri, fyllning, linje, `bodyPr` (attribut för attribut) och nivåstilar ärvs.
  Textstilar per nivå: stycke `pPr` → formens `lstStyle` → layoutens → mallens platshållare → mallens
  `titleStyle`/`bodyStyle`/`otherStyle` → `defaultTextStyle` (formar utan platshållare: `otherStyle`).
  `clrMap` + `clrMapOvr`, `p:style` (`lnRef`, `fillRef` 1–999/1001–, `fontRef`), `useBgFill`, `grpFill`,
  `showMasterSp`, dolda former (`hidden`), dolda bilder (`show="0"`), `firstSlideNum`. Tomma platshållare ritas
  inte (som i bildspel).
- **Former:** alla 187 förinställda former och `custGeom` med guider, `arcTo` (synliga vinklar som POI),
  `fill`-lägen (`darken`/`lighten`…), grupper (`chOff`/`chExt`), rotation och spegling, pilspetsar.
- **Fyllningar:** enfärg, linjär och radiell övertoning, bildfyllning, mönster (riktiga mönster, se omgång 2), bakgrunder
  (`bg`/`bgRef`).
- **Bilder:** `srcRect`, alfa (`alphaModFix`), gråskala, klippning till formen, SVG via `asvg:svgBlip`, EMF som
  bara bär en bitmapp.
- **Text:** insättningar, `anchor`, `anchorCtr`, `wrap`, `vert`/`vert270`, `rot`, spalter, nivåer, `marL`/
  `indent`/`marR`, tabbar, `spcBef`/`spcAft`/`lnSpc` (procent och punkter), lagrad `normAutofit`
  (`fontScale` på storlekarna, `lnSpcReduction` på radavståndet; räknas inte om), punkter och numrering
  (`buChar`, alla `buAutoNum`-scheman med räknare per nivå, `buFont`/`buClr`/`buSzPct`/`buSzPts`), höger-till-
  vänster (full bidi, se omgång 2), östasiatiska och komplexa skrifter (`ea`/`cs` och skriftens typsnitt ur temat),
  fält (`slidenum`), hyperlänkar (temats länkfärg och understrykning), versaler, upphöjt, teckenavstånd,
  understrykning, genomstrykning, markering.
- **Tabeller:** (se *Tabeller och SmartArt* nedan för inbyggda format m.m.) rutnät, sammanslagna celler, cellmarginaler och förankring, cellernas fyllningar och
  kanter, tabellformat ur `tableStyles.xml` (`wholeTbl`, band, första/sista rad och kolumn), tabeller från
  höger till vänster.
- **SmartArt:** den sparade ritdelen (`dsp:`) ritas som en grupp, med `txXfrm` för texten.
- **Diagram, EMF/WMF:** ritas, se *Diagram och EMF/WMF* nedan. Okända diagramtyper och chartex (`cx:`) blir en grå
  ram med etikett.

## Radhöjd (kalibrerat)

Mätt med `pdftotext -bbox` i PowerPoints PDF (`cppcon18-say-nothing` bild 18, Calibri 20–28 pt, 90 %;
`owasp-top10-2017-en` bild 23, Arial 9,5 pt, 100 %):

- En rad vid 100 % är **1,2 × teckenstorleken** för alla typsnitt (inte typsnittets egna mått), delad mellan
  upp- och nedstapel i förhållandet winAscent:winDescent.
- Vid lägre procent tas skillnaden bort från **uppstapeln**; nedstapeln är oförändrad. Avståndet mellan två
  baslinjer = föregående rads nedstapel + radens minskade uppstapel (+ `spcBef`).
- `spcBef` gäller inte första stycket i en textruta.
- `lnSpcReduction` dras från procenten (90 % − 10 % = 80 %).

## Typsnitt

Ordning: inbäddat i filen → installerat med exakt namn → symboltypsnitt (Wingdings, Symbol …) översätts
till Unicode → Carlito/Caladea (Calibri, Calibri Light, Cambria) → ersättningstabellen → generiskt →
Carlito. Ersättarna har en **vågrät skalning** så att radbrytningen blir som med originalet: originalets
medelbredd (vägd efter engelsk bokstavsfrekvens) delad med ersättarens, mätt ur breddtabellerna
(`/Widths`) i PowerPoints PDF-exporter i referensmaterialet (t.ex. Segoe UI 0,440 em ≈ Liberation Sans
0,441; Segoe UI Semibold 0,454 → Liberation Sans Bold × 0,953; Consolas 0,550 → Liberation Mono × 0,9165;
Aptos 0,425 → Liberation Sans × 0,964; Century Gothic 0,483 → × 1,094 för bokstäver, men siffrorna är lika
breda som Arials, så 1,05 används). Skalningen är en medelvärdesapproximation: enskilda tecken kan bli för
breda eller smala. Mätningen gjordes med pypdf
(`/Widths` för WinAnsi-typsnitten) och fontTools (`hmtx` för ersättarna); bara kvoterna står i `fonts.rs`.
Obs: kvoterna och radhöjden är kalibrerade mot samma PowerPoint-PDF:er som jämförelseprovet mäter.

- **Aptos** har ingen fri, metriskt lik ersättare; Liberation Sans med skalning används.
- **Segoe UI** ersätts av Selawik (Microsoft, OFL) om det är installerat, annars Liberation Sans. Selawik
  följer inte med Kladd.
- **Calibri Light**, **Segoe UI Light/Semilight** och andra tunna vikter som saknas ritas med ersättaren i
  normal vikt men görs syntetiskt tunnare i rastret (se omgång 2 nedan).
- **Inbäddade typsnitt:** okomprimerad och MicroType Express-komprimerad EOT (även XOR-krypterad), rå TrueType
  och GUID-obfuskering läses (se omgång 2 nedan).
- Tecken som typsnittet saknar tas ur en reservlista (CJK: IPAPGothic/Noto CJK/WenQuanYi; annars DejaVu Sans …).

## Prov

- **Enhetsprov** i varje modul och `src/pptx/tests.rs`: egna minimala .pptx byggs i provet (zip i minnet) för
  platshållararv (läge, storlek, färg, nivåer, punkter), `clrMapOvr`, tomma platshållare, `firstSlideNum`
  och dolda bilder, stilmatrisen, rotation, grupper med barnkoordinater, `mc:AlternateContent` + lagrad
  autoanpassning, radbrytning och radavstånd, trasiga filer (fel, ingen panik) och PDF (sidor och text).
- **Korpus** (`tests/corpus/pptx/`, MIT, python-pptx): `corpus_pptx_miniatyrer` renderar bild 1 i storleken av
  PowerPoints `docProps/thumbnail.jpeg` och jämför; värdet i `manifest.toml` får inte sjunka mer än 0,03.
- **Jämförelseprovet** (`pptx::compare::powerpoint_reference`, ignorerat):

  ```
  KLADD_PPTX_REFS=…/scratchpad/pptx/downloads KLADD_PPTX_OUT=/tmp/jmf \
    cargo test pptx::compare::powerpoint_reference -- --ignored --nocapture
  ```

  `KLADD_PPTX_DECKS=a,b` och `KLADD_PPTX_SLIDES=3,5` begränsar urvalet, `KLADD_PPTX_NO_SIDES=1` hoppar över
  bilderna. Mappen per presentation ska ha `deck.pptx`, `ref-NN.png` (PowerPoints PDF i 72 dpi) och gärna
  `lo-NN.png` (LibreOffice). `pageToSlide` läses ur `../decks.json` (dolda bilder saknas i PDF:en).
  Måttet: gråskala, gaussisk oskärpa σ = 1 px, SSIM i 8×8-fönster med steg 4, medel (1,0 = lika). Utdata:
  `table.md`, `scores.csv` och sida-vid-sida-bilder (PowerPoint | Kladd | skillnad i rött).
- Felsökning: `KLADD_PPTX_DUMP=fil.pptx:7 cargo test pptx::tests::dump_scene -- --ignored --nocapture` skriver
  visningslistan; `KLADD_PPTX_THUMBS=mapp` mäter miniatyrerna i en mapp och skriver sida-vid-sida-bilder.

## Resultat mot PowerPoint (15 presentationer, SSIM-medel)

Mätt med jämförelseprovet (1,0 = lika som PowerPoints PDF). "Före" är den första hela ritvägen (arv, former,
text med kalibrerat radavstånd), "efter" är den här versionen (bland annat `useBgFill`, dolda former, SVG-alfa,
bildtransformen, bidi, SmartArts `txXfrm`, tabeller från höger till vänster, uppmätta breddkvoter för
ersättningstypsnitt). LibreOffice 24.2 är renderad i samma behållare och har därför samma typsnittsbrist
(dess reservtypsnitt är Inter); Kladds breddkvoter och radhöjd är kalibrerade mot samma PDF:er som mäts här.

| Presentation | Bilder | Kladd före | Kladd efter | LibreOffice | Kladd efter, utan diagram/EMF | LO utan diagram/EMF | Bilder där Kladd > LO |
|---|---:|---:|---:|---:|---:|---:|---:|
| cncf-overview-ja | 52 | 0.830 | 0.829 | 0.797 | 0.829 | 0.797 | 38/52 |
| cppcon14-parallel-overview | 37 | 0.828 | 0.827 | 0.806 | 0.827 | 0.806 | 20/37 |
| cppcon15-stl-algorithms-mac | 99 | 0.785 | 0.802 | 0.728 | 0.814 | 0.755 | 93/99 |
| cppcon17-refactor-or-die | 13 | 0.980 | 0.981 | 0.965 | 0.981 | 0.965 | 10/13 |
| cppcon18-say-nothing | 35 | 0.956 | 0.956 | 0.912 | 0.956 | 0.912 | 35/35 |
| cppcon19-charconv | 64 | 0.844 | 0.847 | 0.734 | 0.847 | 0.734 | 64/64 |
| cppcon19-macrofree | 70 | 0.858 | 0.922 | 0.861 | 0.922 | 0.861 | 68/70 |
| ms-copilot-workshop | 58 | 0.892 | 0.927 | 0.902 | 0.927 | 0.902 | 43/58 |
| ms-workshop-dlcv | 41 | 0.913 | 0.943 | 0.923 | 0.943 | 0.923 | 34/41 |
| msrc-eko19 | 23 | 0.861 | 0.878 | 0.834 | 0.899 | 0.847 | 22/23 |
| msrc-identity | 34 | 0.928 | 0.928 | 0.912 | 0.928 | 0.912 | 27/34 |
| msrc-win32k | 35 | 0.862 | 0.879 | 0.833 | 0.881 | 0.833 | 33/35 |
| owasp-top10-2017-en | 25 | 0.850 | 0.876 | 0.768 | 0.876 | 0.768 | 23/25 |
| owasp-top10-2017-he | 25 | 0.675 | 0.680 | 0.632 | 0.680 | 0.632 | 13/25 |
| psconf19-pscore | 21 | 0.930 | 0.930 | 0.914 | 0.930 | 0.913 | 16/21 |
| **alla** | 632 | 0.855 | 0.873 | 0.821 | | | 539/632 |

## Licenser

- `src/pptx/geom/presetShapeDefinitions.xml`: Apache POI, Apache-2.0 (`LICENSE-APACHE-POI.txt`, POI:s NOTICE och
  Kladds ändringar i `geom/NOTICE.md`), ursprungligen ECMA-376 del 1. Ändrat: `pie`-textrektangeln
  (`t`/`r` var omkastade) och borttagna blanksteg.
- Utvärderaren, färgmodifierarna (`tint`/`shade` i scRGB) och autoanpassningen följer POI:s beteende
  (Apache-2.0); LibreOffice (MPL) och ONLYOFFICE (AGPL) har bara lästs för beteende, ingen kod är porterad.
- Korpusfilerna: python-pptx, MIT (`tests/corpus/pptx/SOURCES.md`). Referenspresentationerna (CppCon, MSRC,
  OWASP …) ligger **inte** i git; de flesta saknar licens.

## Kvar

Sammanställt efter omgång 7 (detaljer i respektive avsnitt nedan):

- **Redigering:** gjord i omgång 3 och 5 (se *Redigering och sparande* och avsnitten för omgång 5 nedan). Kvar:
  text i tabeller i grupper; `spAutoFit` i grupper; duplicera inbäddade objekt (OLE) som enskild form (diagram och SmartArt: omgång 9);
  diagramdata: flernivåkategorier skrivs som en nivå, bubbelstorlekar och diagramtypen ändras inte (se
  *Redigera diagramdata*);
  marginaler, avstånd före/efter, radavstånd i punkter och andra numreringsscheman i formatraden; markering över flera tabellceller;
  autoanpassning efter storleksändring av flera former eller en grupp; (återställning efter krasch gjordes i omgång 8).
- **Visning:** föredragsvyns skärmval saknar skärmlista på Wayland utan XWayland och är inte prövat med två
  riktiga skärmar (se *Föredragsvyn väljer skärm (omgång 7, w-pshow3)*); markering av text på bilden; ljud och video: se *Ljud och video i bildspelet (omgång 4)*;
  sökmarkeringen täcker hela glyfkörningen vid ligaturer och höger-till-vänster (klusteroffset per glyf saknas
  i `GlyphRun`).
- **Diagram:** yt-3D (`surface3DChart`), chartex (`cx:`), sekundär x-axel i punktdiagram, datumaxelns
  `majorTimeUnit` i månader/år som exakta månadsgränser; sekundäraxlar, trendlinjer, felstaplar,
  radar och datatabeller finns men saknar referensbilder från PowerPoint (se *Sekundäraxlar, trendlinjer,
  felstaplar, radar och datatabeller*);
  3D-diagrammen utan referensbilder (stapel/linje/yta) är inte kalibrerade (se *3D i diagram och former*).
- **EMF/WMF:** `ExcludeClipRect`, fler regionoperationer, streckade/mönstrade penslar, `ETO_GLYPH_INDEX`. EMF+: regionerna
  xor/exkludera/komplement, riktiga streckmönster i penslar, bildattribut och effekter, relativa punkter, glyfnummer
  i `DrawDriverString`, ändpilar (se *EMF+*).
- **Tabeller:** lodrät text i celler låter inte raden växa; några val är inte prövade mot referensbilder (se
  avsnittet).
- **Effekter:** oskärpa i spegling; tunna vikter, inre skugga och mjuka kanter i PDF:en; 3D-text i fler fall (`sp3d` på
  `a:bodyPr`), perspektiv och extrudering bortom en enkel affin förvrängning (se *3D i diagram och former*).
- **SmartArt:** layoutmotorn (se *SmartArt-layout (omgång 3)* och *SmartArt: hierarkier och böjda kopplingar
  (omgång 5)*) används bara när ritdelen saknas eller är tom. Saknas: rutor som växer med texten när texten
  och den synliga formen är olika noder (`list1` i ReportProg: texten kan sticka ut nedtill), `rule type="w"
  val="INF"`, egna förskjutningar i `composite` (kugghjul med ett och två hjul),
  hierarkins `hang` i två spalter (`secLinDir`), nivåetiketterna i `hierarchy5` (bakgrundskolumnerna i
  `bgShapesFlow` följer inte hierarkin när den krymps; ett försök att krympa `hierFlow` till sin ruta gjorde
  släktträdet sämre och togs bort) och böjda kopplingar utan `…srcNode`-namn (`VerticalCurvedList`).
- **Fyllningar:** `rotWithShape` för linjära övertoningar; stoppordningen i banövertoningar är inte verifierad
  (diagrambakgrunden i `msrc-eko19` blir för ljus); bildeffekterna `lum` m.fl. (`duotone` gjordes i omgång 5)
- **Text:** `fontAlgn`, `buBlip`, WordArt (`prstTxWarp`: gjort i omgång 9 men utan referensbilder), bindestreck, `buChar` med flera tecken (owasp-2010-es).
- **Typsnitt:** utan Microsofts typsnitt ligger Verdana-presentationerna ~0,05 lägre i jämförelsen (mätt i omgång 7);
  PowerPoints extra krympning utöver filens `fontScale` (cppcon20 bild 33) är oförklarad (se *Textkrympning och
  typsnittsmått (omgång 7, w-pfid3)*).
- **Minne:** avkodade bilder hålls i en cache på högst 256 MB per presentation och skalas ner till högst
  2560 bildpunkter.

## Visningen

Presentationsvyn i appen (`view.rs`, `glue.rs`) och de rena delarna den bygger på. Förebilder: PDF-visaren
(verktygsrad, sidopanel, presentationsläge, sökfält; `pdfview/chrome.rs` delar `tool_btn` m.fl.) och EPUB-vyn
(lägesminne, *Redigera en kopia*).

| Modul | Gränssnitt |
|---|---|
| `view.rs` | `PptxTab { deck, current, find, … }`: `toolbar`, `sidebar` (miniatyrer), `show` (bild för bild eller rullande lista, anteckningspanel), `find_bar`, `handle_keys`; bildspel `start_show`/`show_page`/`show_keys`/`stop_show`; `pdf_bytes`, `begin_export`/`poll_export`; `memory`/`restore`. `Prefs` (miniatyrer, anteckningar, läge, `Zoom`) och `Memory` ligger i inställningarna (`settings.pptx`, `settings.pptx_memory`). Rena hjälpare: `scale_for`, `zoom_step`, `parse_slide_input`, `pdf_of`. |
| `glue.rs` | `KladdApp::pptx_*`: verktygsrad, sidopanel, sökfält, tangenter, helskärm (`pptx_sync_fullscreen`), PDF-export, lägesminne, *Redigera en kopia*. |
| `slideshow.rs` | `Show::new(hidden, start)`, `screen()` (bild, svart/vit skärm, slutskärm), `next`/`prev`/`first`/`last`, `toggle_blank`, `upcoming` (förrendering); klick-steg och uppspelning, se *Bildspel: övergångar, animeringar och föredragsvy*. |
| `find.rs` | `slide_text(&Scene) -> SlideText` (bildens text ur glyfkörningarna med tecknens lägen), `find_all`, `hits_for`, `hit_rects` (rektanglar i punkter). |
| `notes.rs` | `notes(deck, i)`/`notes_text` (anteckningssidans brödtextplatshållare), `paragraphs(txBody)` (nivå, fet, kursiv), `shapes(tree)`. |
| `copy_md.rs` | `deck_to_markdown(deck) -> (String, bilder)` för *Redigera en kopia*. |

- **Rendering:** en pool med högst två samtidiga renderingar (`render_slide` i en egen tråd, panik ger en vit
  bild). Varje bild önskar en textur av ett slag (bildspel, vy, miniatyr) i en viss bredd; i slutet av bildrutan
  startas önskningarna i den ordningen. Miniatyrernas bredd avrundas uppåt till 32 bildpunkter så att en
  storleksändring av panelen inte renderar om allt. Texturer långt från det synliga släpps.
- **Bildspel:** helskärm via `ViewportCommand::Fullscreen`, som följer fliken (`fullscreen_sent`). Byts aktiv
  flik under bildspelet (en fil öppnas utifrån) avslutas det, så att fönstret inte fastnar i helskärm. Medan
  bildspelet pågår går alla tangenter till det (`handle_shortcuts`), och `ui()` ritar bara bilden.
- **Sök:** registret byggs i en bakgrundstråd när sökfältet öppnas: varje bilds visningslista byggs
  (`render::slide_scene`, utan raster) och glyfkörningarnas text och lägen sparas, plus anteckningarna. Träffarna
  visas efter hand. Körningar på samma baslinje som fortsätter där den förra slutade fogas ihop utan mellanrum,
  andra skiljs med ett blanksteg (så att en fras över en radbrytning hittas). Tecken och glyfer avbildas ett till
  ett när antalen stämmer och glyferna går åt höger; annars (ligaturer, höger till vänster) markeras hela
  körningen. **Önskemål till ritmotorn:** klusteroffset per glyf i `GlyphRun` (rustybuzz har dem) skulle ge
  exakta träffrektanglar även för ligaturer och bidi.
- **Redigera en kopia:** rubrik per bild ur titelplatshållaren (`title`/`ctrTitle`, annars "Bild N"); brödtext-
  platshållare (`body`/`obj`/bara `idx`) ger punktlistor med nivåer (fyra blanksteg per nivå, som Word-importen),
  `buAutoNum` numrerade listor och `buNone` vanliga stycken; textrutor ger stycken; tabeller blir Markdown-tabeller
  (första raden rubrikrad, sammanslagna celler tomma, `<br>` för radbrytningar); bilder läggs in med
  `bild:`-adresser (PNG/JPEG/GIF/BMP/WebP/SVG, inte EMF/WMF); SmartArt ger datamodellens text som punktlista;
  sidfot, datum och bildnummer hoppas över; anteckningarna blir ett citat. Provet sparar kopian som .docx och
  läser tillbaka den.
- **Filformat:** `.ppsx`, `.potx`, `.pptm`, `.ppsm`, `.potm` öppnas som `.pptx` (`pptx::EXTENSIONS`; ingen
  kontroll av huvuddelens innehållstyp, makron läses inte). `.ppt` går via `legacy.rs` (`target_ext` → `pptx`)
  och `Document::from_converted` öppnar resultatet i presentationsvyn.
- **Utskrift:** `print.rs` skriver ut `PptxTab::pdf_bytes()` (samma PDF som exporten, utan dolda bilder).
- **Paketering:** `src/pptx/geom/LICENSE-APACHE-POI.txt` och `NOTICE.md` följer med som `POI-LICENSE` och
  `POI-NOTICE.md` bredvid typsnittslicenserna (deb, flatpak, AppImage, Windows, macOS). Kladd har ingen
  om-/licensdialog (*Om Kladd* är en notis), så de listas inte i appen.
- **Prov:** `view_tests.rs` (egen presentation med anteckningar, tabell, bild och dold bild byggd i provet),
  enhetsprov i `slideshow.rs`, `find.rs`, `notes.rs` och `view.rs`. Det ignorerade
  `soffice_konverterar_ppt` gör en `.ppt` av en korpusfil med LibreOffice och öppnar den.
- **Kvar:** (övergångar, animeringar och föredragsvy gjordes i omgång 3, ljud och video i omgång 4, länkar och bildnummer i omgång 5) markering och kopiering av text på bilden, engelsk handbok (handboken finns bara på svenska).
- **Visning:** miniatyrlist, bildspelsläge, sök, PDF-export i menyn, lägesminne, *Redigera en kopia*,
  anteckningar, `.ppt` via LibreOffice, handboken.

## Diagram och EMF/WMF (omgång 2)

### Diagram

`charts.rs` (hooken) → `chart_model.rs` (`c:chartSpace` → `Chart`: plottar, serier ur `c:numCache`/`c:strCache`/
`c:numLit`/`c:strLit`, axlar, förklaring, titel, `c:manualLayout`, `c:view3D`) → `chart_draw.rs` (layout och
ritning till `Scene`) med `chart_fmt.rs` (Excels talformat inklusive datum). Formateringen (`c:spPr`, `c:txPr`,
`c:rich`) går genom `Builder::paint` och `TextEnv::run_style`, så temafärger, övertoningar och typsnitt blir som
i formerna.

- **Typer:** stapel och liggande stapel (grupperad/staplad/100 %, `gapWidth`, `overlap`), linje (markörer,
  `smooth`), yta, cirkel/ring (`firstSliceAng`, `explosion`, `holeSize`), 3D-cirkel, 3D-stapel/linje/yta
  (se *3D i diagram och former*), punktdiagram. Okända typer (radar, yta 3D, aktie …) och `cx:` (chartex) →
  platshållaren. Flera plottar i samma rityta ritas på samma axlar (ingen sekundäraxel).
- **Färger:** seriens/punktens `spPr`, annars diagramformatet `c:style` (1 = gråskala, 2 = accent 1–6 med
  ljusare/mörkare varianter efter sex serier, 3–8 = en accentfärg i nyanser).
- **Layout** (uppmätt i PowerPoints PDF-export av docx4j:s `p4-*`, 432 × 252 pt, text 11,97 pt): yttre marginal
  7 pt; värdeetiketterna slutar 0,92 em före ritytan; kategorietiketternas baslinje 1,57 em under axeln;
  förklaringens baslinje 0,48 em ovanför marginalen, nyckeln 0,55 em, 0,245 em till texten och 0,98 em mellan
  posterna (linjediagram: en linje på 1,59 em); ritytans överkant 0,45 em under marginalen och högerkant
  0,33 em innanför; kategorier på strecken (`midCat`) flyttar in ritytan så att första och sista etiketten får
  plats; cirkelns diameter 92,5 % av ritytans minsta sida (3D: 88 % av det). Med `layoutTarget inner` gäller
  den manuella rektangeln ritytan direkt.
- **Skala:** som Excel: 0 med om det minsta värdet är under 5/6 av det största, största + 5 %, steg
  1/2/5·10ⁿ — det minsta där etiketterna får plats: lodrät axel minst 1,5 em mellan strecken, vågrät minst
  etikettens bredd + 2 em. Ger samma axlar som PowerPoint för alla tretton `p4`-diagrammen.
- **Prov:** `chart_model`/`chart_fmt`/`chart_draw` har enhetsprov, `chart_tests.rs` ritar egna minimala
  diagram genom hela ritvägen. `KLADD_CHART_REFS=…/docx4j-chart-render/src/test/resources/charts/render/office
  cargo test chart_draw::tests::docx4j_referens -- --ignored --nocapture` jämför textens lägen med JSON-filerna
  ur PowerPoints PDF (docx4j, Apache-2.0; filerna ligger inte i git): medelfel 1,8 pt vågrätt och 0,3 pt lodrätt
  över 169 texter (Aptos ersätts med Liberation Sans). Datumetiketterna i `p4-area` skiljer sig: PDF:en är
  gjord med ett annat språk (`m/d/yyyy` visas som `1/05/2002`).

### EMF/WMF

`emf/` är en uppspelare för den vanliga delmängden av MS-EMF och MS-WMF, med Apache POI:s `hemf`/`hwmf` som
förebild för beteendet (se `emf/NOTICE.md`): `records.rs` (EMF), `wmf.rs` (WMF med och utan `Placeable`-huvud),
`player.rs` (ritytans tillstånd och operationerna), `dib.rs` (bitmappar). `media::metafile` spelar upp filen i
bildens ram med `a:srcRect` (negativa värden ger luft); ritar uppspelningen inget används den
största bitmappen eller platshållaren som förut. Bildformens egen fyllning (`p:pic/p:spPr`, inte en ärvd från
layoutens platshållare) ritas nu bakom bilden
(`render.rs`, några rader) — metafilerna i `cppcon15-stl-algorithms-mac` är genomskinliga och har en ljus
fyllning.

- Koordinater: logiskt → världstransform → fönster/viewport och mappningsläge → enhetens bildpunkter →
  0,01 mm (`szlMillimeters`, eller `szlMicrometers` om de finns) → `rclFrame` → bildens ram.
- Banor (`BeginPath` … `FillPath`/`StrokePath`/`StrokeAndFillPath`/`SelectClipPath`), polygoner och
  polylinjer (16 och 32 bitar), Bézier, rektanglar, ellipser, bågar, `SetPolyFillMode` (jämn/udda eller
  vindning), stockobjekt (`NULL_PEN` m.fl.), pennor (bredd, streck, ändar, hörn; kosmetiska = 0,75 pt),
  penslar (fyllda; streckade och mönster som blandfärg), `SaveDC`/`RestoreDC`, rektangel- och banklipp (som
  balanserade `PushClip`/`PopClip`), `ExtTextOutW` (typsnitt ur `LOGFONT` via `FontBook`, glyfer på
  `dx`-listans lägen, justering, vridning, understrykning), `StretchDIBits`/`BitBlt`/`StretchBlt`/
  `SetDIBitsToDevice`/`AlphaBlend` (och `BitBlt` utan källa som fyllning).
- Inte gjort: regionoperationer utöver snitt/ersätt, `ExcludeClipRect`, streckmönster i penslar, rasteroperationer
  utöver de vanligaste, text som glyfnummer (`ETO_GLYPH_INDEX`). EMF+ ritas av `plus.rs` (se *EMF+*).

### Resultat mot PowerPoint (diagram och EMF/WMF)

Jämförelseprovet på alla 33 presentationer med PowerPoint-PDF (1 121 bilder) före och efter: ingen
presentation fick lägre medel, ingen bild blev sämre och alla bilder med diagram eller EMF blev bättre, medel
0,8717 → 0,8735.

| Bild | Innehåll | Före | Efter |
|---|---|---:|---:|
| cppcon15-stl-algorithms-mac 50/55/61/63 | EMF (tabeller, pilar, text som banor) | 0,670–0,806 | 0,880–0,929 |
| cppcon15-stl-algorithms-mac 79–88 | EMF (tusentals banor, klipp) | 0,673–0,880 | 0,726–0,935 |
| cppcon16-iterator-haiku 46 | EMF med text (`ExtTextOutW`), `BitBlt` | 0,575 | 0,687 |
| cppcon17-inherited-codebase-mac 33–36 | EMF med klippbanor och text | 0,802–0,957 | 0,892–0,984 |
| cppcon17-inherited-codebase-mac 7 | 3D-cirkel med etikett | 0,830 | 0,943 |
| msrc-eko19 5 | 100 % staplad yta | 0,688 | 0,773 |
| msrc-eko19 6 | 100 % staplad yta med etiketter | 0,645 | 0,768 |
| msrc-win32k 8 | 3D-cirkel, utskjuten sektor | 0,784 | 0,865 |

Kvar: diagramytans radiella övertoning i `msrc-eko19` (banövertoningen ritas för ljus, `render.rs`), sekundäraxlar, datatabeller, trendlinjer, felstaplar, radar- och
yt-3D-diagram, `cx:` (chartex). Tid i debug för den tyngsta EMF-bilden (`cppcon15` bild 83, 22 000 element):
visningslistan 60 ms, rastret 1,8 s (en bild utan EMF i samma presentation: 1,2 s), PDF 0,56 s.

## Tabeller och SmartArt (omgång 2)

Ersätter punkterna *Tabeller* och *SmartArt* under "Kvar till nästa omgång" ovan.

**Tabeller** (`tables.rs`):

- **Formatet** slås upp i filens `ppt/tableStyles.xml` och annars bland PowerPoints 74 inbyggda format
  (`table_builtin.rs`, data i `table_builtin.xml`). Saknas `a:tableStyleId` används inget format (inte
  listans `def`).
- **Formatdelar** i stigande prioritet: `wholeTbl`, `band1H`/`band2H`, `band1V`/`band2V`, `lastCol`,
  `firstCol`, `lastRow`, `firstRow`, `seCell`, `swCell`, `neCell`, `nwCell`. Banden räknas efter
  rubrikraden/-kolumnen och gäller inte första/sista raden eller kolumnen när de är påslagna.
  Hörncellerna gäller när både raden och kolumnen är påslagna.
- **Kanter:** varje del gäller ett område (hela tabellen, en rad eller en kolumn). En cellkant på
  områdets yttersida tar delens `left`/`right`/`top`/`bottom`, en kant inuti området `insideH`/`insideV`.
  Varje linje i rutnätet ritas en gång: cellernas egna `a:lnL`/`lnR`/`lnT`/`lnB` (även `a:noFill`) går
  före formatet, annars vinner delen med högst prioritet av de två cellerna. `a:lnRef` ger temats
  linjestil, `cmpd="dbl"` två linjer à en tredjedel, `prstDash` streckning (mönster under 1 pt ritas
  heldraget, som PowerPoints PDF i 72 dpi visar dem). Diagonaler: `a:lnTlToBr`/`lnBlToTr` och formatets
  `tl2br`/`tr2bl`. Sammanslagna celler tar kanterna från ursprungscellen. Har båda cellerna en egen tunn
  kant (under 1 pt) ritas linjen två gånger, som när PowerPoint ritar varje cells kanter (en delad
  hårfin linje blir mörkare; i PowerPoints PDF i 72 dpi är den en hel svart bildpunkt).
- **Fyllning:** cellens egen (även `a:noFill`) före formatets `a:fill`/`a:fillRef` (temats fyllningar);
  tabellens bakgrund ur `a:tblPr` eller formatets `a:tblBg`.
- **Text:** formatets `a:tcTxStyle` (`b`, `i`, `a:fontRef` major/minor, färg) läggs som en nivålista
  mellan cellens `a:lstStyle` och mallens stilar, så att den går före `otherStyle`/`defaultTextStyle` men
  efter körningens egna egenskaper.
- **Radhöjd:** `h` är minsta höjd; raden växer med texten. En cell över flera rader (`rowSpan`) får
  plats genom att den sista raden växer. Lodrät text (`vert`) får inte raden att växa.

**Inbyggda tabellformat.** `table_builtin_gen.py` läser `ppt/tableStyles.xml` i PowerPoint-sparade filer i
de licensierade provsamlingarna (Apache POI `test-data`, Apache-2.0; Open-XML-SDK, ShapeCrawler,
python-pptx, MIT) och skriver `table_builtin.xml` och `table_builtin_sources.md` (källa per GUID).
47 av 74 format finns i samlingarna. Övriga härleds ur ett syskon i samma familj genom att byta
accentfärgen; regeln provas av skriptet på alla familjer med flera observerade medlemmar (avviker ett
format stannar skriptet), och 7 av de 27 härledda stämmer exakt med PowerPoint-filer i referensmaterialet
som inte är licensierade (de används bara som kontroll). Ej verifierade: Dark Style 1 med accent (regeln i
oxml-drawing, MIT OR Apache-2.0) och Dark Style 2 – Accent 3/4 och 5/6. GUID-listan är Microsofts.

**SmartArt** (`smartart.rs`):

- Ritdelen ritas som förut. Textfärgen (`richtext.rs`, några rader; gäller alla former med `p:style`):
  körningens färg, sedan formens och platshållarnas egna nivåstilar (`a:lstStyle` på bild, layout och
  mall), sedan formens `p:style/a:fontRef`, sedan mallens `p:txStyles` och `defaultTextStyle`. Förut
  gick mallens textstilar före `fontRef`, så SmartArt-former och infogade former fick svart text där
  PowerPoint visar vit (`msrc-identity` bild 22 och 31, pratbubblan i `cppcon19-macrofree` bild 22). Ritdelen slår ihop en nod och dess text; visar layouten texten i
  en egen punkt (`presOf` till en `revTx`-punkt, t.ex. pyramiden i `cppcon17-refactor-or-die` bild 4)
  skriver `prepare_drawing` färgdefinitionens textfärg (`dgm:txFillClrLst`) in i formens `a:fontRef` när
  presentationen läses in (`model.rs`, en rad).
- Utan ritdel: datamodellens noder (`dgm:pt` utan typ, `node`, `asst`) i `parOf`-ordning som punktlista
  i en ruta med accent 1, storleken nedskalad tills texten får plats. Utan text: platshållaren som förut.
- Kugghjulen i `msrc-win32k` och layoutmotorn för SmartArt: se *SmartArt-layout (omgång 3)*.

**Resultat** (jämförelseprovet, SSIM-medel, alla 30 presentationer med PowerPoint-PDF, 1121 bilder; före =
omgång 1). Ingen presentation blev sämre; fyra enskilda bilder sjönk 0,003–0,013 (förklaring nedan).

| Presentation | Bilder | Före | Efter | Bilder med tabell/SmartArt: före → efter |
|---|---:|---:|---:|---|
| cppcon14-decomposing | 48 | 0.8943 | 0.8967 | 4: 0.912 → 0.917 |
| cppcon14-parallel-overview | 37 | 0.8266 | 0.8268 | 2: 0.845 → 0.848 |
| cppcon15-functional | 51 | 0.8518 | 0.8537 | 1: 0.853 → 0.949 |
| cppcon17-refactor-or-die | 13 | 0.9812 | 0.9820 | 6: 0.988 → 0.990 |
| cppcon19-charconv | 64 | 0.8475 | 0.8481 | 10: 0.914 → 0.918 |
| cppcon19-macrofree | 70 | 0.9217 | 0.9221 | (inga; pratbubblor med `fontRef`) |
| ms-copilot-workshop | 58 | 0.9266 | 0.9266 | 2: 0.936 → 0.937 |
| msrc-identity | 34 | 0.9283 | 0.9384 | 9: 0.933 → 0.971 |
| msrc-win32k | 35 | 0.8785 | 0.8793 | 5: 0.802 → 0.806 |
| owasp-top10-2010-es | 22 | 0.8724 | 0.8903 | 20: 0.863 → 0.883 |
| owasp-top10-2017-en/he/ja/ko/ru | 126 | | | +0.0005 – +0.0009 var |
| psconf19-pscore | 21 | 0.9301 | 0.9331 | 2: 0.923 → 0.955 |
| psconf22-chasing-seconds | 21 | 0.9033 | 0.9052 | 1: 0.841 → 0.882 |
| **alla** | 1121 | 0.8717 | 0.8728 | 181: 0.798 → 0.804 |

Sämre bilder: `cppcon19-macrofree` 22 och 51 (pratbubblans text är nu vit som i PowerPoint, men radbrytningen
skiljer eftersom de inbäddade typsnitten inte kan läsas), `msrc-win32k` 4 (kugghjulens text är vit som i
PowerPoint, men PowerPoint lägger om kugghjulen), `owasp-top10-2017-ja` 23 (kanterna ritas en gång per linje
med fyrkantiga ändar i stället för en gång per cellsida; skillnaden är under en bildpunkt).

Obs till textmotorn: SmartArt-texten i `owasp-top10-2010-es` bild 17–20 har `a:buChar char="••"` och ett
indrag som är smalare än punkten; PowerPoint visar ett tecken och texten direkt efter punkten, Kladd två
tecken och texten vid nästa tabbstopp (`richtext.rs`/`text.rs`).

**Prov:** `table_tests.rs` (sammanslagna celler, inbyggt format med band och rubrikrad, filens format
före det inbyggda, diagonaler och egna kanter, dubbel linje och temats linjestil, rader som växer även
över `rowSpan`, formatdelarnas ordning och text, SmartArt med `fontRef`-färg, `revTx`-färg och reserven
utan ritdel) och `table_builtin.rs` (alla 74 format finns och har `wholeTbl`).

## Omgång 2: ritmotor, text och typsnitt

Nya moduler: `effects.rs` (effektlistor → `scene::Effect`, ritningen i rastret), `fills.rs` (mönster,
`a:tile`, rektangulära övertoningar) och `mtx.rs` (MicroType Express). `Scene` har fått markörerna
`Item::BeginEffect(Vec<Effect>)`/`Item::EndEffect`; listan är fortfarande platt, så den som bara läser
glyfkörningar (sökning) kan hoppa över dem. `RunStyle` har nya fält (`effects`, `underline_kind`,
`underline_color`, `strike_double`) med standardvärden, och `FontFace` har `weight`.

- **Effekter:** yttre skugga (`outerShdw`, `prstShdw` som yttre skugga) med oskärpa, avstånd, riktning,
  `sx`/`sy`/`kx`/`ky` runt `algn`; inre skugga; glöd; mjuka kanter; spegling nedåt (`stA`/`endA`/`stPos`/
  `endPos`/`dist`, oskärpan görs inte). Effekterna ärvs som PowerPoint gör: första `a:effectLst` i
  platshållarkedjans `spPr` (en tom lista stänger av), annars `p:style/a:effectRef idx` mot temats
  `a:effectStyleLst` (med stilmatrisens platshållarfärg). Gäller former (formen; utan fyllning och linje
  texten), bilder, grupper (`grpSpPr`) och textkörningar (`a:rPr/a:effectLst`). Rastret ritar innehållet i
  ett eget lager stort som innehållet plus effektens räckvidd och bygger effekterna ur lagrets täckning
  (gaussisk oskärpa som tre lådfilter, σ = halva `blurRad`). PDF:en får skugga, glöd och spegling som en
  rasterbild i 144 dpi under innehållet; mjuka kanter, inre skugga och tunn text görs bara i rastret.
  Bilder med genomskinliga partier får ingen yttre skugga: PowerPoints PDF saknar den i det enda fallet i
  materialet (`psconf22-chasing-seconds` bild 11 och 17), osäkert om det gäller generellt.
- **`objectDefaults`:** gäller bara nya former i PowerPoint och används inte vid ritningen (ingen ändring).
- **Fyllningar:** `a:pattFill` ritas som riktiga mönster (alla 48 förinställda; Kladds egna 8×8-rutor efter
  utseendet i PowerPoint, `pctNN` med en Bayer-matris, en ruta = 6 pt som vid 100 % i PowerPoint); PDF:en
  får mönstrets medelfärg. `a:tile` upprepar bilden (storlek ur bildpunkterna vid 96 dpi × `sx`/`sy`,
  `algn`, `tx`/`ty`, spegling `x`/`y`/`xy`). Banövertoningar med `path="rect"`/`"shape"` får rektangulära
  nivåkurvor från `fillToRect` (en förberäknad bild); `circle` som förut. Stoppens riktning i
  banövertoningar (läge 0 ytterst) är oförändrad från omgång 1 och inte kontrollerad mot materialet.
- **3D** (`sp3d`/`scene3d`, fasning): görs inte. Fasningarna i materialet (owasp-presentationerna,
  cppcon14) sitter på små former där skillnaden inte syns i måttet.
- **Text:** bidi enligt UAX #9 med `unicode-bidi` (nivåer per stycke över alla körningar, formning per nivå,
  omordning per rad enligt L2; körningens text i logisk ordning för sökning och PDF:ens textlager). Stycken
  med `rtl="1"` har indrag och punkt från högerkanten; `algn` är absolut (l = vänster), men ett justerat
  styckes sista rad ställs till höger. Kapitäler (`cap="small"`): gemener som versaler i 80 %, övriga tecken
  i full storlek. Upphöjt/nedsänkt i två tredjedelar av storleken (uppmätt i PowerPoints PDF:
  `cppcon14-parallel-overview` bild 7 och `cppcon19-charconv` bild 50 ger 0,665), förskjutningen räknas på
  full storlek. Alla understrykningar (`dbl`, `heavy`, prickade/streckade varianter, vågiga, `words`) och
  `uFill`; dubbel genomstrykning. `eaVert`: östasiatiska tecken står upprätt (en körning per tecken som
  vrids tillbaka). `kern` (minsta storlek för kerning) prövades men infördes inte: bara 9–11 pt brödtext
  i owasp-presentationerna ändrades, med bättre mått i två och sämre i två presentationer; kerning görs
  alltid som förut.
- **Typsnitt:** MicroType Express avkodas (`mtx.rs`, efter W3C:s MTX-specifikation: LZCOMP med tre
  adaptiva Huffmanträd, sedan CTF → TrueType: `glyf`/`loca` återskapas, hintningen och tabellerna
  `cvt `/`fpgm`/`prep`/`hdmx`/`VDMX`/`LTSH` tas bort; CFF-typsnitt behåller sina tabeller). Alla 49
  `.fntdata` i materialet avkodas; inbäddad Calibri har samma teckenbredder som Carlito. Tunna vikter som
  saknas (`Light`, `Semilight`, `Thin` i namnet) ritas med ersättaren i normal vikt och skrapas
  0,012 em (Light), 0,009 em (Semilight) eller 0,02 em (Thin, ExtraLight) per kant med en tjock linje i
  läget `DestinationOut` (uppskattat ur stamtjockleken: Calibri 0,074 em mot Calibri Light 0,050 em, Segoe
  UI 0,083 em mot Light 0,047 em).
- **Prov:** `effects.rs` (skugga, glöd, mjuka kanter, inre skugga, spegling i rastret; tolkningen av en
  effektlista; `effectRef` mot korpusfilens tema och PDF med effekter), `fills.rs` (mönstertäthet,
  upprepning i rastret, rektangulär övertoning), `text.rs` (bidi med parenteser, punkt till höger,
  kapitäler), `render.rs` (`eaVert`), `mtx.rs` (LZCOMP med bokstavliga symboler, DUP2 och kopior på båda
  sidor om 512, körlängd, CTF-glyfer → TrueType som ttf-parser läser). Ignorerade prov:
  `pptx::mtx::mtx_referenspresentationer` (avkodar alla `.fntdata` under `KLADD_PPTX_REFS`, jämför Calibri
  med Carlito och skriver PDF:er till `KLADD_MTX_PDF`) och `pptx::compare::tid_per_bild`.

### Tid per bild (debug)

`pptx::compare::tid_per_bild` (visningslista + raster i 960 × 540, debug, delad maskin med andra byggen):
median 415 ms per bild över 1 121 bilder, 95:e percentilen 2,3 s. Visningslistan (formning och utläggning
av text) tar 11–600 ms i median per presentation (owasp-presentationerna med mycket 9-punktstext är
tyngst). De riktigt långsamma bilderna (3–35 s) är första avkodningen av stora bilder (PNG/JPEG i
`image` utan optimering i debug), som sedan cachas. Formade textkörningar cachas inte: i debug är
formningen inte det som dominerar, och i en optimerad byggnad är den en bråkdel. Att öppna en presentation
med inbäddade MTX-typsnitt tar längre tid (alla typsnitt avkodas vid öppningen: `cppcon19-macrofree` 0,8 s,
`psconf19-pscore` 1,8 s, `cncf-overview-ja` 1,7 s i debug).

### Resultat mot PowerPoint, omgång 2 (SSIM-medel, alla presentationer med PowerPoint-PDF)

"Före" är omgång 1 (09f28e5), mätt på samma maskin, för alla 33 presentationer med PowerPoint-PDF
(provet tar nu också mappar med `ref-1.png`, som de tre `covid-infographic-*`). Ingen
presentation blev sämre utom `cppcon14-cheap-logging` (−0,00001, bild 1: textskuggan ritas på
ersättaren för det saknade typsnittet Harlow Solid Italic). Bland de 15 presentationerna med
LibreOffice-rendering är Kladd nu närmare PowerPoint på 573 av 632 bilder (539 före).

| Presentation | Bilder | Före | Efter | LibreOffice |
|---|---:|---:|---:|---:|
| cncf-overview-ja | 52 | 0.829 | 0.924 | 0.797 |
| cppcon14-cheap-logging | 18 | 0.876 | 0.876 | – |
| cppcon14-decomposing | 48 | 0.894 | 0.899 | – |
| cppcon14-new-old-thing | 13 | 0.981 | 0.981 | – |
| cppcon14-parallel-overview | 37 | 0.827 | 0.832 | 0.806 |
| cppcon15-functional | 51 | 0.852 | 0.852 | – |
| cppcon15-stl-algorithms-mac | 99 | 0.802 | 0.803 | 0.728 |
| cppcon16-iterator-haiku | 46 | 0.796 | 0.796 | – |
| cppcon17-inherited-codebase-mac | 71 | 0.971 | 0.971 | – |
| cppcon17-refactor-or-die | 13 | 0.981 | 0.985 | 0.965 |
| cppcon18-say-nothing | 35 | 0.956 | 0.957 | 0.912 |
| cppcon18-simplicity | 43 | 0.952 | 0.952 | – |
| cppcon19-charconv | 64 | 0.847 | 0.848 | 0.734 |
| cppcon19-macrofree | 70 | 0.922 | 0.951 | 0.861 |
| cppcon20-stl-features | 45 | 0.857 | 0.857 | – |
| ms-copilot-workshop | 58 | 0.927 | 0.930 | 0.902 |
| ms-workshop-dlcv | 41 | 0.943 | 0.944 | 0.923 |
| msrc-eko19 | 23 | 0.878 | 0.881 | 0.834 |
| msrc-identity | 34 | 0.928 | 0.929 | 0.912 |
| msrc-win32k | 35 | 0.879 | 0.881 | 0.833 |
| owasp-top10-2010-es | 22 | 0.872 | 0.883 | – |
| owasp-top10-2017-en | 25 | 0.876 | 0.882 | 0.768 |
| owasp-top10-2017-he | 25 | 0.680 | 0.698 | 0.632 |
| owasp-top10-2017-ja | 25 | 0.718 | 0.724 | – |
| owasp-top10-2017-ko | 26 | 0.661 | 0.667 | – |
| owasp-top10-2017-ru | 25 | 0.816 | 0.822 | – |
| psconf18-jea | 15 | 0.907 | 0.907 | – |
| psconf19-pscore | 21 | 0.930 | 0.971 | 0.914 |
| psconf22-chasing-seconds | 21 | 0.903 | 0.904 | – |
| psconf22-video-processing | 20 | 0.924 | 0.925 | – |
| covid-infographic-exposed-fr | 1 | 0.726 | 0.726 | – |
| covid-infographic-hospitalized-fr | 1 | 0.640 | 0.640 | – |
| covid-infographic-waiting-fr | 1 | 0.787 | 0.787 | – |
| **alla 33** | 1124 | 0.871 | 0.880 | |

## Redigering och sparande (omgång 3)

Presentationen kan ändras i redigeringsläget och sparas källbevarande. Moduler:

| Modul | Gränssnitt |
|---|---|
| `edit_xml.rs` | Förlustfri XML: `parse(&[u8]) -> XDoc` (UTF-8; UTF-16 och trasig XML ger `None`, delen redigeras inte), `XElem` med normaliserade namn (`p:sp` oavsett prefix, samma tabell som `xml.rs`) och originalets start-/sluttaggar, text och kommentarer; `to_bytes()` ger byte för byte samma del om inget ändrats. En attributändring skriver bara om den taggen. Nya element skapas som text med dokumentets prefix (`XDoc::fragment`, `ensure_prefix`). |
| `edit.rs` | `Session` (utgångsläget: zip-filen som öppnades eller sparades, rörda delar, ångra/gör om som ögonblicksbilder av de delar ett steg ändrade, sammanslagen skrivning inom 1,5 s, `dirty`), `Txn` (delar tolkade för ändring, relationer `add_rel`/`remove_rel`, innehållstyper `ct_override`/`ct_default`, unika delnamn som aldrig återanvänds), `save_bytes(deck, ext)` och `mark_saved`. Efter varje ändring byggs `Deck` om ur de nya delarna (`Deck::from_package` med typsnitt och bildcachar från den förra), så ritmodellen tolkas alltid ur samma byte som sparas. |
| `save.rs` | `write_zip(base, pkg, touched)`: originalets poster i ordning, orörda (och rörda men lika) kopieras komprimerade som de är (`raw_copy_file`), ändrade skrivs om, borttagna utelämnas, nya läggs sist. |
| `edit_ops.rs` | Former: `shapes(deck, bild)` (toppnivåformer med ärvd placering för träffprov), `set_xf`, `delete_shape`, `duplicate_shape`, `reorder_shape`, `insert_textbox`, `insert_picture`, `set_text`. Bilder: `new_slide(after, layout)`, `duplicate_slide`, `delete_slide`, `move_slide`, `set_hidden`. `set_notes`. |
| `edit_text.rs` | `TextModel` (stycken med `a:pPr`, körningar med `a:rPr`, `a:br`, fält och okända element som följer med), redigering med `Pos { para, ch }`, `write_into` (orörda stycken skrivs som de var), `carets` → `Carets` (markör, markering, upp/ned, radens början/slut, träff). |
| `edit_view.rs` | `Editor` i `PptxTab` (redigeringsläget, markering, dragning, text, anteckningar), lagret över bilden, tangenterna, sidopanelens meny och dragning. |

- **Former adresseras** med läget bland bildens toppnivåformer i ritmodellen och `p:cNvPr/@id` som kontroll (id kan
  förekomma två gånger i verkliga filer). I den förlustfria XML:en räknas ett `mc:AlternateContent` som så många
  former som dess valda gren har (samma val som `xml.rs`); en sådan form flyttas i alla grenar (samma id), tas bort
  och dupliceras som helhet, men dess text redigeras inte.
- **Schemaordning:** `a:xfrm` först i `spPr` (skapas när placeringen ärvdes från layouten, med ärvda värden),
  `p:txBody` före `p:extLst`, `sldIdLst` efter mall-/anteckningsmall-/utdelningslistorna, `notesMasterIdLst` direkt
  efter `sldMasterIdLst`, `a:pPr` först och `a:endParaRPr` sist i `a:p`.
- **Ta bort form:** kopplingar (`a:stCxn`/`a:endCxn`) till formen tas bort, effekter i `p:timing` som riktar sig mot
  den (`p:spTgt/@spid`) och `p:bldP` likaså; blir en referens kvar (t.ex. en utlösare) tas hela tidsträdet bort.
- **Duplicera form:** nya id (samma nya id i alla grenar), `a16:creationId` tas bort, förskjutning 0,25 tum.
  Grafiska ramar med diagram/SmartArt/OLE vägras (de skulle dela delar).
- **Ny bild:** layoutens platshållare utom datum, sidfot, bildnummer och sidhuvud, tomma (`p:spPr` tom, `p:txBody`
  med ett tomt stycke om layoutens har text). `sldId` = största + 1 (minst 256); bilden läggs i samma avsnitt
  (`p14:sectionLst`) som bilden före. `docProps/app.xml` `Slides` räknas om.
- **Ta bort bild:** `sldId`, relationen, delen, dess relationer och innehållstyp, anteckningssidan, länkar från andra
  delar (relationen och `a:hlinkClick`/`a:hlinkHover` med det id:t), anpassade visningar och avsnitt; delar som bara
  bilden använde (media, diagram) tas bort om ingen annan relation pekar på dem.
- **Duplicera bild:** delen och dess relationer kopieras; layout, media, länkar och teman delas; anteckningssidan,
  diagram, SmartArt-delar och inbäddningar kopieras (med samma relations-id, så XML:en behöver inte ändras);
  `p14:creationId` får ett nytt värde.
- **Flytta bild:** `sldId` flyttas; i avsnitten flyttar bilden till grannens avsnitt.
- **Anteckningar:** brödtextplatshållaren får en körning per rad med formateringen från första körningen. Saknas
  anteckningssidan skapas den (bildplatshållare och brödtext, relationer åt båda hållen); saknas anteckningsmallen
  skapas en enkel mall med en kopia av första mallens tema.
- **Spara:** `Ctrl+S` → `Document::save_to` → `PptxTab::save_bytes(filändelse)`. Innehållstypen för
  `presentation.xml` ändras bara när filändelsen byter format (`.pptx`/`.ppsx`/`.potx` och makrovarianterna; till ett
  format utan makron tas `vbaProject` bort). Digitala signaturer (`_xmlsignatures/`, ursprungsrelationen och
  innehållstyperna) tas bort vid första ändringen. En `.ppt` som konverterats kräver *Spara som* (`needs_save_as`).
  Automatisk sparning går genom `save_to`; `autosave.rs` mäter tystnad med textens kontrollsumma, som för en
  presentation alltid är tom, så den sparar ~3 s efter att fliken blivit ändrad (också mitt i skrivandet; man kan
  fortsätta skriva, sparningen avslutar bara ångra-sammanslagningen). Återställning efter krasch: se *Återställning och stora presentationer (omgång 8)*.
- **Markören:** `text::layout_carets` är samma utläggning som `text::layout` och ger dessutom markörlägen (klustrens
  början, radbrytningar och styckenas slut; `Seg` vet vilken körning och vilket tecken det börjar i).
  `TextModel::carets` bygger textramen som `render::Builder::text_body`/`place_text` (arv, `bodyPr`, geometrins
  textrektangel, vridning, lodrät text) med en körning per modellens del. Provet `markorlagen_foljer_texten` jämför
  med glyfernas lägen i den ritade bilden. Höger-till-vänster: markören står vid klustrens logiska ordning (ungefärligt).
- **Rendering under redigering:** `Pool` har en version per bild; en ändrad bild renderas om i bakgrunden och den
  gamla texturen visas tills den nya är klar (en äldre rendering ersätter aldrig en nyare). Ändras antalet eller
  ordningen släpps alla texturer. Sökregistret byggs om.
- **Prov** (`edit_tests.rs`, egen fixtur med tema, mall, två layouter, anteckningar och anteckningsmall, animering,
  grupp, `mc:AlternateContent`, länk mellan bilder, avsnitt, `customXml` och en okänd del): tur och retur utan
  ändring (samma delar i samma ordning, också för alla korpusfiler, och förlustfri XML för varje del), ändrad text
  (formatering kvar, alla andra delar byte för byte lika), flytta/storlek (också ärvd placering och grupp), ångra/
  gör om, ta bort form (animering städas) och duplicera (nya id), ordning, `mc:AlternateContent`, ny bild med
  layout (avsnitt, `app.xml`), ta bort bild (länkar, anteckningar, media), flytta/duplicera/dölja bild, anteckningar
  med och utan mall, infoga textruta och bild, signaturer, format, sammanslagen skrivning och markörlägen. Varje
  sparad fil går genom `validate` (zip läsbar, varje del har innehållstyp och varje `Override` en del, relationernas
  ägare och mål finns, alla `r:id`/`r:embed` finns bland delens relationer, unika form-id per bild, `sldId` ≥ 256 och
  unika, avsnitten nämner bara bilder som finns, Kladd öppnar filen). Ignorerade prov: `validera_fil`
  (`KLADD_PPTX_VALIDATE=fil`) och `redigera_alla` (`KLADD_PPTX_SWEEP=mapp`, `KLADD_PPTX_SWEEP_OUT=mapp`: varje
  presentation sparas oförändrad, redigeras i fem steg, kontrolleras, öppnas och renderas).
- `validate` kontrollerar också sluttaggarnas namn och att alla prefix är deklarerade (med `quick_xml::NsReader`):
  `edit_xml` och `xml.rs` släpper igenom båda. Det hittade två fel som är rättade: ett `a:endParaRPr` som blev
  `a:rPr` behöll sin sluttagg, och en fil som deklarerar `a:` bara på enskilda element fick nya element med ett
  odeklarerat prefix (nu deklareras det på roten).
- **Resultat:** `redigera_alla` på hela materialet under `pptx/downloads` (543 `.pptx`, med python-pptx-, POI-,
  Open-XML-SDK- och ShapeCrawler-proven): oförändrad sparning ger samma delar i alla, och efter sex redigeringar
  (flytta, skriva/backsteg/Enter/fetstil, ny bild, anteckningar, duplicera, ta bort) går alla igenom `validate`
  (utöver fel som originalet redan hade), öppnas igen och renderas. python-pptx öppnar alla redigerade filer vars
  original den öppnar (de som inte öppnas är ISO Strict-filer och en trasig krasch-provfil, som python-pptx inte
  heller öppnar i original). LibreOffice 24.2 (`soffice --convert-to pdf`) konverterade 34 av 40 slumpvis valda
  redigerade filer; de 6 andra konverteras inte heller i original (kontrollerat för 4). Jämförelseprovet mot
  PowerPoint är oförändrat för alla 1 124 bilder (medel 0,8842, samma värde per bild som `integ2`).
- **Inte kontrollerat mot PowerPoint** (finns inte i behållaren), så att PowerPoint öppnar filerna utan
  reparationsdialog är inte bevisat; ordningen i schemat och relationerna är gjorda för det.

## Bildspel: övergångar, animeringar och föredragsvy (omgång 3)

| `scene.rs` | `Item::BeginShape { id }`/`EndShape` runt varje toppnivåform på bilden (`p:cNvPr/@id`; bara bildens eget formträd, inte mall/layout eller former inuti grupper och SmartArt), `Item::Para(n)` före varje stycke i en textram (från `text.rs`), `Scene::shape_ranges() -> Vec<(u32, Range<usize>)>`. Markörerna ritas inte (raster, PDF och sökningen hoppar över dem). |
| `transition.rs` | `Transition::of_slide(root)` (`kind`, `dur`, `adv_click`, `adv_after`); `pieces(kind, p, aspect) -> Vec<Piece>` (konvexa polygoner i texturens koordinater med avbildning till målet och alfa, lager gammal/ny/svart); `reveal(Reveal, p, aspect)` för avslöjningsformerna (används också av animeringarna). |
| `anim.rs` + `anim_expr.rs` | `Timeline::of_slide(root)`: klickgrupper (`Group { auto, effects, dur }`), `clicks()`, `groups_at_step(k)`, `chain(k)` (grupperna som spelas när man kommer till steg k), `targets()`, `initially_hidden(t)`, `state(target, geom, chain, t) -> State` (synlig, opacitet, förskjutning, skala, vridning, avslöjning). Formlerna i `p:tav`/`by`/`from`/`to` räknas av `anim_expr::eval`. |
| `anim_layers.rs` | `split(&Scene, &[Target]) -> Vec<LayerItems>` (fasta lager och mål i ritordning), `filter` (styckeval med balanserade effekt-/klippmarkörer), `render(..) -> Vec<Rendered>` (förmultiplicerad RGBA beskuren till innehållet + marginal för skugga/glöd/spegling, i samma bildpunktsrutnät som hela bilden). |
| `slideshow.rs` | `Show` har klick-steg per bild (`with_steps`, `step`, `peek_next`, `position`); `Playback` (`next(now, click)`, `prev`, `jump`, `tick`, `frame(now) -> Frame`, `animating`, `auto_due`); `Timer` och `clock_text` för föredragsvyn. Rent, provat utan GUI. |
| `presenter.rs` | `ShowView` (ägs av `PptxTab` under bildspelet): bakgrundsrendering av lagren (högst två trådar), bildrutan som egui-nät (`paint_slide`, `clip_convex`), föredragsvyn; `timings(deck, timelines, animate)`. |

- **Tidsträdet:** huvudsekvensens `p:par` är klickgrupper. En grupp med `evt="onBegin"` (eller en fördröjning utan
  `indefinite`) startar själv: först på bilden när övergången är klar, annars när gruppen före är klar. Inom gruppen
  börjar en tidsförskjuten del med *efter föregående* vid max(skriven fördröjning, förra delens slut) – PowerPoint
  skriver den summerade fördröjningen (t.ex. 1000, 3560), men 0 förekommer efter effekter på 1 ms.
  Beteendena tolkas generellt (inte per `presetID`): `p:set style.visibility`, `p:animEffect` (`fade`, `wipe(dir)`,
  `barn`, `circle`, `diamond`, `plus`, `box`, `blinds`, `checkerboard`, `randombar`, `dissolve`, `wheel`, `wedge`,
  `strips`; annat = toning), `p:anim` (`ppt_x`/`ppt_y`/`ppt_w`/`ppt_h`/`style.rotation`/`r`/`style.opacity` med nyckelbilder
  och formler), `p:animScale`, `p:animRot`, `p:animMotion` (banan som polylinje, kurvor i 8 steg, längs båglängden),
  färgbyten (`p:animClr`, `p:set` av färger i betoningar) som en blinkning. `accel`/`decel`, `autoRev` och
  `repeatCount` gäller; `fill="remove"` tar bort effekten när den är klar. `p:txEl/p:pRg` ger ett mål per stycke;
  `graphicEl` (SmartArt/diagram i delar) och `bg` gäller hela formen; `charRg` och `p:iterate` delar texten
  (*omgång 4* nedan), utlösare (`interactiveSeq`) likaså. Ett mål som inte finns i visningslistan (t.ex. på
  layouten) ritas som vanligt – aldrig "dolt för alltid".
- **Lagren:** en bild utan mål är ett enda lager (samma bild som förut). Med mål delas listan vid varje animerad form
  så att ritordningen behålls (en animerad form under en fast hamnar under den). Stycken i samma form blir egna lager;
  formens geometri och övriga stycken stannar i det fasta lagret. Provet `lagren_ger_samma_bild_som_hela_renderingen`
  visar att lagren ihoplagda ger samma bildpunkter (±2) som hela renderingen.
- **Uppspelning:** övergången ritar den gamla bilden i sitt slutläge och den nya i läget före sina animeringar; nästa
  bild förrenderas. Bakåt hoppar utan animering. `advTm` räknas från stegets början (efter övergången) men väntar
  tills stegets animeringar är klara; finns klick-steg kvar tar den automatiska övergången nästa steg. `advClick="0"`
  gör att musklick inte byter bild (tangenter gör det). Medan lagren renderas visas inget av bilden (svart), så att en
  form med in-effekt aldrig syns för tidigt, och uppspelningens klocka står still så att övergången och de
  självstartande animeringarna inte hinner gå under väntan (föredragsvyns förflutna tid går som vanligt).
- **Föredragsvyn** öppnas med `Alt+F5` i vyn (bildspel från början med föredragsvyn, `PptxTab::handle_keys`) eller
  under bildspelet. Den är en egui-viewport (`show_viewport_immediate`); utan stöd för flera fönster
  (`ctx.embed_viewports()`) växlar `Alt+F5` vyn i samma fönster. Kladd avgör inte själv om det finns två skärmar och
  öppnar inte föredragsvyn automatiskt: talarens fönster öppnas som ett vanligt fönster och publikens är helskärm.
- **Referensmaterialet:** 257 bilder har övergångar (toning 147, genom svart/`p14:reveal` 81, torka 18, push 11) och
  614 klick-steg; alla 1 081 mål hittas i visningslistan (`anim_layers::tests::referensmaterialets_animeringar`,
  ignorerat, `KLADD_PPTX_REFS`).
- **Kvar:** `p14`-övergångarnas riktiga 3D (kub, vändning och prisma är 2D-approximationer), riktiga färgbyten i betoningar (kräver
  omrendering), val av skärm. (Morph, `iterate`, utlösare och ljud/video gjordes i omgång 4.)

## 3D i diagram och former (omgång 3)

Nya moduler: `chart_3d.rs` (kamera, projektion, belysning, cirkelns och staplarnas ytor, målarordning; rena
funktioner), `chart_3d_draw.rs` (undermodul till `chart_draw.rs`, delar `Draw`) och `bevel.rs` (`a:sp3d`/
`a:scene3d` på former). `scene::Effect` har fått `Bevel`, `Contour` och `Camera` (sist i listan); kroken i
`render.rs` är `bevel::with_3d` för former och bilder, och `pdf.rs` ritar fasningen som ett rasteröverlägg
(`effects::overlay`, bara kantzonen) och former med en 3D-kamera helt som rasterbild (`effects::rasterized`).

**Diagram.**

- **Modellen:** `View3D` har `rotX`/`rotY` som `Option` (standardvärdena beror på typen: cirkel 30/0,
  stapel/linje/yta 15/20), `depthPercent`, `hPercent`, `rAngAx`, `perspective`; `Chart::walls` (`c:floor`,
  `c:sideWall`, `c:backWall`); `Plot::three_d`, `shape` (`c:shape`) och `gap_depth`.
- **Kameran:** rätvinkliga axlar (`rAngAx`, standard) ger en sned parallellprojektion där framsidan är
  oförvrängd och en enhet bakåt flyttar punkten (sin `rotY`, sin `rotX` · cos `rotY`); annars vrids världen
  `rotY` och `rotX` och `perspective` ger synfältet `perspective / 2` grader. Ytornas skuggning räknas alltid
  med den riktiga vridningen.
- **Belysningen:** en riktad ljuskälla (40° till vänster om rakt upp, 36° ut från skärmen i kamerans
  koordinater) och 35 % omgivningsljus, anpassat med minsta kvadrat till sidornas färger i de två 3D-cirklarna
  i PowerPoints PDF-export (`msrc-win32k` bild 8, `rotX` 30: sidan rakt fram 55 % av toppens ljushet,
  vänsterkanten 77 %, högerkanten 39 %; `cppcon17-inherited-codebase-mac` bild 7, `rotX` 50: 38 %).
- **3D-cirkeln:** toppar, sidor (de delar av bågen som vetter mot betraktaren, med en vågrät övertoning i
  ljusheten) och snittytor där en sektor är utskjuten; sidor och snittytor bakifrån och fram, topparna sist.
  Tjockleken 0,30 r vid `hPercent` 100 och storleken 84 % av det största som får plats valdes mot de två
  bilderna (uppmätt tjocklek 0,22–0,28 r; PowerPoints perspektiv i cirkeln görs inte).
- **Stapel, linje och yta:** en låda med bakvägg, sidovägg och golv (deras `spPr`; utan fyllning som
  standard), värdeaxelns rutnät på väggarna, serierna som föremål ritade bakifrån och fram (varje föremåls
  ytor med baksidesgallring och ljushet relativt framsidan). Staplar: lådor, cylindrar (36 sidor), koner och
  pyramider (`coneToMax`/`pyramidToMax` som stympade mot axelns största värde), grupperade, staplade, 100 %
  och `standard` (serierna på djupet när diagrammet har en `serAx`). Linjer som band (ovansida, framsida så tjock
  som 1,6 × linjebredden, minst 2,25 pt, undersida och ändar) och ytor som skivor, på var sin rad på djupet,
  lika djupa som staplarna (`gapDepth`), första serien närmast. Tomma punkter följer `c:dispBlanksAs` (`zero`
  när elementet saknas, som standardvärdet i ECMA-376; `gap`, `span`); ytor har alltid noll. 2D-linjerna
  är oförändrade (luckor). I förklaringen har 3D-linjer en ruta i bandets färg. Axeletiketterna längs lådans främre kanter,
  seriernas namn till höger om djupet.
- **Inte gjort:** `surface3DChart`, perspektiv i 3D-cirkeln, datatabeller i 3D, att räkna in etikettbredden i
  lådans placering vid stor vridning. Stapel/linje/yta i 3D finns inte i referensmaterialet och är bara
  prövade med egna fixturer (`chart_tests.rs`) och genom att titta på bilderna.

**Former** (`bevel.rs`):

- **Arv:** `a:scene3d` och `a:sp3d` var för sig ur första `spPr` i platshållarkedjan, annars ur temats
  effektstil via `effectRef` (Office 2007-temans tredje effektstil har en fasning; `bevel::THEME_3D`).
  `effectRef idx="3"` förekommer bara i `cppcon14-parallel-overview` (1), `cppcon17-inherited-codebase-mac`
  (2) och `owasp-top10-2010-es` (101, SmartArt); med och utan temats 3D gav samma mått i de åtta
  presentationerna med fasningar (cppcon14 ×2, msrc-eko19, owasp-2017 ×5), och owasp-2010-es blev bättre.
- **Fasning** (`bevelT`; `bevelB` och `extrusionH` syns inte framifrån): avståndet till formens kant
  (exakt euklidiskt avståndsfält, Felzenszwalb–Huttenlocher, ur lagrets täckning) → läget i profilen →
  normalen (profilens lutning × `h` / bredden) → ljusheten (omgivning + Lambert + Blinn-glans, relativt en
  plan yta) gånger färgen. De tolv profilerna är uppskattade ur PowerPoints galleri. `threePt` är anpassad
  till kvadraterna i `cppcon14-parallel-overview` bild 14 (PowerPoint rastrerar fasningar i PDF:en i
  200 dpi; fasetternas ljushet uppåt 1,04, nedåt 0,52, vänster 0,81, höger 0,57 → omgivning 0,29, ljuset 25°
  vänster om rakt upp och 61° ut från planet). Ljuset vrids med formens och gruppens rotation men inte med
  speglingar (kvadraterna sitter i en grupp vriden 90° med `flipV` och är ljusast åt höger). `rev` vrider
  riggen (125° i SmartArt-pilarna på samma bild stämmer), utom för de jämna riggarna (`balanced` …).
  Glansen efter materialet (`warmMatte` 0,77, `plastic`/`metal` 1, `flat`/`matte`/`dkEdge` 0), riggen
  `flat` ger ingen skuggning. Den synliga zonen är halva `w` (`bevel::ZONE`): uppmätt 6–8 pt för `w` 13 pt,
  och 0,5 gav bäst mått av 0,3–1,0.
- **Kontur** (`contourW`, `contourClr`): ett band runt formen ur avståndsfältet utanför.
- **Kameror** som inte tittar rakt framifrån (isometriska, perspektiv, egna `a:rot`): formen förvrängs
  affint runt sin mitt (planet vridet `lon`/`lat`, parallellprojektion) och extruderas `extrusionH` längs
  den projicerade djupaxeln i `extrusionClr` (annars 60 % av fyllningen); sneda kameror bara extruderar.
  Texten förvrängs inte. Ingen form i materialet har en sådan kamera.
- **Inte gjort:** 3D-text (`sp3d` på `a:bodyPr`), riktigt perspektiv, ljusare/mörkare extruderingssidor.

**Prov:** `chart_3d.rs` (hörnens lägen vid rätvinklig vy, vridning och perspektiv, belysningen mot
PowerPoints cirklar, cirkelns ytor och ritordning, framsidans vinkelintervall, lådans synliga sidor och
ordning, utåtriktade normaler för alla former), `chart_tests.rs` (3D-stapel genom hela ritvägen med
skuggade sidor, alla typer och former inom ramen, 3D-cirkel med övertonade sidor före topparna),
`bevel.rs` (avståndsfältet, profilernas form, ljuset som i PowerPoint, ljuset vrids med formen men inte med
speglingar, `orthographicFront` utan fasning ger samma visningslista som utan `scene3d`, fasning/kontur/
kamera i rastret och PDF-överlägget, kamerornas förvrängning).

**Resultat** (jämförelseprovet, alla 33 presentationer, 1 124 bilder; före = 2.11.0, `integ2`): medel
0,88424 → 0,88441. Ingen presentation blev sämre; en bild sjönk 0,0009 (`owasp-top10-2017-ko` bild 15,
fasningen på en liten ruta i hörnet), 136 bilder blev bättre.

| Bild | Innehåll | Före | Efter |
|---|---|---:|---:|
| cppcon14-parallel-overview 14 | `coolSlant` på kvadrater och cirklar, SmartArt-pilar | 0,8813 | 0,8998 |
| cppcon14-parallel-overview 33 | fasade former | 0,8145 | 0,8260 |
| cppcon14-parallel-overview 10 / 4 | fasade former | 0,6420 / 0,8794 | 0,6492 / 0,8827 |
| owasp-top10-2010-es 6 / 17 / 19 | fasade SmartArt-former | 0,8863 / 0,9213 / 0,8179 | 0,9003 / 0,9263 / 0,8223 |
| owasp-top10-2017-* (alla fem) | `circle` på rubrikrutan på varje bild | | +0,0009–0,0010 per presentation |
| cppcon14-decomposing 5 / 39 | `coolSlant`, `balanced` vriden 145° | 0,8773 / 0,8912 | 0,8788 / 0,8921 |
| msrc-win32k 8 | 3D-cirkel, utskjuten | 0,8669 | 0,8695 |
| cppcon17-inherited-codebase-mac 7 | 3D-cirkel, `rotX` 50 | 0,9454 | 0,9462 |
## SmartArt-layout (omgång 3)

**Varför kugghjulen hamnade fel.** Alla 35 SmartArt i referensmaterialet (10 presentationer, 28 bilder) har en
ritdel, och 33 av dem har former. Ingen av ritdelarna med former är inaktuell: PowerPoints PDF visar
ritdelens former (jämfört bild för bild för kugghjulen, `vList5` i owasp en/ko/ja och pyramiden), och för de
layouter motorn klarar (`vList5`, `pyramid3`, kugghjulens lägen) ger den samma former som ritdelen. Kugghjulen i `msrc-win32k` (bild 4, 5, 6 och
22) ligger i **grupper som skalar sina barn** (`chExt` ≠ `ext`, 16–92 %). Ritdelen är sparad i ramens *visade*
storlek, så gruppens skalning gäller ramens läge och storlek men inte formerna i ritdelen; Kladd skalade dem en
gång till (bild 4: 79 %). `smartart::drawing_transform` tar bort gruppskalningen (rotation och spegling gäller
fortfarande). Hypotesen att PowerPoint lägger om layouten när filen öppnas stämmer alltså inte för materialet;
färg- och stildefinitionerna tillämpas också rätt (ingen skillnad hittad).

**Regel för ritdelen.** Ritdelen (`dsp:dataModelExt@relId`, annars den enda på bladet) används när den har
former. Saknas den eller är `dsp:spTree` tom (PowerPoint sparar ibland en tom ritdel; `owasp-top10-2017-he`
bild 20–21, där PowerPoint lägger ut diagrammet ur datamodellen) lägger layoutmotorn ut diagrammet när
presentationen läses in (`smartart::lay_out_missing`, efter typsnitten) i ramens visade storlek, och resultatet
ritas som en ritdel (nyckel `<datadel>#kladd` i `Deck::drawings`). Saknas layoutdefinitionen eller går
resultatet inte att läsa (text under 5 punkter, text som inte får plats ens i
regelns minsta storlek, eller mer än hälften av datamodellens text utan form) blir det som förut datamodellens
text som punktlista. Ett panik i motorn ger också reserven (`catch_unwind`).

**Layoutmotorn** (`dgm/`, ECMA-376 del 1 §21.4):

| Fil | Innehåll |
| `dgm/data.rs` | `Model`: punkterna, `parOf`-trädet med `parTrans`/`sibTrans`, axlarna (`ch`, `des`, `followSib`, `precedSib`, `par`, `ancst`, `root`, `self`, listor som `axis="par ch"`), typfilter, `st`/`cnt`/`step`, `hideLastTrans`. |
| `dgm/tree.rs` | `Tree`: `layoutNode`, `forEach` (även `ref`), `choose`/`if` (`cnt`, `pos`, `revPos`, `posEven`/`posOdd`, `depth`, `maxDepth`, `var` ur `presLayoutVars`/`varLst`), villkor (`constrLst`: `for`/`forName`/`ptType`, `refType`/`refFor`/`refForName`, `fact`, `op`; längder i mm, en längd ur en teckenstorlek räknas i mm per punkt), regler (`ruleLst`, även förälderns `for="ch"`/`"des"`), algoritmerna och presentationspunkternas egna värden (`custScaleX/Y`, `custLinFactX/Y`, `custLinFactNeighborX/Y`, `custAng`). |
| `dgm/emit.rs` | Formerna som `p:spTree`: geometri (`adjLst` i formdefinitionens ordning), `p:style` ur stildefinitionen med färgerna ur färgdefinitionen (`repeat`/`cycle`/`span`, index ur `presStyleIdx`/`presStyleCnt`), `scene3d`/`sp3d` ur stildefinitionen, formatering ur punkten och presentationspunkten (`dgm:spPr`), text ur `presOf` med PowerPoints styckeformat (90 % radavstånd, 35 %/15 % efter stycket, punkter från `stBulletLvl`), `txXfrm` (upprätt text i vridna former), marginaler i förhållande till teckenstorleken och teckenstorleken krympt i halva punkter tills texten får plats (minst regelns värde; `op="equ"` ger gruppen den minsta). Text med egen formatering (`custT`) behåller sina storlekar. |

Algoritmer: `lin` (barnen efter varandra längs `linDir`; flödet krymps lika för alla när de inte får plats,
tvärs över bara storlekar räknade ur flödesriktningen; ihop centrerade längs flödet efter utbredningen,
justerade tvärs över efter rutan; uppmätt mot `vList5`, `vList2`, `hProcess9`), `composite` (`l`/`t`/`r`/`b`/
`ctrX`/`ctrY`/`w`/`h` och förskjutningar, `ar`), `snake` (det antal per rad som ger störst noder, sista raden
centrerad), `cycle` (lika vinkelsteg från `stAng`, radien så att noderna inte överlappar), `pyra` (nivåer som
trapetser med pyramidens sidor; `fromT` = omvänd pyramid), `hierRoot`/`hierChild` (se omgång 5), `tx`, `sp`,
`conn` (pil i sin ruta; linjer och böjda kopplingar: se omgång 5). Bara noder med `tx` visar text (utan
`presOf` sin egen punkts). En
nods egna villkor är standardvärden: förälderns villkor för den går före. Får helheten inte plats krymps och
centreras den.

**Jämförelse mot ritdelarna.** Det ignorerade provet `smartart_tests::oracle` (`KLADD_DGM_ORACLE`, en lista med
presentationer) lägger ut varje diagram som har en ritdel och jämför formerna med PowerPoints (överlapp per
presentationspunkt). 57 diagram i referensmaterialet och provsamlingarna: `vList5` 0,95–1,00 (12 diagram),
`pyramid3` 1,00, `hProcess9` 1,00, `default` 1,00, `venn1` 1,00, `IconCircleLabelList` (små) 0,86–0,94,
`VerticalCurvedList` 0,82, `hChevron3` 0,78, `AlternatingHexagons` 0,75, `process1` 0,68, `vList2` 0,50–0,74
(texten som får rutan att växa saknas), `gear1` med tre kugghjul 0,44 (kugghjulen stämmer, pilarna saknas; med
ett och två kugghjul har PowerPoint egna förskjutningar i `composite`), `hList1`, `list1`, `pyramid2`,
`lProcess2`, `vList3` 0,12–0,43, `IconLabelList` 0,01, `hierarchy4` 0–0,92, medel 0,64. `rita_layoutmotorns_bilder`
(`KLADD_DGM_RENDER`, `KLADD_DGM_OUT`) ritar bilderna där motorn används till PNG.

**Resultat** (jämförelseprovet, SSIM; före = 2.11.0, `integ2`). Alla 1 124 bilder: 0,8842 → 0,8846; ingen
presentation blev sämre. Presentationer som ändrades: `msrc-win32k` (35 bilder) 0,8843 → 0,8913,
`owasp-top10-2017-he` (25) 0,7025 → 0,7112. Bilder med SmartArt som ändrades:

| Bild | Före | Efter | Orsak |
|---|---:|---:|---|
| msrc-win32k 4 | 0.798 | 0.891 | ritdel i skalad grupp (79/80 %) |
| msrc-win32k 5 | 0.884 | 0.904 | två ritdelar i grupper (16–33 %) |
| msrc-win32k 6 | 0.846 | 0.899 | ritdel i skalad grupp (87/90 %) |
| msrc-win32k 22 | 0.614 | 0.693 | ritdel i skalad grupp (92/93 %); resten är rubrikens radbrytning |
| owasp-top10-2017-he 20 | 0.602 | 0.752 | tom ritdel → layoutmotorn (`vList5`) |
| owasp-top10-2017-he 21 | 0.522 | 0.589 | tom ritdel → layoutmotorn (`vList5`) |

Övriga 22 bilder med SmartArt är oförändrade: ritdelen stämmer med PowerPoints PDF, och skillnaderna där är
typsnitt och radbrytning (koreansk, japansk och rysk text i `owasp-top10-2017-ko/ja/ru` 20–21, rubrikerna i
`msrc-win32k` 22), `buChar="••"` i `owasp-top10-2010-es` 17–20 och ikonerna i `msrc-identity`.

**Prov** (`smartart_tests.rs`, egna minimala diagram): `lin` med mellanrum, krympning och teckenstorlek i grupp,
egen skalning och förskjutning, `composite` med `ar`, `snake`, `cycle`, `pyra`, hierarki (trädet direkt),
datamodellens axlar och urval, `choose`/`if` efter antal, tom ritdel → layoutmotorn, oläslig layout → reserven,
ritdel i skalad grupp.

## Utlösare, bokstav för bokstav och mediekommandon (omgång 4)

Allt i `anim.rs`, `anim_layers.rs`, `slideshow.rs` och klickdelen av `presenter.rs`; prov i `anim_pieces_tests.rs`
(egna minimala bilder) och i modulernas `tests`.

**Utlösare (`interactiveSeq`).** `Timeline::triggers: Vec<Trigger { shape, groups }>`: varje `p:seq` med
`nodeType="interactiveSeq"` och `p:cond evt="onClick"`/`p:tgtEl/p:spTgt` är en utlösare. Gruppernas tolkning delas
med huvudsekvensen (`parse_groups`); ett klick på formen spelar alla grupperna efter varandra (`Trigger::state(target,
unit, geom, t)`: `t < 0` = inte klickad, `INFINITY` = klar). Utlösarnas mål ingår i `Timeline::targets()` (egna lager)
och döljs tills klicket; `Timeline::layer_state` lägger huvudsekvensens och utlösarnas tillstånd ovanpå varandra
(`State::compose`). `ShowView::new` tar bort utlösare vars form inte går att träffa (`Timeline::retain_triggers`:
formen ska vara en toppnivåform i `edit_ops::shapes`, inte en tom platshållare, med yta), så att deras mål visas
som vanligt. `Playback` håller utlösarnas lägen för aktuell bild (`click_shape(shape, now)`, `trigger_shapes()`,
`SlideState::trig`); de nollställs när bilden byts (inte under en övergång) och en utlösare som spelas startar inte
om av ett nytt klick (`restart="whenNotActive"`), men spelas igen när den är klar. Träffprovet (`ShowView::trigger_at`)
använder `ShapeInfo::hit` (vridning inräknad, översta formen vinner); handen visas över en utlösare. I föredragsvyn
gäller samma klick på den aktuella bilden. Tangenterna går i huvudsekvensen som förut. Utan animeringar
(*Spela upp animeringar* av) finns inga utlösare.

**Bokstav för bokstav och ord för ord (`p:iterate`, `p:charRg`).** `Effect::iter: Option<Iter { kind, step, n,
backwards }>` (`type="lt"` tecken, `"wd"` ord; `tmAbs` ms eller `tmPct` av en dels längd; `"el"` delar inte) och
`Effect::chars` (`p:charRg st/end`, tecknen i formens hela text, delas alltid i tecken). Delarna räknas ur bildens
text (`Texts`: `a:t` i körningar och fält, ett tecken för `a:br`) med samma uppdelning som ritningen
(`scene::word_index`: ett ord är tecknen fram till och med blanksteget efter), och effektens längd blir
`dur + (n − 1) · step`, så att `chain_dur`/`advTm` stämmer innan någon bild är renderad; fler än 600 delar delas
inte. `Effect::shift(unit)` ger fördröjningen för del `unit` (delar bortom `n` följer den sista); `Timeline::state_unit`
räknar delens tillstånd. Texten delas i delar för stycket (`pRg`) eller hela formens text (utan `txEl`; delarna
räknas då över styckena efter varandra); mellan stycken börjar inte räkningen om. `PlacedGlyph::ch`/`word` bär
styckets tecken- och ordnummer (satta i `text.rs`, `NO_CHAR` för punkter och EMF-text; ritningen bryr sig inte).

*Lagerdelning:* `anim_layers::split_units(scene, targets, scopes)` ger förutom formens/styckets helhetslager
(`LayerKind::Target`) ett lager per del (`LayerKind::Piece { scope, unit }`, glyferna delade per tecken med oförändrad
placering och effektmarkörerna kopierade) och ett med resten (`LayerKind::Rest`: punkt, understrykning, markering).
`anim_layers::plan` väljer vad som ritas: har alla delar samma tillstånd (`State::approx_eq`) ritas helhetslagret
med det, annars delarna och resten. Det gör att början och slutet är exakt den statiska bilden (±2, provat med
skuggor på texten) trots att varje del har egen skugga, och att bara medan något rör sig kostar det delarna.
`LayerKind` har fått två varianter (`Piece`, `Rest`); `split` är oförändrad.

**Mediakommandon.** `p:cmd type="call"` (`playFrom(t)`, `play`, `togglePause`, `stop`, `pause`, `resume`) i
huvudsekvensen och i utlösare blir `anim::MediaCmd { shape_id, kind: MediaKind }`:

```rust
pub enum MediaKind { Play { from_s: f32 }, TogglePause, Stop, Pause, Resume }
pub struct MediaCmd { pub shape_id: u32, pub kind: MediaKind }     // shape_id = p:cNvPr/@id
pub struct MediaShape { pub id: u32, pub video: bool }             // Timeline::media / anim::media_shapes(root)
```

`Group::cmds: Vec<(f32, MediaCmd)>` (tid från gruppens start; kommandots egen längd, t.ex. 30 503 ms i `playFrom`,
räknas inte in i gruppens längd), `Timeline::chain_cmds(step)`, `Trigger::cmds()`. `Playback::take_media(&mut self)
-> Vec<MediaCmd>` ger de som kommit sedan sist, i ordning: kommandona för ett klick-steg ges när steget börjar (efter
bildens övergång), utlösarens när man klickat, båda med sin fördröjning, och räknas av `Playback::tick`. Bakåt och
hopp (`prev`, `jump`) och bildbyte kastar kommandon som inte hunnit ges; kön rymmer 256 (äldre kastas om ingen
läser). `ShowView::take_media()` och `ShowView::media_shapes(slide)` är gränssnittet för ljud-/videouppspelningen
(ingen ljud- eller videokod finns här). `play` tolkas som `Play { from_s: 0.0 }`.

**Referensmaterialet** (`referensmaterialets_animeringar`, ignorerat; går nu rekursivt genom `KLADD_PPTX_REFS`):
se resultatet i omgångens rapport; kontrollerar att alla `p:cmd` blir mediakommandon, att inget syns före sin
in-effekt, att allt utan ut-effekt syns till slut (en uppdelad text ritas då som helhet) och att materialet har
`iterate`, utlösare och kommandon.

**Kvar:** utlösare på former i grupper, på layouten och på text inom stycken (delar av text som utlösare); `p:bldP`
`animBg`; `iterate type="el"` (element, ritas som en effekt för hela texten); fler än en klickgrupp i en utlösare
(alla spelas vid ett klick); färgbyten i delar.

## Morph (omgång 4)

`p159:morph` är ett eget övergångsslag (`transition::Kind::Morph(MorphBy)`) i stället för reservens toning.
`xml.rs` väljer nu `mc:Choice Requires="p159"` (namnrymd `http://schemas.microsoft.com/office/powerpoint/2015/09/main`);
alla 65 `p159`-användningar i referensmaterialet är `p159:morph`. Utan `p14:dur` är längden två sekunder (PowerPoints
standard; filen skriver bara `spd="slow"`). `byWord` och `byChar` tolkas men paras som `byObject`.

`morph.rs`:

- **Parning** (`pair`, ur toppnivåformerna i bildens formträd, `infos`): namn som börjar med `!!` paras bara mot samma namn;
  därefter samma namn och samma slag (form, textruta, bild, grupp, tabell, diagram, annat); flera med samma namn paras
  en till en efter samma bild/geometri och text, sedan ordningen; sist omdöpta former av samma slag: samma bild
  (bilder), samma text (textrutor) eller samma geometri och text (övriga). Tomma namnlösa former paras inte på måfå.
- **Ritsteg** (`Plan::ops(p)`): vid mjukat förlopp `e = ease(p)` ligger gamla bildens fasta del (bakgrund, mall, layout)
  under den nya (alfa `e`), därefter den gamla bildens former i sin ordning och den nya bildens i sin, den nya ovanpå.
  Ett par flyttas från sitt läge till det andras (mitt, storlek, vridning närmaste vägen; `xfrm` när båda har det,
  annars lagrens omslutande rektangel) med en affin avbildning per form (`morph_map`), den gamla med alfa
  `min(1, 2(1-e))` och den nya med `min(1, 2e)`: en sida täcker alltid, så en oförändrad form inte blir genomskinlig mitt
  i, och ändpunkterna är exakta. Former utan par tonar ut (`1-e`) respektive in (`e`). Ordningen gör att p=0 är exakt
  den gamla bilden och p=1 exakt den nya (±2 per kanal).
- **Lager** (`Side::build`): `anim_layers::split` med bildspelets animeringsmål och dessutom en hel-form-mål per
  toppnivåform, så att bildspelets animeringstillstånd (`layer_state`) gäller lagren i båda bilderna (den gamla i vila
  efter sista steget, den nya i sitt utgångsläge). Lagrens ytor får luft åt sidorna för text, eftersom
  `anim_layers::extent` räknar textbredd för snävt (sista tecknet kapades). `anim_layers.rs` är oförändrad.
- **Bildspelet** (`presenter.rs`): `paint_morph` ritar stegen med samma `draw_layer` som vanliga bilder (en extra
  avbildning per steg). Paret (föregående bild, bilden) renderas i bakgrunden när övergången börjar, och i förväg för
  nästa bild om den morphar (`peek_next`); tills det är klart, eller utan föregående bild, ritas toningen (`transition::pieces`).
  Bilder utan morph berörs inte.

**Prov** (`morph_tests.rs`): parningsreglerna (egna namn, dubbletter, `!!`, omdöpta), rörelsen (identitet i ändpunkterna,
mitt, storlek, vridning närmaste vägen), alfa, ändpunkterna mot den statiska renderingen och en mellanbild (`compose` med
tiny-skia), ordningen. `referensmaterialets_morph` (ignorerat, `KLADD_PPTX_REFS`): alla 65 övergångar i fyra
presentationer (`msrc-win32k` 24, `ms-copilot-workshop` 37, `msrc-identity` 2, `msrc-eko19` 2) ger ändliga ramar och
ändpunkter som stämmer (som lager skiljer enstaka kantpunkter där former möts; högst 1 % av bytes över 8); 627 former på de nya
bilderna, 95 par.

**Kvar:** fyllnadsfärg och linje interpoleras inte (renderingarna tonas i varandra), text som ändras tonas som helhet
(ingen morph per ord eller tecken), grupper, tabeller och diagram flyttas som en enhet, spegling (`flipH`/`flipV`)
interpoleras inte, och den nya bildens in-animeringar syns inte under övergången (som övriga övergångar).

## Ljud och video i bildspelet (omgång 4)

Nya filer: `media_model.rs` (rent: `of_slide(deck, i) -> SlideMedia` med `MediaShape` per `p:pic` med `a:videoFile`/
`a:audioFile`/`a:wavAudioFile`/`p14:media`, och `TransitionSound` ur `p:sndAc/p:stSnd`; samt en TILLFÄLLIG kopia av
w-ptrigs `MediaCmd` och `step_commands` som tolkar `p:cmd` i huvudsekvensen), `media_audio.rs` (avkodning, mixer,
cpal-utmatning), `media_video.rs` (ffmpeg), `media_play.rs` (`MediaHub`, ägd av `ShowView`), `media_tests.rs`
(provpresentation byggd i provet) och fixturerna `media_fixtures/ton.mp3` och `film.mp4` (egna, 2 respektive 16 kB,
gjorda med ffmpeg `sine`/`testsrc`).

- **Källa:** `p14:media/@r:embed` före `r:link` (länken är ofta en död extern `Target="NULL"`). Länkade filer spelas om de
  finns som sökväg eller `file:`-adress (relativa sökvägar läses från presentationens mapp, omgång 5). `p14:trim/@st` och `@end` är millisekunder som klipps i början respektive slutet (`end` mot
  materialet: `end="113.45"` på en ca 0,3 s lång WAV). `p:cMediaNode`: `vol` (100000 = full), `mute`, `numSld`
  (antal bildbyten mediet överlever, standard 1), `showWhenStopped` (döljer formen när mediet inte spelas, omgång 5).
- **Ljud:** `media_audio::spawn` avkodar i en egen tråd med symphonia (`mp3`, `wav`, `pcm`, `isomp4`, `aac`) och skickar
  stereoblock i en begränsad kö (32 block). Sökning till startpunkten med `SeekMode::Accurate`, annars avkodning och
  kassering. `Mixer` omsamplar linjärt till enhetens takt och kanaler och räknar utmatade bildrutor per röst: det är
  ljudklockan. Strömmen byggs och hålls i en egen tråd (`AudioOut::open`, aldrig på gränssnittstråden); tillståndet
  är `Opening`/`Ready`/`Failed`. Utan enhet (behållaren, CI) loggas en rad och inga röster skapas.
- **Video:** `ffmpeg -nostdin -loglevel error -ss <från> -i <fil> -an -vf fps=25,scale=B:H:…,pad=… -pix_fmt rgba -f rawvideo -`
  (stdin och stderr på null, så inget rör fastnar). Inbäddade filer skrivs till en temporär fil
  (`kladd-media-<pid>-<n>.<ext>`). En läsartråd skickar bildrutor i en kö på sex; gränssnittet visar den senaste vars tid
  (`index/25`) har kommit. `Drop` dödar och avvaktar processen, släpper läsaren och raderar filen. ffmpeg söks i `PATH`
  samt `/opt/homebrew/bin`, `/usr/local/bin`, `/usr/bin`; på Windows `ffmpeg.exe` utan konsolfönster
  (`CREATE_NO_WINDOW`). Windows- och macOS-grenarna är inte kompilerade här. Bildrutans storlek är formens storlek i
  bildpunkter vid senaste klicket (annars 2 px per punkt), högst 1920.
- **Klocka och synk:** med en ljudröst som börjat är rösten klockan (videon väntar högst 1,5 s på att ljudet ska börja),
  annars väggklockan, som ankras i ljudklockan varje bildruta. Paus fryser klockan och pausar rösten; videoprocessen
  står då stilla av sig själv när röret fylls. `playFrom` startar om.
- **Gränssnitt i `presenter.rs`:** `ShowView::media` matas med `on_position(slide, step)` och `update()` varje bildruta,
  ritar via `paint` (videobild, kontroller, notis) i `paint_frame` när ingen övergång pågår, och klick går först till
  `click` (spela/paus eller tidslinjen) innan de går till nästa steg. Mediet stoppas vid bildbyte enligt `numSld`
  och när bildspelet slutar.
- **Reserv:** utan ffmpeg ritas bara stillbilden (`p:blipFill`) och en notis visas en gång per bildspel; videons
  ljud spelas ändå. Utan ljudenhet går videon på väggklockan.
- **Paket:** Linux bygger med `libasound2-dev` (ci.yml, perf.yml, release.yml för deb och AppImage), deb får
  `Suggests: ffmpeg` och `$auto` ger `libasound2`; AppImage lämnar libasound till värden (`--exclude-library`, oprövat
  här); flatpak får `--socket=pulseaudio`. Att ffmpeg går att nå i flatpak (t.ex. tillägget
  `org.freedesktop.Platform.ffmpeg-full`, som innehåller bibliotek men inte säkert programmet `ffmpeg`) är INTE
  undersökt; i flatpak visas därför stillbilden tills det är löst.
- **Vid sammanslagning med w-ptrig:** byt `media_model::MediaCmd`/`CmdKind`/`step_commands` mot uppspelningens
  `take_media()` (mata `MediaHub::apply(ctx, slide, cmd)` och ta bort `step_commands`-delen i `on_position`), och låt
  en utlösare som förbrukat ett klick gå före `MediaHub::click`.
- **Kvar:** ffmpeg i flatpak; spolning av video med ljud utan ffmpeg (lager, rotation, beskärning, `showWhenStopped` och relativa
  länkar gjordes i omgång 5, se nedan).

## Länkar, bildnummer och video i lager (omgång 5, w-pshow2)

- **`show_links.rs`** (rent): `of_slide(deck, i) -> SlideLinks`. Områden: formens egen länk (`p:cNvPr/a:hlinkClick|hlinkHover`, träff med
  `ShapeInfo::hit`, översta formen vinner) och textlänkar (`a:rPr/a:hlinkClick`). Glyfkörningarna känner inte till länkar, så
  formens körningar paras ihop med dem: körningstexten utan blanktecken letas upp i ordning bland glyfkörningarna vars mitt
  ligger i formen (`find::slide_text`, `find::hit_rects` ger rektanglarna per körning, exakta per tecken när glyferna går ett
  till ett). Punkttecken och fält som inte finns i XML-texten hoppas över. Textlänkar går före formlänkar. Bara toppnivåformer
  (och deras gruppbarns/tabellcellers text) får områden; en länk på ett gruppbarn själv gör det inte.
- **Åtgärder (`Action`):** `ppaction://hlinkshowjump?jump=` (`nextslide`, `previousslide`, `firstslide`, `lastslide`,
  `lastslideviewed`, `endshow`), `hlinksldjump` + relation av slag `slide` (mål via delnamn), annars en extern relation: bara
  `http:`, `https:` och `mailto:` (en presentation ska inte kunna starta filer), öppnas med `platform::open`. `hlinkfile`,
  `hlinkpres`, `program`, `macro` utförs inte.
- **`ShowView`:** `click_slide_in` kollar utlösare, media, sedan länk, sedan nästa steg. `hover_trigger` ger handen och utför
  `hlinkHover` en gång när pekaren kommer in (spärr tills pekaren rört sig, så att två bilder med knappar på samma plats inte
  studsar). En animerad form som inte syns (`media_opacity` = 0) går inte att klicka. `Playback::goto` hoppar med bildens
  övergång och animeringar, och `Show::goto` tar med en dold bild i ordningen; `Playback::last_viewed` minns föregående bild.
- **Bildnummer:** siffror samlas i `ShowView::digits` (högst 5, glöms efter 4 s, ritas nere till vänster); `Enter` hoppar till
  nummer 1..=antal (position i presentationen, inte `firstSlideNum`), `Backsteg` tar bort en siffra, annan navigering avbryter.
- **Video i lager:** videoformer får eget lager (`ShowView::layer_targets` lägger dem till de animerade målen, även i morph),
  så videobilden ritas i `draw_layer` ovanpå formens stillbild i formens ritordning och med dess animeringstillstånd,
  övergångens flyttning/klippning och morphens förflyttning (`draw_video`: formens rektangel vriden och speglad, beskuren
  som `Crop::Rect|Ellipse|RoundRect`, andra geometrier ritas som rektangel). `MediaHub::paint` ritar bara kontroller och notis
  nu. `showWhenStopped="0"`: `hidden_when_stopped` döljer hela lagret när mediet inte spelas (före start, efter slutet; paus
  räknas som spelande). Mediaformer i grupper får ingen videobild (som förut: `rect_pt` saknas).
- **Länkade mediefiler:** `media_model::resolve_file` (percent-avkodning, `file:`, Windows-snedstreck, relativt `base_dir`).
  `PptxTab::media_dir` sätts av `pptx_start_show` ur dokumentets sökväg.
- **Prov:** `show_links_tests.rs` (länkdäck byggt i provet; åtgärder, textlänkens träffyta, klick, senast visade, siffror +
  Enter), `media_model::tests`, `media_tests`. Ignorerade `skriv_provfil` (`KLADD_PLINK_OUT`, `KLADD_PMEDIA_OUT`) skriver
  provpresentationer att titta på för hand.
- **Kvar:** länkar på gruppbarn och i
  SmartArt; `hlinkfile`/`hlinkpres`; markering av länkar vid tangentbordsnavigering (Tab); `p:quickTimeFile` som video utan
  `rect_pt` i grupper; videoformer med andra geometrier än rektangel, rundad rektangel och ellips beskärs som rektangel.
- **Kvar:** videons lager ska följa formens animeringstillstånd (dold, tonad) och klippas under övergångar (nu ritas
  videon bara när ingen övergång pågår och ovanpå lagren); rotation och formens geometri (rundade hörn) för videon;
  `showWhenStopped`; länkar relativa mot presentationen; ffmpeg i flatpak; spolning av video med ljud utan ffmpeg.

## SmartArt: hierarkier och böjda kopplingar (omgång 5)

Organisationsscheman och andra hierarkier (`orgChart1`, `hierarchy2`, `hierarchy5`, `hierarchy6` i provsamlingarna,
alla utan ritdel) läggs nu ut av layoutmotorn i stället för att visas som punktlista, med linjer mellan rutorna.
Det finns inga PowerPoint-referenser för dem i materialet; reglerna nedan följer layoutdefinitionerna och
PowerPoints kända utseende (standardschemat, hängande lägsta nivå, assistenter).

- **`hierChild`** (`tree.rs`): barnen efter varandra längs `linDir` (`fromL` standard, `fromR`, `fromT`, `fromB`) med
  `sibSp` emellan (`secSibSp` lodrätt), justerade tvärs över efter `chAlign`.
- **`hierRoot`**: roten först, under den assistentraden (assistenterna två och två på var sin sida om den lodräta
  linjen, `sibSp` från linjen) och sedan barnens rad, `sp` emellan. `hierAlign`: `tCtrCh` (standard) centrerar
  roten över raden; `tL`/`tR` låter raden hänga under roten förskjuten `alignOff` av rotens bredd (`alignOff` är en
  bråkdel, inte millimeter); `lCtrCh`, `lT`, `lB`, `r…` lägger raden bredvid roten (vågräta hierarkier).
  `orgChart1` väljer själv: rotens barn som standardrad, föräldrar till löv (`maxDepth` ≤ 1, `hierBranch="init"`)
  med en hängande spalt.
- **Linjer** (`connect`): kopplingar med `dim="1D"` blir brutna linjer (`a:custGeom` utan fyllning, under
  formerna, med stilen ur färg- och stildefinitionen) från formen för övergångens förälder till barnets
  (`srcNode`/`dstNode` väljer en namngiven nod för samma punkt, t.ex. `rootConnector`). Av `begPts`/`endPts`
  används de två punkter som ligger närmast varandra; `bCtr` → `tCtr` ger knäet `bendDist` före målet
  (`bendPt="end"`), `midL`/`midR` ett lodrätt ben längs linjen och sedan in i sidan, vågrätt ut och in ett knä
  på mitten.
- **Text utan `presOf`:** äldre layouter (`orgChart1#2` i `O12Typical`) har textnoder utan `presOf`; de visar sin
  egen punkts text (förut föll diagrammet tillbaka till punktlistan eftersom ingen text syntes).
- **Rättelser i datamodellen:** `ptType="nonAsst"` är bara vanliga noder (övergångarna räknades förut, så varje
  barn fick tre rutor), och `precedSib` är i dokumentordning så att `st="-1"` ger närmaste föregående syskon
  (kopplingarna hamnade förut alla på första barnets övergång).
- **Böjda kopplingar** (`connRout="curve"` i `composite`, kugghjulens pilar): en cirkelbågspil
  (`circularArrow`, `leftCircularArrow` när `diam` är negativ) runt formen som källnoden hör till
  (`gear1srcNode` → `gear1`) med diametern `diam`, från källnodens till målnodens vinkel; tjockleken är
  kopplingens `h`. Bågarna räknas inte när helheten krymps för att få plats (de får sticka ut, som i PowerPoint).
  Andra böjda kopplingar (t.ex. `cycle8`:s pilar mellan hjälpnoder) ritas inte än. Alla kugghjul i
  referensmaterialet har en ritdel, så bågarna ändrar ingen bild där; bara jämförelsen mot ritdelarna.

- **Text i rutorna:** texten krymps också tills den ryms på bredden innanför insättningarna (ett ord som inte
  kan brytas, t.ex. "Watermelon", stack förut ut), och noder utan marginalvillkor (organisationsschemats rutor)
  får textrutans vanliga insättningar (7,2 pt vid sidorna, 3,6 pt upptill och nedtill, högst en tiondel av
  rutan). Gruppen med `op="equ"` på `primFontSz` får den minsta storleken som ryms i alla.
- **Assistenter:** `Mid-Left`/`Mid-Right` i `SmartArt_OrgChart1` är `type="asst"` i datamodellen och ritas därför
  vid sidan av linjen; i `SmartArt_OrgChart1_3D` är de vanliga noder och hänger från den vågräta linjen.

Av de 15 hierarkierna utan ritdel i provsamlingarna ritas nu alla som diagram (ingen faller tillbaka till
punktlistan). Det finns ingen PowerPoint-referens för dem, så utseendet är inte uppmätt.

**Jämförelse mot ritdelarna** (`oracle`, 57 diagram): `gear1` med tre kugghjul 0,44 → 0,82, med ett och två
0,03–0,25 → 0,09–0,49 (PowerPoints egna förskjutningar saknas), medel 0,638 → 0,662. Övriga layouter oförändrade.

**Prov:** `hierarki_med_roten_over_barnen_och_linjer` (rutor, avstånd, centrering och linjernas ändpunkter),
`bojd_koppling_blir_en_cirkelbagspil` (läge, storlek och vinklar), `langt_ord_krymps_inom_rutan_och_gruppen_far_samma_storlek`.


## Textformat och autoanpassning (omgång 5)

Moduler: `edit_format.rs` (modellens formatfunktioner), `edit_fit.rs` (autoanpassning), `edit_bar.rs` (formatraden,
`PptxTab::format_text`); tangenterna står i `text_keys` i `edit_view.rs`.

- **Formatfunktioner** på `TextModel` mellan två lägen (`edit_runs` delar körningarna vid gränserna som `toggle`
  gör): `set_size`/`step_size`, `set_color`, `set_align`, `set_bullet`. Utan markering gäller ordet vid markören;
  ett intervall som når styckets slut sätter formatet också på `a:endParaRPr` (som tomma stycken och nästa skrivna
  tecken ärver). `sz` skrivs i hundradels punkt; storlekssteget utgår från körningens ärvda storlek
  (`Carets::paras[..].runs`, utan autoanpassningens `fontScale`, annars skulle krympningen skrivas in i filen) och
  följer PowerPoints lista (8 … 96). Färgen byter ut alla fyllningar i `a:rPr` mot `a:solidFill` med `a:schemeClr`
  (temats `tx1`, `bg1`, `accent1` …) eller `a:srgbClr`, placerad efter `a:ln` och före effekter, markering,
  understrykningar, typsnitt och länkar (schemats ordning; prov i `edit_format.rs`). Justering sätter `algn` på
  varje stycke i intervallet (`l` skrivs alltid ut, eftersom layouter ofta centrerar). Punkter på: `marL`/`indent`,
  `a:buFont` + `a:buChar` före `a:tabLst`/`a:defRPr`; av: `a:buNone` med `marL="0" indent="0"`.
- **Formatraden** syns när formen är markerad eller man skriver i den och formen är en vanlig textform
  (`Kind::Shape`, inte `mc:AlternateContent`). Visat format kommer från `Carets::paras` (ärvt värde ur samma
  utläggning som ritar bilden); när bara formen är markerad cachas det per presentation och form. Storleksfältet
  lämnar tillbaka tangentbordsfokus till redigeringslagret efter `Enter`. `Ctrl+E` är bara redigeringsläget på/av
  när man inte skriver (annars centrerar det). `Ctrl+Skift+>`/`<` kommer som `Key::Period`/`Key::Comma` med Skift
  (US) respektive `Key::IntlBackslash` (nordiskt `<>`: `>` med Skift); `Ctrl+]`/`Ctrl+[` fungerar på alla
  layouter.
- **Autoanpassning** (`edit_fit::TextModel::autofit`, anropas bara av `commit_text`, alltså när texten ändras):
  `Carets::carets_fit(.., Some((skala, minskning)))` lägger ut texten med ett prövat steg och ger textens höjd mot
  rutans (`text_h`/`avail_h`). Stegen (`LADDER`): (100 %, 0), (100 %, 10 %), (100 %, 20 %), 92,5 %, 85 %, … 25 % med
  20 % minskning. Värdet på formen behålls om det ryms och inget mjukare steg ryms; ryms det inte väljs första
  steget som är kraftigare och ryms (annars det sista); ryms ett mjukare steg växer texten tillbaka (binärsökning,
  eftersom "ryms" är monotont). Normalfallet kostar ett–två utläggningar per tecken. `a:normAutofit` skapas på
  formens egen `a:bodyPr` (före `a:scene3d`/`a:sp3d`/`a:flatTx`/`a:extLst`) om den ärvdes; vid 100 % skrivs ett
  tomt `<a:normAutofit/>`. Vertikal text, flera spalter och `wrap="none"` hoppas över (`Carets::fit_ok`).
  `a:spAutoFit`: höjden blir textens höjd + övre och nedre insättning när texten inte ryms; krymper texten
  minskar höjden lika mycket som texten men aldrig under det som behövs; ankaret (`ctr`, `b`) flyttar `y` så att
  mitten respektive nederkanten står kvar (vridna former behåller överkanten). Allt skrivs i samma transaktion som
  texten (`set_text_fit`, ett ångra-steg).
- **Jämförelse mot PowerPoint** (`autoanpassning_mot_materialet`, ignorerat prov): av 357 former i materialet med
  lagrad `fontScale`/`lnSpcReduction` ger en omräkning från grunden exakt samma steg i 128 (36 %), ett mildare i
  115 och ett kraftigare i 114; det lagrade steget ryms i vår utläggning i 216 (60 %). Skillnaderna är lika många
  åt båda hållen, så det är inget systematiskt fel i stegen utan skillnader i utläggningen (typsnitt som saknas,
  radavstånd, att PowerPoint inte räknar om förrän man redigerar). Därför räknas värdet bara om vid textändring och
  behålls annars om det ryms.
- **Prov:** `edit_format.rs` (varje funktion, schemaordning), `edit_tests.rs`: `autoanpassning_*` (steg ryms/ryms
  inte, monotont, tillbaka till 100 %, behåll värde som ryms), `spautofit_*`, `textformat_tur_och_retur_*`
  (sparad fil går genom `validate`, öppnas igen och ritas med nya storlek, färg, justering och punkter);
  `redigera_alla` gör också ett textformatssteg med autoanpassning.
- **Tabellceller** (`edit_table.rs`): `geometry` räknar om rutnätet ur `a:tblGrid`, `a:tr/@h` och cellernas text
  (raden växer som i `tables.rs`, men utan tabellformatets textstil: bara presentationens grundstilar och cellens
  `a:lstStyle`, så markören kan stå någon punkt fel i en rubrikrad med fetstil ur formatet); `cell_at` ger cellen
  under en punkt, `next_cell` läsordningen, `TextModel::cell_carets` markörlägena (delar `carets_core` med
  formerna) och `set_cell_text` skriver `a:txBody` i `a:tc` (`write_cell_body`, skapas före `a:tcPr`). `TextState::cell`
  pekar ut cellen; `commit_text` väljer `set_cell_text` och hoppar över autoanpassningen. Dubbelklick, klick på en
  markerad tabell, `Enter` (cell 0,0) och klick i en annan cell börjar redigera; `Tab`/`Skift+Tab` går mellan celler
  (efter sista cellen läggs ingen rad till). Tabeller som är vridna, speglade, höger-till-vänster eller har lodrät
  celltext redigeras inte. Prov: `text_i_tabellcell_tur_och_retur`.
- **Flera former** (`Editor::more` utöver `sel`, `selection()`): Skift/Ctrl+klick växlar, dragruta (`band`) markerar
  det den rör, `Ctrl+A` allt. Dra en markerad form flyttar alla (`Drag::others`, ett steg); pilarna, `Delete`
  (bakifrån), `Ctrl+D` (bakifrån, dubbletterna markeras via nya id) och ordna (en form i taget med återslagning ur id,
  sammanslagna till ett ångra-steg) gäller alla. Storlek och vridning bara för en form (handtagen visas inte).
  Formatraden gäller alla markerade former med text och står kvar hela redigeringsläget. Prov:
  `flera_former_flyttas_dupliceras_och_tas_bort_i_ett_steg`.
- **Grupper** (`edit_group.rs`): ett barn adresseras med gruppens toppnivåläge och barnets `p:cNvPr/@id`
  (`TextState::child`). `find_child` ger barnets nod och föräldratransformen (`child_transform` är samma uträkning som
  `render::group`: `chOff`/`chExt` mot `off`/`ext`, också för undergrupper), som `TextModel::in_parent` ger
  `carets_fit`; `child_at` träffar översta formen under en punkt; `set_child_text` skriver `p:txBody` (och
  `a:normAutofit`) i barnet i XML:en (söks utan att gå in i `mc:AlternateContent`). Klick markerar gruppen som förut,
  dubbelklick går in i barnet och ett klick på ett annat barn byter. `spAutoFit` räknas inte om för grupper.
- **Ny tabellrad:** `Tab` i sista cellen (`is_last_cell`) anropar `edit_table::add_row`: en kopia av sista raden med
  `a:tcPr` och `a:endParaRPr` kvar, tom text, utan `a:extLst` (`a16:rowId`) och `rowSpan`/`vMerge`; formens höjd växer
  med radens `h`. Markören går till den nya radens första cell.
- **Tabellformatets textstil:** `tables::cell_style_list` (enda ändringen i `tables.rs`: en funktion på slutet) ger
  formatets textstil för en cell som nivålista; `edit_table` lägger den mellan cellens `a:lstStyle` och grundstilarna,
  som `draw_table`, både för radhöjderna och markören.
- **Autoanpassning efter storleksändring:** `refit_after_resize` (efter en handtagsdragning av en textform): ny
  autoanpassning ur den nya storleken (`spAutoFit`: exakt textens höjd, `f32::MAX` som tidigare höjd; `normAutofit`:
  stegen) skrivs med `set_fit_only` och samma sammanslagningsnyckel som storleksändringen, så ett ångra-steg.
- **Prov:** `text_i_form_i_grupp_med_skalning`, `ny_tabellrad_kopierar_sista_raden_tom`,
  `tabellformatets_fetstil_ger_markor_som_texten`, `autoanpassning_efter_storleksandring`.
- **Kvar:** `spAutoFit` i grupper; text i tabeller i grupper; teckensnitt, radavstånd, nivåspecifika punkttecken och
  numrerade listor i formatraden; format på markeringen som visas blandat (raden visar värdet i körningen vid
  markören); redigering och markering över flera tabellceller; autoanpassning efter storleksändring av flera former
  eller en grupp.

## Närmare PowerPoint på de sämsta bilderna (omgång 5, w-pfid)

Utgångsläge: `integ4/scores.csv`, medel 0,8848 över 1 124 bilder. De ~40 lägsta bilderna (och de sämsta
presentationernas medel) sågs sida vid sida med PowerPoints PDF och grupperades efter orsak.

**Orsaker, rättade**
- **`a:clrChange` saknades** (`covid-infographic-*`, 3 presentationer, dessutom `cppcon14-cheap-logging` och
  `-parallel-overview`, `owasp-top10-2010-es`, `msrc-eko19`). Teckningar med vit botten som PowerPoint gör genomskinlig
  täckte texten bakom sig. `apply_clr_change` i `render.rs` byter bildpunkter nära `clrFrom` (±24 per kanal, JPEG-brus)
  mot `clrTo` med dess alfa.
- **Formar utan platshållare använde mallens `otherStyle`.** PowerPoint använder presentationens `defaultTextStyle`
  för sådana former (`covid-infographic-*`: mallen säger 15,3 pt, PowerPoint ritar 18 pt). `TxKind::Free` i
  `inherit.rs` hoppar över mallens stil; tabellceller och `dt`/`ftr`/`sldNum` använder `otherStyle` som förut.
  Presentationsmedel: covid 0,64/0,73/0,79 → 0,95/0,96/0,97.
- **Bilder i temats fyllningsstilar** (`bgRef idx=1003` → `a:blipFill` i `a:bgFillStyleLst`) letades upp i bildens
  relationer i stället för temats (`Theme::rels`), så bakgrunden föll tillbaka på en ensfärgad yta
  (`cppcon16-iterator-haiku`, 0,798 → 0,875). `a:duotone` (ljushet → blandning mellan två färger) görs i
  `Builder::duotone`, både för fyllningar och för bilder.
- **`a:br` utan `sz`** ärver 18 pt och gjorde raden för hög i tabellceller med 9 pt text (`owasp-top10-2017-en` bild 23,
  0,58 → 0,91). En radbrytning som är större än radens text räknas inte; en lika stor räknas som förut (att hoppa över
  alla gjorde `cncf-overview-ja` sämre).

**Orsaker som inte går att rätta (typsnitt som saknas här)**
- Koreanska, japanska och hebreiska bilder i `owasp-top10-2017-*` (de lägsta presentationerna efter covid): PowerPoint
  ritade med Malgun Gothic/Meiryo/Arial, här finns bara WenQuanYi/IPA/Unifont. Ändrad radbrytning och glyfformer ger
  det låga värdet, inte layouten.
- `ms-copilot-workshop` bild 30 (Aptos), `cppcon14-parallel-overview` bild 10 (Segoe-lik brödtext), `cppcon20`/`cppcon19`
  (Verdana → DejaVu Sans är ~6 % bredare än typsnittet i PDF:en).

**Prövat och förkastat**
- Räkna om `normAutofit` vid ritning (nästa steg i PowerPoints stege när texten inte ryms med de sparade
  värdena): sämre i `cppcon15-stl-algorithms-mac` (0,815 → 0,811), `cppcon19-charconv` (0,849 → 0,809) och
  `cppcon20-stl-features` (0,857 → 0,814). PowerPoints PDF krymper ibland mer än filens värden, men inte i de fall där
  våra typsnitt är bredare. Orsaken är inte klarlagd; `cppcon20` bild 33 och `cppcon16-iterator-haiku` bild 45 visar
  fenomenet (PowerPoint ~92 % teckenstorlek, filen har bara `lnSpcReduction`).

**Andra passet (w-pfid)**
- **Temafyllningar via `fillRef`:** `Builder::paint` slår upp bilden i temats relationer för alla noder som ligger i
  temats `fillStyleLst`/`bgFillStyleLst` (pekarjämförelse), inte bara för bakgrunden. `lnRef`/`effectRef` har inga
  bildfyllningar och behövde inget.
- **`TxKind::Free` var för grov:** att hoppa över hela `otherStyle` gjorde sex bilder sämre (`ms-workshop-dlcv` 24/25 på
  grund av `defTabSz`, `msrc-win32k` 1/5/11/12). Nu gäller mallens `otherStyle` utom textfärgen (formens `fontRef` ska
  gå före, `msrc-win32k` bild 5 har vit text) och teckenstorleken när den avviker mer än 10 % från `defaultTextStyle`
  (`Master::other_free`). Tumregeln passar alla referensbilder men är inte en känd PowerPoint-regel: 15,3 mot 18 pt
  (covid) ignoreras, 17,65 mot 18 pt (win32k) gäller.
- **Punkt i centrerat/högerställt stycke** hänger nu lika långt före texten som i vänsterställt stycke, i stället för
  att stå kvar vid vänstermarginalen. Referensmaterialet har inga bilder med centrerad punktlista, så ändringen är
  prövad bara mot en minimal fixtur (`punkt_hanger_fore_centrerad_text`) och bygger på hur PowerPoint ritar sådana
  stycken enligt minnet, inte på en referensbild.
- **Fler av de lägsta bilderna** (`cppcon19-charconv` 8, `owasp-top10-2017-ru` 4, `cncf-overview-ja` 21): typsnittsskillnader.
  Brödtexten är ~1 % bredare här än i PowerPoints PDF (Verdana-ersättning), vilket ger en extra radbrytning mot
  rutans kant; ru: rubrikerna bryts annorlunda av samma skäl; ja: japanska typsnitt.

**Kvar**
- `a:clrChange` med annan färg än vitt har ingen egen provbild; toleransen är uppmätt bara på vitt.
- `owasp-top10-2017-he` bild 21 och 4 (0,35 respektive 0,41 för LibreOffice, Kladd 0,59/0,67): inte undersökta utöver typsnitten.

## Typsnitt, radavstånd och numrerade listor (omgång 6)

- `edit_format.rs`: `set_font` (byter `a:latin` på plats eller lägger det efter fyllning/effekter/understrykning och före
  `a:ea`/`a:cs`/`a:sym`/länkar; panose och teckenuppsättning hör till det gamla typsnittet och försvinner; `a:ea`/`a:cs`
  får samma namn bara om de redan finns, och ett temanamn `+mj-lt`/`+mn-lt` ger `+mj-ea`/`+mj-cs` resp. `+mn-…`),
  `set_line_spacing` (`a:lnSpc` som `a:pPr`:s första barn, `spcPct` i hundratusendelar) och `set_numbered`
  (`a:buFont +mj-lt` + `a:buAutoNum type="arabicPeriod"`, `marL` 342900 + 457200 per nivå, `indent` −342900; av = punkter av).
  Prov för schemaordningen finns för alla tre.
- Formatraden (`edit_bar.rs`): `ParaFmt` har nu `font`, `ln_spc` och `numbered` ur samma utläggning som ritar bilden.
  Typsnittsmenyn listar temats två typsnitt (namnen upplöses med `inherit::theme_font`) och `fonts::system_db()`s familjer
  (sorterade, lästa en gång per flik). Numrerad lista skiljs från punkt på om punkttexten börjar med en bokstav eller siffra.
- Kvar: radavstånd i punkter (`spcPts`) visas inte i menyn, avstånd före/efter, `buAutoNum` med andra scheman
  (romerska, bokstäver) och startnummer, sökruta i typsnittsmenyn.

## SmartArt: bildplatshållare (omgång 6)

Tomma bildplatshållare i SmartArt (`dgm:shape blipPhldr="1"`, t.ex. `vList4`, `pList1`, `vList3` i
mallarna i provsamlingarna) ritas som formen med PowerPoints bildsymbol i mitten (`emit.rs`, `picture_glyph`):
en grå ram med berg och sol, en kvadrat på 40 % av formens kortaste sida, som en egen form ovanpå
(`a:custGeom` med tre banor). Prov: `bildplatshallare_far_en_bildsymbol`. Text som får rutan att växa och
nivåetiketterna i `hierarchy5` hanns inte med (se *Kvar*).

## Autoanpassning och textfall (omgång 6, w-pfid2)

Ingen kodändring i ritmotorn; det här är det som undersöktes och förkastades, så att ingen behöver göra om det.

- **`prstTxWarp`/WordArt:** alla träffar i materialet är `textNoShape` (ingen förvridning) utom en `textPlain`
  (`psconf22-chasing-seconds`, också utan synlig effekt). Ingen verklig WordArt finns att jämföra mot. **`buBlip`**
  förekommer inte. **`fontAlgn`** är `base`/`auto`/`b`/`ctr`; det spelar bara roll med olika teckenstorlek på samma rad
  och är inte prövat.
- **Autoanpassningens gåta (`cppcon20-stl-features` 33, `cppcon16-iterator-haiku` 45):** PowerPoint ritar texten med ~92,5 %
  teckenstorlek fast filen bara har `lnSpcReduction="10000"`. Villkoret "ingen `fontScale`, men texten ryms inte med de
  sparade värdena" (steg ur PowerPoints stege, med vår egen utläggning som mått) prövades: bild 33 blev +0,03 men elva
  andra bilder i `cppcon19-charconv`/`cppcon20` blev 0,16–0,30 sämre (presentationsmedel −0,019/−0,020). Alla fem
  bilder i `cppcon20` har identisk `bodyPr` och vår text är för hög (322–369 mot 281 pt) i alla; PowerPoint krymper bara
  bild 33. Slutsats: PowerPoint räknar om med typsnittets verkliga mått (Verdana) när PDF:en görs, och våra mått med
  DejaVu Sans räcker inte för att avgöra när. Går inte att rätta utan Verdanas bredder.
- **`lnSpcReduction` på radavståndet:** att dra av bara en del (0,5 eller 0,75 av värdet) i stället för hela gjorde
  `cppcon15`/`cppcon19`/`cppcon20` 0,02–0,06 sämre; den nuvarande avdragsregeln (hela värdet av procenttalet) är rätt.
  `cppcon15-stl-algorithms-mac` bild 9 (110 % radavstånd, 77,5 %/20 %) har ändå ~6 % för tät text; orsaken är inte klarlagd.

## Föredragsvyn väljer skärm (omgång 7, w-pshow3)

- **Vad egui/winit ger:** `ViewportCommand::SetMonitor(n)` (och `ViewportBuilder::with_monitor`) sätter fönstret i kantlös helskärm på
  skärm nummer n i winits `available_monitors()`-ordning, men varken egui eller eframe ger skärmlistan eller numret på den skärm
  fönstret ligger på (`ViewportInfo` har bara `monitor_size` och `outer_rect`).
- **`show_screens.rs`:** skärmlistan läses i samma ordning som winits `available_monitors()`:
  - Linux/X11: RandR via `x11rb` (direkt beroende, ren Rust, bara `randr`): kretsarna från `get_screen_resources_current` med storlek
    och utgång, samma urval som winit (`x11/monitor.rs`).
  - Windows: `EnumDisplayMonitors(0, null, …)` + `GetMonitorInfoW` (`windows-sys`, funktionen `Win32_Graphics_Gdi` tillagd); winit
    (`windows/monitor.rs`) lägger monitorerna i uppräkningens ordning, och det gör vi också (`rcMonitor`, bildpunkter).
  - macOS: `CGDisplay::active_displays()` + `bounds()` (`core-graphics` 0.23, samma som winit; `macos/monitor.rs` använder samma
    lista i samma ordning). Enheten är punkter, inte bildpunkter (`units_per_point`).
  - Wayland utan XWayland: tom lista = som förut (inget *Byt skärm*, inget skärmval).
  `KLADD_SCREENS="x,y,b,h;x,y,b,h"` ersätter listan för prov. Valet är rent och provat (`audience`, `presenter`). Windows- och
  macOS-grenarna är kontrollerade med `cargo check --target x86_64-pc-windows-msvc`/`aarch64-apple-darwin` på en liten provkrate
  med modulen (hela kladd går inte att korskontrollera här: ring/cc-rs saknar `lib.exe` respektive Apple-verktyg), men inte körda.
- **Beteende:** vid start läses Kladd-fönstrets `outer_rect` (mitten) → `home`. Med föredragsvy går publiken till nästa skärm
  (`(home+1)%n`), utan föredragsvy stannar den (om inte *Visa*-menyns val `Prefs::audience_screen` är satt, som gäller alltid).
  `glue.rs::pptx_sync_fullscreen` skickar `SetMonitor(n)` i stället för `Fullscreen(true)` och återställer fönstrets läge när
  bildspelet slutar. Föredragsvyns fönster får `with_position` på sin skärm och flyttas med `OuterPosition` när *Byt skärm*
  (knappen i föredragsvyn eller `Alt+S`, `ShowView::swap_screens`) byter.
- **Prövat:** bara i Xvfb med en skärm (RandR-listan = 1; med `KLADD_SCREENS` visades menyn och föredragsvyns fönster flyttades
  mellan de två rektanglarna med `Alt+S`). Själva `SetMonitor` mellan verkliga skärmar är inte prövad här (Xvfb har bara en
  RandR-krets), och inte heller Windows/macOS (bara kompilerade).

## SmartArt: rutor som växer med texten (omgång 7)

Textnoder med regeln `rule type="h" val="INF"` (`vList2`, `list1`, `process1`/`process4`, rutorna i
organisationsscheman) växer med sin text i stället för att texten krymps, och den gemensamma storleken väljs så
att hela diagrammet ryms (`dgm/mod.rs`, `grow_and_shrink`):

1. För en storlek *f* (villkorens `primFontSz`/`secFontSz` med `val` gånger `Tree::font_k` = *f* / utgångsstorleken)
   läggs diagrammet ut utan krympning (`Tree::no_shrink`: varken `lin` eller helheten krymps). Höjder ur
   teckenstorleken (`h = 0,52 × primFontSz` i `vList2`) följer med.
2. Utskriften i växläge (`Emitter::grow_mode`) behåller storleken för de växande rutorna och sparar höjden texten
   behöver (Kladds textmotor, med insättningar, plus formens textrektangels marginal) i `needs`. Rutor vars höjd
   ska vara lika (`h` med `op="equ"`) får den största i gruppen.
3. Diagrammet läggs ut igen med de höjderna som lägsta höjd (`Tree::grow`) och ska rymmas i ramen.
4. Den största storleken i halva punkter (från utgångsstorleken ned till regelns minsta eller 5 pt) som ryms väljs
   med binärsökning. Ryms ingen (organisationsscheman, vars rutor inte beror på teckenstorleken) läggs diagrammet
   ut som förut.

Samtidigt, uppmätt mot PowerPoints ritdelar för `vList2` i msrc-identity:
- Text på nivå 1 och nedåt är 78 % av den primära storleken när `secFontSz` saknas (31 → 24, 22 → 17 pt).
- `lnSpAfParP`/`lnSpAfChP` ger avståndet efter stycken (standard 35 % och 15 %).
- En marginal ur en längd (`lMarg refType="w" fact="0.09"`) räknar längden i millimeter och marginalen i punkter
  (16,3 pt för en ruta på 513 pt, som i PowerPoints ritdel); en saknad sidomarginal hos en nod med andra
  marginaler blir 0,56 × storleken; punktindraget 0,77 × storleken.
- Avståndet efter det sista stycket räknas inte in i höjden (med det blev medlet sämre: 0,837 → 0,819).

**Jämförelse mot ritdelarna** (`oracle`): `vList2` 0,50/0,64/0,74 → 0,59/0,96/0,96, `list1` 0,40 → 0,62, medel
0,662 → 0,677; övriga layouter oförändrade. Prov: `rutor_vaxer_med_texten_och_storleken_krymps_tills_allt_ryms`.

## Textkrympning och typsnittsmått (omgång 7, w-pfid3)

Mätt med Microsofts Core Fonts (Verdana, Arial, Georgia, Trebuchet, Courier New, Comic Sans, Impact; Calibri, Segoe UI
och Aptos ingår inte) installerade tillfälligt i behållaren, aldrig i repot, och borttagna efteråt.

- **Typsnittens del av felet:** jämförelsen mot PowerPoint med typsnitten installerade ger totalmedel 0,8895 → 0,8988.
  `cppcon15-functional` 0,854 → 0,908, `cppcon19-charconv` 0,849 → 0,895, `cppcon20-stl-features` 0,857 → 0,902,
  `owasp-top10-2017-he` 0,712 → 0,725, covid-bilderna +0,003–0,005, övriga oförändrade. Det som återstår i dessa
  presentationer beror alltså inte på Verdana/Arial.
- **Krympregeln finns inte:** även med riktiga typsnitt gör varje villkor för att räkna om `normAutofit` vid ritning
  (ingen `fontScale` men texten ryms inte; med eller utan krav på `lnSpcReduction`) bilder 0,3–0,4 sämre
  (`cppcon20-stl-features` 19/41, `cppcon19-charconv` 20/51; presentationsmedel −0,02 till −0,04). Bild 41 överskrider
  rutan med 88 pt men ritas av PowerPoint utan krympning, medan bild 33 (överskott 20 pt) krymps; PDF-exporten räknar
  alltså inte om. Det sparade värdet gäller. Bild 33 förblir oförklarad (0,49).
- **Fynd:** `a:sym typeface="Wingdings"` på privata tecken (U+F020–F0FF) ignorerades; tecknet blev en tom ruta
  (cppcon20 bild 33, "→"; reserven var Unifont, som ritar en hex-ruta). Nu ritas sådana tecken, när ingen annan reserv än Unifont finns, i `a:sym`-typsnittet (Wingdings-pilen blir ➔ ur DejaVu Sans), smileyn 15 % smalare eftersom Wingdings-smileyn är mindre (`msrc-identity` 33: 0,953 → 0,963; med full storlek blev bilden sämre än rutan), pilen oskalad (`cppcon20-stl-features` 22 blev sämre med skalning).
- **Ersättare:** Verdana → DejaVu Sans har redan rätt bredd (mätt 71,54 mot 71,27 em per provtext, skalning 1,004;
  bold 0,998), så uppgiften om att DejaVu är ~6 % bredare stämmer inte. Arial/Courier New/Times/Calibri har
  metrikkompatibla ersättare, Trebuchet ≈ Liberation Sans (1,005). Nytt i `substitutes`: Georgia → Liberation
  Serif ×1,085 (fet ×1,204) och Comic Sans → Liberation Sans ×1,038 (fet ×1,011). Inget sådant typsnitt finns i
  referensmaterialet, så skalningen är mätt men inte prövad mot någon bild.

## Ny presentation och former att rita (omgång 8)

- **`new_deck.rs`:** `build(Variant) -> Vec<u8>` skriver en hel `.pptx` (zip i minnet) med eget tema (`Kladd`: färgschema ur
  tre paletter `Kladd`/`Skog`/`Skymning`, typsnitten Calibri Light/Calibri, egen `a:fmtScheme` med tre fyllningar, linjer,
  effekter och bakgrunder), en bildmall (rubrik, text, datum, sidfot, bildnummer, `p:txStyles` med nio nivåer), sju layouter
  (`title`, `obj`, `secHead`, `twoObj`, `twoTxTwoObj`, `titleOnly`, `blank`, med svenska namn), en första bild i
  Rubrikbild med tomma platshållare, anteckningsmall med eget tema (`theme2.xml`), `docProps`, `presProps`, `viewProps`,
  `tableStyles` (bara standardformatets id). Måtten är våra egna (inte Microsofts); ingen del är kopierad. Provet
  `ny_presentation_egen_inte_microsofts` kontrollerar temanamnet.
- **Flöde:** `glue.rs` (`pptx_open_new_dialog`, `pptx_new_dialog`, `pptx_install_new`, `pptx_request_new_from_file`,
  `pptx_new_from_file`), `Document::pptx_untitled` (ingen sökväg; *Spara* går till *Spara som*, `from_ext` är tom så
  innehållstypen byts till `.pptx` när en mall sparas) och två kommandon (`file.new_presentation`,
  `file.new_presentation_template`) plus en rad i startvyn. Fliken startar i redigeringsläget.
- **Former** (`edit_new.rs`): `insert_shape(txn, bild, ShapeKind, Xf)` skriver `p:sp` (ordningen `nvSpPr`, `spPr`, `style`,
  `txBody`) eller `p:cxnSp` för linjen (riktningen som `flipH`/`flipV`), med `p:style` ur temat (form: `lnRef` 2 med
  `shade`, `fillRef` 1, `effectRef` 0, `fontRef minor` i `lt1`; linje: `lnRef` 1, `fillRef` 0). Gränssnittet:
  `Editor::tool`/`new_drag`, `PptxTab::shape_tool` (dra en ruta, ett klick ger 144 × 86,4 pt, `Esc` avbryter), och i
  `edit_view.rs` bara en anropsgren plus `!tool_on &&` på musblocken. Textrutan använder `insert_textbox` och börjar skriva.
- **Prov** (`new_deck_tests.rs`): alla varianter går genom `validate`, öppnas, ritas; en ny bild per layout, text i rubriken,
  sparning och återöppning; python-pptx öppnar filen och LibreOffice konverterar den till PDF när de finns; alla formtyper
  ritas och får temats stil.
- **Kvar:** fler färgteman (och typsnittsval i dialogen), en bildmallsvy, fler grundformer (stjärna, hjärta, pilar åt
  andra håll) och dra-för-att-rita med `Skift` (proportionellt).

## Redigera diagramdata (omgång 8)

Dubbelklick på ett diagram i redigeringsläget öppnar *Diagramdata* (`edit_chart_ui.rs`): kategorier × serier,
seriernas namn, lägg till/ta bort kategorier och serier, diagrammets rubrik och axelrubrikerna. *OK* skriver allt
i ett ångringssteg; oförändrad tabell ger inget steg. Kroken i `edit_view.rs` är några rader: dubbelklicket (båda
grenarna), fönstret ritas i `edit_overlay`, tangenterna går inte till redigeringen medan fönstret är öppet, och
`set_deck` renderar om bilder vars diagramdel ändrats (diagrammet är en egen del, så bildens del är orörd; gäller
också ångra/gör om).

- **Diagramdelen** (`edit_chart.rs`, förlustfritt med `edit_xml.rs`): läsning ur seriernas `c:tx`, `c:cat`/
  `c:xVal` och `c:val`/`c:yVal` (cache eller literal; kategorierna ur första serien som har några, tal- och
  datumkategorier visas formaterade men behåller talet om texten inte ändras). Skrivning: cacharna skrivs om
  (`ptCount`, `formatCode` och cachens `extLst` kvar), `c:f` får nytt slut när antalet kategorier ändras (lodräta
  och vågräta områden), en ändrad kategori som inte är ett tal gör kategorierna till `strRef`/`strCache`. En ny
  serie är en kopia av sista seriens `c:ser` med nytt `idx`/`order`, utan `c:spPr`/`c:dPt`/trendlinjer/
  felstaplar/`extLst` (diagrammets stil ger färgen) och med `c:f` för namn och värden en kolumn (rad) längre bort
  per ny serie. Borttagna serier tas bort ur sin plott; serierna står i tabellens ordning per plott. Rubriker:
  `c:tx/c:rich` med första styckets `a:pPr` och körningens `a:rPr` kvar (rad = stycke); tom rubrik tar bort
  `c:title` (diagrammets: `autoTitleDeleted` = 1), en ny skapas med `overlay` 0 på rätt plats i schemat.
- **Arbetsboken** (`edit_chart_xlsx.rs`; `c:externalData` → relation `package` till `ppt/embeddings/*.xlsx`):
  cellerna som `c:f` pekar på skrivs i bladet med det namnet (namn och kategorier som delade strängar sist i
  `sharedStrings.xml`, eller `inlineStr` utan den delen; tal som `v`; tomma värden tar bort värdet men behåller
  cellens format `s`). Rader skapas i ordning och celler i kolumnordning, `spans` tas bort på ändrade rader,
  `dimension` växer. Tabeller (`xl/tables`) som cellerna ligger intill växer (`ref`, `autoFilter`, nya
  `tableColumn` med rubrikcellens text som namn) och kolumnnamnen följer ändrade rubrikceller (Excel kräver att de
  stämmer). En formel som skrivs över gör `xl/calcChain.xml` inaktuell: delen tas bort med relation och
  innehållstyp. Celler för borttagna serier/kategorier lämnas kvar (utanför diagrammets område), så att tabeller
  förblir giltiga. Övriga poster kopieras komprimerade som de är. Länkad arbetsbok (`TargetMode="External"`):
  bara cachen, och en notis.
- **Prov** (`edit_chart_tests.rs`, egen presentation och arbetsbok byggda i provet): referenserna, läsning, tur
  och retur med alla ändringar (validate, diagramdelen läses tillbaka, referenser, källans `extLst` och rubrikens
  formatering kvar, arbetsbokens celler/tabell/strängar, openpyxl om det finns, ritningen visar de nya
  kategorierna, ångra), formel som skrivs över (calcChain borta, ny rad i ordning, oförändrade poster byte för
  byte, openpyxl), länkad arbetsbok, rubrik bort och tillbaka. Det ignorerade `redigera_alla_diagram`
  (`KLADD_PPTX_SWEEP=mapp`, `KLADD_CHART_XLSX_OUT=mapp` sparar arbetsböckerna) ändrar ett värde och lägger till en
  kategori och en serie i varje diagram i materialet: 270 diagram (202 med inbäddad arbetsbok), alla giltiga,
  läses tillbaka med rätt antal och ritas; de 97 sparade arbetsböckerna öppnas alla av openpyxl.
- **Inte gjort:** flernivåkategorier (`multiLvlStrRef`) skrivs som en nivå; bubbelstorlekar (`c:bubbleSize`);
  byta diagramtyp; datum som kategorier skrivs som text om de ändras; nya serier i ett punktdiagram får samma
  x-värden som tabellens kategorier.

## Återställning och stora presentationer (omgång 8, w-precov)

- **Säkerhetskopia (`recovery.rs`, `recover.rs`):** `Recovery::sync` tar nu med presentationsflikar som är ändrade. Kopian är en
  fullständig `.pptx` (`Session::recovery_bytes` = `save::write_zip(base, pkg, touched)`, samma källbevarande skrivning som
  *Spara* men utan att röra sessionen) i `återställning/<pid>-<flik>.pptx` bredvid `…json` (`Snapshot::pptx`, texten tom). Den
  skrivs av skrivtråden via `write_atomic` (tmp + rename), `.pptx` före `.json`, så `.json` är det som visar att en kopia
  finns. Den skrivs bara när `Session::rev()` ändrats sedan sist. `find_orphans` är oförändrad (bara `.json`, halva
  `.tmp`-filer räknas inte). `Found::into_document` öppnar kopian (`Deck::open`), `PptxTab::mark_recovered` räknar den som
  ändrad (`Session::mark_dirty`) och dokumentets sökväg är originalets; Spara skriver dit. Ångra-historiken återställs inte.
  Kopian rensas som för text (sparad, stängd eller ren flik).
- **Stora presentationer (`big_tests.rs`, ignorerat):** `KLADD_PBIG=600 cargo test stora_presentationer -- --ignored --nocapture`
  bygger en syntetisk presentation (rubrik och sex punkter på varje bild, bild på var annan, tabell på var femte) och mäter
  öppning, första bild, miniatyrer, sökregister, PDF, en redigering, säkerhetskopian och `VmHWM`. Mått i debugbygge (inget
  `--release`), 4 kärnor delade med andra körningar, 600 bilder, före → efter: öppna 345 → 156 ms, redigering 270 → 51 ms,
  minnestopp 154 MB (oförändrat). Per bild kostar visningslistan ca 25–50 ms och rastreringen av en miniatyr ca 30–45 ms
  (debug), jämnt fördelat: ingen enskild flaskhals, så vinsterna kommer av att fördela bilderna på trådar (200 bilder, samma
  körning: sökregister 6,1 s med en tråd → 1,9 s med tre, miniatyrer 6,4 s med två trådar → 4,0 s med tre; PDF 28 → 22 s
  vid 600 bilder, eftersom krilla-skrivningen av sidorna är i följd och ca 40 % av tiden).
- **Gjort för stora presentationer:** `par.rs` (`workers()` = kärnor − 1, högst 6; `map` ger resultat i ordning);
  `Deck::from_package` tolkar bilderna parallellt och tar över en bild ur `reuse` när både bildens del och dess relationsdel
  är samma `Arc` (en redigering rör en eller två bilder); sökregistret byggs av `workers()` trådar; `max_jobs()` (miniatyrer)
  är `workers().max(2)`; `pdf::write` bygger visningslistorna parallellt i omgångar om `2 × workers()`.
- **Kvar:** PDF-skrivningen av sidorna är i följd (krilla); en redigering bygger fortfarande om bilderna som ändrats och
  klonar övriga (`Node::clone`); första bildens första rendering laddar typsnitt (ca 0,4 s i debug); avkodade bilder i
  cachen delas redan mellan ombyggnader.

## Redigera SmartArt-text (omgång 8)

`edit_smartart.rs`, med några rader krokar i `edit_view.rs` (`TextState::smart`, dubbelklick, `commit_text`,
markörlägena i `set_deck`, tangenterna i `text_keys`).

- **Hitta noden:** dubbelklick i redigeringsläget på en form i ett SmartArt-diagram (en toppnivåram). Formen tas ur
  ritdelen som ritas: PowerPoints sparade (`dsp:`), annars Kladds motors (`Deck::drawings` med `#kladd`). Träffprovet
  använder formens textruta (`dsp:txXfrm` med formens vridning) i ritdelens koordinater (`drawing_transform`). Noden
  är den enda punkt (`node`/`asst`) som en `presOf`-koppling till formens presentationspunkt (`modelId`) kommer
  från; i motorns ritdel står den i attributet `kladdPt` (bara i minnet, skrivs aldrig). Former som visar flera
  noder (t.ex. `vList5`:s underpunkter) redigeras inte.
- **Text:** samma textmodell, markör och formatrad som former. Modellen läses ur ritdelens `dsp:txBody` (det som
  ritas, med storlekarna), annars ur datamodellens `dgm:t` (markörlägena räknas då med storleken motorn ritar med).
  Skrivningen går till BÅDA: `dsp:sp/dsp:txBody` (hela modellen) och `dgm:pt/dgm:t` (bara texten, stycke för
  stycke, med nodens egna stycke- och körningsformat, så att datamodellen inte får ritdelens anpassade storlekar).
  Utan sparad ritdel skrivs datamodellen med hela modellen och motorn lägger ut diagrammet igen när presentationen
  byggs om (`Deck::from_package` → `lay_out_missing`).
- **Noder:** `Enter` sist i en nod ger ett syskon efter den (ny `dgm:pt` med nodens `dgm:t`-inställningar utan
  text, `parTrans`/`sibTrans`-punkter och en `parOf`-koppling; nya `modelId` som GUID; följande syskons `srcOrd` +1),
  `Tab` gör noden till sista barn till syskonet före, `Skift+Tab` flyttar den till syskon efter föräldern, och
  `Backsteg`/`Delete` i en tom nod utan barn tar bort den (punkten, övergångarna, kopplingen, dess
  presentationspunkter och deras kopplingar). Därefter **tas den sparade ritdelen bort**: `dsp:dataModelExt` i
  datamodellen, bladets `diagramDrawing`-relation och delen (om inget annat blad pekar på den). Kladds motor lägger ut
  diagrammet, och PowerPoint lägger ut det igen ur datamodellen när filen öppnas (det gör PowerPoint alltid när
  ritdelen saknas). Presentationspunkterna för de nya noderna saknas; PowerPoint skapar dem.
- **Prov** (`edit_smartart_tests.rs`): text i en nod med ritdel (datamodellen och ritdelen har samma text,
  formateringen behålls i båda, övriga delar orörda, `validate`, öppnas igen), ny nod (ritdelen, relationen och
  hänvisningen borta; den nya noden syns i rätt ordning efter omläggningen och går att skriva i), ned/upp/ta bort
  och tangenterna. Det ignorerade `smartart_alla` (`KLADD_PPTX_SWEEP`) redigerar en nod och lägger till en nod i
  varje diagram i materialet, sparar, validerar och öppnar igen: 54 diagram, inga fel.
- **Kvar:** (text i former med flera noder gjordes i omgång 9) presentationspunkter och
  egen skala (`custScaleX`/`custScaleY`) för nya noder; SmartArt i grupper.

## Slumpprov (omgång 8, w-pfuzz)

`src/pptx/fuzz_tests.rs`: en egen seedad mutator (xorshift, stabil Rust) som förstör korpusfiler på tre nivåer —
zip (ta bort och byta namn på poster, trunkera, byta byte), XML (ta bort/duplicera/byta element, ta bort attribut,
extrema och negativa tal, tomma texter, ogiltig UTF-8, okända namnrymder, upprepade öppningstaggar) och relationer
(mål på sig själv, på en annan del eller på en del som saknas). Varje fall körs i en egen tråd med `catch_unwind` och
40 s tidsgräns: öppna, rita/rastrera de första bilderna, sök, PDF, tidslinje och bildspelets tider, sedan redigering
(flytta med extrema mått, duplicera/ta bort form, text och format, tabellcell, textruta, anteckningar, duplicera/
flytta/dölj/ny/ta bort bild), spara, `validate` av den sparade filen (när originalet godkänns) och öppna igen.
Kör `KLADD_PPTX_FUZZ=<antal> KLADD_PPTX_FUZZ_SEED=<n> KLADD_PPTX_REFS=<mapp> [KLADD_PPTX_FUZZ_OUT=<mapp>]
cargo test slumpprov_av -- --ignored --nocapture` (helst under `ulimit -v` så att en minnesbomb avbryter i stället för
att fälla maskinen; loggraden `fall N seed S fil` skrivs före varje fall). `slumpprov_ett_fall` kör en fil och tar
tid på stegen. Minnet mäts som ökning av `VmHWM` per fall (störst sett: ~230 MB).

Resultat (≈3 000 fall, 522 korpusfiler under 3 MB): två klasser av paniker, båda aritmetiska overflow (bara i
debugbygge; i release hade de gett tysta felvärden): (1) `p:notesSz` med orimliga mått gav overflow när
anteckningsmallen skapades (`create_notes_master`), rättat vid roten genom att läsa in måtten med samma gränser som
`p:sldSz`; (2) `duplicate_shape` lade till 228 600 på en position nära `i64::MAX`, nu `saturating_add`. Ingen hängning,
ingen minnesbomb och ingen sparad fil som `validate` underkänner när originalet godkänns. En tidig "hängning" var
mutatorn själv (en tagg upprepad 400 gånger i `presentation.xml` gav 757 bilder, och redigering av så många bilder tar
~150 s i debugbygge); upprepningen är nu begränsad. Provets egen `validate` (`edit_tests.rs`) packar upp med `unwrap`
och paniker på trasig zip; det är ett fel i provhjälpen, inte i produkten, och fuzzprovet räknar trasig zip som
underkänd. Före/efter: seed 2 (400 fall) 1 klass → 0; seed 3/4 (500 vardera) 0 produktklasser; efter rättelserna seed
2/5/6 (500 vardera) 0 klasser.

### Slumpprov, andra passet: redigering av diagram, SmartArt, nya presentationer och säkerhetskopia

Provet (`fuzz_tests.rs`) kör nu också: diagramdata (värde, namn, kategori, ny/borttagen serie och kategori, rubriker,
orimliga tal, tomma tabeller) via `edit_chart::write` på förvrängda diagram, de inbäddade arbetsböckerna direkt
(`edit_chart_xlsx::edit` med orimliga celler, även `u32::MAX`, och blad som saknas), SmartArt-text och nodoperationer
(`edit_smartart`), nya presentationer (`new_deck::build`, alla varianter) och diagramfixturen som utgångsfiler, och
`recovery_bytes` efter redigeringarna (måste godkännas av `validate` när originalet gör det). Förvrängningarna går nu
också in i arbetsböckernas zip (blad, delade strängar, tabeller, beräkningskedja) och riktas hälften av gångerna mot
`charts/` och `diagrams/`. 89 av korpusfilerna har diagram eller SmartArt.

Resultat (1 500 fall före rättelsen, seed 11–13; 1 500 efter, seed 11/14/15): en klass, ett fall: en relationsfil med
ogiltig UTF-8 lästes av ritningen (mild tolk) men inte av redigeringens källbevarande tolk, så `copy_part` (duplicera
bild) kopierade ett diagram utan relationer och `r:id` pekade på ingenting. `Txn::raw_rels` faller nu tillbaka på den
milda tolken. Diagram-, arbetsboks-, SmartArt- och säkerhetskopieringsstegen gav inga paniker, hängningar eller ogiltiga
filer. Provets `validate` returnerar nu ett fel för en trasig zip-post i stället för att panika.

## Morph ord för ord och p14-övergångar (omgång 9)

**`byWord` och `byChar`** (`morph.rs`): för par av former (`pair`) vars texter skiljer sig delas texten i delar med
`anim_layers::split_units` (samma `ch`/`word` som `p:iterate`; `unit_scopes` väljer formerna, bara former och textrutor).
Delarnas texter tas ur glyfkörningarna (`unit_texts`, numrerade som `piece_layers` för hela formens text), jämförs som
tecken eller ord utan blanksteg efter, och paras med längsta gemensamma följd (`lcs`). Ett par av delar flyttas från sin
plats på den gamla bilden till sin på den nya (som formpar, samma alfa), övriga delar följer formen och tonas ut respektive
in, och formen utan texten (`LayerKind::Rest`) flyttas som ett vanligt par. Former som vrids, saknar delning (fler än 600 delar)
eller vars texter är lika flyttas som hela objekt. `Op::part` (`Part::Whole`/`Rest`/`Unit`) väljer lager.
Paren ritas nu intill varandra (`Plan::merged_order`: den gamla formen och den nya i samma lista) när paren ligger i samma
ordning på båda bilderna, så att en bakgrund som paras inte lägger sig över paren ovanför; annars ligger hela den gamla
bilden under hela den nya som förut. Ändpunkterna är exakta i båda fallen (provas, och för alla 65 morph-övergångar i
materialet med alla tre sätten).

**p14-övergångar** (`transition.rs`, 2D-approximationer som bitar med affina avbildningar): `Kind::Flip` (`flip`, `switch`:
bladet vänds runt en lodrät eller vågrät axel), `Cube` (`cube`, `box`, `prism`: två sidor av en kub som pressas ihop),
`Gallery` (`gallery`, `conveyor`, `ferris`: push med krympning), `Cells` (`honeycomb` sexhörningar, `glitter` romber, som växer
fram i slumpad ordning), `Shred` (remsor som glider upp och ned), `Flash` (genom vitt, `Layer::White`), `Vortex` (gamla bilden
snurrar och krymper), `Ripple` (cirkel som breder ut sig), `Fly` (`warp`, `flythrough`: gamla bilden flyger mot betraktaren)
och `reveal` som `Pull` (genom svart bara med `thruBlk`). `random` och okända `p14`-element är fortfarande en toning. Provet
`p14_övergångarna_börjar_med_gamla_bilden` kontrollerar att varje slag vid förloppet 0 visar gamla bilden på sin plats.
**Kvar:** perspektiv i kub, vändning och prisma; vortex som remsor; ringarnas ringform; riktningen för `shred`/`vortex`/`ripple`.

## EMF+ (omgång 9, w-pemf)

`emf/plus.rs` (uppspelning och ritning) och `emf/plus_obj.rs` (objekten) spelar upp GDI+-posterna i
`EMR_COMMENT` med signaturen `EMF+` (MS-EMFPLUS) genom samma `Player` som EMF/WMF: EMF+-ritning och GDI-ritning
hamnar i en visningslista i postordning och delar klippbokföringen (`Player::emit_*`, `set_clips`).

- **Val av väg** (`emf::render_inner`): har filen en `EmfPlusHeader` spelas den först med EMF+. Dubbel fil
  (`EmfPlusDual`): EMF+ används bara om något ritades och `Outcome::unsupported == 0`, annars den oförändrade
  EMF-uppspelningen. Fil med bara EMF+: EMF+ ritas alltid. Trasig EMF+ ger aldrig panik, bara reserv.
- **Dubbla filer:** EMF-posterna mellan EMF+-posterna är kopior av dem och hoppas över, utom de efter `GetDC` fram
  till nästa EMF+-post (där GDI ritar text m.m.; GDI-klippet sätts från EMF+-klippet i fönstrets början, därefter
  styr GDI själv). I Office-filerna i materialet ligger nästan all text och många banor i `GetDC`-fönster.
- **Objekt:** pensel (enfärgad, streck, struktur, linjär och banövertoning med matris, mjuka övergångar och
  förinställda färger), penna (bredd och enhet, ändar, hörn, streckstil och egna streck, penselns färg), bana
  (flyttal/16 bitar, längdkodade typer, Bézier, stäng), region (rektangel, bana, tom, oändlig, och/eller),
  typsnitt, strängformat, bild (rå 32/24/16/8 bitar, PNG/JPEG/GIF via `image`, metafil som spelas upp rekursivt med
  djupgräns 3). Objekt i flera bitar (`C`-flaggan, total storlek först i varje bit) sätts ihop.
- **Ritning:** FillRects, DrawRects, FillPolygon, DrawLines, Fill/DrawEllipse, FillPie, DrawPie, DrawArc,
  FillRegion (en bana), FillPath, DrawPath, Fill/DrawClosedCurve, DrawCurve (kardinal spline → Bézier), DrawBeziers,
  DrawImage, DrawImagePoints, DrawString (justering, radbrytning, understrykning), DrawDriverString (med
  `CmapLookup`), Clear.
- **Tillstånd:** Set/Reset/Multiply/Translate/Scale/RotateWorldTransform (före eller efter), SetPageTransform
  (enhet och skala; `LogicalDpi` ur huvudet), Save/Restore och Begin/EndContainer per stackindex, SetClipRect/Path/
  Region (ersätt, snitt, förening av två banor), ResetClip.
- **Mappning:** enhetens bildpunkter → samma `Mapping::Emf` som GDI (huvudets enhet och `rclFrame`). På de dubbla
  filerna i materialet ligger EMF+ och EMF-reservens begränsningsrutor inom 1–2 bildpunkter från varandra.
- **Räknas som ofullständigt** (`unsupported`, ger EMF-reserv i dubbla filer): okänd posttyp, trasigt eller saknat
  objekt, relativa punkter, region xor/exkludera/komplement (approximeras), `DrawDriverString` med glyfnummer.
  Ignoreras utan följder: kantutjämning, textläge, interpolation, sammansättningsläge, bildattribut, effekter.
- **Material:** 30 av PowerPoint-filerna i nedladdningsmaterialet har EMF+ (26 olika), alla dubbla; inga
  "bara EMF+". Proven med bara EMF+ bygger därför på handbyggda fixturer (`emf/plus_tests.rs`: poster → förväntade
  element, dubbla filer med och utan `GetDC`, reserv vid okänd post, trasiga och avkortade poster).
- **Kvar:** streckade penslar som riktiga mönster (idag en blandfärg), `OffsetClip`, förening/xor/exkludera av
  godtyckliga regioner (kräver polygonalgebra), ändpilar och sammansatta linjer, bildattribut (färgnycklar, gamma),
  effekter, vågrät/lodrät text i `StringFormat`, `StrokeFillPath`/Terminal Services-poster.

## Duplicera diagram, WordArt-förvrängning och 3D-text (omgång 9)

- **Duplicera diagram** (`Ctrl+D`, `edit_chart::duplicate_chart_part`, krok i `edit_ops::duplicate_shape`): en
  `p:graphicFrame` med `c:chart` (även i `mc:AlternateContent`) kopieras med en egen diagramdel. Delen kopieras med
  `copy_part` (samma som när en bild dupliceras): relationerna till stil- och färgdelarna (`chartStyle`,
  `chartColorStyle`), den inbäddade arbetsboken (`package`), `themeOverride` och `userShapes` blir egna kopior
  med nya namn (`chart2.xml`, `style2.xml`, `Microsoft_Excel_Worksheet1.xlsx` …) och innehållstyper, bilder och
  externa länkar delas. Bilden får en ny relation och kopians `c:chart/@r:id` pekar på den. SmartArt och
  inbäddade objekt dupliceras fortfarande inte som enskilda former.
- **WordArt** (`warp.rs`, krok i `render.rs::text_body`): `a:bodyPr/a:prstTxWarp` med ECMA-376:s
  `presetTextWarpDefinitions.xml` (40 förvrängningar, oförändrad fil i `geom/` med Ecmas notis i
  `geom/NOTICE.md`; POI har ingen sådan fil). Banorna utvärderas med formernas formelmotor i textrutans storlek
  med `prstTxWarp/a:avLst`. Glyfernas konturer (`raster::glyph_path`) flyttas till textrutans koordinater,
  plattas ut (kurvor i 8 steg, långa linjer delade i 1/120 av textens storlek) och avbildas punkt för punkt:
  - två eller fler banor: textens omslutande rektangel fyller höljet (övre och nedre bana; fler banor stegvis
    uppifrån och ned);
  - en bana: textens överkant hänger från banan när rutans mitt ligger under den (`textArchUp`), annars är banan
    baslinjen (`textArchDown`); bokstäverna läggs ut längs banans längd och höjden längs normalen.
  Glyferna blir fyllda banor (fetstil, kontur, understrykningar förvrängs med), och glyfkörningen står kvar
  osynlig så att sökningen och PDF:ens textlager har texten. Mått mot PowerPoint saknas: ingen verklig WordArt
  finns i materialet (se omgång 6); typsnittsstorleken hålls för banor och sträcks för höljen, vilket kan skilja
  från PowerPoint för texter som inte fyller rutan.
- **3D-text:** `a:bodyPr/a:scene3d` + `a:sp3d` ger samma effekter som på former (`bevel::effects_for`): fasning
  framifrån, kontur och kameror med extrudering, ritade i ett lager över textens glyfer (även efter en
  förvrängning). PDF: fasningen som rasteröverlägg, kameror som rasterbild (som former).
- **Prov:** `warp.rs` (alla 40 förvrängningar ger en avbildning, `textPlain` är identiteten, `textInflate`
  pöser, `textArchUp`/`textArchDown` hänger/står, utplattning och avbildning av banor, en egen presentation
  med åtta förvrängningar och två 3D-texter genom hela ritvägen till raster och PDF, bågtextens bokstäver
  följer bågen), `edit_chart_tests.rs` (duplicerat diagram: egna delar för diagram, stil, färger och
  arbetsbok, `validate`, kopians data ändras utan att originalet eller dess arbetsbok ändras).
- **Resultat:** jämförelseprovet mot `integ9` (1 124 bilder): ingen bild sämre, två bättre —
  `psconf22-chasing-seconds` bild 14 0,8288 → 0,8340 och `msrc-eko19` bild 18 0,9540 → 0,9541; medel
  0,889520 → 0,889525. `redigera_alla` och `redigera_alla_diagram` är gröna.

## SmartArt med flera noder i en form och duplicera SmartArt (omgång 9)

`edit_smartart.rs`; krokarna i `edit_view.rs` är desamma som i omgång 8 (`commit_text` anropar nu `remap`,
`text_keys` anropar `key_target`). Duplicering: några rader i `edit_ops::duplicate_shape`.

- **Vilka noder en form visar:** i PowerPoints ritdel punkterna som en `presOf`-koppling till formens
  presentationspunkt kommer från, i `destOrd`-ordning. En form med en enda punkt som inte är
  presentationspunktens egen nod (`presAssocID`, t.ex. det enda barnet i `vList5`) räknas som en form med flera
  noder, så att formens nivå och punkt inte hamnar i datamodellen. Bara noder (och dokumentets punkt) räknas:
  övergångarnas punkter visas av kopplingar och pilar och redigeras inte. I motorns ritdel står punkterna i attributet
  `kladdPts` (`Tree::shown_points`: textnodens `presOf`-urval utan textfiltret; bara i minnet). Textnoder utan
  text och utan form (en ny, tom nod i en layout utan formgeometri) läggs nu ut som osynliga former sist i
  ritordningen, utan stil, så att de går att hitta och skriva i; utseendet ändras inte.
- **Stycken → noder:** `prepare` går igenom formens noder; en nod med text (som motorns `Model::text`) har lika
  många stycken som sin `dgm:t`, och texten måste vara densamma som formens stycken, annars redigeras formen inte
  (allt eller inget). Noder utan text visas inte (motorn, oftast PowerPoint) eller som ett tomt stycke (ibland
  PowerPoint); båda prövas. En ny, tom nod (efter `Enter`) får ett tomt stycke i modellen, med föregående styckes
  format, och i en form där alla noder saknar text går det som skrivs till den första. Under redigeringen bär `Target::paras` noden för varje stycke; `remap` uppdaterar den vid varje
  ändring: stycken med samma text före och efter det ändrade behåller sina noder, ändrade stycken får nodernas på
  samma plats, och nya stycken (`Enter` mitt i ett stycke, inklistrade rader) nodens där de skrevs. Ett
  sammanslaget stycke (`Backsteg` först i ett stycke) hör till den första noden; den andra blir tom.
- **Skrivning:** varje nods stycken skrivs till dess `dgm:t` som ren text med nodens egen formatering (stycke-
  och körningsformat ur nodens tidigare text, inte formens nivå och punkt; utan körningar, som i en ny nod,
  styckets `endParaRPr`, annars får texten motorns storlek); en nod utan stycken får ett tomt stycke. Hela modellen skrivs till ritdelens `dsp:txBody` som i omgång 8. Formatraden ändrar därför bara den
  sparade ritdelen i en sådan form (och inget när motorn ritar).
- **Tangenter** (`key_target`): `Enter` i slutet av nodens sista stycke ger ett syskon efter noden, `Tab`/
  `Skift+Tab` flyttar noden, `Backsteg`/`Delete` i en nod med ett enda, tomt stycke tar bort den. Efter ändringen
  hittas noden i motorns ritdel (`target_of`), i egen form eller i en form med flera noder. Dokumentets punkt har
  ingen förälder: tangenterna gör inget där. Kan motorn inte lägga ut det ändrade diagrammet
  (`lay_out_frame_with` med den ändrade datamodellen ger `None`) görs ändringen inte och Kladd säger det, eftersom
  diagrammet annars skulle försvinna när PowerPoints ritdel tas bort; texten går att ändra.
- **Duplicera** (`Ctrl+D`, `copy_parts`): `duplicate_shape` släpper igenom SmartArt-ramar och anropar
  `edit_smartart::copy_parts` för kopian. Datamodellen, layouten, snabbformatet och färgerna kopieras med
  `edit_ops::copy_part` (nya delnamn, delarnas egna relationer följer med) och får nya relationer från bladet med
  samma typer; kopians `dgm:relIds` pekar på dem. Den sparade ritdelen (`dsp:dataModelExt relId`) kopieras också
  och kopians `relId` pekar på den nya relationen. `modelId` gäller inom datamodellen och behålls.
  `smartart::drawing_part_of` tar inte längre bladets enda ritdel som reserv när bladet har flera diagram (efter en
  ny nod i kopian har bladet bara originalets ritdel kvar, och kopian ska läggas ut av motorn).
- **Prov** (`edit_smartart_tests.rs`): form med två noder och ritdel (text i rätt nod, `Enter` mitt i ett stycke,
  ingen nivå eller punkt i datamodellen, ritdel och datamodell med samma text), tom nod som tomt stycke och ett
  ensamt barn, form med tre noder ur motorn (`Enter`
  ger ett syskon som går att skriva i, `Backsteg` i den tomma noden, `Tab`), `remap` (ihopslagning, tömt stycke,
  inklistrade rader) och duplicering (egna delar och relationer, text i kopian, ny nod i kopian rör inte
  originalets ritdel). Det ignorerade `smartart_alla` redigerar en form med en nod och en med flera i varje
  diagram, lägger till en nod och skriver i den, och duplicerar varje SmartArt-ram; allt sparas, valideras och
  öppnas igen: 74 former (22 med flera noder, ingen hoppades över), 4 diagram där motorn inte kan lägga ut det
  ändrade diagrammet (inga nya noder), 60 duplicerade ramar, inga fel. Jämförelsen mot PowerPoint är oförändrad
  (de osynliga formerna ritar inget).
- **Kvar:** formatraden i former med flera noder (bara ritdelen); en sammanslagen nods tomma punkt tas inte bort;
  presentationspunkter och egen skala för nya noder; SmartArt i grupper.
