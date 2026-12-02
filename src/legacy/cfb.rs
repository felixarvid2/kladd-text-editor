//! Läser OLE2-behållare (Compound File Binary, [MS-CFB]): .doc, .wps från Works 3 och senare,
//! .ppt. Bara läsning, och hela filen ligger i minnet. Alla kedjor och index kontrolleras, så en
//! trasig eller fientlig fil ger `Err` i stället för panik eller oändlig slinga.

const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FREESECT: u32 = 0xFFFF_FFFF;
const NOSTREAM: u32 = 0xFFFF_FFFF;
/// Största ström vi läser (skydd mot påhittade storlekar).
const MAX_STREAM: u64 = 512 << 20;

/// En post i katalogen.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    /// 1 = lagring (katalog), 2 = ström, 5 = rot.
    pub kind: u8,
    pub left: u32,
    pub right: u32,
    pub child: u32,
    pub start: u32,
    pub size: u64,
}

/// En öppnad behållare.
pub struct Cfb<'a> {
    data: &'a [u8],
    sector: usize,
    mini_sector: usize,
    mini_cutoff: u64,
    fat: Vec<u32>,
    minifat: Vec<u32>,
    entries: Vec<Entry>,
    /// Rotpostens ström: mini-strömmarnas behållare.
    mini_stream: Vec<u8>,
}

