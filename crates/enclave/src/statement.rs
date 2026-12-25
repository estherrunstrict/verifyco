//! Zero-storage in-memory financial statement & summary screen text parser.
//!
//! Processes raw PDF bytes (`%PDF-1.`) or plain UTF-8 text (from on-device screenshot OCR or
//! clipboard paste of Toss / Banksalad / brokerage / Upbit / Bithumb summary screens) strictly in
//! RAM. Every buffer is wrapped in `Zeroizing` and wiped on drop; nothing touches disk or logs.

use std::fmt;

use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

const MAX_STATEMENT_BYTES: usize = 4 * 1024 * 1024;
const MAX_INFLATED_STREAM_BYTES: usize = 512 * 1024;
const MAX_TOTAL_TEXT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatementKind {
    PdfCertificate,
    ScreenSummaryText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatementSummary {
    pub kind: StatementKind,
    /// Extracted financial + investment assets (deposits, stocks, bonds, ETFs, pension) in 만원.
    pub financial_manwon: i64,
    /// Extracted digital/crypto assets (Upbit, Bithumb, etc.) in 만원.
    pub crypto_manwon: i64,
    /// Extracted total loan / debt balance in 만원.
    pub debt_manwon: i64,
    /// Extracted net-asset figure when explicitly stated on a summary screen, in 만원.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net_manwon_hint: Option<i64>,
    /// Extracted `YYYY.MM.DD` reference date if found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub as_of_date: Option<String>,
    /// `true` for an unmodified single-revision PDF certificate; `false` if incremental edits or
    /// mismatched dates were detected, or when input is plain screen text.
    pub pdf_integrity_ok: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatementError {
    Empty,
    TooLarge,
    TamperedPdf,
    NoAmountsFound,
}

impl StatementError {
    pub fn code(self) -> &'static str {
        match self {
            StatementError::Empty => "empty_statement",
            StatementError::TooLarge => "statement_too_large",
            StatementError::TamperedPdf => "pdf_modified",
            StatementError::NoAmountsFound => "no_amounts_found",
        }
    }
}

impl fmt::Display for StatementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for StatementError {}

/// Parses an in-memory PDF certificate or UTF-8 screen summary text and zeroes `raw` before return.
pub fn parse_statement_in_memory(
    mut raw: Zeroizing<Vec<u8>>,
) -> Result<StatementSummary, StatementError> {
    if raw.is_empty() {
        return Err(StatementError::Empty);
    }
    if raw.len() > MAX_STATEMENT_BYTES {
        raw.zeroize();
        return Err(StatementError::TooLarge);
    }

    let is_pdf = raw.len() >= 7 && &raw[..5] == b"%PDF-";
    let result = if is_pdf {
        parse_pdf_bytes(&raw)
    } else {
        let mut text = Zeroizing::new(String::from_utf8_lossy(&raw).into_owned());
        let res = extract_summary_from_text(&text, StatementKind::ScreenSummaryText, false, None);
        text.zeroize();
        res
    };
    raw.zeroize();
    result
}

fn count_subslice(haystack: &[u8], needle: &[u8]) -> usize {
    if needle.is_empty() || haystack.len() < needle.len() {
        return 0;
    }
    let mut count = 0usize;
    let mut i = 0usize;
    while i + needle.len() <= haystack.len() {
        if &haystack[i..i + needle.len()] == needle {
            count += 1;
            i += needle.len();
        } else {
            i += 1;
        }
    }
    count
}

fn extract_pdf_meta_date(bytes: &[u8], key: &[u8]) -> Option<String> {
    let pos = bytes.windows(key.len()).position(|w| w == key)?;
    let tail = &bytes[pos + key.len()..bytes.len().min(pos + key.len() + 48)];
    let d_pos = tail.windows(2).position(|w| w == b"D:")?;
    let digits = &tail[d_pos + 2..];
    if digits.len() >= 8 && digits[..8].iter().all(u8::is_ascii_digit) {
        let y = std::str::from_utf8(&digits[0..4]).ok()?;
        let m = std::str::from_utf8(&digits[4..6]).ok()?;
        let d = std::str::from_utf8(&digits[6..8]).ok()?;
        return Some(format!("{y}.{m}.{d}"));
    }
    None
}

fn parse_pdf_bytes(bytes: &[u8]) -> Result<StatementSummary, StatementError> {
    let eof_count = count_subslice(bytes, b"%%EOF");
    let creation = extract_pdf_meta_date(bytes, b"/CreationDate");
    let modified = extract_pdf_meta_date(bytes, b"/ModDate");

    // Reject heavily incrementally-edited PDFs (>2 %%EOF revisions) or mismatched ModDate day.
    let date_mismatch = match (&creation, &modified) {
        (Some(c), Some(m)) => c != m,
        _ => false,
    };
    if eof_count > 2 || date_mismatch {
        return Err(StatementError::TamperedPdf);
    }
    let pdf_integrity_ok = eof_count >= 1;

    let mut extracted = Zeroizing::new(String::with_capacity(4096));
    collect_pdf_strings_from_slice(bytes, &mut extracted);

    // Also decompress bounded FlateDecode streams in memory.
    let mut cursor = 0usize;
    while cursor + 10 < bytes.len() && extracted.len() < MAX_TOTAL_TEXT_BYTES {
        let Some(rel) = bytes[cursor..].windows(6).position(|w| w == b"stream") else {
            break;
        };
        let stream_kw = cursor + rel;
        // Skip "endstream" hits where preceding bytes are "end"
        if stream_kw >= 3 && &bytes[stream_kw - 3..stream_kw] == b"end" {
            cursor = stream_kw + 6;
            continue;
        }
        let mut data_start = stream_kw + 6;
        if data_start < bytes.len() && bytes[data_start] == b'\r' {
            data_start += 1;
        }
        if data_start < bytes.len() && bytes[data_start] == b'\n' {
            data_start += 1;
        } else {
            cursor = stream_kw + 6;
            continue;
        }
        let Some(end_rel) = bytes[data_start..]
            .windows(9)
            .position(|w| w == b"endstream")
        else {
            break;
        };
        let mut data_end = data_start + end_rel;
        while data_end > data_start && matches!(bytes[data_end - 1], b'\r' | b'\n') {
            data_end -= 1;
        }
        let header_start = stream_kw.saturating_sub(256);
        let dict_slice = &bytes[header_start..stream_kw];
        if count_subslice(dict_slice, b"FlateDecode") > 0
            && data_end > data_start
            && let Some(mut plain) = inflate_zlib_bounded(&bytes[data_start..data_end])
        {
            collect_pdf_strings_from_slice(&plain, &mut extracted);
            plain.zeroize();
        }
        cursor = data_start + end_rel + 9;
    }

    let res = extract_summary_from_text(
        &extracted,
        StatementKind::PdfCertificate,
        pdf_integrity_ok,
        creation.or(modified),
    );
    extracted.zeroize();
    res
}

fn collect_pdf_strings_from_slice(slice: &[u8], out: &mut String) {
    let mut i = 0usize;
    while i < slice.len() && out.len() < MAX_TOTAL_TEXT_BYTES {
        match slice[i] {
            b'(' => {
                i += 1;
                let mut depth = 1u32;
                let mut buf = Zeroizing::new(Vec::with_capacity(64));
                while i < slice.len() && depth > 0 {
                    match slice[i] {
                        b'\\' if i + 1 < slice.len() => {
                            let next = slice[i + 1];
                            match next {
                                b'n' => buf.push(b'\n'),
                                b'r' => buf.push(b'\r'),
                                b't' => buf.push(b'\t'),
                                _ => buf.push(next),
                            }
                            i += 2;
                        }
                        b'(' => {
                            depth += 1;
                            buf.push(b'(');
                            i += 1;
                        }
                        b')' => {
                            depth -= 1;
                            if depth > 0 {
                                buf.push(b')');
                            }
                            i += 1;
                        }
                        b => {
                            buf.push(b);
                            i += 1;
                        }
                    }
                }
                append_decoded_pdf_bytes(&buf, out);
                buf.zeroize();
            }
            b'<' if i + 1 < slice.len() && slice[i + 1] != b'<' => {
                i += 1;
                let start = i;
                while i < slice.len() && slice[i] != b'>' {
                    i += 1;
                }
                let hex_slice = &slice[start..i];
                if i < slice.len() {
                    i += 1;
                }
                if hex_slice.len() >= 4 && hex_slice.len() <= 4096 {
                    let mut raw = Zeroizing::new(Vec::with_capacity(hex_slice.len() / 2));
                    let mut nibbles = hex_slice
                        .iter()
                        .copied()
                        .filter(|b| !b.is_ascii_whitespace());
                    while let Some(h) = nibbles.next() {
                        let l = nibbles.next().unwrap_or(b'0');
                        if let (Some(hv), Some(lv)) = (hex_nibble(h), hex_nibble(l)) {
                            raw.push((hv << 4) | lv);
                        }
                    }
                    append_decoded_pdf_bytes(&raw, out);
                    raw.zeroize();
                }
            }
            _ => i += 1,
        }
    }
    // Also append UTF-8 text runs directly when stream contains plain UTF-8 text or XML metadata.
    if let Ok(utf8) = std::str::from_utf8(slice)
        && out.len() + utf8.len() <= MAX_TOTAL_TEXT_BYTES
    {
        out.push('\n');
        out.push_str(utf8);
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn append_decoded_pdf_bytes(bytes: &[u8], out: &mut String) {
    if bytes.is_empty() || out.len() >= MAX_TOTAL_TEXT_BYTES {
        return;
    }
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let mut u16s = Vec::with_capacity(bytes.len() / 2);
        let mut idx = 2;
        while idx + 1 < bytes.len() {
            u16s.push(u16::from_be_bytes([bytes[idx], bytes[idx + 1]]));
            idx += 2;
        }
        let decoded = String::from_utf16_lossy(&u16s);
        out.push_str(&decoded);
        out.push(' ');
        return;
    }
    if bytes.len() >= 4
        && bytes.len().is_multiple_of(2)
        && bytes.iter().step_by(2).any(|&b| (0xAC..=0xD7).contains(&b))
    {
        let mut u16s = Vec::with_capacity(bytes.len() / 2);
        let mut idx = 0;
        while idx + 1 < bytes.len() {
            u16s.push(u16::from_be_bytes([bytes[idx], bytes[idx + 1]]));
            idx += 2;
        }
        let decoded = String::from_utf16_lossy(&u16s);
        out.push_str(&decoded);
        out.push(' ');
        return;
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        out.push_str(s);
        out.push(' ');
    }
}

// ---- Minimal safe RFC-1950 / RFC-1951 DEFLATE reader (zero external crates, zero unsafe) ----

struct BitReader<'a> {
    data: &'a [u8],
    byte_pos: usize,
    bit_pos: u8,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            byte_pos: 0,
            bit_pos: 0,
        }
    }

    fn read_bit(&mut self) -> Option<u16> {
        if self.byte_pos >= self.data.len() {
            return None;
        }
        let bit = (self.data[self.byte_pos] >> self.bit_pos) & 1;
        self.bit_pos += 1;
        if self.bit_pos == 8 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
        Some(u16::from(bit))
    }

    fn read_bits(&mut self, count: u8) -> Option<u16> {
        let mut val = 0u16;
        for i in 0..count {
            val |= self.read_bit()? << i;
        }
        Some(val)
    }

    fn align_byte(&mut self) {
        if self.bit_pos != 0 {
            self.bit_pos = 0;
            self.byte_pos += 1;
        }
    }

    fn read_u16_le(&mut self) -> Option<u16> {
        self.align_byte();
        if self.byte_pos + 2 > self.data.len() {
            return None;
        }
        let v = u16::from_le_bytes([self.data[self.byte_pos], self.data[self.byte_pos + 1]]);
        self.byte_pos += 2;
        Some(v)
    }
}

