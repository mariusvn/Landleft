
'use strict';
const TILE = 256, LAST = 20, WORLD = 2 ** 32;
// a change shows at most this far, in pixels, from where it is; and a block of 8 x 8 tiles is drawn as a whole
const MARGIN = 1030, BLOCK = 8;
const map = document.getElementById('map'), choice = document.getElementById('style'), live = document.getElementById('live');
const scale = devicePixelRatio > 1.25 ? 2 : 1;
// the middle of the view, as parts of the world, and its zoom, with decimals while it moves
let x = 0.5, y = 0.5, zoom = 2;
let layers = [], revision = +document.body.dataset.revision, moving = 0;

const clamp = (value, low, high) => Math.min(high, Math.max(low, value));
const side = z => TILE * 2 ** z;
const latitude = row => Math.atan(Math.sinh(Math.PI * (1 - 2 * row))) * 180 / Math.PI;
const row = degrees => (1 - Math.asinh(Math.tan(degrees * Math.PI / 180)) / Math.PI) / 2;

// ---- where to start: the address of the page, the first view chosen for this world, or the whole of it

function readAddress(address = location.hash.slice(1)) {
  const [z, lat, lon, style] = address.split('/');
  if ([...choice.options].some(option => option.value === decodeURIComponent(style || ''))) choice.value = decodeURIComponent(style);
  if (lon === undefined || ![z, lat, lon].every(text => text !== '' && isFinite(text))) return false;
  [zoom, x, y] = [clamp(Math.round(z), 0, LAST), clamp(lon / 360 + 0.5, 0, 1), clamp(row(clamp(+lat, -85, 85)), 0, 1)];
  return true;
}
function writeAddress() {
  const digits = Math.max(2, Math.ceil(zoom / 3));
  history.replaceState(null, '', `#${Math.round(zoom)}/${latitude(y).toFixed(digits)}/${((x - 0.5) * 360).toFixed(digits)}/${encodeURIComponent(choice.value)}`);
}
function showAll() {
  const frame = document.body.dataset.frame.split(' ').map(Number);
  if (frame.length < 4) return;
  const [left, top, right, bottom] = frame.map(place => place / WORLD);
  [x, y] = [(left + right) / 2, (top + bottom) / 2];
  const fits = Math.log2(Math.min((map.clientWidth - 40) / Math.max(right - left, 1e-9), (map.clientHeight - 40) / Math.max(bottom - top, 1e-9)) / TILE);
  zoom = clamp(Math.floor(fits), 1, 17);
}

// ---- tiles: a layer for each zoom and style, the older ones shown until the new one is complete

