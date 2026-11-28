//! Bits into bytes, and the two CRCs a frame carries.

/// The largest Rice parameter at which four codes go to a word.
const QUADS_TO: u32 = 14;
/// The largest at which three do; past it, two.
const TRIPLES_TO: u32 = 19;

/// Bits appended to a `Vec<u8>`, most significant first, as FLAC lays them.
pub struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    /// The bits not yet written, at the top; `free` bits are open below them.
    acc: u64,
    free: u32,
}

impl<'a> BitWriter<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        Self {
            out,
            acc: 0,
            free: 64,
        }
    }

    /// The low `bits` of `value`, at most 63 of them; anything above is masked
    /// off, so a negative sample's two's complement goes in as it should.
    #[inline(always)]
    pub fn put(&mut self, value: u64, bits: u32) {
        debug_assert!(bits <= 63);
        if bits == 0 {
            return;
        }
        let value = value & (u64::MAX >> (64 - bits));
        if bits < self.free {
            self.free -= bits;
            self.acc |= value << self.free;
        } else {
            let over = bits - self.free;
            self.acc |= value >> over;
            self.out.extend_from_slice(&self.acc.to_be_bytes());
            self.free = 64 - over;
            self.acc = if over == 0 { 0 } else { value << self.free };
        }
    }

    /// `count` zero bits, any number of them.
    #[inline]
    pub fn zeros(&mut self, mut count: u32) {
        while count > 63 {
            self.put(0, 63);
            count -= 63;
        }
        self.put(0, count);
    }

    /// The Rice codes of `folded` at parameter `k`: as many to a word as
    /// the parameter lets fit one, four to [`QUADS_TO`], three to
    /// [`TRIPLES_TO`] and two past it, so the writer's work is a word's
    /// whatever the codes in it, and a group that does not fit, or a code
    /// of over 63 bits, goes in its parts. Measured on 1920 codes of an
    /// exponential residual at each parameter: four to a word is the
    /// fastest to 14, where four of 15 bits leave three for the
    /// quotients; from 15 to 19, where four seldom fit and each group
    /// falls to its pairs, three to a word take 0.73 to 0.77 of four's
    /// time and pairs 0.88 to 0.93; from 20, where three of 21 bits do not
    /// fit, pairs take 0.92 of four's and three 1.1. The accumulator and
    /// its free bits are locals through the loop, measured a tenth faster
    /// than through `self`.
    pub fn rice_codes(&mut self, folded: &[u32], k: u32) {
        let mask = (1u32 << k) - 1;
        let code = |u: u32| (1u64 << k) | u64::from(u & mask);
        let len = |u: u32| (u >> k) + 1 + k;
        let (mut acc, mut free) = (self.acc, self.free);
        let out = &mut *self.out;
        /// `value`, which has no bit above its `bits`, at most 63 of them.
        #[inline(always)]
        fn fit(out: &mut Vec<u8>, acc: &mut u64, free: &mut u32, value: u64, bits: u32) {
            debug_assert!(bits <= 63 && value >> bits == 0);
            if bits < *free {
                *free -= bits;
                *acc |= value << *free;
            } else {
                let over = bits - *free;
                *acc |= value >> over;
                out.extend_from_slice(&acc.to_be_bytes());
                *free = 64 - over;
                *acc = if over == 0 { 0 } else { value << *free };
            }
        }
        /// One code of any length.
        #[inline(always)]
        fn one(out: &mut Vec<u8>, acc: &mut u64, free: &mut u32, u: u32, k: u32) {
            let total = (u >> k) + 1 + k;
            if total <= 63 {
                fit(
                    out,
                    acc,
                    free,
                    (1u64 << k) | u64::from(u & ((1u32 << k) - 1)),
                    total,
                );
            } else {
                let mut zeros = u >> k;
                while zeros > 63 {
                    fit(out, acc, free, 0, 63);
                    zeros -= 63;
                }
                fit(out, acc, free, 0, zeros);
                fit(
                    out,
                    acc,
                    free,
                    (1u64 << k) | u64::from(u & ((1u32 << k) - 1)),
                    1 + k,
                );
            }
        }
        /// Two codes as one where they fit a word, else each on its own.
        #[inline(always)]
        fn pair(
            out: &mut Vec<u8>,
            acc: &mut u64,
            free: &mut u32,
            (a, b): (u32, u32),
            (ta, tb): (u32, u32),
            k: u32,
        ) {
            if ta + tb <= 63 {
                let mask = (1u32 << k) - 1;
                let code = |u: u32| (1u64 << k) | u64::from(u & mask);
                fit(out, acc, free, (code(a) << tb) | code(b), ta + tb);
            } else {
                one(out, acc, free, a, k);
                one(out, acc, free, b, k);
            }
        }
        let rest = if k <= QUADS_TO {
            let (quads, rest) = folded.as_chunks::<4>();
            for &[u1, u2, u3, u4] in quads {
                let (t1, t2, t3, t4) = (len(u1), len(u2), len(u3), len(u4));
                let (t12, t34) = (t1 + t2, t3 + t4);
                let total = t12 + t34;
                if total <= 63 {
                    // The pairs joined, then the two: a chain of two shifts
                    // rather than three, a twentieth of the writer measured.
                    let first = (code(u1) << t2) | code(u2);
                    let second = (code(u3) << t4) | code(u4);
                    fit(out, &mut acc, &mut free, (first << t34) | second, total);
                } else {
                    pair(out, &mut acc, &mut free, (u1, u2), (t1, t2), k);
                    pair(out, &mut acc, &mut free, (u3, u4), (t3, t4), k);
                }
            }
            rest
        } else if k <= TRIPLES_TO {
            let (triples, rest) = folded.as_chunks::<3>();
            for &[u1, u2, u3] in triples {
                let (t1, t2, t3) = (len(u1), len(u2), len(u3));
                let total = t1 + t2 + t3;
                if total <= 63 {
                    fit(
                        out,
                        &mut acc,
                        &mut free,
                        (((code(u1) << t2) | code(u2)) << t3) | code(u3),
                        total,
                    );
                } else {
                    pair(out, &mut acc, &mut free, (u1, u2), (t1, t2), k);
                    one(out, &mut acc, &mut free, u3, k);
                }
            }
            rest
        } else {
            let (pairs, rest) = folded.as_chunks::<2>();
            for &[u1, u2] in pairs {
                pair(out, &mut acc, &mut free, (u1, u2), (len(u1), len(u2)), k);
            }
            rest
        };
        for &u in rest {
            one(out, &mut acc, &mut free, u, k);
        }
        self.acc = acc;
        self.free = free;
    }

    /// Zero bits up to the next byte, and every byte out.
    pub fn align(&mut self) {
        let held = (64 - self.free).div_ceil(8);
        self.out
            .extend_from_slice(&self.acc.to_be_bytes()[..held as usize]);
        self.acc = 0;
        self.free = 64;
    }
}

