// Same logical layout in SQLite and redb: node, node-by-tile, way, way_node, old_version.
use redb::{Database, ReadableDatabase, ReadableTable, TableDefinition};
use std::time::Instant;

const TOWN_NODES: usize = 20_000;
const WAY_NODES: usize = 8;
const CACHE: usize = 256 << 20;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// 16+16 bit Morton square of a position in 1e-7 degrees (what openstreetmap.org calls a quadtile).
fn tile(lat: i32, lon: i32) -> u32 {
    let x = ((lon as i64 + 1_800_000_000) * 65536 / 3_600_000_001) as u32;
    let y = ((lat as i64 + 900_000_000) * 65536 / 1_800_000_001) as u32;
    spread(x) | spread(y) << 1
}
fn spread(mut v: u32) -> u32 {
    v = (v | v << 8) & 0x00ff00ff;
    v = (v | v << 4) & 0x0f0f0f0f;
    v = (v | v << 2) & 0x33333333;
    (v | v << 1) & 0x55555555
}
fn tiles_of(b: [i32; 4]) -> Vec<u32> {
    let cx = |lon: i32| (lon as i64 + 1_800_000_000) * 65536 / 3_600_000_001;
    let cy = |lat: i32| (lat as i64 + 900_000_000) * 65536 / 1_800_000_001;
    let mut out = vec![];
    for x in cx(b[1])..=cx(b[3]) {
        for y in cy(b[0])..=cy(b[2]) {
            out.push(spread(x as u32) | spread(y as u32) << 1);
        }
    }
    out
}

struct World {
    towns: Vec<(f64, f64)>,
    nodes: Vec<(i32, i32)>,
}
fn world(count: usize) -> World {
    let mut r = Rng(0x9E3779B97F4A7C15);
    let mut w = World { towns: vec![], nodes: Vec::with_capacity(count) };
    for _ in 0..count / TOWN_NODES {
        let c = (-60.0 + 120.0 * r.unit(), -170.0 + 340.0 * r.unit());
        w.towns.push(c);
        for _ in 0..TOWN_NODES / WAY_NODES {
            let (mut la, mut lo) = (c.0 + 0.02 * (r.unit() - 0.5), c.1 + 0.02 * (r.unit() - 0.5));
            for _ in 0..WAY_NODES {
                la += 0.0002 * (r.unit() - 0.5);
                lo += 0.0002 * (r.unit() - 0.5);
                w.nodes.push(((la * 1e7) as i32, (lo * 1e7) as i32));
            }
        }
    }
    w
}
fn node_tags(id: usize) -> &'static [u8] {
    if id % 10 == 0 { b"natural=tree;species=oak" } else { b"" }
}
const WAY_TAGS: &[u8] = b"highway=residential;name=Some Street;maxspeed=30";
/// Node ids of way w (1-based ids); each way starts on the last node of the one before it.
fn way_nodes(w: usize) -> impl Iterator<Item = u64> {
    let first = (w * WAY_NODES) as u64;
    (if first == 0 { 1 } else { first }..=first + WAY_NODES as u64).into_iter()
}
fn way_blob(w: usize) -> Vec<u8> {
    way_nodes(w).flat_map(|n| n.to_le_bytes()).chain(WAY_TAGS.iter().copied()).collect()
}
fn blob_nodes(b: &[u8]) -> impl Iterator<Item = u64> + '_ {
    b[..b.len() - WAY_TAGS.len()].chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()))
}
fn node_value(lat: i32, lon: i32, version: u32, tags: &[u8]) -> Vec<u8> {
    [&lat.to_le_bytes()[..], &lon.to_le_bytes(), &version.to_le_bytes(), &1u32.to_le_bytes(), tags].concat()
}

fn report(name: &str, mut ms: Vec<f64>, found: usize) {
    ms.sort_by(f64::total_cmp);
    println!("{name}: median {:.1} ms, p95 {:.1} ms, worst {:.1} ms ({found} objects per run)", ms[ms.len() / 2], ms[ms.len() * 95 / 100], ms[ms.len() - 1]);
}
fn town_box(c: (f64, f64)) -> [i32; 4] {
    [((c.0 - 0.006) * 1e7) as i32, ((c.1 - 0.006) * 1e7) as i32, ((c.0 + 0.006) * 1e7) as i32, ((c.1 + 0.006) * 1e7) as i32]
}

