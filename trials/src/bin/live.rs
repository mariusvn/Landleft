// Real data: `map` API call written as XML from data.db, and edits reaching the drawn shapes in shapes.db.
use rusqlite::Connection;
use std::{collections::{HashMap, HashSet}, fmt::Write, time::Instant};
use trial::*;

fn spread(v: u32) -> u32 { let mut v = v & 0xffff; for (s, m) in [(8, 0x00ff00ff), (4, 0x0f0f0f0f), (2, 0x33333333), (1, 0x55555555)] { v = (v | v << s) & m; } v }
fn tags_xml(out: &mut String, mut b: &[u8]) {
    let mut text = |b: &mut &[u8]| { let n = get(b) as usize; let s = std::str::from_utf8(&b[..n]).unwrap().replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;"); *b = &b[n..]; s };
    for _ in 0..get(&mut b) { let (k, v) = (text(&mut b), text(&mut b)); let _ = write!(out, "<tag k=\"{k}\" v=\"{v}\"/>"); }
}
fn download(db: &Connection, lat: f64, lon: f64, half: f64) -> rusqlite::Result<(usize, usize, usize)> {
    // one read transaction: a consistent picture, and no file lock taken again for each small query
    let _snapshot = db.unchecked_transaction()?;
    let e = |v: f64| (v * 1e7) as i32;
    let (a, b) = ([e(lat - half), e(lat + half)], [e(lon - half), e(lon + half)]);
    let (p, q) = (project(a[1], b[0]), project(a[0], b[1]));
    let mut nodes: HashMap<i64, (i32, i32, Option<Vec<u8>>)> = HashMap::new();
    let mut by_tile = db.prepare_cached("SELECT id, lat, lon, tags FROM node WHERE tile=?")?;
    for x in p[0] >> 16..=q[0] >> 16 { for y in p[1] >> 16..=q[1] >> 16 {
        let mut rows = by_tile.query([spread(x) | spread(y) << 1])?;
        while let Some(r) = rows.next()? { let (la, lo): (i32, i32) = (r.get(1)?, r.get(2)?); if la >= a[0] && la <= a[1] && lo >= b[0] && lo <= b[1] { nodes.insert(r.get(0)?, (la, lo, r.get(3)?)); } }
    } }
    let mut ids = HashSet::new();
    let mut parents = db.prepare_cached("SELECT way FROM way_node WHERE node=?")?;
    for n in nodes.keys() { let mut rows = parents.query([n])?; while let Some(r) = rows.next()? { ids.insert(r.get::<_, i64>(0)?); } }
    let (mut way, mut node) = (db.prepare_cached("SELECT nodes, tags FROM way WHERE id=?")?, db.prepare_cached("SELECT lat, lon, tags FROM node WHERE id=?")?);
    let mut ways = vec![];
    for id in ids {
        let (refs, tags): (Vec<u8>, Vec<u8>) = way.query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let (mut s, mut l, mut list) = (&refs[..], 0i64, vec![]);
        while !s.is_empty() { let v = get(&mut s); l += (v >> 1) as i64 ^ -((v & 1) as i64); list.push(l); }
        for n in &list { if !nodes.contains_key(n) { if let Ok(v) = node.query_row([n], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))) { nodes.insert(*n, v); } } }
        ways.push((id, list, tags));
    }
    let mut out = String::from("<osm version=\"0.6\">");
    for (id, (la, lo, tags)) in &nodes {
        let _ = write!(out, "<node id=\"{id}\" version=\"1\" lat=\"{:.7}\" lon=\"{:.7}\"", *la as f64 / 1e7, *lo as f64 / 1e7);
        match tags { Some(t) => { out.push('>'); tags_xml(&mut out, t); out.push_str("</node>") } None => out.push_str("/>") }
    }
    for (id, list, tags) in &ways { let _ = write!(out, "<way id=\"{id}\" version=\"1\">"); for n in list { let _ = write!(out, "<nd ref=\"{n}\"/>"); } tags_xml(&mut out, tags); out.push_str("</way>"); }
    Ok((nodes.len(), ways.len(), out.len()))
}
fn main() -> rusqlite::Result<()> {
    let db = Connection::open("data.db")?;
    db.execute_batch("PRAGMA cache_size=-65536; PRAGMA mmap_size=4000000000;")?;
    for (name, lat, lon, half) in [("Montpellier centre, 1 km", 43.611, 3.877, 0.005), ("Nimes, 2 km", 43.837, 4.360, 0.01), ("Montpellier, 4 km", 43.611, 3.877, 0.02), ("Lozere, 10 km", 44.5, 3.5, 0.05)] {
        let t = Instant::now(); let r = download(&db, lat, lon, half)?; let first = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now(); download(&db, lat, lon, half)?;
        println!("{name}: {} nodes, {} ways, {} KB of XML | first {first:.0} ms, again {:.0} ms", r.0, r.1, r.2 >> 10, t.elapsed().as_secs_f64() * 1e3);
    }
    let mut db = Connection::open("shapes.db")?;
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-65536;")?;
    let first: i64 = db.query_row("SELECT max(id) FROM shape", (), |r| r.get(0))?;
    for n in [1i64, 100, 10_000] {
        let t = Instant::now();
        let tx = db.transaction()?;
        {
            let (mut read, mut write, mut boxed) = (tx.prepare("SELECT data FROM shape WHERE id=?")?, tx.prepare("UPDATE shape SET data=? WHERE id=?")?, tx.prepare("UPDATE shape_box SET x0=?, x1=?, y0=?, y1=? WHERE id=?")?);
            for id in first - n - 1_000_000..first - 1_000_000 {
                let mut s = decode(&read.query_row([id], |r| r.get::<_, Vec<u8>>(0))?);
                for p in s.rings.iter_mut().flatten() { p[0] += 40; }
                let b = bounds(&s.rings);
                write.execute((encode(s.kind, s.id, &s.tags, &s.rings), id))?;
                boxed.execute((signed(b[0]), signed(b[2]), signed(b[1]), signed(b[3]), id))?;
            }
        }
        tx.commit()?;
        println!("{n} drawn shapes moved and saved: {:.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    Ok(())
}
