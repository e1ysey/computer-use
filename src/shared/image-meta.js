/**
 * Image metadata sniffing without third-party libraries.
 * Supports JPEG (SOF markers), PNG (IHDR) and WebP (VP8L / VP8 frame header).
 */
export function pngSize(buf) {
  if (buf.length < 24) return null;
  if (buf.readUInt32BE(0) !== 0x89504e47) return null;
  if (buf.toString("ascii", 12, 16) !== "IHDR") return null;
  return { width: buf.readUInt32BE(16), height: buf.readUInt32BE(20) };
}

export function jpegSize(buf) {
  if (buf.length < 4 || buf[0] !== 0xff || buf[1] !== 0xd8) return null;
  let i = 2;
  while (i + 9 < buf.length) {
    if (buf[i] !== 0xff) {
      i++;
      continue;
    }
    const marker = buf[i + 1];
    if (marker === 0xd8 || marker === 0x01 || (marker >= 0xd0 && marker <= 0xd7)) {
      i += 2;
      continue;
    }
    if (marker === 0xd9 || marker === 0xda) break;
    const len = buf.readUInt16BE(i + 2);
    const isSof =
      (marker >= 0xc0 && marker <= 0xc3) || (marker >= 0xc5 && marker <= 0xc7) || (marker >= 0xc9 && marker <= 0xcb) || (marker >= 0xcd && marker <= 0xcf);
    if (isSof) {
      return { height: buf.readUInt16BE(i + 5), width: buf.readUInt16BE(i + 7) };
    }
    i += 2 + len;
  }
  return null;
}

/**
 * WebP (RIFF/WEBP): VP8L (lossless) packs width-1/height-1 in 14-bit fields
 * right after the 0x2f signature; VP8 (lossy) has a 14-bit width/height in the
 * frame header after the 9d 01 2a start code.
 */
export function webpSize(buf) {
  if (buf.length < 30) return null;
  if (buf.readUInt32BE(0) !== 0x52494646) return null; // "RIFF"
  if (buf.readUInt32BE(8) !== 0x57454250) return null; // "WEBP"
  const fourcc = buf.readUInt32BE(12);
  if (fourcc === 0x5650384c) {
    // "VP8L"
    if (buf[20] !== 0x2f) return null;
    const b = buf.readUInt32LE(21);
    return { width: (b & 0x3fff) + 1, height: ((b >>> 14) & 0x3fff) + 1 };
  }
  if (fourcc === 0x56503820) {
    // "VP8 "
    if (buf[23] !== 0x9d || buf[24] !== 0x01 || buf[25] !== 0x2a) return null;
    return { width: buf.readUInt16LE(26) & 0x3fff, height: buf.readUInt16LE(28) & 0x3fff };
  }
  return null;
}

/** @returns {{mime: string, width: number|null, height: number|null} | null} */
export function imageInfo(buf) {
  if (!buf || buf.length < 8) return null;
  const png = pngSize(buf);
  if (png) return { mime: "image/png", width: png.width, height: png.height };
  const jpg = jpegSize(buf);
  if (jpg) return { mime: "image/jpeg", width: jpg.width, height: jpg.height };
  const webp = webpSize(buf);
  if (webp) return { mime: "image/webp", width: webp.width, height: webp.height };
  return null;
}