fn sqlite(w: &World, path: &str) -> rusqlite::Result<()> {
    let t = Instant::now();
    let mut db = rusqlite::Connection::open(path)?;
    db.execute_batch(&format!("PRAGMA page_size=8192; PRAGMA journal_mode=OFF; PRAGMA synchronous=OFF; PRAGMA cache_size=-{};
        CREATE TABLE node(id INTEGER PRIMARY KEY, tile INT, lat INT, lon INT, version INT, changeset INT, tags BLOB);
        CREATE TABLE way(id INTEGER PRIMARY KEY, version INT, changeset INT, data BLOB);
        CREATE TABLE way_node(node INT, way INT, PRIMARY KEY(node, way)) WITHOUT ROWID;
        CREATE TABLE old_version(kind INT, id INT, version INT, data BLOB, PRIMARY KEY(kind, id, version)) WITHOUT ROWID;", CACHE / 1024))?;
    let tx = db.transaction()?;
    {
        let mut q = tx.prepare("INSERT INTO node VALUES(?,?,?,?,1,1,?)")?;
        for (i, &(la, lo)) in w.nodes.iter().enumerate() {
            q.execute((i as i64 + 1, tile(la, lo), la, lo, node_tags(i + 1)))?;
        }
        let mut qw = tx.prepare("INSERT INTO way VALUES(?,1,1,?)")?;
        let mut qn = tx.prepare("INSERT INTO way_node VALUES(?,?)")?;
        for i in 0..w.nodes.len() / WAY_NODES {
            qw.execute((i as i64 + 1, way_blob(i)))?;
        }
        for i in 0..w.nodes.len() / WAY_NODES {
            for n in way_nodes(i) {
                qn.execute((n as i64, i as i64 + 1))?;
            }
        }
        tx.execute("CREATE INDEX node_tile ON node(tile)", ())?;
    }
    tx.commit()?;
    drop(db);
    println!("import: {:.1} s, file {} MB", t.elapsed().as_secs_f64(), std::fs::metadata(path).unwrap().len() >> 20);

    let mut db = rusqlite::Connection::open(path)?;
    db.execute_batch(&format!("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA cache_size=-{};", CACHE / 1024))?;
    let (mut ms, mut found) = (vec![], 0);
    for k in 0..200 {
        let b = town_box(w.towns[k * 7919 % w.towns.len()]);
        let t = Instant::now();
        let _snapshot = db.unchecked_transaction()?;
        let mut qt = db.prepare_cached("SELECT id, lat, lon, version, tags FROM node WHERE tile=?")?;
        let mut qw = db.prepare_cached("SELECT way FROM way_node WHERE node=?")?;
        let mut qd = db.prepare_cached("SELECT data FROM way WHERE id=?")?;
        let mut qn = db.prepare_cached("SELECT lat, lon, version, tags FROM node WHERE id=?")?;
        let mut nodes: std::collections::HashMap<u64, Vec<u8>> = Default::default();
        for tile in tiles_of(b) {
            let mut rows = qt.query([tile])?;
            while let Some(r) = rows.next()? {
                let (la, lo): (i32, i32) = (r.get(1)?, r.get(2)?);
                if la >= b[0] && la <= b[2] && lo >= b[1] && lo <= b[3] {
                    nodes.insert(r.get::<_, i64>(0)? as u64, node_value(la, lo, r.get(3)?, r.get_ref(4)?.as_blob().unwrap()));
                }
            }
        }
        let mut ways = std::collections::HashSet::new();
        for &n in nodes.keys() {
            let mut rows = qw.query([n as i64])?;
            while let Some(r) = rows.next()? {
                ways.insert(r.get::<_, i64>(0)?);
            }
        }
        for &way in &ways {
            let data: Vec<u8> = qd.query_row([way], |r| r.get(0))?;
            for n in blob_nodes(&data) {
                if !nodes.contains_key(&n) {
                    nodes.insert(n, qn.query_row([n as i64], |r| Ok(node_value(r.get(0)?, r.get(1)?, r.get(2)?, r.get_ref(3)?.as_blob().unwrap())))?);
                }
            }
        }
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        found = nodes.len() + ways.len();
    }
    report("map call", ms, found);
    let mut ms = vec![];
    for k in 0..15 {
        let first = (k * 6871 % w.towns.len()) * TOWN_NODES;
        let t = Instant::now();
        let tx = db.transaction()?;
        {
            let mut get = tx.prepare_cached("SELECT lat, lon, version, tags FROM node WHERE id=?")?;
            let mut old = tx.prepare_cached("INSERT INTO old_version VALUES(0,?,?,?)")?;
            let mut put = tx.prepare_cached("UPDATE node SET lat=?, lon=?, tile=?, version=? WHERE id=?")?;
            for i in first..first + 10_000 {
                let id = i as i64 + 1;
                let (la, lo, v, data) = get.query_row([id], |r| { let (a, b, c) = (r.get(0)?, r.get(1)?, r.get(2)?); Ok((a, b, c, node_value(a, b, c, r.get_ref(3)?.as_blob().unwrap()))) })?;
                old.execute((id, v, data))?;
                put.execute((la + 5000, lo + 5000, tile(la + 5000, lo + 5000), v + 1, id))?;
            }
        }
        tx.commit()?;
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    report("upload of 10,000 moved nodes", ms, 10_000);
    Ok(())
}

const NODE: TableDefinition<u64, &[u8]> = TableDefinition::new("node");
const NODE_TILE: TableDefinition<(u32, u64), ()> = TableDefinition::new("node_tile");
const WAY: TableDefinition<u64, &[u8]> = TableDefinition::new("way");
const WAY_NODE: TableDefinition<(u64, u64), ()> = TableDefinition::new("way_node");
const OLD: TableDefinition<(u8, u64, u32), &[u8]> = TableDefinition::new("old_version");

fn redb(w: &World, path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let t = Instant::now();
    let db = Database::builder().set_cache_size(CACHE).create(path)?;
    let tx = db.begin_write()?;
    {
        let mut node = tx.open_table(NODE)?;
        for (i, &(la, lo)) in w.nodes.iter().enumerate() {
            node.insert(i as u64 + 1, node_value(la, lo, 1, node_tags(i + 1)).as_slice())?;
        }
        let mut by_tile: Vec<(u32, u64)> = w.nodes.iter().enumerate().map(|(i, &(la, lo))| (tile(la, lo), i as u64 + 1)).collect();
        by_tile.sort_unstable();
        let mut node_tile = tx.open_table(NODE_TILE)?;
        for k in by_tile {
            node_tile.insert(k, ())?;
        }
        let (mut way, mut way_node) = (tx.open_table(WAY)?, tx.open_table(WAY_NODE)?);
        tx.open_table(OLD)?;
        for i in 0..w.nodes.len() / WAY_NODES {
            way.insert(i as u64 + 1, way_blob(i).as_slice())?;
        }
        for i in 0..w.nodes.len() / WAY_NODES {
            for n in way_nodes(i) {
                way_node.insert((n, i as u64 + 1), ())?;
            }
        }
    }
    tx.commit()?;
    drop(db);
    println!("import: {:.1} s, file {} MB", t.elapsed().as_secs_f64(), std::fs::metadata(path)?.len() >> 20);

    let db = Database::builder().set_cache_size(CACHE).open(path)?;
    let (mut ms, mut found) = (vec![], 0);
    for k in 0..200 {
        let b = town_box(w.towns[k * 7919 % w.towns.len()]);
        let t = Instant::now();
        let tx = db.begin_read()?;
        let (node, node_tile, way, way_node) = (tx.open_table(NODE)?, tx.open_table(NODE_TILE)?, tx.open_table(WAY)?, tx.open_table(WAY_NODE)?);
        let mut nodes: std::collections::HashMap<u64, Vec<u8>> = Default::default();
        for tile in tiles_of(b) {
            for e in node_tile.range((tile, 0)..=(tile, u64::MAX))? {
                let id = e?.0.value().1;
                let v = node.get(id)?.unwrap();
                let v = v.value();
                let (la, lo) = (i32::from_le_bytes(v[..4].try_into()?), i32::from_le_bytes(v[4..8].try_into()?));
                if la >= b[0] && la <= b[2] && lo >= b[1] && lo <= b[3] {
                    nodes.insert(id, v.to_vec());
                }
            }
        }
        let mut ways = std::collections::HashSet::new();
        for &n in nodes.keys() {
            for e in way_node.range((n, 0)..=(n, u64::MAX))? {
                ways.insert(e?.0.value().1);
            }
        }
        for &id in &ways {
            for n in blob_nodes(way.get(id)?.unwrap().value()) {
                if !nodes.contains_key(&n) {
                    nodes.insert(n, node.get(n)?.unwrap().value().to_vec());
                }
            }
        }
        ms.push(t.elapsed().as_secs_f64() * 1e3);
        found = nodes.len() + ways.len();
    }
    report("map call", ms, found);
    let mut ms = vec![];
    for k in 0..15 {
        let first = (k * 6871 % w.towns.len()) * TOWN_NODES;
        let t = Instant::now();
        let tx = db.begin_write()?;
        {
            let (mut node, mut node_tile, mut old) = (tx.open_table(NODE)?, tx.open_table(NODE_TILE)?, tx.open_table(OLD)?);
            for i in first..first + 10_000 {
                let id = i as u64 + 1;
                let data = node.get(id)?.unwrap().value().to_vec();
                let (la, lo, v) = (i32::from_le_bytes(data[..4].try_into()?), i32::from_le_bytes(data[4..8].try_into()?), u32::from_le_bytes(data[8..12].try_into()?));
                old.insert((0, id, v), data.as_slice())?;
                node.insert(id, node_value(la + 5000, lo + 5000, v + 1, &data[16..]).as_slice())?;
                node_tile.remove((tile(la, lo), id))?;
                node_tile.insert((tile(la + 5000, lo + 5000), id), ())?;
            }
        }
        tx.commit()?;
        ms.push(t.elapsed().as_secs_f64() * 1e3);
    }
    report("upload of 10,000 moved nodes", ms, 10_000);
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let count: usize = args[2].parse::<usize>().unwrap() * 1_000_000;
    let w = world(count);
    println!("== {} with {} M nodes, {} M ways", args[1], count / 1_000_000, count as f64 / WAY_NODES as f64 / 1e6);
    let path = format!("bench.{}", args[1]);
    let _ = std::fs::remove_file(&path);
    if args[1] == "sqlite" { sqlite(&w, &path).unwrap() } else { redb(&w, &path).unwrap() }
}
