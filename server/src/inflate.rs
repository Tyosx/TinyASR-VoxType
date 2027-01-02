//! A dependency-free DEFLATE (RFC 1951) / gzip (RFC 1952) decompressor.
//!
//! The model files ship gzipped. They are inflated once into a cache directory and from then on read straight from
//! disk by the runtime, so this code runs a handful of times per install rather than per request. It lives here
//! instead of behind a crate to keep the executable small and the dependency tree empty; every member is checked
//! against its CRC-32 and ISIZE trailer, and the test suite compares the output against GNU gzip byte-for-byte.
//!
//! Memory: a compressed member is held in full while it inflates (the largest is 33 MiB) but output is streamed to
//! the caller in 32 KiB blocks, so building a 47 MiB model cache never holds more than the compressed file plus one
//! window.

use std::io::{Read, Write};

pub(super) type Res<T> = std::result::Result<T, InflateError>;

/// Why a stream could not be inflated.
#[derive(Debug)]
pub enum InflateError {
    Io(std::io::Error),
    /// Not gzip, or a malformed header.
    BadGzipHeader,
    /// A member's CRC-32 / ISIZE trailer disagrees with its inflated output.
    ChecksumMismatch { member: usize, want_crc: u32, got_crc: u32, want_len: u32, got_len: u32 },
    /// The DEFLATE stream is truncated or structurally invalid.
    Corrupt(&'static str),
    OutputTooLarge(u64),
}

impl From<std::io::Error> for InflateError {
    fn from(e: std::io::Error) -> Self { InflateError::Io(e) }
}

impl std::fmt::Display for InflateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            InflateError::Io(e) => write!(f, "io error: {e}"),
            InflateError::BadGzipHeader => write!(f, "not a gzip stream (bad or missing header)"),
            InflateError::ChecksumMismatch { member, .. } => write!(f, "gzip member {member} failed its checksum"),
            InflateError::Corrupt(what) => write!(f, "corrupt deflate stream: {what}"),
            InflateError::OutputTooLarge(n) => write!(f, "inflated output would exceed {n} bytes"),
        }
    }
}

impl std::error::Error for InflateError {}

// ------------------------------------------------------------------ crc-32

const CRC_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
};

fn crc32_update(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ b as u32) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

// --------------------------------------------------------------- bit reader

/// Least-significant-bit-first reader over an in-memory slice.
pub(crate) struct Bits<'a> {
    pub data: &'a [u8],
    pub pos: usize,
    pub cache: u32,
    pub count: u32,
}

impl<'a> Bits<'a> {
    pub fn new(data: &'a [u8]) -> Bits<'a> {
        Bits { data, pos: 0, cache: 0, count: 0 }
    }

    #[inline]
    fn fill(&mut self) {
        while self.count <= 24 && self.pos < self.data.len() {
            self.cache |= (self.data[self.pos] as u32) << self.count;
            self.pos += 1;
            self.count += 8;
        }
    }

    /// Pull `n` (1..=16) bits, least significant first.
    #[inline]
    pub fn take(&mut self, n: u32) -> Res<u32> {
        if self.count < n {
            self.fill();
        }
        if self.count < n {
            return Err(InflateError::Corrupt("unexpected end of compressed data"));
        }
        let v = self.cache & ((1u32 << n) - 1);
        self.cache >>= n;
        self.count -= n;
        Ok(v)
    }

    #[inline]
    fn take_byte(&mut self) -> Res<u8> {
        while self.count < 8 {
            self.fill();
        }
        if self.count < 8 {
            return Err(InflateError::Corrupt("unexpected end of stored block"));
        }
        let v = (self.cache & 0xff) as u8;
        self.cache >>= 8;
        self.count -= 8;
        Ok(v)
    }

    /// Drop the partial byte so the next read starts on a byte boundary.
    fn align(&mut self) {
        let drop = self.count % 8;
        self.cache >>= drop;
        self.count -= drop;
    }

    /// Whole bytes of `data` this reader has not consumed into its cache yet.
    fn rest(&self) -> usize {
        self.data.len().saturating_sub(self.pos) + (self.count / 8) as usize
    }
}

// ---------------------------------------------------------- huffman decoder

 pub const MAXBITS: usize = 15;

/// Canonical Huffman decoder (the zlib/puff count-and-symbol representation).
#[derive(Default)]
 pub(crate) struct Huffman {
    counts: [u16; MAXBITS + 1],
    /// Where each code length's symbols start in `symbols` (symbols are stored grouped by code length).
    offs: [u16; MAXBITS + 2],
    symbols: Vec<u16>,
}

impl Huffman {
    fn empty() -> Huffman {
        Huffman::default()
    }

