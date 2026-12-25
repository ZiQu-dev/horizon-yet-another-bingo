//! A small gzip reader for one purpose: the name in a save's `level.dat` (`lobby_world::is_lobby_world`). The crate has no
//! gzip dependency. Every read is checked and the output is capped, so a damaged file gives `None`, never a panic.

/// The longest code of a DEFLATE Huffman table.
const MAX_BITS: usize = 15;
const LENGTH_BASE: [usize; 29] =
    [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u32; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DISTANCE_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049, 3073, 4097, 6145, 8193,
    12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u32; 30] =
    [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const CODE_LENGTH_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// The content of a gzip file (RFC 1952, one member), or `None` when it is damaged or longer than `max` bytes.
pub fn gunzip(data: &[u8], max: usize) -> Option<Vec<u8>> {
    let header = data.get(..10)?;
    if header[..3] != [0x1f, 0x8b, 8] {
        return None;
    }
    let flags = header[3];
    let mut at = 10;
    if flags & 4 != 0 {
        at += 2 + usize::from(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    }
    for flag in [8, 16] {
        if flags & flag != 0 {
            at += data.get(at..)?.iter().position(|&byte| byte == 0)? + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    inflate(data.get(at..)?, max)
}

struct Bits<'a> {
    data: &'a [u8],
    at: usize,
    bit: u32,
}

impl Bits<'_> {
    fn one(&mut self) -> Option<usize> {
        let value = (*self.data.get(self.at)? >> self.bit) & 1;
        self.bit += 1;
        if self.bit == 8 {
            self.bit = 0;
            self.at += 1;
        }
        Some(usize::from(value))
    }

    fn take(&mut self, count: u32) -> Option<usize> {
        let mut value = 0;
        for shift in 0..count {
            value |= self.one()? << shift;
        }
        Some(value)
    }
}

/// A canonical Huffman table: how many codes each length has, and the symbols in code order.
struct Table {
    counts: [usize; MAX_BITS + 1],
    symbols: Vec<usize>,
}

impl Table {
    fn new(lengths: &[usize]) -> Self {
        let mut counts = [0; MAX_BITS + 1];
        let mut symbols = Vec::new();
        for length in 1..=MAX_BITS {
            let of_length = lengths.iter().enumerate().filter(|(_, &own)| own == length).map(|(symbol, _)| symbol);
            let before = symbols.len();
            symbols.extend(of_length);
            counts[length] = symbols.len() - before;
        }
        Self { counts, symbols }
    }

    fn read(&self, bits: &mut Bits<'_>) -> Option<usize> {
        let (mut code, mut first, mut index) = (0, 0, 0);
        for count in &self.counts[1..] {
            code |= bits.one()?;
            if code < first + count {
                return self.symbols.get(index + code.checked_sub(first)?).copied();
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        None
    }
}

fn inflate(data: &[u8], max: usize) -> Option<Vec<u8>> {
    let mut bits = Bits { data, at: 0, bit: 0 };
    let mut out = Vec::new();
    loop {
        let last = bits.one()? == 1;
        match bits.take(2)? {
            0 => {
                if bits.bit != 0 {
                    bits.bit = 0;
                    bits.at += 1;
                }
                let length = bits.take(16)?;
                if bits.take(16)? != !length & 0xffff || out.len() + length > max {
                    return None;
                }
                out.extend_from_slice(data.get(bits.at..bits.at + length)?);
                bits.at += length;
            }
            1 => {
                let mut lengths = [8; 288];
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                block(&mut bits, &Table::new(&lengths), &Table::new(&[5; 30]), &mut out, max)?;
            }
            2 => {
                let (literals, distances) = dynamic_tables(&mut bits)?;
                block(&mut bits, &literals, &distances, &mut out, max)?;
            }
            _ => return None,
        }
        if last {
            return Some(out);
        }
    }
}

fn dynamic_tables(bits: &mut Bits<'_>) -> Option<(Table, Table)> {
    let literals = bits.take(5)? + 257;
    let distances = bits.take(5)? + 1;
    let codes = bits.take(4)? + 4;
    let mut lengths = [0; 19];
    for &slot in &CODE_LENGTH_ORDER[..codes] {
        lengths[slot] = bits.take(3)?;
    }
    let table = Table::new(&lengths);
    let mut lengths: Vec<usize> = Vec::new();
    while lengths.len() < literals + distances {
        let (value, repeat) = match table.read(bits)? {
            16 => (*lengths.last()?, 3 + bits.take(2)?),
            17 => (0, 3 + bits.take(3)?),
            18 => (0, 11 + bits.take(7)?),
            length => (length, 1),
        };
        lengths.extend(std::iter::repeat_n(value, repeat));
    }
    if lengths.len() != literals + distances {
        return None;
    }
    Some((Table::new(&lengths[..literals]), Table::new(&lengths[literals..])))
}

fn block(bits: &mut Bits<'_>, literals: &Table, distances: &Table, out: &mut Vec<u8>, max: usize) -> Option<()> {
    loop {
        let symbol = literals.read(bits)?;
        if symbol == 256 {
            return Some(());
        }
        if symbol < 256 {
            if out.len() >= max {
                return None;
            }
            out.push(symbol as u8);
            continue;
        }
        let length = LENGTH_BASE.get(symbol - 257)? + bits.take(LENGTH_EXTRA[symbol - 257])?;
        let code = distances.read(bits)?;
        let distance = DISTANCE_BASE.get(code)? + bits.take(DISTANCE_EXTRA[code])?;
        let start = out.len().checked_sub(distance)?;
        if out.len() + length > max {
            return None;
        }
        for index in start..start + length {
            out.push(out[index]);
        }
    }
}
