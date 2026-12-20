//! Image metadata sniffing without third-party libraries (port of src/shared/image-meta.js).
//! Supports JPEG (SOF markers), PNG (IHDR) and WebP (VP8L / VP8 frame header).

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageInfo {
    pub mime: &'static str,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

pub fn png_size(buf: &[u8]) -> Option<(u32, u32)> {
    if buf.len() < 24 {
        return None;
    }
    if u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]) != 0x89504e47 {
        return None;
    }
    // The first chunk must be IHDR (bytes 12..16), like the JS reader.
    if &buf[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes([buf[16], buf[17], buf[18], buf[19]]);
    let h = u32::from_be_bytes([buf[20], buf[21], buf[22], buf[23]]);
    Some((w, h))
}

pub fn jpeg_size(buf: &[u8]) -> Option<(u32, u32)> {
    if buf.len() < 4 || buf[0] != 0xff || buf[1] != 0xd8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < buf.len() {
        if buf[i] != 0xff {
            i += 1;
            continue;
        }
        let marker = buf[i + 1];
        if marker == 0xd8 || marker == 0x01 || (0xd0..=0xd7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xd9 || marker == 0xda {
            break;
        }
        let len = u16::from_be_bytes([buf[i + 2], buf[i + 3]]) as usize;
        let is_sof = (0xc0..=0xc3).contains(&marker)
            || (0xc5..=0xc7).contains(&marker)
            || (0xc9..=0xcb).contains(&marker)
            || (0xcd..=0xcf).contains(&marker);
        if is_sof {
            let h = u16::from_be_bytes([buf[i + 5], buf[i + 6]]) as u32;
            let w = u16::from_be_bytes([buf[i + 7], buf[i + 8]]) as u32;
            return Some((w, h));
        }
        if len == 0 {
            break;
        }
        i += 2 + len;
    }
    None
}

pub fn webp_size(buf: &[u8]) -> Option<(u32, u32)> {
    if buf.len() < 30 {
        return None;
    }
    if &buf[0..4] != b"RIFF" || &buf[8..12] != b"WEBP" {
        return None;
    }
    let fourcc = &buf[12..16];
    if fourcc == b"VP8L" {
        if buf[20] != 0x2f {
            return None;
        }
        let b = u32::from_le_bytes([buf[21], buf[22], buf[23], buf[24]]);
        let w = (b & 0x3fff) + 1;
        let h = ((b >> 14) & 0x3fff) + 1;
        return Some((w, h));
    }
    if fourcc == b"VP8 " {
        if buf[23] != 0x9d || buf[24] != 0x01 || buf[25] != 0x2a {
            return None;
        }
        let w = u16::from_le_bytes([buf[26], buf[27]]) as u32 & 0x3fff;
        let h = u16::from_le_bytes([buf[28], buf[29]]) as u32 & 0x3fff;
        return Some((w, h));
    }
    None
}

pub fn image_info(buf: &[u8]) -> Option<ImageInfo> {
    if buf.len() < 8 {
        return None;
    }
    if let Some((w, h)) = png_size(buf) {
        return Some(ImageInfo { mime: "image/png", width: Some(w), height: Some(h) });
    }
    if let Some((w, h)) = jpeg_size(buf) {
        return Some(ImageInfo { mime: "image/jpeg", width: Some(w), height: Some(h) });
    }
    if let Some((w, h)) = webp_size(buf) {
        return Some(ImageInfo { mime: "image/webp", width: Some(w), height: Some(h) });
    }
    None
}