const fn table8() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
}

/// Eight tables: the CRC of a byte followed by 0 to 7 zero bytes, so eight
/// bytes go in at a time.
const fn tables16() -> [[u16; 256]; 8] {
    let mut tables = [[0u16; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut crc = (i as u16) << 8;
        let mut bit = 0;
        while bit < 8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
            bit += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut i = 0;
        while i < 256 {
            let before = tables[k - 1][i];
            tables[k][i] = (before << 8) ^ tables[0][(before >> 8) as usize];
            i += 1;
        }
        k += 1;
    }
    tables
}

/// x^(8 * 2^j) modulo the CRC-16 polynomial for j up to 31: what a CRC is
/// multiplied by to carry it past 2^j zero bytes, so a CRC over the first
/// half of a frame is carried past the second half's length, a
/// multiplication for each set bit of it, however long a frame is.
const fn powers16() -> [u16; 32] {
    let mut out = [0u16; 32];
    let mut p = 0x0100u16;
    let mut j = 0;
    while j < 32 {
        out[j] = p;
        p = mulmod16(p, p);
        j += 1;
    }
    out
}

/// `a` times `b` as polynomials over GF(2), modulo the CRC-16 polynomial.
const fn mulmod16(a: u16, b: u16) -> u16 {
    let mut r = 0u32;
    let mut a = a as u32;
    let mut b = b;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        b >>= 1;
        a <<= 1;
        if a & 0x10000 != 0 {
            a ^= 0x18005;
        }
    }
    r as u16
}

