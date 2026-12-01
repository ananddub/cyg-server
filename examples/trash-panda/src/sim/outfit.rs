//! A player's outfit, packed in the 32-bit `look` (port of `outfit.ts`; swatch labels are client-only).

use crate::sim::rng::Mulberry32;

#[derive(Debug, Clone, Copy)]
pub struct Swatch {
    pub id: &'static str,
    pub color: u32,
    pub rare: bool,
}
#[derive(Debug, Clone, Copy)]
pub struct Wear {
    pub id: &'static str,
    pub node: &'static str,
    pub tint: bool,
}

const fn sw(id: &'static str, color: u32, rare: bool) -> Swatch {
    Swatch { id, color, rare }
}
const fn wr(id: &'static str, node: &'static str, tint: bool) -> Wear {
    Wear { id, node, tint }
}

pub const FURS: [Swatch; 16] = [
    sw("alley", 0x9a96a3, false), sw("storm", 0x8d8a96, false), sw("dusty", 0xa69888, false), sw("mocha", 0x8f7f72, false),
    sw("ginger", 0xb08a68, false), sw("dusk", 0x6f6875, false), sw("ash", 0xc9bfb0, false), sw("snow", 0xe9e6ef, false),
    sw("soot", 0x4d4858, false), sw("bubblegum", 0xff9ec7, true), sw("mint", 0x8fe3c8, true), sw("lilac", 0xb9a6ff, true),
    sw("sky", 0x8cc8ff, true), sw("mango", 0xffc36b, true), sw("coral", 0xff8f7a, true), sw("lime", 0xc4ec7a, true),
];
pub const BELLIES: [Swatch; 6] = [
    sw("cream", 0xf3ead8, false), sw("milk", 0xfffaf2, false), sw("sand", 0xe6d3ae, false),
    sw("peach", 0xffd6c4, false), sw("mist", 0xdcd9ea, false), sw("latte", 0xd4b796, false),
];
pub const HEADS: [Wear; 7] = [
    wr("none", "", false), wr("beanie", "acc_beanie", true), wr("cap", "acc_cap", true), wr("pirate", "acc_pirate", false),
    wr("tophat", "acc_tophat", true), wr("headphones", "acc_headphones", true), wr("cone", "acc_cone", true),
];
pub const FACES: [Wear; 2] = [wr("none", "", false), wr("shades", "acc_shades", true)];
pub const NECKS: [Wear; 3] = [wr("none", "", false), wr("bandana", "acc_bandana", true), wr("bowtie", "acc_bowtie", true)];
pub const BACKS: [Wear; 2] = [wr("none", "", false), wr("sack", "acc_sack", true)];
pub const ACC_COLORS: [Swatch; 8] = [
    sw("pink", 0xff5d8f, false), sw("sun", 0xffd23f, false), sw("sky", 0x3ec1ff, false), sw("lime", 0x7cff6b, false),
    sw("grape", 0xb084ff, false), sw("orange", 0xff9f43, false), sw("white", 0xffffff, false), sw("ink", 0x2b2340, false),
];

/// Indices into the tables above.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Outfit {
    pub fur: u32,
    pub belly: u32,
    pub head: u32,
    pub face: u32,
    pub neck: u32,
    pub back: u32,
    pub acc: u32,
}

const FLAG: u32 = 0x8000_0000;
/// Bits and option counts, from bit 0 up: fur, belly, head, face, neck, back, acc.
const LAYOUT: [(u32, usize); 7] = [(4, FURS.len()), (3, BELLIES.len()), (3, HEADS.len()), (2, FACES.len()), (2, NECKS.len()), (1, BACKS.len()), (3, ACC_COLORS.len())];

fn fields(o: &Outfit) -> [u32; 7] {
    [o.fur, o.belly, o.head, o.face, o.neck, o.back, o.acc]
}

pub const fn is_outfit(look: u32) -> bool {
    look & FLAG != 0
}

pub fn pack_outfit(o: &Outfit) -> u32 {
    let mut v = 0u32;
    let mut shift = 0;
    for (i, &(bits, len)) in LAYOUT.iter().enumerate() {
        let f = fields(o)[i];
        v |= (if (f as usize) < len { f } else { 0 }) << shift;
        shift += bits;
    }
    v | FLAG
}

/// Fields out of range read as 0.
pub fn unpack_outfit(look: u32) -> Outfit {
    let mut out = [0u32; 7];
    let mut shift = 0;
    for (i, &(bits, len)) in LAYOUT.iter().enumerate() {
        let v = (look >> shift) & ((1 << bits) - 1);
        out[i] = if (v as usize) < len { v } else { 0 };
        shift += bits;
    }
    Outfit { fur: out[0], belly: out[1], head: out[2], face: out[3], neck: out[4], back: out[5], acc: out[6] }
}

fn pick(len: usize, rand: &mut Mulberry32) -> usize {
    (len - 1).min((rand.next_f64() * len as f64).floor() as usize)
}

/// A random outfit, with the odds of the old random looks.
pub fn random_outfit(rand: &mut Mulberry32) -> u32 {
    let common: Vec<usize> = (0..FURS.len()).filter(|&i| !FURS[i].rare).collect();
    let rare: Vec<usize> = (0..FURS.len()).filter(|&i| FURS[i].rare).collect();
    let furs = if rand.next_f64() < 0.1 { &rare } else { &common };
    let n = rand.next_f64();
    let fur = furs[pick(furs.len(), rand)] as u32;
    let belly = pick(BELLIES.len(), rand) as u32;
    let head = pick(HEADS.len(), rand) as u32;
    let face = u32::from(rand.next_f64() < 1.0 / 6.0);
    let neck = if n < 0.17 { 1 } else if n < 0.29 { 2 } else { 0 };
    let back = u32::from(rand.next_f64() < 1.0 / 3.0);
    let acc = pick(ACC_COLORS.len(), rand) as u32;
    pack_outfit(&Outfit { fur, belly, head, face, neck, back, acc })
}

/// A look a client asked for: an outfit with every field in range, or else a random one.
pub fn sanitize_outfit(v: Option<u32>, rand: &mut Mulberry32) -> u32 {
    match v {
        Some(v) if is_outfit(v) => pack_outfit(&unpack_outfit(v)),
        _ => random_outfit(rand),
    }
}

/// What the outfit puts on (accessory node names).
pub fn worn_nodes(o: &Outfit) -> Vec<&'static str> {
    [HEADS[o.head as usize].node, FACES[o.face as usize].node, NECKS[o.neck as usize].node, BACKS[o.back as usize].node]
        .into_iter()
        .filter(|n| !n.is_empty())
        .collect()
}

/// Does anything worn take the accessory colour?
pub fn tintable(o: &Outfit) -> bool {
    HEADS[o.head as usize].tint || FACES[o.face as usize].tint || NECKS[o.neck as usize].tint || BACKS[o.back as usize].tint
}

pub const NAMES: [&str; 12] = ["Trashley", "Binjamin", "Scraps", "Rascal", "Ringo", "Nibbles", "Bandit", "Crumbs", "Munch", "Pickles", "Mochi", "Waffles"];

pub fn random_name(rand: &mut Mulberry32) -> String {
    let n = NAMES[pick(NAMES.len(), rand)];
    format!("{n}{}", (rand.next_f64() * 90.0 + 10.0).floor() as u32)
}