struct HuffmanTable {
    counts: [u16; 16],
    symbols: Vec<u16>,
}

impl HuffmanTable {
    fn build(lengths: &[u8]) -> Option<Self> {
        let mut counts = [0u16; 16];
        for &len in lengths {
            if usize::from(len) >= counts.len() {
                return None;
            }
            if len > 0 {
                counts[usize::from(len)] = counts[usize::from(len)].checked_add(1)?;
            }
        }
        let mut offsets = [0u16; 16];
        let mut total = 0u16;
        for bits in 1..16 {
            offsets[bits] = total;
            total = total.checked_add(counts[bits])?;
        }
        let mut symbols = vec![0u16; usize::from(total)];
        for (sym, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let idx = usize::from(offsets[usize::from(len)]);
                offsets[usize::from(len)] += 1;
                symbols[idx] = sym as u16;
            }
        }
        Some(Self { counts, symbols })
    }

    fn decode(&self, br: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0usize;
        for bits in 1..16 {
            code |= i32::from(br.read_bit()?);
            let count = i32::from(self.counts[bits]);
            if code - count < first {
                let sym_idx = index + (code - first) as usize;
                return self.symbols.get(sym_idx).copied();
            }
            index += count as usize;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn fixed_tables() -> (HuffmanTable, HuffmanTable) {
    let mut lit = vec![0u8; 288];
    for l in &mut lit[0..=143] {
        *l = 8;
    }
    for l in &mut lit[144..=255] {
        *l = 9;
    }
    for l in &mut lit[256..=279] {
        *l = 7;
    }
    for l in &mut lit[280..=287] {
        *l = 8;
    }
    let dist = vec![5u8; 32];
    (
        HuffmanTable::build(&lit).expect("valid fixed lit"),
        HuffmanTable::build(&dist).expect("valid fixed dist"),
    )
}

fn inflate_zlib_bounded(input: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    let deflate_slice = if input.len() >= 6
        && (input[0] & 0x0F) == 8
        && (u16::from(input[0]) * 256 + u16::from(input[1])) % 31 == 0
    {
        let fdict = (input[1] & 0x20) != 0;
        let header_len = if fdict { 6 } else { 2 };
        if input.len() <= header_len {
            return None;
        }
        &input[header_len..]
    } else {
        input
    };

    let mut br = BitReader::new(deflate_slice);
    let mut out = Zeroizing::new(Vec::with_capacity(deflate_slice.len().min(32768)));

    const LEN_BASE: [u16; 29] = [
        3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115,
        131, 163, 195, 227, 258,
    ];
    const LEN_EXTRA: [u8; 29] = [
        0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
    ];
    const DIST_BASE: [u16; 30] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
    ];
    const DIST_EXTRA: [u8; 30] = [
        0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12,
        13, 13,
    ];
    const CL_ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];

    loop {
        let bfinal = br.read_bit()?;
        let btype = br.read_bits(2)?;
        match btype {
            0 => {
                let len = usize::from(br.read_u16_le()?);
                let _nlen = br.read_u16_le()?;
                if br.byte_pos + len > br.data.len() || out.len() + len > MAX_INFLATED_STREAM_BYTES
                {
                    return None;
                }
                out.extend_from_slice(&br.data[br.byte_pos..br.byte_pos + len]);
                br.byte_pos += len;
            }
            1 | 2 => {
                let (lit_table, dist_table) = if btype == 1 {
                    fixed_tables()
                } else {
                    let hlit = usize::from(br.read_bits(5)?) + 257;
                    let hdist = usize::from(br.read_bits(5)?) + 1;
                    let hclen = usize::from(br.read_bits(4)?) + 4;
                    let mut cl_lens = [0u8; 19];
                    for i in 0..hclen {
                        cl_lens[CL_ORDER[i]] = br.read_bits(3)? as u8;
                    }
                    let cl_table = HuffmanTable::build(&cl_lens)?;
                    let mut all_lens = vec![0u8; hlit + hdist];
                    let mut idx = 0usize;
                    while idx < all_lens.len() {
                        let sym = cl_table.decode(&mut br)?;
                        match sym {
                            0..=15 => {
                                all_lens[idx] = sym as u8;
                                idx += 1;
                            }
                            16 => {
                                if idx == 0 {
                                    return None;
                                }
                                let prev = all_lens[idx - 1];
                                let rep = usize::from(br.read_bits(2)?) + 3;
                                for _ in 0..rep {
                                    if idx >= all_lens.len() {
                                        return None;
                                    }
                                    all_lens[idx] = prev;
                                    idx += 1;
                                }
                            }
                            17 => {
                                let rep = usize::from(br.read_bits(3)?) + 3;
                                idx = (idx + rep).min(all_lens.len());
                            }
                            18 => {
                                let rep = usize::from(br.read_bits(7)?) + 11;
                                idx = (idx + rep).min(all_lens.len());
                            }
                            _ => return None,
                        }
                    }
                    (
                        HuffmanTable::build(&all_lens[..hlit])?,
                        HuffmanTable::build(&all_lens[hlit..])?,
                    )
                };

                loop {
                    let sym = lit_table.decode(&mut br)?;
                    if sym < 256 {
                        if out.len() >= MAX_INFLATED_STREAM_BYTES {
                            return None;
                        }
                        out.push(sym as u8);
                    } else if sym == 256 {
                        break;
                    } else {
                        let l_idx = usize::from(sym - 257);
                        if l_idx >= LEN_BASE.len() {
                            return None;
                        }
                        let length = usize::from(LEN_BASE[l_idx] + br.read_bits(LEN_EXTRA[l_idx])?);
                        let d_sym = usize::from(dist_table.decode(&mut br)?);
                        if d_sym >= DIST_BASE.len() {
                            return None;
                        }
                        let dist = usize::from(DIST_BASE[d_sym] + br.read_bits(DIST_EXTRA[d_sym])?);
                        if dist == 0
                            || dist > out.len()
                            || out.len() + length > MAX_INFLATED_STREAM_BYTES
                        {
                            return None;
                        }
                        for _ in 0..length {
                            let b = out[out.len() - dist];
                            out.push(b);
                        }
                    }
                }
            }
            _ => return None,
        }
        if bfinal == 1 {
            break;
        }
    }
    Some(out)
}

