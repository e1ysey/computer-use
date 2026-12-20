/**
 * Tiny dependency-free PNG encoder (RGB8, filter 0). The mock backend renders
 * lossless WebP (webp.js); this encoder is kept for tests and callers that
 * want PNG bytes directly.
 *
 * `pixelFn` may be a `(x, y) => [r, g, b]` callback or a flat RGB Buffer
 * (width*height*3 bytes). The buffer path copies rows verbatim and skips the
 * per-pixel allocation, which is ~5x faster for full-size frames — the encoder
 * runs synchronously on the daemon event loop.
 */
import zlib from "node:zlib";

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const typeBuf = Buffer.from(type, "ascii");
  const body = Buffer.concat([typeBuf, data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body), 0);
  return Buffer.concat([len, body, crc]);
}

/**
 * @param {number} width
 * @param {number} height
 * @param {(x: number, y: number) => [number, number, number]} pixelFn
 * @returns {Buffer} PNG bytes
 */
export function encodePng(width, height, pixelFn) {
  const stride = width * 3 + 1;
  // allocUnsafe: every byte is written below (filter byte + pixel data).
  const raw = Buffer.allocUnsafe(stride * height);
  if (Buffer.isBuffer(pixelFn)) {
    if (pixelFn.length !== width * height * 3) {
      throw new RangeError(`encodePng: buffer must be ${width * height * 3} bytes (got ${pixelFn.length})`);
    }
    for (let y = 0; y < height; y++) {
      const row = y * stride;
      raw[row] = 0; // filter: none
      pixelFn.copy(raw, row + 1, y * width * 3, (y + 1) * width * 3);
    }
  } else {
    for (let y = 0; y < height; y++) {
      const row = y * stride;
      raw[row] = 0; // filter: none
      for (let x = 0; x < width; x++) {
        const [r, g, b] = pixelFn(x, y);
        const o = row + 1 + x * 3;
        raw[o] = r & 0xff;
        raw[o + 1] = g & 0xff;
        raw[o + 2] = b & 0xff;
      }
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 2; // color type: truecolor RGB
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;
  const idat = zlib.deflateSync(raw, { level: 6 });
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", idat),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** Simple solid-fill helper: returns [r,g,b] across a rounded rect. */
export function fillRect(px, x0, y0, w, h, color) {
  return (x, y) => (x >= x0 && x < x0 + w && y >= y0 && y < y0 + h ? color : px(x, y));
}