static CRC8: [u8; 256] = table8();
static CRC16: [[u16; 256]; 8] = tables16();
static POWERS16: [u16; 32] = powers16();

/// The frame header's CRC: polynomial 0x07, from zero.
pub fn crc8(bytes: &[u8]) -> u8 {
    bytes
        .iter()
        .fold(0u8, |crc, &byte| CRC8[usize::from(crc ^ byte)])
}

/// The frame's CRC: polynomial 0x8005, from zero. The frame is taken as two
/// halves, each eight bytes at a time through the tables, the two chains of
/// lookups independent so that the loads of one wait on nothing of the
/// other, and the first half's CRC is carried past the second half's bytes
/// by multiplication: 0.47 µs on a 2300-byte frame against 0.77 for one
/// chain, which was its loads' latency, eight bytes a lookup's wait.
pub fn crc16(bytes: &[u8]) -> u16 {
    let (first, second) = bytes.split_at(bytes.len() / 2 / 8 * 8);
    let (eights, _) = first.as_chunks::<8>();
    let (others, rest) = second.as_chunks::<8>();
    let (mut a, mut b) = (0u16, 0u16);
    for (x, y) in eights.iter().zip(others) {
        a = crc16_eight(a, x);
        b = crc16_eight(b, y);
    }
    for y in &others[eights.len()..] {
        b = crc16_eight(b, y);
    }
    let b = rest.iter().fold(b, |crc, &byte| {
        (crc << 8) ^ CRC16[0][usize::from((crc >> 8) as u8 ^ byte)]
    });
    carry16(a, second.len()) ^ b
}

/// `crc` carried over eight more bytes.
#[inline(always)]
fn crc16_eight(crc: u16, &[b0, b1, b2, b3, b4, b5, b6, b7]: &[u8; 8]) -> u16 {
    CRC16[7][usize::from(b0 ^ (crc >> 8) as u8)]
        ^ CRC16[6][usize::from(b1 ^ crc as u8)]
        ^ CRC16[5][usize::from(b2)]
        ^ CRC16[4][usize::from(b3)]
        ^ CRC16[3][usize::from(b4)]
        ^ CRC16[2][usize::from(b5)]
        ^ CRC16[1][usize::from(b6)]
        ^ CRC16[0][usize::from(b7)]
}