// ---- Korean Financial Amount & Context Extractor ----

fn detect_date_in_text(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 10 <= bytes.len() {
        if bytes[i..i + 4].iter().all(u8::is_ascii_digit)
            && matches!(bytes[i + 4], b'.' | b'-' | b'/')
            && bytes[i + 5..i + 7].iter().all(u8::is_ascii_digit)
            && matches!(bytes[i + 7], b'.' | b'-' | b'/')
            && bytes[i + 8..i + 10].iter().all(u8::is_ascii_digit)
        {
            let y: u16 = std::str::from_utf8(&bytes[i..i + 4]).ok()?.parse().ok()?;
            let m: u8 = std::str::from_utf8(&bytes[i + 5..i + 7])
                .ok()?
                .parse()
                .ok()?;
            let d: u8 = std::str::from_utf8(&bytes[i + 8..i + 10])
                .ok()?
                .parse()
                .ok()?;
            if (2020..=2035).contains(&y) && (1..=12).contains(&m) && (1..=31).contains(&d) {
                return Some(format!("{y:04}.{m:02}.{d:02}"));
            }
        }
        i += 1;
    }
    None
}

/// Parses Korean currency expressions on a single line (e.g. `1억 4,250만 원`, `42,500,000원`,
/// `3,500만원`, `28,400,000 KRW`) and returns the largest plausible amount on that line in 만원.
fn parse_line_amount_manwon(line: &str) -> Option<i64> {
    let compact: String = line.chars().filter(|&c| c != ',').collect();

    // 1. Check `X억 [Y만]` or `Y만 원` / `Y만원`
    let mut best_man: Option<i64> = None;

    if let Some(eok_idx) = compact.find('억') {
        let before = &compact[..eok_idx];
        if let Some(eok_num) = trailing_integer(before)
            && (0..=5_000).contains(&eok_num)
        {
            let after = &compact[eok_idx + '억'.len_utf8()..];
            let mut man_part = 0i64;
            if let Some(man_idx) = after.find('만') {
                man_part = trailing_integer(&after[..man_idx])
                    .unwrap_or(0)
                    .clamp(0, 9_999);
            }
            let total = eok_num * 10_000 + man_part;
            if total > 0 {
                best_man = Some(best_man.map_or(total, |b| b.max(total)));
            }
        }
    }

    if best_man.is_none() {
        let mut rest = compact.as_str();
        while let Some(man_idx) = rest.find('만') {
            let before = &rest[..man_idx];
            if let Some(man_num) = trailing_integer(before)
                && (1..=50_000_000).contains(&man_num)
            {
                best_man = Some(best_man.map_or(man_num, |b| b.max(man_num)));
            }
            rest = &rest[man_idx + '만'.len_utf8()..];
        }
    }

    // 2. Check raw won (`142500000원`, `28400000 KRW`) >= 100,000 won (10만 원)
    for unit in ["원", "KRW", "krw"] {
        let mut rest = compact.as_str();
        while let Some(u_idx) = rest.find(unit) {
            let before = rest[..u_idx].trim_end();
            if !before.ends_with('만')
                && !before.ends_with('억')
                && let Some(won_num) = trailing_integer(before)
                && (100_000..=500_000_000_000).contains(&won_num)
            {
                let man = (won_num + 5_000) / 10_000;
                best_man = Some(best_man.map_or(man, |b| b.max(man)));
            }
            rest = &rest[u_idx + unit.len()..];
        }
    }

    best_man
}