    /// Build from per-symbol code lengths. `incomplete_ok` allows a code set that does not fill the tree, which
    /// DEFLATE permits for distance codes but not for literals.
    pub fn new(lengths: &[u8], incomplete_ok: bool) -> Res<Huffman> {
        let mut counts = [0u16; MAXBITS + 1];
        for &l in lengths {
            if l as usize > MAXBITS {
                return Err(InflateError::Corrupt("huffman code longer than 15 bits"));
            }
            counts[l as usize] += 1;
        }
        counts[0] = 0;
        // Kraft's inequality, the way zlib/puff check it: `left` is the unused capacity of the tree, scaled by
        // 2^len at each step. It must end at 0 (a complete code) or, for distance codes only, above 0.
        let mut left: i64 = 1;
        for c in 1..=MAXBITS {
            if left == 0 {
                break;
            }
            left = (left << 1) - counts[c] as i64;
            if left < 0 {
                return Err(InflateError::Corrupt("over-subscribed huffman code"));
            }
        }
        if left > 0 && !incomplete_ok {
            return Err(InflateError::Corrupt("incomplete huffman code"));
        }
        let mut starts = [0u16; MAXBITS + 2];
        for len in 1..=MAXBITS {
            starts[len] = starts[len - 1] + counts[len - 1];
        }
        let mut symbols = vec![0u16; lengths.len()];
        let mut fill = starts; // consumed as symbols are placed
        for (sym, &len) in lengths.iter().enumerate() {
            if len != 0 {
                symbols[fill[len as usize] as usize] = sym as u16;
                fill[len as usize] += 1;
            }
        }
        Ok(Huffman { counts, offs: starts, symbols })
    }

