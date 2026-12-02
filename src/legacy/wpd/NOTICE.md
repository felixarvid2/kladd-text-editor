# WordPerfect- och Works-läsarna: källor

Läsarna i `src/legacy/wpd.rs`, `src/legacy/wpd/` och `src/legacy/works.rs` är skrivna för Kladd. Ingen kod är
kopierad. Formatbeskrivningen kommer från att läsa källkoden till libwpd och libwps (Document Liberation
Project, `git.code.sf.net/p/libwpd/code` och `git.code.sf.net/p/libwps/code`, december 2026; MPL-2.0/LGPL-2.1+):
filhuvuden, kodernas längd och betydelse, prefixpaket, formatsidor (FDP) och Works 5–8:s index och taggade
egenskaper.

## Teckentabeller (`chars.rs`)

Vilket tecken som hör till vilken plats i WordPerfects teckenuppsättningar 1 (Multinational), 4 (typografiska
tecken), 8 (grekiska, bara alfabetet) och 10 (kyrilliska, bara ryska alfabetet), och byten 0x01–0x20 i
WordPerfect 6-text, följer libwpd:s tabeller (`src/lib/libwpd_internal.cpp`, där uppsättning 1 och 4 anges som
skrivna av Ariya Hidayat för KWord under LGPL, och `src/lib/WP6Parser.cpp`). Tabellerna är omskrivna i egen
form (teckensträngar), bara de uppsättningar som behövs för vanlig text är med, och platser utan en enkel
Unicode-motsvarighet är utelämnade. Corels egen dokumentation har inte använts.

Teckentabell 437 i `works.rs` är IBM:s välkända kodsida.