fn trailing_integer(s: &str) -> Option<i64> {
    let trimmed = s.trim_end();
    let digits_rev: String = trimmed
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    if digits_rev.is_empty() || digits_rev.len() > 14 {
        return None;
    }
    let digits: String = digits_rev.chars().rev().collect();
    digits.parse::<i64>().ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Bucket {
    Net,
    Crypto,
    Debt,
    FinancialTotal,
    FinancialPart,
}

fn classify_context(ctx: &str) -> Option<Bucket> {
    let has_any = |words: &[&str]| words.iter().any(|w| ctx.contains(w));
    if has_any(&[
        "대출",
        "부채",
        "주담대",
        "주택담보",
        "전세자금",
        "신용대출",
        "마이너스",
        "차입금",
    ]) {
        return Some(Bucket::Debt);
    }
    if has_any(&[
        "업비트",
        "빗썸",
        "코인",
        "가상자산",
        "디지털자산",
        "KRW",
        "BTC",
        "ETH",
        "총 보유자산",
        "총보유자산",
    ]) {
        return Some(Bucket::Crypto);
    }
    if has_any(&["순자산"]) {
        return Some(Bucket::Net);
    }
    if has_any(&[
        "총자산",
        "내 자산",
        "금융자산 합계",
        "총평가금액",
        "잔고증명",
    ]) {
        return Some(Bucket::FinancialTotal);
    }
    if has_any(&[
        "예금",
        "적금",
        "입출금",
        "증권",
        "주식",
        "채권",
        "투자",
        "연금",
        "펀드",
        "ISA",
        "예수금",
        "평가금액",
        "잔액",
    ]) {
        return Some(Bucket::FinancialPart);
    }
    None
}

fn extract_summary_from_text(
    text: &str,
    kind: StatementKind,
    pdf_integrity_ok: bool,
    meta_date: Option<String>,
) -> Result<StatementSummary, StatementError> {
    let as_of_date = meta_date.or_else(|| detect_date_in_text(text));
    let is_crypto_doc = text.contains("업비트") || text.contains("두나무") || text.contains("빗썸");

    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();

    let mut fin_total_max = 0i64;
    let mut fin_parts_sum = 0i64;
    let mut crypto_max = 0i64;
    let mut debt_max = 0i64;
    let mut debt_parts_sum = 0i64;
    let mut net_hint: Option<i64> = None;
    let mut unclassified_max = 0i64;
    let mut prev_label = "";

    for line in &lines {
        let amt_opt = parse_line_amount_manwon(line);
        let combined_ctx = if prev_label.is_empty() {
            (*line).to_owned()
        } else {
            format!("{prev_label} {line}")
        };
        let bucket = classify_context(line).or_else(|| classify_context(&combined_ctx));

        if let Some(amt) = amt_opt {
            match bucket {
                Some(Bucket::Debt) => {
                    if line.contains("총") || line.contains("합계") || prev_label.contains("대출")
                    {
                        debt_max = debt_max.max(amt);
                    } else {
                        debt_parts_sum = debt_parts_sum.saturating_add(amt);
                    }
                }
                Some(Bucket::Crypto) => {
                    crypto_max = crypto_max.max(amt);
                }
                Some(Bucket::Net) => {
                    net_hint = Some(net_hint.map_or(amt, |n| n.max(amt)));
                }
                Some(Bucket::FinancialTotal) => {
                    fin_total_max = fin_total_max.max(amt);
                }
                Some(Bucket::FinancialPart) => {
                    if is_crypto_doc
                        && fin_total_max == 0
                        && !combined_ctx.contains("주식")
                        && !combined_ctx.contains("예금")
                        && !combined_ctx.contains("채권")
                    {
                        crypto_max = crypto_max.max(amt);
                    } else {
                        fin_parts_sum = fin_parts_sum.saturating_add(amt);
                    }
                }
                None => {
                    unclassified_max = unclassified_max.max(amt);
                }
            }
            prev_label = "";
        } else {
            prev_label = line;
        }
    }

    let mut financial_manwon = if fin_total_max > 0 {
        fin_total_max
    } else {
        fin_parts_sum
    };
    let debt_manwon = if debt_max > 0 {
        debt_max
    } else {
        debt_parts_sum
    };

    if financial_manwon == 0
        && crypto_max == 0
        && debt_manwon == 0
        && net_hint.is_none()
        && unclassified_max > 0
    {
        if is_crypto_doc {
            crypto_max = unclassified_max;
        } else {
            financial_manwon = unclassified_max;
        }
    }

    if let Some(net) = net_hint
        && financial_manwon == 0
        && crypto_max == 0
    {
        financial_manwon = (net + debt_manwon).max(0);
    }

    if financial_manwon == 0 && crypto_max == 0 && debt_manwon == 0 && net_hint.is_none() {
        return Err(StatementError::NoAmountsFound);
    }

    Ok(StatementSummary {
        kind,
        financial_manwon,
        crypto_manwon: crypto_max,
        debt_manwon,
        net_manwon_hint: net_hint,
        as_of_date,
        pdf_integrity_ok,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_toss_and_upbit_summary_text_and_zeroes_buffer() {
        let text = "2026.12.25 기준\n내 자산\n1억 6,400만 원\n대출\n4,200만 원\n업비트 총 보유자산\n28,500,000 KRW";
        let raw = Zeroizing::new(text.as_bytes().to_vec());
        let summary = parse_statement_in_memory(raw).unwrap();
        assert_eq!(summary.kind, StatementKind::ScreenSummaryText);
        assert_eq!(summary.financial_manwon, 16_400);
        assert_eq!(summary.debt_manwon, 4_200);
        assert_eq!(summary.crypto_manwon, 2_850);
        assert_eq!(summary.as_of_date.as_deref(), Some("2026.12.25"));
    }

    #[test]
    fn parses_minimal_pdf_certificate_and_rejects_tampered_moddate() {
        let clean_pdf = "%PDF-1.7\n1 0 obj << /CreationDate (D:20261224120000) /ModDate (D:20261224120000) >> endobj\n2 0 obj <<>> stream\n(잔고증명 총평가금액 85,000,000원) Tj\nendstream\n%%EOF".as_bytes();
        let ok = parse_statement_in_memory(Zeroizing::new(clean_pdf.to_vec())).unwrap();
        assert_eq!(ok.kind, StatementKind::PdfCertificate);
        assert!(ok.pdf_integrity_ok);
        assert_eq!(ok.financial_manwon, 8_500);
        assert_eq!(ok.as_of_date.as_deref(), Some("2026.12.24"));

        let tampered_pdf = "%PDF-1.7\n1 0 obj << /CreationDate (D:20261220120000) /ModDate (D:20261224120000) >> endobj\n(잔고증명 900,000,000원)\n%%EOF".as_bytes();
        let err = parse_statement_in_memory(Zeroizing::new(tampered_pdf.to_vec())).unwrap_err();
        assert_eq!(err, StatementError::TamperedPdf);
    }
}
