// Builds world.db from a .osm.pbf: `world data file.pbf` (OSM tables), `world shapes file.pbf` (what is drawn).
use osmpbf::{BlobDecode, BlobReader, Element, RelMemberType};
use rayon::prelude::*;
use std::{collections::HashMap, time::Instant};
use trial::*;

type Tags = Vec<(String, String)>;
#[derive(Default)]
struct Part { nodes: Vec<(i64, i32, i32)>, tagged: Vec<(i64, Tags)>, ways: Vec<(i64, Vec<i64>, Tags)>, rels: Vec<(i64, Vec<(i64, bool)>, Tags)> }
fn own<'a>(t: impl Iterator<Item = (&'a str, &'a str)>) -> Tags { t.map(|(k, v)| (k.to_string(), v.to_string())).collect() }

fn read(path: &str) -> Vec<Part> {
    let blobs: Vec<_> = BlobReader::from_path(path).unwrap().map(|b| b.unwrap()).collect();
    blobs.par_iter().map(|b| {
        let mut p = Part::default();
        if let BlobDecode::OsmData(block) = b.decode().unwrap() {
            block.for_each_element(|e| match e {
                Element::DenseNode(n) => { p.nodes.push((n.id(), n.decimicro_lat(), n.decimicro_lon())); let t = own(n.tags()); if !t.is_empty() { p.tagged.push((n.id(), t)) } }
                Element::Node(n) => { p.nodes.push((n.id(), n.decimicro_lat(), n.decimicro_lon())); let t = own(n.tags()); if !t.is_empty() { p.tagged.push((n.id(), t)) } }
                Element::Way(w) => p.ways.push((w.id(), w.refs().collect(), own(w.tags()))),
                Element::Relation(r) => p.rels.push((r.id(), r.members().filter(|m| m.member_type == RelMemberType::Way).map(|m| (m.member_id, m.role().ok() == Some("inner"))).collect(), own(r.tags()))),
            });
        }
        p
    }).collect()
}
fn morton(p: Pt) -> u64 {
    let s = |v: u32| { let mut v = v as u64; for (k, m) in [(16, 0x0000ffff0000ffffu64), (8, 0x00ff00ff00ff00ff), (4, 0x0f0f0f0f0f0f0f0f), (2, 0x3333333333333333), (1, 0x5555555555555555)] { v = (v | v << k) & m; } v };
    s(p[0]) | s(p[1]) << 1
}

/// First zoom where the tags are worth showing; None: never drawn.
fn first_zoom(tags: &Tags, kind: Kind) -> Option<u8> {
    let mut z: Option<u8> = None;
    for (k, v) in tags {
        let n = match (k.as_str(), v.as_str(), kind) {
            ("place", "city", Kind::Point) => 5, ("place", "town", Kind::Point) => 8, ("place", "village" | "suburb", Kind::Point) => 11, ("place", "hamlet" | "neighbourhood" | "locality" | "quarter", Kind::Point) => 14,
            ("natural", "peak", Kind::Point) => 12, ("natural", "tree", Kind::Point) => 17,
            ("amenity" | "shop" | "tourism" | "historic" | "leisure" | "office", _, Kind::Point) => 16,
            (_, _, Kind::Point) => continue,
            ("highway", "motorway", _) => 5, ("highway", "trunk", _) => 6, ("highway", "primary", _) => 7, ("highway", "secondary", _) => 9, ("highway", "tertiary" | "motorway_link" | "trunk_link", _) => 10,
            ("highway", "unclassified" | "residential" | "primary_link" | "secondary_link" | "tertiary_link" | "living_street", _) => 12, ("highway", "service" | "track" | "pedestrian", _) => 13, ("highway", _, _) => 14,
            ("railway", "rail", _) => 8, ("railway", "tram" | "light_rail", _) => 12, ("railway", _, _) => 14, ("aeroway", _, _) => 11,
            ("waterway", "river", Kind::Line) => 7, ("waterway", "canal", Kind::Line) => 9, ("waterway", _, Kind::Line) => 13,
            ("coastal_sea", _, _) => 0, ("admin_level", "2" | "4", Kind::Line) => 4, ("admin_level", "6", Kind::Line) => 7, ("admin_level", "8", Kind::Line) => 12,
            ("building", _, Kind::Area) => 14, ("landuse" | "natural" | "leisure" | "waterway" | "water", _, Kind::Area) => 5, ("amenity" | "tourism", _, Kind::Area) => 12, ("barrier" | "natural", _, Kind::Line) => 15,
            _ => continue,
        };
        z = Some(z.map_or(n, |z| z.min(n)));
    }
    z
}
fn is_area(tags: &Tags) -> bool {
    let has = |k: &str| tags.iter().find(|t| t.0 == k).map(|t| t.1.as_str());
    if let Some(a) = has("area") { return a == "yes"; }
    ["building", "landuse", "leisure", "amenity", "tourism", "place", "aeroway"].iter().any(|k| has(k).is_some()) || has("natural").is_some_and(|v| v != "coastline" && v != "cliff" && v != "tree_row") || has("waterway") == Some("riverbank")
}
/// Ways joined end to end; returns chains, closed ones first repeating their first node.
fn join(mut pieces: Vec<Vec<i64>>) -> Vec<Vec<i64>> {
    let mut ends: HashMap<i64, Vec<usize>> = HashMap::new();
    for (i, p) in pieces.iter().enumerate() { if p.len() > 1 { ends.entry(p[0]).or_default().push(i); ends.entry(p[p.len() - 1]).or_default().push(i); } }
    let mut out = vec![];
    for i in 0..pieces.len() {
        let mut chain = std::mem::take(&mut pieces[i]);
        if chain.len() < 2 { continue; }
        for _ in 0..2 {
            while chain[0] != chain[chain.len() - 1] {
                let end = chain[chain.len() - 1];
                let Some(&next) = ends[&end].iter().find(|&&n| !pieces[n].is_empty()) else { break };
                let mut p = std::mem::take(&mut pieces[next]);
                if p[0] != end { p.reverse(); }
                chain.extend_from_slice(&p[1..]);
            }
            chain.reverse();
        }
        out.push(chain);
    }
    out
}

