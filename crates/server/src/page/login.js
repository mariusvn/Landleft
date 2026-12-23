
'use strict';
// Proves that the password is known without sending it: SCRAM-SHA-256 (RFC 5802), whose message is the number of the page.
// Browsers keep `crypto.subtle` from pages without HTTPS: SHA-256 is written here.
const K = new Int32Array(64), START = new Int32Array(8), W = new Int32Array(64);
for (let number = 2, found = 0; found < 64; number++) {
  let isPrime = true;
  for (let divisor = 2; divisor * divisor <= number; divisor++) if (number % divisor === 0) isPrime = false;
  if (!isPrime) continue;
  if (found < 8) START[found] = Math.sqrt(number) * 2 ** 32;
  K[found++] = Math.cbrt(number) * 2 ** 32;
}

// adds to the state the block whose 16 words are in W
function compress(state) {
  for (let i = 16; i < 64; i++) {
    const p = W[i - 15], q = W[i - 2];
    W[i] = W[i - 16] + W[i - 7] + ((p >>> 7 | p << 25) ^ (p >>> 18 | p << 14) ^ p >>> 3) + ((q >>> 17 | q << 15) ^ (q >>> 19 | q << 13) ^ q >>> 10);
  }
  let [a, b, c, d, e, f, g, h] = state;
  for (let i = 0; i < 64; i++) {
    const s = h + ((e >>> 6 | e << 26) ^ (e >>> 11 | e << 21) ^ (e >>> 25 | e << 7)) + (e & f ^ ~e & g) + K[i] + W[i] | 0;
    const t = ((a >>> 2 | a << 30) ^ (a >>> 13 | a << 19) ^ (a >>> 22 | a << 10)) + (a & b ^ a & c ^ b & c) | 0;
    h = g; g = f; f = e; e = d + s | 0; d = c; c = b; b = a; a = s + t | 0;
  }
  state[0] += a; state[1] += b; state[2] += c; state[3] += d; state[4] += e; state[5] += f; state[6] += g; state[7] += h;
}
function toBytes(words) {
  const view = new DataView(new ArrayBuffer(words.length * 4));
  words.forEach((word, i) => view.setInt32(i * 4, word));
  return new Uint8Array(view.buffer);
}
function addBlocks(state, bytes) {
  const view = new DataView(bytes.buffer);
  for (let at = 0; at < bytes.length; at += 64) {
    for (let i = 0; i < 16; i++) W[i] = view.getInt32(at + i * 4);
    compress(state);
  }
  return state;
}
// `before`: the bytes that `start` already holds
function sha256(bytes, start = START, before = 0) {
  const padded = new Uint8Array(Math.ceil((bytes.length + 9) / 64) * 64);
  padded.set(bytes);
  padded[bytes.length] = 0x80;
  new DataView(padded.buffer).setUint32(padded.length - 4, (before + bytes.length) * 8);
  return addBlocks(start.slice(), padded);
}
// the two states every HMAC of this key starts from
function keyStates(key) {
  const block = new Uint8Array(64);
  block.set(key.length > 64 ? toBytes(sha256(key)) : key);
  return [0x36, 0x5c].map(pad => addBlocks(START.slice(), block.map(byte => byte ^ pad)));
}
function hmac([inner, outer], message) {
  return sha256(toBytes(sha256(message, inner, 64)), outer, 64);
}
function pbkdf2(password, salt, rounds) {
  const states = keyStates(password);
  let last = hmac(states, new Uint8Array([...salt, 0, 0, 0, 1]));
  const total = last.slice();
  for (let round = 1; round < rounds; round++) {
    for (const start of states) {
      W.set(last);
      W[8] = 0x80000000;
      W.fill(0, 9, 15);
      W[15] = 96 * 8;
      last = start.slice();
      compress(last);
    }
    for (let i = 0; i < 8; i++) total[i] ^= last[i];
  }
  return toBytes(total);
}
function prove(password, salt, rounds, message) {
  const text = new TextEncoder();
  const clientKey = hmac(keyStates(pbkdf2(text.encode(password), salt, rounds)), text.encode('Client Key'));
  const signature = hmac(keyStates(toBytes(sha256(toBytes(clientKey)))), text.encode(message));
  return btoa(String.fromCharCode(...toBytes(clientKey.map((word, i) => word ^ signature[i]))));
}

const form = document.getElementById('login');
form?.addEventListener('submit', async event => {
  if (event.submitter?.name === 'refuse') return;
  event.preventDefault();
  const { page, name, proof, allow } = form.elements;
  if (allow.disabled) return;
  allow.disabled = true;
  allow.textContent = form.dataset.working;
  try {
    const answer = await fetch('/oauth2/salt', { method: 'POST', body: new URLSearchParams({ name: name.value }) });
    const salt = Uint8Array.from(atob(await answer.text()), letter => letter.charCodeAt());
    // lets the button change first: what follows takes a moment
    await new Promise(resolve => setTimeout(resolve, 30));
    proof.value = prove(document.getElementById('password').value, salt, +form.dataset.rounds, page.value);
  } catch { /* sent without a proof: the server, or its absence, then says what is wrong */ }
  form.submit();
});
