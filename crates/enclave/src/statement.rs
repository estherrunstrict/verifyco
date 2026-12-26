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
    /// Optional static document profile (`"credit4u"`, `"bank_debt_cert"`, `"exchange"`,
    /// `"certificate"`) without naming any specific financial institution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_profile: Option<&'static str>,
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
    let before_len = out.len();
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
    // Append UTF-8 text runs directly only when no PDF `(...)` / `<hex>` string literals were extracted
    // (e.g. plain XMP/XML metadata streams), avoiding duplicate raw `(...) Tj` operator text.
    if out.len() == before_len
        && let Ok(utf8) = std::str::from_utf8(slice)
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
    if !bytes.contains(&0x00)
        && let Ok(s) = std::str::from_utf8(bytes)
    {
        out.push_str(s);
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitScale {
    One,
    Thousand,
    TenThousand,
    Million,
}

impl UnitScale {
    fn to_manwon(self, raw: i64) -> i64 {
        match self {
            UnitScale::One => (raw + 5_000) / 10_000,
            UnitScale::Thousand => (raw + 5) / 10,
            UnitScale::TenThousand => raw,
            UnitScale::Million => raw.saturating_mul(100),
        }
    }

    fn min_standalone_raw(self) -> i64 {
        match self {
            // At least 100,000 won (10만 원) so row numbers / days / percentages are ignored.
            UnitScale::One => 100_000,
            // At least 100 천원 (10만 원) so row indices `1`, `2`, `3` or `3건` are ignored.
            UnitScale::Thousand => 100,
            UnitScale::TenThousand => 10,
            UnitScale::Million => 1,
        }
    }
}

fn detect_doc_unit_scale(text: &str, is_credit4u: bool) -> UnitScale {
    let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains("단위:천원") || compact.contains("(천원)") {
        UnitScale::Thousand
    } else if compact.contains("단위:백만원") || compact.contains("(백만원)") {
        UnitScale::Million
    } else if compact.contains("단위:만원") || compact.contains("(만원)") {
        UnitScale::TenThousand
    } else if compact.contains("단위:원") || compact.contains("(원)") {
        UnitScale::One
    } else if is_credit4u {
        UnitScale::Thousand
    } else {
        UnitScale::One
    }
}

fn is_date_or_code_token(tok: &str) -> bool {
    let t = tok.trim_matches(|c: char| matches!(c, '|' | '(' | ')' | '[' | ']' | ',' | ';'));
    if t.is_empty() {
        return true;
    }
    if t.contains('%')
        || t.ends_with('건')
        || t.ends_with('년')
        || t.ends_with('월')
        || t.ends_with('일')
    {
        return true;
    }
    // Dates like 2024.05.10, 2024-05-10, 2024/05/10 or account numbers with '-'
    if t.contains('-') || t.contains('/') || t.contains(':') {
        return true;
    }
    if t.contains('.') {
        return true;
    }
    // Unformatted 8-digit YYYYMMDD date (e.g. 20240510)
    if t.len() == 8
        && t.bytes().all(|b| b.is_ascii_digit())
        && (t.starts_with("19") || t.starts_with("20"))
    {
        return true;
    }
    false
}

/// Parses a single whitespace-delimited token inside a structured Credit4U / bank-debt table into
/// `Some(manwon)` (supporting both explicit Korean units and table-level `UnitScale`, plus `"0"`).
fn parse_table_money_token(tok: &str, scale: UnitScale, allow_zero: bool) -> Option<i64> {
    if is_date_or_code_token(tok) {
        return None;
    }
    let trimmed = tok.trim_matches(|c: char| matches!(c, '|' | '(' | ')' | '[' | ']' | ';'));
    if trimmed.is_empty() {
        return None;
    }
    if allow_zero && (trimmed == "0" || trimmed == "0원" || trimmed == "0천원") {
        return Some(0);
    }
    if let Some(rest) = trimmed.strip_suffix("천원") {
        let cleaned: String = rest.chars().filter(|&c| c != ',').collect();
        if let Ok(n) = cleaned.parse::<i64>()
            && (0..=500_000_000).contains(&n)
        {
            return Some((n + 5) / 10);
        }
    }
    if trimmed.contains('억') || trimmed.contains('만') || trimmed.ends_with('원') {
        return parse_line_amount_manwon(trimmed);
    }
    let has_comma = trimmed.contains(',');
    let cleaned: String = trimmed.chars().filter(|&c| c != ',').collect();
    if cleaned.is_empty() || cleaned.len() > 13 || !cleaned.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let raw = cleaned.parse::<i64>().ok()?;
    // Require comma formatting or >= min_standalone_raw so serial codes / row indices aren't read as money.
    if raw < scale.min_standalone_raw() {
        return None;
    }
    if !has_comma && matches!(scale, UnitScale::One) && raw < 1_000_000 {
        return None;
    }
    let man = scale.to_manwon(raw);
    (0..=50_000_000).contains(&man).then_some(man)
}

/// Extracts total remaining loan principal (in 만원) from a Korean Credit Information Services
/// (`한국신용정보원 크레딧포유 본인신용정보 열람서`) PDF/text or a commercial bank debt certificate
/// (`부채증명서` / `금융거래확인서`), handling both newline-per-row and PDF `Tj` space-separated
/// streams, `(단위: 천원)` / `(단위: 원)` scaling, and `[약정금액, 대출잔액]` column pairs.
fn extract_structured_loan_doc(text: &str) -> Option<(i64, &'static str)> {
    let is_credit4u = text.contains("한국신용정보원")
        || text.contains("크레딧포유")
        || text.contains("Credit4U")
        || text.contains("본인신용정보");
    let is_bank_debt_cert = !is_credit4u
        && (text.contains("부채증명")
            || text.contains("금융거래확인서")
            || text.contains("대출잔액증명")
            || text.contains("채무잔액증명"));
    if !is_credit4u && !is_bank_debt_cert {
        return None;
    }
    let profile = if is_credit4u {
        "credit4u"
    } else {
        "bank_debt_cert"
    };
    let scale = detect_doc_unit_scale(text, is_credit4u);

    // Isolate the active loan table slice (`대출정보` / `대출내역` / `여신거래`) and stop before
    // guarantee, credit-card, or inquiry sections so non-loan limits are never summed.
    let start_idx = [
        "[대출정보]",
        "대출정보",
        "대출내역",
        "여신거래내역",
        "대출현황",
    ]
    .iter()
    .filter_map(|kw| text.find(kw))
    .min()
    .unwrap_or(0);
    let after_start = &text[start_idx..];
    let end_rel = [
        "채무보증",
        "보증정보",
        "카드정보",
        "신용카드",
        "조회정보",
        "신용조회",
        "공공정보",
    ]
    .iter()
    .filter_map(|kw| after_start.find(kw).filter(|&pos| pos > 12))
    .min()
    .unwrap_or(after_start.len());
    let loan_slice = &after_start[..end_rel];

    let saw_no_loans = [
        "내역이 없습니다",
        "내역이없습니다",
        "해당사항 없음",
        "해당사항없음",
        "조회된 내역이 없",
        "정보가 없습니다",
    ]
    .iter()
    .any(|kw| loan_slice.contains(kw));

    let raw_tokens: Vec<&str> = loan_slice
        .split(|c: char| c.is_whitespace() || c == '|')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();

    let mut explicit_total_man: Option<i64> = None;
    let mut row_balances_sum: i64 = 0;
    let mut saw_any_loan_figure = false;

    let resolve_run_balance = |run: &[i64]| -> Option<i64> {
        match run {
            [] => None,
            [only] => Some(*only),
            [.., prev, last] => {
                // Standard Credit4U & bank certificate column order: `[약정금액(한도), 대출잔액]`.
                if *prev > 0 && *last <= prev.saturating_mul(12) / 10 {
                    Some(*last)
                } else {
                    Some(prev.saturating_add(*last))
                }
            }
        }
    };

    let mut i = 0usize;
    while i < raw_tokens.len() {
        let tok = raw_tokens[i];
        let is_total_kw = matches!(
            tok,
            "합계" | "총계" | "소계" | "잔액합계" | "대출총액" | "총대출잔액" | "채무합계"
        ) || (i + 1 < raw_tokens.len()
            && ((tok == "총" && raw_tokens[i + 1].contains("대출잔액"))
                || (tok.contains("대출잔액") && raw_tokens[i + 1].contains("합계"))
                || (tok.contains("채무잔액") && raw_tokens[i + 1].contains("합계"))));

        if is_total_kw {
            let mut look = i + 1;
            if look < raw_tokens.len()
                && (raw_tokens[look].contains("대출잔액") || raw_tokens[look].contains("합계"))
            {
                look += 1;
            }
            // Skip an optional count token like `3건` right after `합계`
            if look < raw_tokens.len() && raw_tokens[look].ends_with('건') {
                look += 1;
            }
            let mut total_run: Vec<i64> = Vec::new();
            while look < raw_tokens.len() && total_run.len() < 3 {
                if let Some(val) =
                    parse_table_money_token(raw_tokens[look], scale, !total_run.is_empty())
                {
                    total_run.push(val);
                    look += 1;
                } else if raw_tokens[look] == ":" || raw_tokens[look] == "-" {
                    look += 1;
                } else {
                    break;
                }
            }
            if let Some(bal) = resolve_run_balance(&total_run) {
                explicit_total_man = Some(explicit_total_man.map_or(bal, |prev| prev.max(bal)));
                saw_any_loan_figure = true;
                i = look;
                continue;
            }
        }

        if let Some(first_val) = parse_table_money_token(tok, scale, false) {
            let mut run = vec![first_val];
            let mut j = i + 1;
            while j < raw_tokens.len() && run.len() < 3 {
                // Allow `"0"` or `"-"` (`0` remaining balance on minus-account / repaid loan) right after contracted amount
                if raw_tokens[j] == "-" {
                    run.push(0);
                    j += 1;
                    break;
                } else if let Some(next_val) = parse_table_money_token(raw_tokens[j], scale, true) {
                    run.push(next_val);
                    j += 1;
                } else {
                    break;
                }
            }
            if let Some(bal) = resolve_run_balance(&run) {
                row_balances_sum = row_balances_sum.saturating_add(bal);
                saw_any_loan_figure = true;
            }
            i = j;
            continue;
        }
        i += 1;
    }

    if let Some(total) = explicit_total_man {
        return Some((total, profile));
    }
    if saw_any_loan_figure {
        return Some((row_balances_sum, profile));
    }
    if saw_no_loans {
        return Some((0, profile));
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
    if let Some((structured_debt_manwon, profile)) = extract_structured_loan_doc(text) {
        return Ok(StatementSummary {
            kind,
            financial_manwon: 0,
            crypto_manwon: 0,
            debt_manwon: structured_debt_manwon,
            net_manwon_hint: None,
            as_of_date,
            pdf_integrity_ok,
            doc_profile: Some(profile),
        });
    }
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

    let doc_profile = if is_crypto_doc {
        Some("exchange")
    } else if kind == StatementKind::PdfCertificate {
        Some("certificate")
    } else {
        None
    };

    Ok(StatementSummary {
        kind,
        financial_manwon,
        crypto_manwon: crypto_max,
        debt_manwon,
        net_manwon_hint: net_hint,
        as_of_date,
        pdf_integrity_ok,
        doc_profile,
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

    #[test]
    fn parses_credit4u_all_bank_loan_pdf_stream_and_bank_debt_certificate() {
        // 1. Single-line PDF `Tj` stream from Credit4U (`단위: 천원`):
        //    - KB mortgage: contracted 300,000천원, remaining balance 268,000천원 (26,800만)
        //    - Kakao credit loan: contracted 50,000천원, remaining balance 32,000천원 (3,200만)
        //    - Shinhan minus account: limit 30,000천원, remaining balance 0천원 (0만)
        //    - Followed by credit-card / guarantee section that must NOT be summed into debt!
        let credit4u_pdf = "%PDF-1.7\n1 0 obj << /CreationDate (D:20261226080000) /ModDate (D:20261226080000) >> endobj\n2 0 obj <<>> stream\n(한국신용정보원 본인신용정보 열람서) Tj (대출정보) Tj ((단위: 천원)) Tj (국민은행) Tj (주택담보대출) Tj (2023.08.14) Tj (2053.08.14) Tj (300,000) Tj (268,000) Tj (카카오뱅크) Tj (일반신용대출) Tj (2025.02.01) Tj (2027.02.01) Tj (50,000) Tj (32,000) Tj (신한은행) Tj (한도대출) Tj (2024.06.10) Tj (2027.06.10) Tj (30,000) Tj (0) Tj (신용카드) Tj (한도) Tj (20,000) Tj\nendstream\n%%EOF".as_bytes();
        let c4u = parse_statement_in_memory(Zeroizing::new(credit4u_pdf.to_vec())).unwrap();
        assert_eq!(c4u.kind, StatementKind::PdfCertificate);
        assert!(c4u.pdf_integrity_ok);
        assert_eq!(c4u.doc_profile, Some("credit4u"));
        assert_eq!(c4u.debt_manwon, 30_000);
        assert_eq!(c4u.financial_manwon, 0);

        // 2. Credit4U with bottom `합계` row (`380,000 | 300,000`) must not double-count rows + total
        let credit4u_with_total = "한국신용정보원 크레딧포유 본인신용정보 열람서\n2026-12-26\n[대출정보] (단위: 천원)\n우리은행 | 전세자금대출 | 2024.05.01 | 2026.05.01 | 200,000 | 180,000\n하나은행 | 신용대출 | 2025.01.15 | 2027.01.15 | 80,000 | 54,000\n합계 | 280,000 | 234,000";
        let c4u_tot =
            parse_statement_in_memory(Zeroizing::new(credit4u_with_total.as_bytes().to_vec()))
                .unwrap();
        assert_eq!(c4u_tot.doc_profile, Some("credit4u"));
        assert_eq!(c4u_tot.debt_manwon, 23_400);

        // 3. Zero-loan Credit4U report (`조회된 내역이 없습니다`) confirms debt_manwon == 0
        let credit4u_zero =
            "한국신용정보원 본인신용정보 열람서\n[대출정보] (단위: 천원)\n조회된 내역이 없습니다.";
        let c4u_zero =
            parse_statement_in_memory(Zeroizing::new(credit4u_zero.as_bytes().to_vec())).unwrap();
        assert_eq!(c4u_zero.doc_profile, Some("credit4u"));
        assert_eq!(c4u_zero.debt_manwon, 0);

        // 4. Commercial bank `금융거래확인서 (단위: 원)` with `[대출금액, 대출잔액]`
        let bank_cert = "%PDF-1.7\n1 0 obj << /CreationDate (D:20261226080000) >> endobj\n2 0 obj <<>> stream\n(금융거래확인서) Tj ((단위: 원)) Tj (대출내역) Tj (주택담보대출) Tj (2022-04-15) Tj (250,000,000) Tj (215,400,000) Tj (신용대출) Tj (2025-01-10) Tj (40,000,000) Tj (28,000,000) Tj\nendstream\n%%EOF".as_bytes();
        let bcert = parse_statement_in_memory(Zeroizing::new(bank_cert.to_vec())).unwrap();
        assert_eq!(bcert.doc_profile, Some("bank_debt_cert"));
        assert_eq!(bcert.debt_manwon, 24_340);
    }
}