function layerFor(z, style) {
  let layer = layers.find(layer => layer.z === z && layer.style === style);
  if (!layer) {
    layer = { z, style, tiles: new Map(), box: map.appendChild(document.createElement('div')) };
    layer.box.className = 'layer';
  } else map.appendChild(layer.box);
  layers = layers.filter(other => other !== layer).concat(layer);
  return layer;
}
function load(layer, tile) {
  tile.stop?.abort();
  const stop = tile.stop = new AbortController();
  // asked about each time: the browser then only receives what changed
  fetch(`tiles/${encodeURIComponent(layer.style)}/${layer.z}/${tile.x}/${tile.y}${scale === 2 ? '@2x' : ''}.png`, { cache: 'no-cache', signal: stop.signal })
    .then(answer => answer.ok ? answer.blob() : Promise.reject(answer.status))
    .then(blob => {
      const next = new Image(TILE, TILE), address = URL.createObjectURL(blob);
      next.alt = '';
      next.draggable = false;
      next.src = address;
      return next.decode().finally(() => URL.revokeObjectURL(address)).then(() => {
        if (stop.signal.aborted) return;
        next.style.transform = `translate(${tile.x * TILE - layer.left}px,${tile.y * TILE - layer.top}px)`;
        tile.image?.remove();
        tile.image = layer.box.appendChild(next);
        tile.done = true;
        tidy();
      });
    })
    .catch(() => {
      if (stop.signal.aborted) return;
      // the server is away or cannot draw it: what is under stays, and it is asked for again later
      tile.done = true;
      tile.failed = true;
      tidy();
    });
}
function drop(layer) {
  layer.tiles.forEach(tile => tile.stop?.abort());
  layer.box.remove();
}
/** Older layers go once the current one covers them. */
function tidy() {
  const top = layers[layers.length - 1];
  if (moving || layers.length < 2 || ![...top.tiles.values()].every(tile => tile.done)) return;
  layers.slice(0, -1).forEach(drop);
  layers = [top];
}
function draw() {
  const [width, height] = [map.clientWidth, map.clientHeight];
  const layer = layerFor(clamp(Math.round(zoom), 0, LAST), choice.value);
  const size = side(layer.z), count = 2 ** layer.z, shown = 2 ** (layer.z - zoom);
  const first = (centre, length) => Math.max(0, Math.floor((centre * size - length / 2 * shown) / TILE));
  const last = (centre, length) => Math.min(count - 1, Math.floor((centre * size + length / 2 * shown) / TILE));
  const [left, right, top, bottom] = [first(x, width), last(x, width), first(y, height), last(y, height)];
  // positions are counted from a near place: a browser has no pixel 200,000,000
  if (layer.left === undefined) [layer.left, layer.top] = [left * TILE, top * TILE];
  const missing = [];
  for (let row = top; row <= bottom; row++) for (let column = left; column <= right; column++) {
    const key = `${column}/${row}`;
    if (!layer.tiles.has(key)) {
      const tile = { x: column, y: row };
      layer.tiles.set(key, tile);
      missing.push(tile);
    }
  }
  layer.tiles.forEach((tile, key) => {
    if (tile.x < left - 1 || tile.x > right + 1 || tile.y < top - 1 || tile.y > bottom + 1) {
      tile.stop?.abort();
      tile.image?.remove();
      layer.tiles.delete(key);
    }
  });
  // the middle first
  const distance = tile => Math.hypot(tile.x + 0.5 - x * count, tile.y + 0.5 - y * count);
  missing.sort((a, b) => distance(a) - distance(b)).forEach(tile => load(layer, tile));
  for (const layer of layers) {
    if (layer.left === undefined) continue;
    const factor = 2 ** (zoom - layer.z), whole = side(zoom);
    const place = (centre, length, origin) => { const at = length / 2 - centre * whole + origin * factor; return moving ? at : Math.round(at); };
    layer.box.style.transform = `translate(${place(x, width, layer.left)}px,${place(y, height, layer.top)}px) scale(${factor})`;
  }
  map.style.background = choice.selectedOptions[0].dataset.ground;
  drawScale();
  tidy();
}
function drawScale() {
  const metres = 40075016.686 * Math.cos(latitude(y) * Math.PI / 180) / side(zoom), most = metres * 110;
  const power = 10 ** Math.floor(Math.log10(most)), length = [5, 2, 1].find(step => step * power <= most) * power;
  const bar = document.querySelector('#scale span');
  bar.style.width = `${length / metres}px`;
  bar.textContent = length >= 1000 ? `${length / 1000} km` : `${length} m`;
}
let waiting = false;
function drawSoon() {
  if (!waiting) requestAnimationFrame(() => { waiting = false; draw(); });
  waiting = true;
}

// ---- moving

const keep = () => { [x, y, zoom] = [clamp(x, 0, 1), clamp(y, 0, 1), clamp(zoom, 0, LAST)]; };
/** Changes the zoom, a point of the window staying on the same place. */
function zoomAt(target, px, py) {
  target = clamp(target, 0, LAST);
  const [dx, dy] = [px - map.clientWidth / 2, py - map.clientHeight / 2];
  const change = 1 / side(zoom) - 1 / side(target);
  [x, y, zoom] = [x + dx * change, y + dy * change, target];
  keep();
}
let goal = null;
function glide(target, px = map.clientWidth / 2, py = map.clientHeight / 2) {
  const running = goal !== null;
  goal = { zoom: clamp(Math.round(target), 0, LAST), px, py };
  if (running) return;
  moving++;
  const still = matchMedia('(prefers-reduced-motion: reduce)').matches;
  const step = () => {
    const left = goal.zoom - zoom;
    const arrived = still || Math.abs(left) < 0.02;
    zoomAt(arrived ? goal.zoom : zoom + left * 0.28, goal.px, goal.py);
    if (arrived) { goal = null; moving--; writeAddress(); } else requestAnimationFrame(step);
    draw();
  };
  step();
}
let wheel = 0;
map.addEventListener('wheel', event => {
  event.preventDefault();
  wheel += event.deltaY * (event.deltaMode ? 33 : 1) * (event.ctrlKey ? 4 : 1);
  if (Math.abs(wheel) < 60) return;
  glide((goal?.zoom ?? zoom) - Math.sign(wheel), event.clientX, event.clientY);
  wheel = 0;
}, { passive: false });