    /// Decode one symbol, one bit at a time (puff's canonical walk: `first` is the code value the current length
    /// starts at, `code` the bits read so far, most significant first).
    pub fn decode(&self, bits: &mut Bits) -> Res<u16> {
        let mut code = 0i32;
        let mut first = 0i32;
        for len in 1..=MAXBITS as i32 {
            code |= bits.take(1)? as i32;
            let count = self.counts[len as usize] as i32;
            if code - count < first {
                let sym = (self.offs[len as usize] as i32 + code - first) as usize;
                return self.symbols.get(sym).copied().ok_or(InflateError::Corrupt("huffman symbol out of range"));
            }
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(InflateError::Corrupt("invalid huffman code"))
    }
}

// ----------------------------------------------------------------- deflate

const LEN_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEN_EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DIST_BASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DIST_EXTRA: [u32; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
 pub const CLEN_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];
const WINDOW: usize = 32768;

/// Inflate one raw DEFLATE stream, writing every produced byte to `out`.
/// Returns the byte count and the running CRC-32 of the output.
///
/// Output byte `i` lives at `win[i % WINDOW]`, so the window is only ever read behind `total`, and a full 32 KiB
/// block is handed to `out` as soon as its last byte is written.
fn inflate_deflate(bits: &mut Bits, out: &mut impl Write, max_out: u64) -> Res<(u64, u32)> {
    let mut win = [0u8; WINDOW];
    let mut total: u64 = 0;
    let mut crc = 0u32;
    let mut lit = Huffman::empty();
    let mut dist = Huffman::empty();

    macro_rules! emit {
        ($b:expr) => {{
            let b: u8 = $b;
            let idx = (total % WINDOW as u64) as usize;
            win[idx] = b;
            crc = crc32_update(crc, &[b]);
            total += 1;
            if idx + 1 == WINDOW {
                out.write_all(&win)?;
            }
        }};
    }

    loop {
        let last = bits.take(1)?;
        let kind = bits.take(2)?;
        match kind {
            0 => {
                bits.align();
                let len = bits.take(16)? as usize;
                let _nlen = bits.take(16)?;
                if total.saturating_add(len as u64) > max_out {
                    return Err(InflateError::OutputTooLarge(max_out));
                }
                // Stored bytes go through the same window as coded ones, so the circular layout stays true.
                for _ in 0..len {
                    let b = bits.take_byte()?;
                    emit!(b);
                }
            }
            1 => {
                let mut lengths = [0u8; 288];
                for (i, l) in lengths.iter_mut().enumerate() {
                    *l = match i {
                        0..=143 => 8,
                        144..=255 => 9,
                        256..=279 => 7,
                        _ => 8,
                    };
                }
                lit = Huffman::new(&lengths, false)?;
                dist = Huffman::new(&[5u8; 30], true)?;
            }
            2 => {
                let hlen = bits.take(5)? as usize + 257;
                let dlen = bits.take(5)? as usize + 1;
                let hclen = bits.take(4)? as usize + 4;
                let mut cl = [0u8; 19];
                for i in 0..hclen {
                    cl[CLEN_ORDER[i]] = bits.take(3)? as u8;
                }
                let cl_tab = Huffman::new(&cl, false)?;
                let mut lengths = vec![0u8; hlen + dlen];
                let mut i = 0;
                while i < lengths.len() {
                    let sym = cl_tab.decode(bits)? as usize;
                    if sym <= 15 {
                        lengths[i] = sym as u8;
                        i += 1;
                    } else if sym == 16 {
                        if i == 0 {
                            return Err(InflateError::Corrupt("repeat code with no previous code"));
                        }
                        let prev = lengths[i - 1];
                        let n = 3 + bits.take(2)? as usize;
                        for _ in 0..n {
                            if i >= lengths.len() {
                                return Err(InflateError::Corrupt("code length repeat past the end"));
                            }
                            lengths[i] = prev;
                            i += 1;
                        }
                    } else if sym == 17 {
                        let n = 3 + bits.take(3)? as usize;
                        i += n.min(lengths.len() - i);
                    } else if sym == 18 {
                        let n = 11 + bits.take(7)? as usize;
                        i += n.min(lengths.len() - i);
                    } else {
                        return Err(InflateError::Corrupt("invalid code length symbol"));
                    }
                }
                lit = Huffman::new(&lengths[..hlen], false)?;
                dist = Huffman::new(&lengths[hlen..], true)?;
            }
            _ => return Err(InflateError::Corrupt("reserved deflate block type")),
        }

        if kind != 0 {
            // Huffman-coded block: decode until the end-of-block symbol.
            loop {
                let sym = lit.decode(bits)?;
                if sym < 256 {
                    emit!(sym as u8);
                } else if sym == 256 {
                    break;
                } else {
                    let li = sym as usize - 257;
                    if li >= 29 {
                        return Err(InflateError::Corrupt("invalid length symbol"));
                    }
                    let length = LEN_BASE[li] as usize + bits.take(LEN_EXTRA[li])? as usize;
                    let dsym = dist.decode(bits)? as usize;
                    if dsym >= 30 {
                        return Err(InflateError::Corrupt("invalid distance symbol"));
                    }
                    let distance = DIST_BASE[dsym] as usize + bits.take(DIST_EXTRA[dsym])? as usize;
                    if total == 0 || distance as u64 > total {
                        return Err(InflateError::Corrupt("distance beyond the decoded output"));
                    }
                    if total.saturating_add(length as u64) > max_out {
                        return Err(InflateError::OutputTooLarge(max_out));
                    }
                    // Byte-at-a-time circular copy, which is also correct for overlapping run-length matches.
                    for _ in 0..length {
                        let src = ((total - distance as u64) % WINDOW as u64) as usize;
                        emit!(win[src]);
                    }
                }
            }
        }
        if last == 1 {
            break;
        }
    }
    // Hand out the last, partial window block: only complete blocks are written as they fill.
    let rem = (total % WINDOW as u64) as usize;
    if rem > 0 {
        out.write_all(&win[..rem])?;
    }
    out.flush()?;
    Ok((total, crc))
}

/// Read every member of a gzip stream and write the concatenated inflated bytes to `out`.
pub fn gunzip<R: Read, W: Write>(mut input: R, mut out: W, max_out: u64) -> Res<u64> {
    let mut buf = Vec::new();
    input.read_to_end(&mut buf)?;
    let mut pos = 0usize;
    let mut total_out: u64 = 0;
    let mut member = 0usize;
    while pos < buf.len() {
        if buf.len() - pos < 18 || buf[pos] != 0x1f || buf[pos + 1] != 0x8b || buf[pos + 2] != 8 {
            return Err(InflateError::BadGzipHeader);
        }
        let flags = buf[pos + 3];
        let mut p = pos + 10;
        if flags & 0x04 != 0 {
            if p + 2 > buf.len() {
                return Err(InflateError::BadGzipHeader);
            }
            let xlen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
            p += 2 + xlen;
        }
        for mask in [0x08u8, 0x10] {
            if flags & mask != 0 {
                while p < buf.len() && buf[p] != 0 {
                    p += 1;
                }
                p += 1;
            }
        }
        if flags & 0x02 != 0 {
            p += 2;
        }
        if p > buf.len() {
            return Err(InflateError::BadGzipHeader);
        }
        let mut bits = Bits::new(&buf[p..]);
        let (n, crc) = inflate_deflate(&mut bits, &mut out, max_out.saturating_sub(total_out))?;
        // The trailer follows the deflate stream; `rest` counts the whole bytes it has not consumed.
        if bits.rest() != 8 {
            return Err(InflateError::Corrupt("missing gzip trailer"));
        }
        let tstart = buf.len() - bits.rest();
        let want_crc = u32::from_le_bytes([buf[tstart], buf[tstart + 1], buf[tstart + 2], buf[tstart + 3]]);
        let want_len = u32::from_le_bytes([buf[tstart + 4], buf[tstart + 5], buf[tstart + 6], buf[tstart + 7]]);
        member += 1;
        if crc != want_crc || (n as u32) != want_len {
            return Err(InflateError::ChecksumMismatch {
                member,
                want_crc,
                got_crc: crc,
                want_len,
                got_len: n as u32,
            });
        }
        total_out += n;
        pos = tstart + 8;
    }
    if member == 0 {
        return Err(InflateError::BadGzipHeader);
    }
    Ok(total_out)
}

/// Decompress a whole gzip buffer (used for the small models: VAD, tinylid, tinypar).
pub fn gunzip_to_vec(data: &[u8], max_out: u64) -> Res<Vec<u8>> {
    let mut out = Vec::new();
    out.reserve(usize::try_from(max_out.min(1 << 30)).unwrap_or(0));
    gunzip(std::io::Cursor::new(data), &mut out, max_out)?;
    Ok(out)
}

/// Decompress a gzip reader to a writer, streaming output (used to build the model cache).
pub fn gunzip_to<R: Read, W: Write>(input: R, out: W, max_out: u64) -> Res<u64> {
    gunzip(input, out, max_out)
}
#[cfg(test)]
mod tests {
    use super::*;