fn main() -> rusqlite::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let t = Instant::now();
    let parts = read(&args[2]);
    let nodes: Vec<(i64, i32, i32)> = parts.iter().flat_map(|p| p.nodes.iter().copied()).collect();
    let ways = || parts.iter().flat_map(|p| p.ways.iter());
    println!("read pbf: {:.1} s, {} nodes, {} ways, {} relations", t.elapsed().as_secs_f64(), nodes.len(), ways().count(), parts.iter().map(|p| p.rels.len()).sum::<usize>());
    let file = format!("{}.db", args[1]);
    let _ = std::fs::remove_file(&file);
    let mut db = rusqlite::Connection::open(&file)?;
    db.execute_batch("PRAGMA page_size=8192; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-1000000;")?;
    let t = Instant::now();
    if args[1] == "data" {
        db.execute_batch("CREATE TABLE node(id INTEGER PRIMARY KEY, tile INT, lat INT, lon INT, version INT, changeset INT, tags BLOB);
            CREATE TABLE way(id INTEGER PRIMARY KEY, version INT, changeset INT, nodes BLOB, tags BLOB); CREATE TABLE way_node(node INT, way INT, PRIMARY KEY(node, way)) WITHOUT ROWID;")?;
        let tx = db.transaction()?;
        {
            let mut tagged: HashMap<i64, Vec<u8>> = parts.par_iter().flat_map_iter(|p| &p.tagged).map(|(id, t)| { let mut o = vec![]; put_tags(&mut o, t); (*id, o) }).collect();
            let mut q = tx.prepare("INSERT INTO node VALUES(?,?,?,?,1,1,?)")?;
            for &(id, la, lo) in &nodes { q.execute((id, (morton(project(la, lo)) >> 32) as u32, la, lo, tagged.remove(&id)))?; }
            let mut q = tx.prepare("INSERT INTO way VALUES(?,1,1,?,?)")?;
            let mut pairs = vec![];
            for (id, refs, tags) in ways() {
                let (mut o, mut l, mut g) = (vec![], 0i64, vec![]);
                for r in refs { let d = r - l; put(&mut o, ((d << 1) ^ (d >> 63)) as u64); l = *r; pairs.push((*r, *id)); }
                put_tags(&mut g, tags);
                q.execute((id, o, g))?;
            }
            pairs.par_sort_unstable();
            pairs.dedup();
            let mut q = tx.prepare("INSERT INTO way_node VALUES(?,?)")?;
            for p in pairs { q.execute(p)?; }
            tx.execute("CREATE INDEX node_tile ON node(tile)", ())?;
        }
        tx.commit()?;
    } else {
        let at = |id: i64| nodes.binary_search_by_key(&id, |n| n.0).ok().map(|i| project(nodes[i].1, nodes[i].2));
        let line = |refs: &[i64]| refs.iter().filter_map(|&r| at(r)).collect::<Vec<Pt>>();
        let way_by_id: HashMap<i64, &(i64, Vec<i64>, Tags)> = ways().map(|w| (w.0, w)).collect();
        let mut border: HashMap<i64, u8> = HashMap::new();
        for r in parts.iter().flat_map(|p| &p.rels) {
            if r.2.iter().any(|t| t.0 == "boundary" && t.1 == "administrative") {
                if let Some(l) = r.2.iter().find(|t| t.0 == "admin_level").and_then(|t| t.1.parse::<u8>().ok()) { for m in &r.1 { let e = border.entry(m.0).or_insert(l); *e = l.min(*e); } }
            }
        }
        let mut shapes: Vec<(Kind, u64, Tags, Vec<Vec<Pt>>)> = ways().collect::<Vec<_>>().par_iter().flat_map_iter(|(id, refs, tags)| {
            let mut out = vec![];
            let mut tags = tags.clone();
            tags.retain(|t| t.0 != "admin_level" && t.0 != "source");
            let closed = refs.len() > 3 && refs[0] == refs[refs.len() - 1];
            if !tags.is_empty() { out.push((if closed && is_area(&tags) { Kind::Area } else { Kind::Line }, *id as u64 * 4, tags, vec![line(refs)])); }
            if let Some(l) = border.get(id) { out.push((Kind::Line, *id as u64 * 4 + 1, vec![("admin_level".into(), l.to_string())], vec![line(refs)])); }
            out
        }).collect();
        shapes.par_extend(parts.par_iter().flat_map(|p| &p.rels).filter(|r| r.2.iter().any(|t| t.0 == "type" && t.1 == "multipolygon")).map(|r| {
            let pick = |inner: bool| r.1.iter().filter(|m| m.1 == inner).filter_map(|m| way_by_id.get(&m.0)).map(|w| w.1.clone()).collect::<Vec<_>>();
            let rings = [pick(false), pick(true)].into_iter().flat_map(join).filter(|c| c[0] == c[c.len() - 1]).map(|c| line(&c)).collect();
            (Kind::Area, r.0 as u64 * 4 + 2, r.2.clone(), rings)
        }));
        shapes.extend(parts.iter().flat_map(|p| &p.tagged).filter_map(|(id, t)| Some((Kind::Point, *id as u64 * 4 + 3, t.clone(), vec![vec![at(*id)?]]))));
        // the extract cuts the coastline: close its longest chain out at sea, keep the closed rings as islands
        let mut coast = join(ways().filter(|w| w.2.iter().any(|t| t.0 == "natural" && t.1 == "coastline")).map(|w| w.1.clone()).collect());
        coast.sort_by_key(|c| (c[0] == c[c.len() - 1], std::cmp::Reverse(c.len())));
        println!("coastline: {} chains, {} still open", coast.len(), coast.iter().filter(|c| c[0] != c[c.len() - 1]).count());
        if let Some(main) = coast.first().filter(|c| c[0] != c[c.len() - 1]) {
            let mut sea = line(main);
            if sea[0][0] > sea[sea.len() - 1][0] { sea.reverse(); }
            sea.push(project(432000000, 60000000)); sea.push(project(410000000, 60000000)); sea.push(project(410000000, 30500000));
            let mut rings = vec![sea];
            rings.extend(coast.iter().filter(|c| c[0] == c[c.len() - 1]).map(|c| line(c)));
            shapes.push((Kind::Area, 1, vec![("coastal_sea".into(), "yes".into())], rings));
        }
        let mut rows: Vec<(u64, [u32; 4], u8, u8, Vec<u8>)> = shapes.par_iter().flat_map_iter(|(kind, id, tags, rings)| {
            let mut out = vec![];
            let b = bounds(rings);
            let Some(mut first) = first_zoom(tags, *kind).filter(|_| b[0] <= b[2]) else { return out };
            if *kind == Kind::Area { while first < 20 && ((b[2] - b[0]).max(b[3] - b[1]) as f64) < 2.5 * units_per_px(first) { first += 1; } }
            for (from, to) in BANDS.into_iter().filter(|b| b.1 >= first) {
                let tolerance = if to == 20 { 0.0 } else { 0.4 * units_per_px(to) };
                let mut simple: Vec<Vec<Pt>> = rings.iter().map(|r| simplify(r, tolerance)).collect();
                if *kind == Kind::Area { let r = bounds(&simple); simple.retain(|s| { let k = bounds(std::slice::from_ref(s)); s.len() > 3 && (k == r || ((k[2] - k[0]).max(k[3] - k[1]) as f64) > units_per_px(to)) }); }
                if !simple.is_empty() { out.push((morton([(b[0] / 2 + b[2] / 2), (b[1] / 2 + b[3] / 2)]), b, from.max(first), to, encode(*kind, *id, tags, &simple))); }
            }
            out
        }).collect();
        // neighbours on the map become neighbours in the file
        rows.par_sort_by_key(|r| (r.3, r.0));
        println!("prepared {} rows in {:.1} s", rows.len(), t.elapsed().as_secs_f64());
        db.execute_batch("CREATE TABLE shape(id INTEGER PRIMARY KEY, data BLOB); CREATE VIRTUAL TABLE shape_box USING rtree_i32(id, x0, x1, y0, y1, z0, z1);")?;
        let tx = db.transaction()?;
        {
            let (mut a, mut b) = (tx.prepare("INSERT INTO shape VALUES(?,?)")?, tx.prepare("INSERT INTO shape_box VALUES(?,?,?,?,?,?,?)")?);
            for (i, r) in rows.iter().enumerate() {
                a.execute((i as i64, &r.4))?;
                b.execute((i as i64, signed(r.1[0]), signed(r.1[2]), signed(r.1[1]), signed(r.1[3]), r.2, r.3))?;
            }
        }
        tx.commit()?;
        for (from, to) in BANDS { println!("  zooms {from}-{to}: {} shapes, {} MB", rows.iter().filter(|r| r.3 == to).count(), rows.iter().filter(|r| r.3 == to).map(|r| r.4.len()).sum::<usize>() >> 20); }
    }
    drop(db);
    println!("written in {:.1} s, {} MB", t.elapsed().as_secs_f64(), std::fs::metadata(&file).unwrap().len() >> 20);
    Ok(())
}