const fingers = new Map();
const spread = () => { const [a, b] = [...fingers.values()]; return { x: (a.x + b.x) / 2, y: (a.y + b.y) / 2, size: Math.hypot(a.x - b.x, a.y - b.y) }; };
map.addEventListener('pointerdown', event => {
  if (event.button) return;
  if (!fingers.size) { moving++; map.classList.add('held'); }
  map.setPointerCapture(event.pointerId);
  fingers.set(event.pointerId, { x: event.clientX, y: event.clientY });
});
map.addEventListener('pointermove', event => {
  const finger = fingers.get(event.pointerId);
  if (!finger) return;
  const before = fingers.size === 2 ? spread() : finger;
  const from = { ...before };
  [finger.x, finger.y] = [event.clientX, event.clientY];
  const to = fingers.size === 2 ? spread() : finger;
  x -= (to.x - from.x) / side(zoom);
  y -= (to.y - from.y) / side(zoom);
  if (fingers.size === 2 && from.size > 0) zoomAt(zoom + Math.log2(to.size / from.size), to.x, to.y);
  keep();
  drawSoon();
});
const release = event => {
  if (!fingers.delete(event.pointerId) || fingers.size) return;
  map.classList.remove('held');
  moving--;
  if (zoom % 1) glide(zoom); else { draw(); writeAddress(); }
};
map.addEventListener('pointerup', release);
map.addEventListener('pointercancel', release);
map.addEventListener('dblclick', event => glide(zoom + 1, event.clientX, event.clientY));
document.getElementById('in').onclick = () => glide((goal?.zoom ?? zoom) + 1);
document.getElementById('out').onclick = () => glide((goal?.zoom ?? zoom) - 1);
map.addEventListener('keydown', event => {
  const move = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[event.key];
  if (event.ctrlKey || event.metaKey || event.altKey) return;
  if (move) { x += move[0] * 160 / side(zoom); y += move[1] * 160 / side(zoom); keep(); draw(); writeAddress(); }
  else if (event.key === '+' || event.key === '=') glide((goal?.zoom ?? zoom) + 1);
  else if (event.key === '-') glide((goal?.zoom ?? zoom) - 1);
  else return;
  event.preventDefault();
});
choice.onchange = () => { draw(); writeAddress(); map.focus(); };
addEventListener('resize', drawSoon);
addEventListener('hashchange', () => { if (readAddress()) draw(); });

// ---- following the changes of the world

/** Asks again for the tiles that these areas may touch, or for all of them. */
function refresh(areas) {
  for (const layer of layers) layer.tiles.forEach(tile => {
    const block = at => at - at % BLOCK, unit = WORLD / side(layer.z);
    const [left, top] = [(block(tile.x) * TILE - MARGIN) * unit, (block(tile.y) * TILE - MARGIN) * unit];
    const size = (BLOCK * TILE + 2 * MARGIN) * unit;
    const touches = area => area[4] <= layer.z && area[5] >= layer.z && area[0] <= left + size && area[2] >= left && area[1] <= top + size && area[3] >= top;
    if (tile.failed || !areas || areas.some(touches)) { tile.failed = false; load(layer, tile); }
  });
}
function follow() {
  const events = new EventSource('live');
  const show = on => { live.classList.toggle('on', on); live.textContent = on ? live.dataset.on : live.dataset.off; };
  let late = [], timer = 0, isFirst = true;
  show(false);
  events.onmessage = message => {
    const change = JSON.parse(message.data);
    show(true);
    if ('now' in change) {
      // after a silence, anything may have changed, the style too
      late = isFirst && change.now === revision ? late : null;
      [isFirst, revision] = [false, change.now];
    } else {
      late = change.areas && late && late.concat(change.areas);
      revision = change.revision;
    }
    // several uploads in a row are one refresh
    timer ||= setTimeout(() => { refresh(late); [late, timer] = [[], 0]; }, 150);
  };
  events.onerror = () => {
    show(false);
    // refused, and not only cut: the browser gives up by itself
    if (events.readyState === EventSource.CLOSED) setTimeout(follow, 10000);
  };
}

if (!readAddress() && !readAddress(document.body.dataset.view)) showAll();
draw();
map.focus({ preventScroll: true });
follow();