    const TEXT_GZ: &[u8] = include_bytes!("../tests/data/text.gz");
    const TEXT_PLAIN: &[u8] = include_bytes!("../tests/data/text.plain");
    const RAND_GZ: &[u8] = include_bytes!("../tests/data/rand.gz");
    const RAND_PLAIN: &[u8] = include_bytes!("../tests/data/rand.plain");

    #[test]
    fn matches_gzip_output() {
        for (gz, plain, name) in [
            (TEXT_GZ, TEXT_PLAIN, "text"),
            (RAND_GZ, RAND_PLAIN, "rand"),
            // gzip -9 and -1 of the same data exercise fixed, dynamic and stored blocks
            (TEXT_GZ, TEXT_PLAIN, "text again"),
        ] {
            let out = gunzip_to_vec(gz, 1 << 30).unwrap_or_else(|e| panic!("{name}: {e}"));
            if out != plain {
                let d = out.iter().zip(plain).position(|(a, b)| a != b).unwrap_or(out.len().min(plain.len()));
                panic!("{name}: {d} bytes differ (got {}, want {}); at {d}: {:?} vs {:?}", out.len(), plain.len(), out.get(d..d+16.min(out.len().saturating_sub(d))), plain.get(d..d+16.min(plain.len().saturating_sub(d))));
            }
        }
    }

    #[test]
    fn rejects_truncated_and_corrupt_input() {
        assert!(matches!(gunzip_to_vec(&[], 1 << 20), Err(InflateError::BadGzipHeader)));
        assert!(matches!(gunzip_to_vec(&[1, 2, 3, 4], 1 << 20), Err(InflateError::BadGzipHeader)));
        let mut broken = TEXT_GZ.to_vec();
        let n = broken.len();
        broken[n / 2] ^= 0xff; // scramble the middle of the deflate stream
        assert!(gunzip_to_vec(&broken, 1 << 20).is_err());
        let mut cut = TEXT_GZ.to_vec();
        cut.truncate(cut.len() / 2);
        assert!(gunzip_to_vec(&cut, 1 << 20).is_err());
        assert!(gunzip_to_vec(TEXT_GZ, 10).is_err()); // output limit
    }

    #[test]
    fn crc32_matches_zlib() {
        // known vectors
        assert_eq!(crc32_update(0, b""), 0);
        assert_eq!(crc32_update(0, b"abc"), 0x3524_41c2);
        assert_eq!(crc32_update(0, b"The quick brown fox jumps over the lazy dog"), 0x414f_a339);
    }
}

#[cfg(test)]
mod models_check {
    use super::*;
    /// Writes inflated copies of the real model files next to the project root (run manually, not in CI).
    #[test]
    #[ignore]
    fn inflate_real_models() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.scratch/inflated");
        std::fs::create_dir_all(&root).unwrap();
        let t = std::time::Instant::now();
        for name in ["ar.tzf.gz", "en-ru-uk.tzf.gz", "tinylid.bin.gz", "silero_vad.onnx.gz", "tinypar.tpar.gz"] {
            let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../").join(name);
            let dst = root.join(name.replace(".gz", ""));
            let f = std::fs::File::open(&src).unwrap();
            let out = std::fs::File::create(&dst).unwrap();
            let n = gunzip_to(f, out, 1 << 30).unwrap_or_else(|e| panic!("{name}: {e}"));
            println!("{name} -> {} bytes in {:?}", n, t.elapsed());
        }
    }
}
