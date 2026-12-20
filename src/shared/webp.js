/**
 * Native lossless WebP (VP8L) encoder — zero dependencies, pure JavaScript.
 *
 * Emits a complete RIFF/WEBP file with a single VP8L chunk:
 *
 *   header (0x2f, 14-bit w-1, 14-bit h-1, alpha flag, version 0)
 *   → optional SUBTRACT_GREEN transform (reversible, no side data)
 *   → one prefix-code group: green+length, red, blue, alpha, distance
 *   → LZ77-coded pixel stream (literals | backward references)
 *
 * The output is pixel-exact (lossless): decode == input RGB(A) bytes.
 * Compression comes from (a) the subtract-green colour decorrelation,
 * (b) LZ77 over 32-bit transformed pixels, (c) canonical Huffman codes per
 * channel — no colour cache and no meta prefix codes, which keeps the
 * encoder small and fast while still beating PNG several times over on
 * screen content.
 *
 * Format reference: RFC 9649 §3.4–3.7 (WebP lossless bitstream).
 */

const CL_ORDER = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const CL_CODE_LIMIT = 7; // code-length code lengths are 3-bit fields
const MAX_CODE_LEN = 15;
const MAX_MATCH = 4096;
const MAX_DISTANCE = 1048576 - 128; // leave headroom for the +120 plane-code offset
const MIN_MATCH = 4;
const MAX_CHAIN = 24;
const HASH_BITS = 16;

/** LSB-first bit writer (VP8L reads bytes in order, bits LSB-first). */
class BitWriter {
  constructor(size = 1 << 15) {
    this.buf = Buffer.allocUnsafe(size);
    this.pos = 0;
    this.acc = 0;
    this.n = 0;
  }

  _byte(b) {
    if (this.pos >= this.buf.length) {
      const nb = Buffer.allocUnsafe(this.buf.length * 2);
      this.buf.copy(nb, 0, 0, this.pos);
      this.buf = nb;
    }
    this.buf[this.pos++] = b;
  }

  /** Write the low `bits` bits of `v` (bits <= 24). */
  write(v, bits) {
    if (bits <= 0) return;
    this.acc |= (v & ((1 << bits) - 1)) << this.n;
    this.n += bits;
    while (this.n >= 8) {
      this._byte(this.acc & 0xff);
      this.acc >>>= 8;
      this.n -= 8;
    }
  }

  finish() {
    if (this.n > 0) {
      this._byte(this.acc & 0xff);
      this.acc = 0;
      this.n = 0;
    }
    return this.buf.subarray(0, this.pos);
  }
}

// ------------------------------------------------------------------ LZ77 prefix codes

/** prefix code → [extra bits, offset]; value = offset + extra + 1 (RFC 9649 §3.6.2.2). */
const LZ_PREFIX = (() => {
  const offset = new Int32Array(40);
  const extra = new Uint8Array(40);
  for (let p = 0; p < 40; p++) {
    if (p < 4) {
      offset[p] = p;
      extra[p] = 0;
    } else {
      const e = (p - 2) >> 1;
      extra[p] = e;
      offset[p] = (2 + (p & 1)) << e;
    }
  }
  return { offset, extra };
})();

/** value (>= 1) → prefix code index (0..39). */
function lzPrefixFor(value) {
  const x = value - 1;
  let lo = 0;
  let hi = 39;
  while (lo < hi) {
    const mid = (lo + hi + 1) >> 1;
    if (LZ_PREFIX.offset[mid] <= x) lo = mid;
    else hi = mid - 1;
  }
  return lo;
}