fn u16_at(d: &[u8], o: usize) -> Option<u16> {
    d.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Är det här en OLE2-behållare?
pub fn is_cfb(data: &[u8]) -> bool {
    data.starts_with(&MAGIC)
}

impl<'a> Cfb<'a> {
    pub fn open(data: &'a [u8]) -> Result<Self, String> {
        if !is_cfb(data) || data.len() < 512 {
            return Err("inte en OLE2-fil".into());
        }
        let shift = u16_at(data, 30).ok_or("trasigt huvud")?;
        let sector = match shift {
            9 => 512,
            12 => 4096,
            _ => return Err("okänd sektorstorlek".into()),
        };
        let mini_shift = u16_at(data, 32).ok_or("trasigt huvud")?;
        if mini_shift != 6 {
            return Err("okänd ministorlek".into());
        }
        let n_fat = u32_at(data, 44).ok_or("trasigt huvud")? as usize;
        let dir_start = u32_at(data, 48).ok_or("trasigt huvud")?;
        let mini_cutoff = u64::from(u32_at(data, 56).ok_or("trasigt huvud")?);
        let minifat_start = u32_at(data, 60).ok_or("trasigt huvud")?;
        let n_minifat = u32_at(data, 64).ok_or("trasigt huvud")? as usize;
        let mut difat_next = u32_at(data, 68).ok_or("trasigt huvud")?;
        let n_difat = u32_at(data, 72).ok_or("trasigt huvud")? as usize;
        let total_sectors = data.len().saturating_sub(sector) / sector + 1;
        // Orimliga antal i huvudet (trasiga eller avkortade filer) begränsas till filens storlek.
        let (n_fat, n_minifat, n_difat) = (n_fat.min(total_sectors), n_minifat.min(total_sectors), n_difat.min(total_sectors));

        let mut cfb = Cfb { data, sector, mini_sector: 64, mini_cutoff, fat: Vec::new(), minifat: Vec::new(), entries: Vec::new(), mini_stream: Vec::new() };

        // DIFAT: 109 platser i huvudet, sedan en kedja av DIFAT-sektorer.
        let mut fat_sectors: Vec<u32> = (0..109).filter_map(|i| u32_at(data, 76 + i * 4)).filter(|&s| s != FREESECT && s != ENDOFCHAIN).collect();
        let per = sector / 4 - 1;
        let mut seen = 0usize;
        while difat_next != ENDOFCHAIN && difat_next != FREESECT && seen <= n_difat {
            let Some(s) = cfb.sector_slice(difat_next) else { break };
            for i in 0..per {
                let v = u32_at(s, i * 4).unwrap_or(FREESECT);
                if v != FREESECT && v != ENDOFCHAIN {
                    fat_sectors.push(v);
                }
            }
            difat_next = u32_at(s, per * 4).unwrap_or(ENDOFCHAIN);
            seen += 1;
        }
        fat_sectors.truncate(n_fat.max(1).min(fat_sectors.len()));
        for s in fat_sectors {
            // En FAT-sektor utanför filen (avkortad fil): kedjorna som pekar dit tar slut där.
            let Some(sl) = cfb.sector_slice(s) else { break };
            cfb.fat.extend(sl.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])));
        }

        // Katalogen.
        let dir = cfb.chain(dir_start, u64::MAX)?;
        for rec in dir.chunks_exact(128) {
            let name_len = (u16_at(rec, 64).unwrap_or(0) as usize).min(64);
            let units: Vec<u16> = rec[..name_len.saturating_sub(2)].chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
            let name = String::from_utf16_lossy(&units);
            let kind = rec[66];
            let size_lo = u64::from(u32_at(rec, 120).unwrap_or(0));
            let size_hi = u64::from(u32_at(rec, 124).unwrap_or(0));
            // Version 3 (512-byte-sektorer) ska ignorera de höga bitarna.
            let size = if sector == 512 { size_lo } else { size_lo | (size_hi << 32) };
            cfb.entries.push(Entry {
                name,
                kind,
                left: u32_at(rec, 68).unwrap_or(NOSTREAM),
                right: u32_at(rec, 72).unwrap_or(NOSTREAM),
                child: u32_at(rec, 76).unwrap_or(NOSTREAM),
                start: u32_at(rec, 116).unwrap_or(ENDOFCHAIN),
                size,
            });
        }
        let root = cfb.entries.first().cloned().ok_or("tom katalog")?;
        if root.kind != 5 {
            return Err("rotposten saknas".into());
        }

        // Mini-FAT och ministrömmen.
        if n_minifat > 0 && minifat_start != ENDOFCHAIN {
            let mf = cfb.chain(minifat_start, u64::MAX).unwrap_or_default();
            cfb.minifat = mf.chunks_exact(4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]])).collect();
        }
        if root.size > 0 && root.start != ENDOFCHAIN {
            cfb.mini_stream = cfb.chain(root.start, root.size).unwrap_or_default();
        }
        Ok(cfb)
    }

    fn sector_slice(&self, s: u32) -> Option<&'a [u8]> {
        let off = (s as usize).checked_add(1)?.checked_mul(self.sector)?;
        // Sista sektorn får vara kort (filer som inte fyllts ut).
        let end = (off + self.sector).min(self.data.len());
        if off >= end {
            return None;
        }
        self.data.get(off..end)
    }

    /// Följer en kedja i FAT och returnerar högst `limit` byte. En kedja som pekar utanför filen
    /// eller FAT (avkortade filer) eller går i slinga ger det som hann läsas, som i Word och
    /// LibreOffice; bara en kedja som inte ger något alls är ett fel.
    fn chain(&self, start: u32, limit: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut s = start;
        let mut steps = 0usize;
        let limit = limit.min(MAX_STREAM) as usize;
        while s != ENDOFCHAIN && out.len() < limit {
            if steps > self.fat.len() {
                break;
            }
            steps += 1;
            let Some(sl) = self.sector_slice(s) else { break };
            out.extend_from_slice(sl);
            match self.fat.get(s as usize) {
                Some(&next) if next != FREESECT => s = next,
                _ => break,
            }
        }
        if out.is_empty() && start != ENDOFCHAIN && limit > 0 {
            return Err("kedjan pekar utanför filen".into());
        }
        out.truncate(limit);
        Ok(out)
    }

    fn mini_chain(&self, start: u32, size: u64) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        let mut s = start;
        let mut steps = 0usize;
        let size = size.min(MAX_STREAM) as usize;
        while s != ENDOFCHAIN && out.len() < size {
            if steps > self.minifat.len() {
                break;
            }
            steps += 1;
            let off = (s as usize).checked_mul(self.mini_sector).ok_or("trasig miniström")?;
            let end = (off + self.mini_sector).min(self.mini_stream.len());
            let Some(sl) = self.mini_stream.get(off..end).filter(|sl| !sl.is_empty()) else { break };
            out.extend_from_slice(sl);
            match self.minifat.get(s as usize) {
                Some(&next) if next != FREESECT => s = next,
                _ => break,
            }
        }
        out.truncate(size);
        Ok(out)
    }

    /// Alla poster (för felsökning och för att känna igen format).
    #[cfg(test)]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Strömmens innehåll.
    pub fn read_entry(&self, e: &Entry) -> Result<Vec<u8>, String> {
        if e.kind != 2 {
            return Err("inte en ström".into());
        }
        if e.size < self.mini_cutoff { self.mini_chain(e.start, e.size) } else { self.chain(e.start, e.size) }
    }

    /// Barnen till en lagring (rot = 0), i katalogträdets ordning.
    pub fn children(&self, storage: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let Some(root) = self.entries.get(storage) else { return out };
        let mut stack = vec![root.child];
        while let Some(i) = stack.pop() {
            if i == NOSTREAM || out.len() > self.entries.len() {
                continue;
            }
            let Some(e) = self.entries.get(i as usize) else { continue };
            if out.contains(&(i as usize)) {
                continue;
            }
            out.push(i as usize);
            stack.push(e.left);
            stack.push(e.right);
        }
        out
    }

    /// Strömmen eller lagringen med sökvägen `path` ("WordDocument", "ObjectPool/_123/Ole").
    /// Namn jämförs utan hänsyn till skiftläge, som i formatet.
    pub fn find(&self, path: &str) -> Option<usize> {
        let mut cur = 0usize;
        let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
        for part in &parts {
            match self.children(cur).into_iter().find(|&i| self.entries[i].name.eq_ignore_ascii_case(part)) {
                Some(i) => cur = i,
                // Trasigt katalogträd: en ström i roten letas upp bland alla poster.
                None if parts.len() == 1 => return self.entries.iter().position(|e| e.kind == 2 && e.name.eq_ignore_ascii_case(part)),
                None => return None,
            }
        }
        Some(cur)
    }

    /// Läser en ström via sökväg.
    pub fn stream(&self, path: &str) -> Option<Vec<u8>> {
        let i = self.find(path)?;
        self.read_entry(&self.entries[i]).ok()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Bygger en minimal OLE2-fil (version 3) med de givna strömmarna i roten. Strömmar under
    /// 4096 byte hamnar i ministrömmen, som i riktiga filer.
    pub(crate) fn build(streams: &[(&str, &[u8])]) -> Vec<u8> {
        const S: usize = 512;
        let mut sectors: Vec<Vec<u8>> = Vec::new();
        let mut fat: Vec<u32> = Vec::new();
        let alloc = |data: &[u8], sectors: &mut Vec<Vec<u8>>, fat: &mut Vec<u32>| -> u32 {
            if data.is_empty() {
                return ENDOFCHAIN;
            }
            let first = sectors.len() as u32;
            let n = data.len().div_ceil(S);
            for (k, c) in data.chunks(S).enumerate() {
                let mut v = c.to_vec();
                v.resize(S, 0);
                sectors.push(v);
                fat.push(if k + 1 == n { ENDOFCHAIN } else { first + k as u32 + 1 });
            }
            first
        };
        // Ministrömmen och mini-FAT.
        let mut mini = Vec::new();
        let mut minifat: Vec<u32> = Vec::new();
        let mut starts = Vec::new();
        for (_, d) in streams {
            if d.len() < 4096 {
                let first = (mini.len() / 64) as u32;
                let n = d.len().div_ceil(64).max(1);
                for k in 0..n {
                    minifat.push(if k + 1 == n { ENDOFCHAIN } else { first + k as u32 + 1 });
                }
                let mut v = d.to_vec();
                v.resize(n * 64, 0);
                mini.extend(v);
                starts.push(first);
            } else {
                starts.push(u32::MAX);
            }
        }
        let mut big_starts = Vec::new();
        for (i, (_, d)) in streams.iter().enumerate() {
            big_starts.push(if starts[i] == u32::MAX { alloc(d, &mut sectors, &mut fat) } else { starts[i] });
        }
        let mini_start = alloc(&mini, &mut sectors, &mut fat);
        let mf_bytes: Vec<u8> = minifat.iter().flat_map(|v| v.to_le_bytes()).collect();
        let minifat_start = alloc(&mf_bytes, &mut sectors, &mut fat);
        // Katalogen: rot + strömmar som en högerkedja.
        let mut dir = Vec::new();
        let entry = |name: &str, kind: u8, child: u32, right: u32, start: u32, size: u32| {
            let mut r = vec![0u8; 128];
            let units: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            for (k, u) in units.iter().enumerate().take(32) {
                r[k * 2..k * 2 + 2].copy_from_slice(&u.to_le_bytes());
            }
            r[64..66].copy_from_slice(&((units.len() * 2) as u16).to_le_bytes());
            r[66] = kind;
            r[68..72].copy_from_slice(&NOSTREAM.to_le_bytes());
            r[72..76].copy_from_slice(&right.to_le_bytes());
            r[76..80].copy_from_slice(&child.to_le_bytes());
            r[116..120].copy_from_slice(&start.to_le_bytes());
            r[120..124].copy_from_slice(&size.to_le_bytes());
            r
        };
        dir.extend(entry("Root Entry", 5, if streams.is_empty() { NOSTREAM } else { 1 }, NOSTREAM, mini_start, mini.len() as u32));
        for (i, (name, d)) in streams.iter().enumerate() {
            let right = if i + 1 < streams.len() { i as u32 + 2 } else { NOSTREAM };
            dir.extend(entry(name, 2, NOSTREAM, right, big_starts[i], d.len() as u32));
        }
        let dir_start = alloc(&dir, &mut sectors, &mut fat);
        // FAT-sektorer (markeras med 0xFFFFFFFD).
        let n_fat = (fat.len() + 1).div_ceil(S / 4).max(1);
        let fat_first = sectors.len() as u32;
        for _ in 0..n_fat {
            fat.push(0xFFFF_FFFD);
        }
        let mut fat_bytes: Vec<u8> = fat.iter().flat_map(|v| v.to_le_bytes()).collect();
        fat_bytes.resize(n_fat * S, 0xFF);
        for c in fat_bytes.chunks(S) {
            sectors.push(c.to_vec());
        }
        let mut h = vec![0u8; S];
        h[..8].copy_from_slice(&MAGIC);
        h[24..26].copy_from_slice(&0x3Eu16.to_le_bytes());
        h[26..28].copy_from_slice(&3u16.to_le_bytes());
        h[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
        h[30..32].copy_from_slice(&9u16.to_le_bytes());
        h[32..34].copy_from_slice(&6u16.to_le_bytes());
        h[44..48].copy_from_slice(&(n_fat as u32).to_le_bytes());
        h[48..52].copy_from_slice(&dir_start.to_le_bytes());
        h[56..60].copy_from_slice(&4096u32.to_le_bytes());
        h[60..64].copy_from_slice(&minifat_start.to_le_bytes());
        h[64..68].copy_from_slice(&(if minifat.is_empty() { 0u32 } else { (mf_bytes.len().div_ceil(S)) as u32 }).to_le_bytes());
        h[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        for i in 0..109 {
            let v = if i < n_fat { fat_first + i as u32 } else { FREESECT };
            h[76 + i * 4..80 + i * 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut out = h;
        for s in sectors {
            out.extend(s);
        }
        out
    }

    #[test]
    fn laser_sma_och_stora_strommar() {
        let big: Vec<u8> = (0..10_000u32).map(|i| (i % 251) as u8).collect();
        let file = build(&[("WordDocument", &big), ("1Table", b"tabell"), ("CompObj", b"x")]);
        let c = Cfb::open(&file).unwrap();
        assert_eq!(c.stream("WordDocument").unwrap(), big);
        assert_eq!(c.stream("1table").unwrap(), b"tabell");
        assert_eq!(c.stream("CompObj").unwrap(), b"x");
        assert!(c.stream("0Table").is_none());
    }

    #[test]
    fn trasiga_filer_ger_fel_inte_panik() {
        let file = build(&[("WordDocument", &[7u8; 5000]), ("1Table", b"abc")]);
        // Slumpmässiga byte-ändringar och avkortningar: inget får panikera eller hänga.
        let mut seed = 0x1234_5678u32;
        for round in 0..3000 {
            let mut f = file.clone();
            for _ in 0..(round % 8 + 1) {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                let i = seed as usize % f.len();
                f[i] = (seed >> 8) as u8;
            }
            if round % 5 == 0 {
                f.truncate(seed as usize % f.len());
            }
            if let Ok(c) = Cfb::open(&f) {
                for e in c.entries().to_vec() {
                    let _ = c.read_entry(&e);
                }
                let _ = c.find("WordDocument");
            }
        }
    }
}