/// `crc` carried past `n` zero bytes: multiplied by x^(8n), a power for
/// each bit of `n`.
fn carry16(crc: u16, n: usize) -> u16 {
    debug_assert!(u32::try_from(n).is_ok());
    POWERS16
        .iter()
        .enumerate()
        .filter(|&(j, _)| n >> j & 1 != 0)
        .fold(crc, |crc, (_, &p)| mulmod16(crc, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check values the CRC catalogue gives these two polynomials for
    /// "123456789": CRC-8 (SMBUS) 0xF4 and CRC-16/UMTS (BUYPASS) 0xFEE8; and
    /// the two halves eight bytes at a time agree with the byte-at-a-time
    /// CRC on every length, the halves falling on every alignment.
    #[test]
    fn the_crcs_match_the_catalogue() {
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc16(b"123456789"), 0xFEE8);
        let bytes: Vec<u8> = (0..300u32).map(|i| (i * 37 + 11) as u8).collect();
        for len in 0..bytes.len() {
            let slow = bytes[..len].iter().fold(0u16, |crc, &byte| {
                (crc << 8) ^ CRC16[0][usize::from((crc >> 8) as u8 ^ byte)]
            });
            assert_eq!(crc16(&bytes[..len]), slow, "{len} bytes");
        }
    }

    /// A frame longer than 65 535 bytes, the second half's length past
    /// sixteen bits, is carried by the higher powers.
    #[test]
    fn the_crc_carries_past_sixteen_bits_of_length() {
        let bytes: Vec<u8> = (0..200_003u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let slow = bytes.iter().fold(0u16, |crc, &byte| {
            (crc << 8) ^ CRC16[0][usize::from((crc >> 8) as u8 ^ byte)]
        });
        assert_eq!(crc16(&bytes), slow);
    }

    #[test]
    fn bits_land_most_significant_first() {
        let mut out = Vec::new();
        let mut w = BitWriter::new(&mut out);
        w.put(0b101, 3);
        w.put(-2i32 as u32 as u64, 5);
        // Quotient 2, a one, then 01: a folded value of 2 * 4 + 1.
        w.rice_codes(&[9], 2);
        w.zeros(70);
        w.put(1, 1);
        w.align();
        assert_eq!(
            out,
            [
                0b1011_1110,
                0b0010_1000,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0,
                0b0001_0000
            ]
        );
    }

    /// Rice codes written four, three or two to a word by the parameter,
    /// and one at a time where a group does not fit, and codes of over 63
    /// bits, all come out as the codes written bit by bit, at parameters
    /// either side of each grouping's edge and in every count of codes
    /// modulo the group. The quotients run to 2^9 as a rule, to 2^12 in one
    /// code of fifty and 2^18 in another, whatever the parameter, so that
    /// each group fits or falls to its parts, a code runs past 63 bits and
    /// its zeros past 63, and the writer that checks it, a bit at a time,
    /// has no more zeros to put than that.
    #[test]
    fn rice_codes_come_out_as_written_singly() {
        let mut seed = 0x9E37_79B9u32;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed
        };
        for k in [
            0u32,
            3,
            9,
            QUADS_TO,
            QUADS_TO + 1,
            17,
            TRIPLES_TO,
            TRIPLES_TO + 1,
            25,
            30,
        ] {
            let folded: Vec<u32> = (0..203)
                .map(|i| {
                    let bits = k + match i % 50 {
                        49 => 18,
                        48 => 12,
                        _ => 9,
                    };
                    next() >> (32 - bits.min(32))
                })
                .collect();
            for count in [folded.len(), folded.len() - 1, folded.len() - 2, 5] {
                let folded = &folded[..count];
                let mut fast = Vec::new();
                let mut w = BitWriter::new(&mut fast);
                w.rice_codes(folded, k);
                w.align();
                let mut slow = Vec::new();
                let mut w = BitWriter::new(&mut slow);
                for &u in folded {
                    w.zeros(u >> k);
                    w.put(1, 1);
                    for b in (0..k).rev() {
                        w.put(u64::from((u >> b) & 1), 1);
                    }
                }
                w.align();
                assert_eq!(fast, slow, "parameter {k}, {count} codes");
            }
        }
    }

    /// Writes that straddle the accumulator's edge come out the same as the
    /// bits written one at a time.
    #[test]
    fn writes_across_the_word_boundary_hold() {
        let values: Vec<(u64, u32)> = (1..200u64)
            .map(|i| (i.wrapping_mul(0x9E37_79B9_7F4A_7C15), (i % 63 + 1) as u32))
            .collect();
        let mut fast = Vec::new();
        let mut w = BitWriter::new(&mut fast);
        for &(v, bits) in &values {
            w.put(v, bits);
        }
        w.align();
        let mut slow = Vec::new();
        let mut w = BitWriter::new(&mut slow);
        for &(v, bits) in &values {
            for b in (0..bits).rev() {
                w.put((v >> b) & 1, 1);
            }
        }
        w.align();
        assert_eq!(fast, slow);
    }
}