/** Distance-code → neighbouring-pixel offsets (RFC 9649 §3.6.2.2.1, codes 1..120). */
const DIST_OFFSETS = [
  0, 1, 1, 0, 1, 1, -1, 1, 0, 2, 2, 0, 1, 2, -1, 2, 2, 1, -2, 1, 2, 2, -2, 2, 0, 3, 3, 0, 1, 3, -1, 3, 3, 1, -3, 1, 2, 3, -2, 3,
  3, 2, -3, 2, 0, 4, 4, 0, 1, 4, -1, 4, 4, 1, -4, 1, 3, 3, -3, 3, 2, 4, -2, 4, 4, 2, -4, 2, 0, 5, 3, 4, -3, 4, 4, 3, -4, 3, 5, 0,
  1, 5, -1, 5, 5, 1, -5, 1, 2, 5, -2, 5, 5, 2, -5, 2, 4, 4, -4, 4, 3, 5, -3, 5, 5, 3, -5, 3, 0, 6, 6, 0, 1, 6, -1, 6, 6, 1, -6, 1,
  2, 6, -2, 6, 6, 2, -6, 2, 4, 5, -4, 5, 5, 4, -5, 4, 3, 6, -3, 6, 6, 3, -6, 3, 0, 7, 7, 0, 1, 7, -1, 7, 5, 5, -5, 5, 7, 1, -7, 1,
  4, 6, -4, 6, 6, 4, -6, 4, 2, 7, -2, 7, 7, 2, -7, 2, 3, 7, -3, 7, 7, 3, -7, 3, 5, 6, -5, 6, 6, 5, -6, 5, 8, 0, 4, 7, -4, 7, 7, 4,
  -7, 4, 8, 1, 8, 2, 6, 6, -6, 6, 8, 3, 5, 7, -5, 7, 7, 5, -7, 5, 8, 4, 6, 7, -6, 7, 7, 6, -7, 6, 8, 5, 7, 7, -7, 7, 8, 6, 8, 7,
];

/** plane code (1..120 → neighbour, >120 → scan-line distance + 120) for a scan-line distance. */
function makeDistanceCoder(width) {
  const map = new Map();
  for (let i = 0; i < 120; i++) {
    const d = DIST_OFFSETS[i * 2] + DIST_OFFSETS[i * 2 + 1] * width;
    if (d >= 1 && !map.has(d)) map.set(d, i + 1);
  }
  return (dist) => {
    const c = map.get(dist);
    return c !== undefined ? c : dist + 120;
  };
}

// ------------------------------------------------------------------ Huffman

/**
 * Length-limited Huffman code lengths via package-merge (exact, always a
 * complete code). `weights` holds one weight per symbol (all > 0).
 * Returns an Int32Array of code lengths (<= maxLen).
 */
function packageMergeLengths(weights, maxLen) {
  const n = weights.length;
  if (n === 0) return new Int32Array(0);
  if (n === 1) return new Int32Array([1]);
  // Items live in parallel arrays; leaves first (ids 0..n-1).
  const iw = new Array(n * 4);
  const il = new Array(n * 4);
  const ir = new Array(n * 4);
  const isym = new Array(n * 4);
  let nextId = 0;
  const leaves = new Array(n);
  for (let s = 0; s < n; s++) {
    const id = nextId++;
    iw[id] = weights[s];
    il[id] = -1;
    ir[id] = -1;
    isym[id] = s;
    leaves[s] = id;
  }
  leaves.sort((a, b) => iw[a] - iw[b]);
  let cur = leaves.slice();
  for (let level = 2; level <= maxLen; level++) {
    const pkgs = [];
    for (let i = 0; i + 1 < cur.length; i += 2) {
      const a = cur[i];
      const b = cur[i + 1];
      const id = nextId++;
      iw[id] = iw[a] + iw[b];
      il[id] = a;
      ir[id] = b;
      isym[id] = -1;
      pkgs.push(id);
    }
    const next = [];
    let i = 0;
    let j = 0;
    while (i < leaves.length && j < pkgs.length) {
      if (iw[leaves[i]] <= iw[pkgs[j]]) next.push(leaves[i++]);
      else next.push(pkgs[j++]);
    }
    while (i < leaves.length) next.push(leaves[i++]);
    while (j < pkgs.length) next.push(pkgs[j++]);
    cur = next;
  }
  const counts = new Int32Array(n);
  const take = Math.min(cur.length, 2 * n - 2);
  const stack = [];
  for (let k = 0; k < take; k++) stack.push(cur[k]);
  while (stack.length) {
    const id = stack.pop();
    if (isym[id] >= 0) counts[isym[id]]++;
    else {
      stack.push(il[id], ir[id]);
    }
  }
  return counts;
}

