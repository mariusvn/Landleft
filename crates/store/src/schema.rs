//! The tables. Current objects have their own, fast to read by number and by place; every superseded version goes to
//! `old_version` and never leaves it.

/// "LLFT", in the header of the file: tells a world from any other SQLite database.
pub const APPLICATION_ID: i32 = 0x4C4C_4654;
/// Goes up with each change of these tables; `World::open` then has to convert older files.
pub const VERSION: i32 = 1;

pub const TABLES: &str = "
-- names, limits and totals of the world
CREATE TABLE setting(name TEXT PRIMARY KEY, value) WITHOUT ROWID;

-- one row per upload; `at` in milliseconds never goes back
CREATE TABLE revision(id INTEGER PRIMARY KEY, at INTEGER NOT NULL, changeset INTEGER NOT NULL);
CREATE INDEX revision_at ON revision(at);
CREATE INDEX revision_changeset ON revision(changeset);

CREATE TABLE changeset(
    id INTEGER PRIMARY KEY, user INTEGER NOT NULL, opened INTEGER NOT NULL, closed INTEGER, tags BLOB NOT NULL,
    created INTEGER NOT NULL DEFAULT 0, modified INTEGER NOT NULL DEFAULT 0, deleted INTEGER NOT NULL DEFAULT 0,
    min_lat INTEGER, min_lon INTEGER, max_lat INTEGER, max_lon INTEGER);

-- `square`: see square.rs; `tags` is NULL for the many nodes that have none
CREATE TABLE node(
    id INTEGER PRIMARY KEY, version INTEGER NOT NULL, revision INTEGER NOT NULL, visible INTEGER NOT NULL,
    lat INTEGER NOT NULL, lon INTEGER NOT NULL, square INTEGER NOT NULL, tags BLOB);
CREATE TABLE way(
    id INTEGER PRIMARY KEY, version INTEGER NOT NULL, revision INTEGER NOT NULL, visible INTEGER NOT NULL,
    nodes BLOB NOT NULL, tags BLOB);
CREATE TABLE relation(
    id INTEGER PRIMARY KEY, version INTEGER NOT NULL, revision INTEGER NOT NULL, visible INTEGER NOT NULL,
    members BLOB NOT NULL, tags BLOB);

-- which visible ways use a node, which visible relations have an object as a member
CREATE TABLE way_node(node INTEGER, way INTEGER, PRIMARY KEY(node, way)) WITHOUT ROWID;
CREATE TABLE relation_member(kind INTEGER, member INTEGER, relation INTEGER, PRIMARY KEY(kind, member, relation)) WITHOUT ROWID;

-- superseded versions, valid from `revision` until the revision `until`, that one excluded
CREATE TABLE old_version(
    kind INTEGER, id INTEGER, version INTEGER, revision INTEGER NOT NULL, until INTEGER NOT NULL, visible INTEGER NOT NULL,
    data BLOB NOT NULL, tags BLOB, PRIMARY KEY(kind, id, version)) WITHOUT ROWID;

-- the versions each upload made (not those of an import, which are all the objects it brought)
CREATE TABLE change(revision INTEGER, kind INTEGER, id INTEGER, version INTEGER, PRIMARY KEY(revision, kind, id, version)) WITHOUT ROWID;

-- how many visible objects carry a tag; `value` is '' for the total of a key (see `counted_value`)
CREATE TABLE tag_use(key TEXT, value TEXT, uses INTEGER NOT NULL, PRIMARY KEY(key, value)) WITHOUT ROWID;

-- What is drawn (see shape.rs), prepared from the objects by each upload. An object has at most one row per band of zooms;
-- `zoom`, the first one where it shows, tells which. After an import, neighbours on the map follow each other.
CREATE TABLE shape(id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, object INTEGER NOT NULL, revision INTEGER NOT NULL, zoom INTEGER NOT NULL, data BLOB NOT NULL);
CREATE VIRTUAL TABLE shape_box USING rtree_i32(id, min_x, max_x, min_y, max_y, min_zoom, max_zoom);

-- Coastlines (see shape/coast.rs). `ring`: the lowest way of the closed ring it is in, NULL when it is loose. Land and sea
-- are in `shape` too, with the kind 3, or 4 when they are kept from before a coast was broken.
CREATE TABLE coast_way(way INTEGER PRIMARY KEY, first INTEGER NOT NULL, last INTEGER NOT NULL, ring INTEGER);
CREATE INDEX coast_way_first ON coast_way(first);
CREATE INDEX coast_way_last ON coast_way(last);
CREATE INDEX coast_way_ring ON coast_way(ring);
-- `depth`: how many rings are around; x, y: a point inside, to tell that
CREATE TABLE coast_ring(
    kept INTEGER, way INTEGER, depth INTEGER NOT NULL, area INTEGER NOT NULL, x REAL NOT NULL, y REAL NOT NULL, PRIMARY KEY(kept, way)) WITHOUT ROWID;
CREATE INDEX coast_ring_y ON coast_ring(y);
CREATE INDEX coast_ring_area ON coast_ring(area);
-- the ways a kept shape was made of
CREATE TABLE kept_way(way INTEGER PRIMARY KEY, ring INTEGER NOT NULL);
CREATE INDEX kept_way_ring ON kept_way(ring);

-- superseded shapes, drawn from `revision` until the revision `until`, that one excluded. Apart, so that the present never
-- reads them. `data` may only hold what differs from the shape that came next (see blob.rs, `splice`).
CREATE TABLE old_shape(
    id INTEGER PRIMARY KEY, kind INTEGER NOT NULL, object INTEGER NOT NULL, revision INTEGER NOT NULL, until INTEGER NOT NULL,
    zoom INTEGER NOT NULL, data BLOB NOT NULL);
CREATE INDEX old_shape_object ON old_shape(kind, object, revision);
CREATE VIRTUAL TABLE old_shape_box USING rtree_i32(id, min_x, max_x, min_y, max_y, min_zoom, max_zoom, first_revision, last_revision);

-- where each upload changed the drawing, and at which zooms
CREATE TABLE redrawn(
    revision INTEGER, number INTEGER, min_x INTEGER NOT NULL, min_y INTEGER NOT NULL, max_x INTEGER NOT NULL, max_y INTEGER NOT NULL,
    first_zoom INTEGER NOT NULL, last_zoom INTEGER NOT NULL, PRIMARY KEY(revision, number)) WITHOUT ROWID;

CREATE TABLE user(
    id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE, role TEXT NOT NULL, password TEXT,
    disabled INTEGER NOT NULL DEFAULT 0, created INTEGER NOT NULL, last_visit INTEGER);
CREATE TABLE token(
    hash BLOB PRIMARY KEY, user INTEGER NOT NULL, purpose TEXT NOT NULL, created INTEGER NOT NULL) WITHOUT ROWID;
";

/// Built apart: an import fills the table first, which is much faster.
pub const NODE_SQUARE_INDEX: &str = "CREATE INDEX node_square ON node(square) WHERE visible;";
/// Also built apart by an import.
pub const SHAPE_OBJECT_INDEX: &str = "CREATE INDEX shape_object ON shape(kind, object);";
