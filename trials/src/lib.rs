//! Shapes ready to draw: projected to the Mercator square (u32 = 1 cm), tags kept whole, one row per zoom band.
pub type Pt = [u32; 2];
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind { Point, Line, Area }
pub struct Shape { pub kind: Kind, pub id: u64, pub tags: Vec<(String, String)>, pub rings: Vec<Vec<Pt>> }
impl Shape {
    pub fn tag(&self, key: &str) -> Option<&str> { self.tags.iter().find(|t| t.0 == key).map(|t| t.1.as_str()) }
}

/// (first zoom, last zoom) of each band; its shapes are simplified for its last zoom. The last one is exact.
pub const BANDS: [(u8, u8); 5] = [(0, 5), (6, 8), (9, 11), (12, 13), (14, 20)];

pub fn project(lat_e7: i32, lon_e7: i32) -> Pt {
    let (lat, lon) = ((lat_e7 as f64 / 1e7).clamp(-85.05112878, 85.05112878).to_radians(), lon_e7 as f64 / 1e7);
    let y = 0.5 - (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln() / std::f64::consts::TAU;
    [((lon / 360.0 + 0.5) * 4294967296.0).clamp(0.0, 4294967295.0) as u32, (y * 4294967296.0).clamp(0.0, 4294967295.0) as u32]
}
/// Projected units per pixel at a zoom (256 px tiles).
pub fn units_per_px(z: u8) -> f64 { 16777216.0 / (1u64 << z) as f64 }

pub fn put(out: &mut Vec<u8>, mut v: u64) {
    while v >= 128 { out.push(v as u8 | 128); v >>= 7; }
    out.push(v as u8);
}
pub fn get(b: &mut &[u8]) -> u64 {
    let (mut v, mut s) = (0, 0);
    loop { let c = b[0]; *b = &b[1..]; v |= ((c & 127) as u64) << s; if c < 128 { return v; } s += 7; }
}
fn put_i(out: &mut Vec<u8>, v: i64) { put(out, ((v << 1) ^ (v >> 63)) as u64) }
fn get_i(b: &mut &[u8]) -> i64 { let v = get(b); (v >> 1) as i64 ^ -((v & 1) as i64) }
pub fn put_tags(out: &mut Vec<u8>, tags: &[(String, String)]) {
    put(out, tags.len() as u64);
    for (k, v) in tags { for s in [k, v] { put(out, s.len() as u64); out.extend_from_slice(s.as_bytes()); } }
}
fn get_str(b: &mut &[u8]) -> String { let n = get(b) as usize; let s = String::from_utf8_lossy(&b[..n]).into_owned(); *b = &b[n..]; s }
pub fn encode(kind: Kind, id: u64, tags: &[(String, String)], rings: &[Vec<Pt>]) -> Vec<u8> {
    let mut o = vec![kind as u8];
    put(&mut o, id);
    put_tags(&mut o, tags);
    put(&mut o, rings.len() as u64);
    for r in rings {
        put(&mut o, r.len() as u64);
        let mut last = [0i64; 2];
        for p in r { for a in 0..2 { put_i(&mut o, p[a] as i64 - last[a]); last[a] = p[a] as i64; } }
    }
    o
}
pub fn decode(mut b: &[u8]) -> Shape {
    let kind = [Kind::Point, Kind::Line, Kind::Area][b[0] as usize];
    b = &b[1..];
    let id = get(&mut b);
    let tags = (0..get(&mut b)).map(|_| (get_str(&mut b), get_str(&mut b))).collect();
    let rings = (0..get(&mut b)).map(|_| {
        let mut last = [0i64; 2];
        (0..get(&mut b)).map(|_| { for a in &mut last { *a += get_i(&mut b); } [last[0] as u32, last[1] as u32] }).collect()
    }).collect();
    Shape { kind, id, tags, rings }
}

/// Douglas-Peucker; `tolerance` in projected units.
pub fn simplify(line: &[Pt], tolerance: f64) -> Vec<Pt> {
    if line.len() < 3 || tolerance <= 0.0 { return line.to_vec(); }
    let mut keep = vec![false; line.len()];
    (keep[0], keep[line.len() - 1]) = (true, true);
    let mut stack = vec![(0, line.len() - 1)];
    while let Some((a, b)) = stack.pop() {
        let (p, q) = (line[a].map(f64::from), line[b].map(f64::from));
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let l2 = dx * dx + dy * dy;
        let (mut far, mut at) = (tolerance * tolerance, 0);
        for i in a + 1..b {
            let c = line[i].map(f64::from);
            let t = if l2 == 0.0 { 0.0 } else { (((c[0] - p[0]) * dx + (c[1] - p[1]) * dy) / l2).clamp(0.0, 1.0) };
            let d = (p[0] + t * dx - c[0]).powi(2) + (p[1] + t * dy - c[1]).powi(2);
            if d > far { (far, at) = (d, i); }
        }
        if at > 0 { keep[at] = true; stack.push((a, at)); stack.push((at, b)); }
    }
    line.iter().zip(keep).filter(|k| k.1).map(|k| *k.0).collect()
}
pub fn bounds(rings: &[Vec<Pt>]) -> [u32; 4] {
    rings.iter().flatten().fold([u32::MAX, u32::MAX, 0, 0], |b, p| [b[0].min(p[0]), b[1].min(p[1]), b[2].max(p[0]), b[3].max(p[1])])
}
/// SQLite's integer R*Tree holds signed 32-bit values.
pub fn signed(v: u32) -> i32 { (v ^ 0x8000_0000) as i32 }
