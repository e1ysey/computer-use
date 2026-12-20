/**
 * Minimal VP8L (WebP lossless) decoder used by the tests to prove that
 * src/shared/webp.js is pixel-exact. Mirrors RFC 9649 §3.4–3.7 for the subset
 * the encoder produces: SUBTRACT_GREEN (or no transform), one prefix-code
 * group, no colour cache, no meta prefix codes.
 */

const CL_ORDER = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const DIST_OFFSETS = [
  0, 1, 1, 0, 1, 1, -1, 1, 0, 2, 2, 0, 1, 2, -1, 2, 2, 1, -2, 1, 2, 2, -2, 2, 0, 3, 3, 0, 1, 3, -1, 3, 3, 1, -3, 1, 2, 3, -2, 3,
  3, 2, -3, 2, 0, 4, 4, 0, 1, 4, -1, 4, 4, 1, -4, 1, 3, 3, -3, 3, 2, 4, -2, 4, 4, 2, -4, 2, 0, 5, 3, 4, -3, 4, 4, 3, -4, 3, 5, 0,
  1, 5, -1, 5, 5, 1, -5, 1, 2, 5, -2, 5, 5, 2, -5, 2, 4, 4, -4, 4, 3, 5, -3, 5, 5, 3, -5, 3, 0, 6, 6, 0, 1, 6, -1, 6, 6, 1, -6, 1,
  2, 6, -2, 6, 6, 2, -6, 2, 4, 5, -4, 5, 5, 4, -5, 4, 3, 6, -3, 6, 6, 3, -6, 3, 0, 7, 7, 0, 1, 7, -1, 7, 5, 5, -5, 5, 7, 1, -7, 1,
  4, 6, -4, 6, 6, 4, -6, 4, 2, 7, -2, 7, 7, 2, -7, 2, 3, 7, -3, 7, 7, 3, -7, 3, 5, 6, -5, 6, 6, 5, -6, 5, 8, 0, 4, 7, -4, 7, 7, 4,
  -7, 4, 8, 1, 8, 2, 6, 6, -6, 6, 8, 3, 5, 7, -5, 7, 7, 5, -7, 5, 8, 4, 6, 7, -6, 7, 7, 6, -7, 6, 8, 5, 7, 7, -7, 7, 8, 6, 8, 7,
];

class BitReader {
  constructor(buf) {
    this.buf = buf;
    this.bytePos = 0;
    this.bitPos = 0;
  }
  read(bits) {
    let v = 0;
    for (let i = 0; i < bits; i++) {
      if (this.bytePos >= this.buf.length) throw new Error("VP8L: out of data");
      const b = (this.buf[this.bytePos] >>> this.bitPos) & 1;
      v |= b << i;
      this.bitPos++;
      if (this.bitPos === 8) {
        this.bitPos = 0;
        this.bytePos++;
      }
    }
    return v >>> 0;
  }
}

/** Canonical Huffman code from code lengths (max 15 bits). */
function buildCode(lengths) {
  let used = 0;
  for (const l of lengths) if (l > 0) used++;
  // Single leaf: 0 bits consumed (RFC 9649 §3.7.2.1).
  if (used === 1) {
    let sym = 0;
    for (let i = 0; i < lengths.length; i++) if (lengths[i] > 0) sym = i;
    return { single: sym, byLen: null, map: null, counts: null };
  }
  if (used === 0) throw new Error("VP8L: empty prefix code");
  const maxLen = Math.max(...lengths);
  const bl = new Array(maxLen + 1).fill(0);
  for (const l of lengths) if (l > 0) bl[l]++;
  // Canonical first-code recurrence: firstCode[bits] = (firstCode[bits-1] + bl[bits-1]) << 1.
  const next = new Array(maxLen + 1).fill(0);
  let code = 0;
  let prev = 0;
  for (let bits = 1; bits <= maxLen; bits++) {
    code = (code + prev) << 1;
    next[bits] = code;
    prev = bl[bits];
  }
  const map = new Map();
  for (let s = 0; s < lengths.length; s++) {
    const l = lengths[s];
    if (l === 0) continue;
    map.set(`${l}:${next[l]}`, s);
    next[l]++;
  }
  return { single: -1, maxLen, map, bl };
}

function readSymbol(br, h) {
  if (h.single >= 0) return h.single;
  let code = 0;
  for (let len = 1; len <= h.maxLen; len++) {
    code = (code << 1) | br.read(1);
    const s = h.map.get(`${len}:${code}`);
    if (s !== undefined) return s;
  }
  throw new Error("VP8L: invalid Huffman code");
}