/**
 * Canonical Huffman codes for a symbol histogram.
 * @returns {{lengths: Uint8Array, codes: Uint32Array, single: number}} codes are
 *   bit-reversed so they can be written LSB-first; `single` is the symbol index
 *   when the code has exactly one used symbol (such codes consume 0 bits per
 *   symbol), else -1.
 */
function buildHuffman(freqs, maxLen) {
  const n = freqs.length;
  const used = [];
  for (let i = 0; i < n; i++) if (freqs[i] > 0) used.push(i);
  const lengths = new Uint8Array(n);
  const codes = new Uint32Array(n);
  if (used.length === 0) {
    lengths[0] = 1; // empty code: coded as a single-symbol code (symbol 0)
    return { lengths, codes, single: 0 };
  }
  if (used.length === 1) {
    lengths[used[0]] = 1;
    return { lengths, codes, single: used[0] };
  }
  const weights = used.map((s) => freqs[s]);
  const lens = packageMergeLengths(weights, maxLen);
  for (let i = 0; i < used.length; i++) lengths[used[i]] = lens[i];

  // Canonical code assignment: shorter codes first, then ascending symbol.
  const bl = new Int32Array(maxLen + 1);
  for (const s of used) bl[lengths[s]]++;
  const nextCode = new Int32Array(maxLen + 1);
  let code = 0;
  for (let bits = 1; bits <= maxLen; bits++) {
    code = (code + bl[bits - 1]) << 1;
    nextCode[bits] = code;
  }
  for (let s = 0; s < n; s++) {
    const l = lengths[s];
    if (l === 0) continue;
    const c = nextCode[l]++;
    codes[s] = reverseBits(c, l);
  }
  return { lengths, codes, single: -1 };
}

function reverseBits(v, bits) {
  let r = 0;
  for (let k = 0; k < bits; k++) {
    r = (r << 1) | (v & 1);
    v >>>= 1;
  }
  return r;
}

