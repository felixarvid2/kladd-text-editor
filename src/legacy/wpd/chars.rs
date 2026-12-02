// SPDX-License-Identifier: MPL-2.0
// Tabellerna bygger på libwpd:s `libwpd_internal.cpp`, som libwpd ger ut under MPL-2.0 (eller LGPL-2.1+);
// Kladd använder dem under MPL-2.0, så den här filen (men inte resten av Kladd) omfattas av MPL-2.0.
// Källkoden finns i Kladds arkiv. Se `NOTICE.md` i samma katalog.
//! WordPerfects teckenuppsättningar → Unicode (bara de som behövs för vanlig text).
//!
//! WordPerfect lagrar tecken utanför ASCII som (teckenuppsättning, nummer). Tabellerna här är
//! skrivna för Kladd som teckensträngar; vilken plats som är vilket tecken följer WordPerfects
//! uppsättningar så som libwpd tolkar dem (se `src/legacy/wpd/NOTICE.md`). Uppsättningar och platser
//! som saknas här ger inget tecken (hellre tomt än fel tecken).

/// Uppsättning 1 (Multinational 1), plats 0–241. `\0` = ingen enkel motsvarighet.
const MULTINATIONAL: &str = concat!(
    // 0–23: fristående diakritiska tecken, ß
    "\u{300}\u{B7}\u{303}\u{302}\u{335}\u{338}\u{301}\u{308}",
    "\u{304}\u{313}\u{315}\u{2BC}\u{326}\u{315}\u{B0}\u{307}",
    "\u{30B}\u{327}\u{328}\u{30C}\u{337}\u{305}\u{306}ß",
    // 24–
    "ĸjÁáÂâÄäÀàÅåÆæÇçÉéÊêËëÈèÍíÎîÏïÌìÑñÓóÔôÖöÒòÚúÛûÜüÙùŸÿÃãĐđØøÕõÝýÐðÞþ",
    "ĂăĀāĄąĆćČčĈĉĊċĎďĚěĖėĒēĘęǴǵĞğǦǧĢģĜĝĠġĤĥĦħİiĪīĮįĨĩĲĳĴĵĶķĹĺĽľĻļĿŀŁłŃń",
    // 156 (’N) saknas
    "\0ŉŇňŅņŐőŌōŒœŔŕŘřŖŗŚśŠšŞşŜŝŤťŢţŦŧŬŭŰűŪūŲųŮůŨũŴŵŶŷŹźŽžŻżŊŋ",
    // 212–225: bokstäver med makron/grav som saknar eget tecken
    "\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
    // 226–241
    "ỲỳĎďƠơƯưĔĕĬĭIıŎŏ",
);

/// Uppsättning 4 (typografiska tecken), plats 0–78.
const TYPOGRAPHIC: &str = concat!(
    "●○■•*¶§¡¿«»£¥₧ƒªº½¼¢²ⁿ®©¤¾³‛’‘‟”“–—‹›○□†‡™℠℞●◦■▪□▫‒ﬀﬃﬄﬁﬂ…$₣₢₠₤‚„⅓⅔⅛⅜⅝⅞ⓂⓅ€℅℆‰№—¹",
);

/// Uppsättning 8 (grekiska), plats 0–51: alfabetet i par (versal, gemen).
const GREEK: &str = "ΑαΒβΒϐΓγΔδΕεΖζΗηΘθΙιΚκΛλΜμΝνΞξΟοΠπΡρΣσΣςΤτΥυΦφΧχΨψΩω";

/// Uppsättning 10 (kyrilliska), plats 0–65: ryska alfabetet i par (versal, gemen).
const CYRILLIC: &str = "АаБбВвГгДдЕеЁёЖжЗзИиЙйКкЛлМмНнОоПпРрСсТтУуФфХхЦцЧчШшЩщЪъЫыЬьЭэЮюЯя";

/// WordPerfect 6: byte 0x01–0x20 i texten är vanliga bokstäver med accent.
const WP6_LOW: &str = "åÅæÆäÄáàâãÃçÇëéÉèêíñÑøØõÕöÖüÜúùß";

fn nth(table: &str, i: u8) -> Option<char> {
    table.chars().nth(usize::from(i)).filter(|&c| c != '\0' && c != ' ')
}

/// Tecken `c` i uppsättning `set` (WordPerfect 6). `None` = okänt.
pub fn wp6(set: u8, c: u8) -> Option<char> {
    match set {
        0 => (0x20..0x7F).contains(&c).then_some(char::from(c)),
        1 => nth(MULTINATIONAL, c),
        4 => nth(TYPOGRAPHIC, c),
        8 => nth(GREEK, c),
        10 => nth(CYRILLIC, c),
        _ => None,
    }
}

/// Tecken `c` i uppsättning `set` (WordPerfect 5). Grekiska och kyrilliska är ordnade annorlunda
/// i 5.x och tas inte med.
pub fn wp5(set: u8, c: u8) -> Option<char> {
    match set {
        0 => (0x20..0x7F).contains(&c).then_some(char::from(c)),
        1 => nth(MULTINATIONAL, c),
        4 => nth(TYPOGRAPHIC, c),
        _ => None,
    }
}

/// WordPerfect 6: byte 0x01–0x20 i brödtexten.
pub fn wp6_low(b: u8) -> Option<char> {
    WP6_LOW.chars().nth(usize::from(b.checked_sub(1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabellerna_har_ratt_langd_och_stickprov() {
        assert_eq!(MULTINATIONAL.chars().count(), 242);
        assert_eq!(TYPOGRAPHIC.chars().count(), 79);
        assert_eq!(GREEK.chars().count(), 52);
        assert_eq!(CYRILLIC.chars().count(), 66);
        assert_eq!(WP6_LOW.chars().count(), 32);
        assert_eq!(wp6(1, 23), Some('ß'));
        assert_eq!(wp6(1, 26), Some('Á'));
        assert_eq!(wp6(1, 71), Some('ü'));
        assert_eq!(wp6(1, 156), None);
        assert_eq!(wp6(1, 157), Some('ŉ'));
        assert_eq!(wp6(1, 210), Some('Ŋ'));
        assert_eq!(wp6(1, 241), Some('ŏ'));
        assert_eq!(wp6(4, 3), Some('•'));
        assert_eq!(wp6(4, 28), Some('’'));
        assert_eq!(wp6(4, 33), Some('–'));
        assert_eq!(wp6(4, 72), Some('€'));
        assert_eq!(wp6(4, 70), Some('Ⓜ'));
        assert_eq!(wp6(4, 71), Some('Ⓟ'));
        assert_eq!(wp6(4, 78), Some('¹'));
        assert_eq!(wp6(4, 79), None);
        assert_eq!(wp6(8, 51), Some('ω'));
        assert_eq!(wp6(10, 65), Some('я'));
        assert_eq!(wp6_low(1), Some('å'));
        assert_eq!(wp6_low(0x20), Some('ß'));
        assert_eq!(wp6_low(0), None);
        assert_eq!(wp6(1, 250), None);
    }
}