function readPrefixCode(br, alphabetSize) {
  const lengths = new Array(alphabetSize).fill(0);
  const simple = br.read(1);
  if (simple === 1) {
    const numSymbols = br.read(1) + 1;
    const isFirst8 = br.read(1);
    const s0 = br.read(1 + 7 * isFirst8);
    lengths[s0] = 1;
    if (numSymbols === 2) {
      const s1 = br.read(8);
      lengths[s1] = 1;
    }
    return buildCode(lengths);
  }
  const numCl = 4 + br.read(4);
  const clLengths = new Array(19).fill(0);
  for (let i = 0; i < numCl; i++) clLengths[CL_ORDER[i]] = br.read(3);
  const cl = buildCode(clLengths);
  let maxSymbol = alphabetSize;
  if (br.read(1) === 1) {
    const lengthNbits = 2 + 2 * br.read(3);
    maxSymbol = 2 + br.read(lengthNbits);
  }
  let i = 0;
  let prev = 0;
  while (i < maxSymbol && i < alphabetSize) {
    const s = readSymbol(br, cl);
    if (s < 16) {
      lengths[i++] = s;
      if (s !== 0) prev = s;
    } else if (s === 16) {
      const rep = 3 + br.read(2);
      for (let k = 0; k < rep && i < alphabetSize; k++) lengths[i++] = prev;
    } else if (s === 17) {
      const rep = 3 + br.read(3);
      for (let k = 0; k < rep && i < alphabetSize; k++) lengths[i++] = 0;
    } else {
      const rep = 11 + br.read(7);
      for (let k = 0; k < rep && i < alphabetSize; k++) lengths[i++] = 0;
    }
  }
  return buildCode(lengths);
}

function prefixValue(br, prefix) {
  if (prefix < 4) return prefix + 1;
  const extraBits = (prefix - 2) >> 1;
  const offset = (2 + (prefix & 1)) << extraBits;
  return offset + br.read(extraBits) + 1;
}

/**
 * @param {Uint8Array|Buffer} file complete WebP file
 * @returns {{width: number, height: number, rgba: Buffer}}
 */
export function decodeWebp(file) {
  if (file.subarray(0, 4).toString("ascii") !== "RIFF" || file.subarray(8, 12).toString("ascii") !== "WEBP") {
    throw new Error("not a RIFF/WEBP file");
  }
  const fourcc = file.subarray(12, 16).toString("ascii");
  if (fourcc !== "VP8L") throw new Error(`unsupported WebP chunk ${fourcc}`);
  const chunkSize = file.readUInt32LE(16);
  const payload = file.subarray(20, 20 + chunkSize);
  if (payload[0] !== 0x2f) throw new Error("bad VP8L signature");
  const br = new BitReader(payload.subarray(1));
  const width = br.read(14) + 1;
  const height = br.read(14) + 1;
  br.read(1); // alpha_is_used hint
  const version = br.read(3);
  if (version !== 0) throw new Error(`VP8L version ${version}`);

  let subtractGreen = false;
  while (br.read(1) === 1) {
    const type = br.read(2);
    if (type === 2) subtractGreen = true;
    else throw new Error(`VP8L: transform ${type} not supported by the test decoder`);
  }
  const colorCache = br.read(1);
  if (colorCache) throw new Error("VP8L: colour cache not supported by the test decoder");
  const meta = br.read(1);
  if (meta) throw new Error("VP8L: meta prefix codes not supported by the test decoder");

  const green = readPrefixCode(br, 280);
  const red = readPrefixCode(br, 256);
  const blue = readPrefixCode(br, 256);
  const alpha = readPrefixCode(br, 256);
  const dist = readPrefixCode(br, 40);

  const n = width * height;
  const px = new Uint32Array(n);
  let pos = 0;
  while (pos < n) {
    const s = readSymbol(br, green);
    if (s < 256) {
      const g = s;
      const r = readSymbol(br, red);
      const b = readSymbol(br, blue);
      const a = readSymbol(br, alpha);
      px[pos++] = ((a << 24) | (r << 16) | (g << 8) | b) >>> 0;
    } else if (s < 280) {
      const len = prefixValue(br, s - 256);
      const dc = prefixValue(br, readSymbol(br, dist));
      let d;
      if (dc <= 120) {
        const xi = DIST_OFFSETS[(dc - 1) * 2];
        const yi = DIST_OFFSETS[(dc - 1) * 2 + 1];
        d = xi + yi * width;
        if (d < 1) d = 1;
      } else {
        d = dc - 120;
      }
      if (d > pos || pos + len > n) throw new Error("VP8L: bad back-reference");
      for (let k = 0; k < len; k++) px[pos + k] = px[pos + k - d];
      pos += len;
    } else {
      throw new Error("VP8L: unexpected green symbol");
    }
  }

  const out = Buffer.alloc(n * 4);
  for (let i = 0; i < n; i++) {
    const P = px[i];
    let r = (P >>> 16) & 0xff;
    const g = (P >>> 8) & 0xff;
    let b = P & 0xff;
    const a = P >>> 24;
    if (subtractGreen) {
      r = (r + g) & 0xff;
      b = (b + g) & 0xff;
    }
    out[i * 4] = r;
    out[i * 4 + 1] = g;
    out[i * 4 + 2] = b;
    out[i * 4 + 3] = a;
  }
  return { width, height, rgba: out };
}

/** RGBA buffer → RGB (drop alpha) for comparisons against RGB inputs. */
export function rgbaToRgb(rgba) {
  const n = rgba.length / 4;
  const out = Buffer.alloc(n * 3);
  for (let i = 0; i < n; i++) {
    out[i * 3] = rgba[i * 4];
    out[i * 3 + 1] = rgba[i * 4 + 1];
    out[i * 3 + 2] = rgba[i * 4 + 2];
  }
  return out;
}