/** Write one prefix code description (simple form when <= 2 symbols, else normal). */
function writePrefixCode(bw, huff) {
  const { lengths, codes, single } = huff;
  const used = [];
  for (let i = 0; i < lengths.length; i++) if (lengths[i] > 0) used.push(i);

  // Simple code: 1 or 2 symbols (both length 1), symbol values must be <= 255.
  if (used.length <= 2 && used.every((s) => s < 256)) {
    bw.write(1, 1);
    bw.write(used.length === 2 ? 1 : 0, 1); // num_symbols - 1
    if (used.length <= 1) {
      const s = used.length === 1 ? used[0] : 0;
      if (s <= 1) {
        bw.write(0, 1);
        bw.write(s, 1);
      } else {
        bw.write(1, 1);
        bw.write(s, 8);
      }
    } else {
      const [s0, s1] = used;
      if (s0 <= 1) {
        bw.write(0, 1);
        bw.write(s0, 1);
      } else {
        bw.write(1, 1);
        bw.write(s0, 8);
      }
      bw.write(s1, 8);
    }
    return;
  }

  // Normal code: the code lengths themselves are prefix-coded.
  const seqSym = [];
  const seqExtra = [];
  const seqBits = [];
  let i = 0;
  const n = lengths.length;
  while (i < n) {
    const v = lengths[i];
    let run = 1;
    while (i + run < n && lengths[i + run] === v) run++;
    if (v === 0) {
      let left = run;
      while (left > 0) {
        if (left >= 11) {
          const take = Math.min(138, left);
          seqSym.push(18);
          seqExtra.push(take - 11);
          seqBits.push(7);
          left -= take;
        } else if (left >= 3) {
          const take = Math.min(10, left);
          seqSym.push(17);
          seqExtra.push(take - 3);
          seqBits.push(3);
          left -= take;
        } else {
          seqSym.push(0);
          seqExtra.push(0);
          seqBits.push(0);
          left -= 1;
        }
      }
    } else {
      seqSym.push(v);
      seqExtra.push(0);
      seqBits.push(0);
      let left = run - 1;
      while (left >= 3) {
        const take = Math.min(6, left);
        seqSym.push(16);
        seqExtra.push(take - 3);
        seqBits.push(2);
        left -= take;
      }
      while (left > 0) {
        seqSym.push(v);
        seqExtra.push(0);
        seqBits.push(0);
        left--;
      }
    }
    i += run;
  }
  const clFreq = new Int32Array(19);
  for (const s of seqSym) clFreq[s]++;
  const cl = buildHuffman(clFreq, CL_CODE_LIMIT);

  bw.write(0, 1); // normal code
  let num = 4;
  for (let k = 0; k < 19; k++) if (cl.lengths[CL_ORDER[k]] !== 0) num = Math.max(num, k + 1);
  bw.write(num - 4, 4);
  for (let k = 0; k < num; k++) bw.write(cl.lengths[CL_ORDER[k]], 3);
  bw.write(0, 1); // max_symbol flag: 0 = full alphabet follows
  for (let k = 0; k < seqSym.length; k++) {
    const s = seqSym[k];
    bw.write(cl.codes[s], cl.lengths[s]);
    if (seqBits[k] > 0) bw.write(seqExtra[k], seqBits[k]);
  }
}

// ------------------------------------------------------------------ encoder

function hash4(a, b, c, d) {
  let h = Math.imul(a, 0x1e35a7bd) ^ Math.imul(b, 0x85ebca6b) ^ Math.imul(c, 0xc2b2ae35) ^ Math.imul(d, 0x27d4eb2f);
  h = Math.imul(h ^ (h >>> 15), 0x2545f491);
  return (h >>> 16) & ((1 << HASH_BITS) - 1);
}

function writeSymbol(bw, huff, sym) {
  if (huff.single >= 0) return; // single-symbol code consumes no bits
  bw.write(huff.codes[sym], huff.lengths[sym]);
}

/**
 * Encode an image as lossless WebP.
 *
 * @param {number} width
 * @param {number} height
 * @param {Uint8Array|Buffer} input RGB (w*h*3) or RGBA (w*h*4) bytes, row-major
 * @param {{subtractGreen?: boolean}} [opts]
 * @returns {Buffer} complete .webp file bytes
 */
export function encodeWebp(width, height, input, opts = {}) {
  if (!Number.isInteger(width) || !Number.isInteger(height) || width < 1 || height < 1) {
    throw new RangeError(`encodeWebp: bad dimensions ${width}x${height}`);
  }
  if (width > 16384 || height > 16384) throw new RangeError("encodeWebp: dimensions exceed 16384");
  const n = width * height;
  const rgba = input.length === n * 4;
  if (!rgba && input.length !== n * 3) {
    throw new RangeError(`encodeWebp: input must be ${n * 3} (RGB) or ${n * 4} (RGBA) bytes (got ${input.length})`);
  }
  const subtractGreen = opts.subtractGreen !== false;
  const distCode = makeDistanceCoder(width);

  // Pack pixels as 0xAARRGGBB (after the optional subtract-green transform).
  const px = new Uint32Array(n);
  let alphaUsed = false;
  if (rgba) {
    for (let i = 0; i < n; i++) {
      const o = i * 4;
      const r = input[o];
      const g = input[o + 1];
      const b = input[o + 2];
      const a = input[o + 3];
      if (a !== 255) alphaUsed = true;
      const rr = subtractGreen ? (r - g) & 0xff : r;
      const bb = subtractGreen ? (b - g) & 0xff : b;
      px[i] = ((a << 24) | (rr << 16) | (g << 8) | bb) >>> 0;
    }
  } else {
    for (let i = 0; i < n; i++) {
      const o = i * 3;
      const r = input[o];
      const g = input[o + 1];
      const b = input[o + 2];
      const rr = subtractGreen ? (r - g) & 0xff : r;
      const bb = subtractGreen ? (b - g) & 0xff : b;
      px[i] = ((0xff << 24) | (rr << 16) | (g << 8) | bb) >>> 0;
    }
  }

  // ---- LZ77 tokenisation -------------------------------------------------
  const gFreq = new Uint32Array(280); // 0..255 literals, 256..279 length prefixes
  const rFreq = new Uint32Array(256);
  const bFreq = new Uint32Array(256);
  const aFreq = new Uint32Array(256);
  const dFreq = new Uint32Array(40);
  // Token buffers grow on demand (screen content needs a few thousand entries,
  // not n) and the hash chains store index+1 so zero-filled arrays mean "empty".
  let tokCap = 4096;
  let tokLen = new Uint16Array(tokCap); // 0 = literal, else match length
  let tokVal = new Uint32Array(tokCap); // literal pixel, or match distance
  let nt = 0;
  const pushTok = (len, val) => {
    if (nt === tokCap) {
      tokCap *= 2;
      const l2 = new Uint16Array(tokCap);
      l2.set(tokLen);
      tokLen = l2;
      const v2 = new Uint32Array(tokCap);
      v2.set(tokVal);
      tokVal = v2;
    }
    tokLen[nt] = len;
    tokVal[nt] = val;
    nt++;
  };

  const head = new Int32Array(1 << HASH_BITS); // stores index+1 (0 = empty)
  const prev = new Int32Array(n);

  let i = 0;
  while (i < n) {
    let bestLen = 0;
    let bestDist = 0;
    // Fast path: horizontal run of the same pixel (distance 1).
    if (i > 0 && px[i] === px[i - 1]) {
      const lim = Math.min(MAX_MATCH, n - i);
      let l = 1;
      while (l < lim && px[i + l] === px[i]) l++;
      bestLen = l;
      bestDist = 1;
    }
    if (bestLen < MAX_MATCH && i + 4 <= n) {
      const h = hash4(px[i], px[i + 1], px[i + 2], px[i + 3]);
      let cand = head[h] - 1;
      prev[i] = head[h];
      head[h] = i + 1;
      let chain = MAX_CHAIN;
      const lim = Math.min(MAX_MATCH, n - i);
      while (cand >= 0 && chain-- > 0) {
        const dist = i - cand;
        if (dist > MAX_DISTANCE) break;
        if (px[cand + bestLen] === px[i + bestLen] && px[cand] === px[i]) {
          let l = 0;
          while (l < lim && px[cand + l] === px[i + l]) l++;
          if (l > bestLen) {
            bestLen = l;
            bestDist = dist;
            if (l >= MAX_MATCH) break;
          }
        }
        cand = prev[cand] - 1;
      }
    }
    if (bestLen >= MIN_MATCH) {
      pushTok(bestLen, bestDist);
      const lp = lzPrefixFor(bestLen);
      gFreq[256 + lp]++;
      const dcode = distCode(bestDist);
      dFreq[lzPrefixFor(dcode)]++;
      // Register skipped positions so later matches can reach them. Indexing
      // every interior pixel of a long match costs ~90% of the encoder time
      // for almost no size gain on screen content, so long matches only
      // index their first 2 and last 4 pixels.
      const ins = (j) => {
        if (j + 4 <= n) {
          const hh = hash4(px[j], px[j + 1], px[j + 2], px[j + 3]);
          prev[j] = head[hh];
          head[hh] = j + 1;
        }
      };
      if (bestLen <= 8) {
        for (let k = 1; k < bestLen; k++) ins(i + k);
      } else {
        ins(i + 1);
        ins(i + 2);
        ins(i + bestLen - 4);
        ins(i + bestLen - 3);
        ins(i + bestLen - 2);
        ins(i + bestLen - 1);
      }
      i += bestLen;
    } else {
      const P = px[i];
      pushTok(0, P);
      gFreq[(P >>> 8) & 0xff]++;
      rFreq[(P >>> 16) & 0xff]++;
      bFreq[P & 0xff]++;
      aFreq[P >>> 24]++;
      i++;
    }
  }

  // ---- Huffman codes ------------------------------------------------------
  const gH = buildHuffman(gFreq, MAX_CODE_LEN);
  const rH = buildHuffman(rFreq, MAX_CODE_LEN);
  const bH = buildHuffman(bFreq, MAX_CODE_LEN);
  const aH = buildHuffman(aFreq, MAX_CODE_LEN);
  const dH = buildHuffman(dFreq, MAX_CODE_LEN);

  // ---- Bitstream ----------------------------------------------------------
  const bw = new BitWriter(Math.max(1 << 12, nt));
  bw.write(width - 1, 14);
  bw.write(height - 1, 14);
  bw.write(alphaUsed ? 1 : 0, 1);
  bw.write(0, 3); // version
  if (subtractGreen) {
    bw.write(1, 1); // transform present
    bw.write(2, 2); // SUBTRACT_GREEN_TRANSFORM
  }
  bw.write(0, 1); // end of transforms
  bw.write(0, 1); // no colour cache
  bw.write(0, 1); // no meta prefix codes

  writePrefixCode(bw, gH);
  writePrefixCode(bw, rH);
  writePrefixCode(bw, bH);
  writePrefixCode(bw, aH);
  writePrefixCode(bw, dH);

  for (let t = 0; t < nt; t++) {
    const len = tokLen[t];
    if (len === 0) {
      const P = tokVal[t];
      writeSymbol(bw, gH, (P >>> 8) & 0xff);
      writeSymbol(bw, rH, (P >>> 16) & 0xff);
      writeSymbol(bw, bH, P & 0xff);
      writeSymbol(bw, aH, P >>> 24);
    } else {
      const dist = tokVal[t];
      const lp = lzPrefixFor(len);
      writeSymbol(bw, gH, 256 + lp);
      const lb = LZ_PREFIX.extra[lp];
      if (lb > 0) bw.write(len - 1 - LZ_PREFIX.offset[lp], lb);
      const dcode = distCode(dist);
      const dp = lzPrefixFor(dcode);
      writeSymbol(bw, dH, dp);
      const db = LZ_PREFIX.extra[dp];
      if (db > 0) bw.write(dcode - 1 - LZ_PREFIX.offset[dp], db);
    }
  }
  const bits = bw.finish();

  // ---- RIFF/WEBP container ------------------------------------------------
  // RIFF chunks are word-aligned: an odd-sized VP8L payload gets one 0 pad byte.
  const payload = Buffer.concat([Buffer.from([0x2f]), bits]);
  const pad = payload.length & 1;
  const body = Buffer.allocUnsafe(8 + payload.length + pad);
  body.write("VP8L", 0, "ascii");
  body.writeUInt32LE(payload.length, 4);
  payload.copy(body, 8);
  if (pad) body[8 + payload.length] = 0;
  const file = Buffer.allocUnsafe(12 + body.length);
  file.write("RIFF", 0, "ascii");
  file.writeUInt32LE(4 + body.length, 4);
  file.write("WEBP", 8, "ascii");
  body.copy(file, 12);
  return file;
}
