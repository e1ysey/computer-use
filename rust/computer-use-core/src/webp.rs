//! Native lossless WebP (VP8L) encoder — zero dependencies (port of src/shared/webp.js).
//!
//! Emits a complete RIFF/WEBP file with a single VP8L chunk:
//!   header (0x2f, 14-bit w-1, 14-bit h-1, alpha flag, version 0)
//!   → optional SUBTRACT_GREEN transform (reversible, no side data)
//!   → one prefix-code group: green+length, red, blue, alpha, distance
//!   → LZ77-coded pixel stream (literals | backward references)
//!
//! Output is pixel-exact (lossless). Format reference: RFC 9649 §3.4–3.7.

const CL_ORDER: [usize; 19] = [17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
const CL_CODE_LIMIT: usize = 7;
const MAX_CODE_LEN: usize = 15;
const MAX_MATCH: usize = 4096;
const MAX_DISTANCE: i64 = 1_048_576 - 128;
const MIN_MATCH: usize = 4;
const MAX_CHAIN: usize = 24;
const HASH_BITS: usize = 16;

struct BitWriter {
    buf: Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter {
    fn new(cap: usize) -> Self {
        BitWriter { buf: Vec::with_capacity(cap), acc: 0, n: 0 }
    }
    #[inline]
    fn write(&mut self, v: u32, bits: u32) {
        if bits == 0 {
            return;
        }
        let mask: u32 = if bits >= 32 { u32::MAX } else { (1u32 << bits) - 1 };
        self.acc |= ((v & mask) as u64) << self.n;
        self.n += bits;
        while self.n >= 8 {
            self.buf.push((self.acc & 0xff) as u8);
            self.acc >>= 8;
            self.n -= 8;
        }
    }
    fn finish(mut self) -> Vec<u8> {
        if self.n > 0 {
            self.buf.push((self.acc & 0xff) as u8);
        }
        self.buf
    }
}

// ------------------------------------------------------------------ LZ77 prefix codes

#[inline]
fn lz_offset(p: usize) -> i32 {
    if p < 4 {
        p as i32
    } else {
        let e = (p - 2) >> 1;
        ((2 + (p & 1)) as i32) << e
    }
}

#[inline]
fn lz_extra(p: usize) -> u32 {
    if p < 4 {
        0
    } else {
        ((p - 2) >> 1) as u32
    }
}

/// value (>= 1) → prefix code index (0..39).
fn lz_prefix_for(value: i64) -> usize {
    let x = (value - 1) as i32;
    let (mut lo, mut hi) = (0usize, 39usize);
    while lo < hi {
        let mid = (lo + hi + 1) >> 1;
        if lz_offset(mid) <= x {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    lo
}

/// Distance-code → neighbouring-pixel offsets (RFC 9649 §3.6.2.2.1, codes 1..120).
const DIST_OFFSETS: [i32; 240] = [
    0, 1, 1, 0, 1, 1, -1, 1, 0, 2, 2, 0, 1, 2, -1, 2, 2, 1, -2, 1, 2, 2, -2, 2, 0, 3, 3, 0, 1, 3, -1, 3, 3, 1, -3, 1, 2, 3, -2, 3, 3, 2, -3, 2,
    0, 4, 4, 0, 1, 4, -1, 4, 4, 1, -4, 1, 3, 3, -3, 3, 2, 4, -2, 4, 4, 2, -4, 2, 0, 5, 3, 4, -3, 4, 4, 3, -4, 3, 5, 0, 1, 5, -1, 5, 5, 1, -5, 1, 2, 5, -2, 5,
    5, 2, -5, 2, 4, 4, -4, 4, 3, 5, -3, 5, 5, 3, -5, 3, 0, 6, 6, 0, 1, 6, -1, 6, 6, 1, -6, 1, 2, 6, -2, 6, 6, 2, -6, 2, 4, 5, -4, 5, 5, 4, -5, 4, 3, 6, -3, 6,
    6, 3, -6, 3, 0, 7, 7, 0, 1, 7, -1, 7, 5, 5, -5, 5, 7, 1, -7, 1, 4, 6, -4, 6, 6, 4, -6, 4, 2, 7, -2, 7, 7, 2, -7, 2, 3, 7, -3, 7, 7, 3, -7, 3, 5, 6, -5, 6,
    6, 5, -6, 5, 8, 0, 4, 7, -4, 7, 7, 4, -7, 4, 8, 1, 8, 2, 6, 6, -6, 6, 8, 3, 5, 7, -5, 7, 7, 5, -7, 5, 8, 4, 6, 7, -6, 7, 7, 6, -7, 6, 8, 5, 7, 7, -7, 7,
    8, 6, 8, 7,
];

/// scan-line distance → plane code (1..120 neighbour, else distance + 120).
fn make_distance_coder(width: usize) -> std::collections::HashMap<i64, i64> {
    let mut map: std::collections::HashMap<i64, i64> = std::collections::HashMap::new();
    let w = width as i64;
    for i in 0..120usize {
        let d = DIST_OFFSETS[i * 2] as i64 + DIST_OFFSETS[i * 2 + 1] as i64 * w;
        if d >= 1 && !map.contains_key(&d) {
            map.insert(d, (i + 1) as i64);
        }
    }
    map
}

#[inline]
fn dist_code(map: &std::collections::HashMap<i64, i64>, dist: i64) -> i64 {
    match map.get(&dist) {
        Some(&c) => c,
        None => dist + 120,
    }
}

// ------------------------------------------------------------------ Huffman

/// Length-limited Huffman code lengths via package-merge (exact, complete code).
fn package_merge_lengths(weights: &[u64], max_len: usize) -> Vec<u32> {
    let n = weights.len();
    if n == 0 {
        return vec![];
    }
    if n == 1 {
        return vec![1];
    }
    let mut iw: Vec<u64> = Vec::with_capacity(n * 4);
    let mut il: Vec<i32> = Vec::with_capacity(n * 4);
    let mut ir: Vec<i32> = Vec::with_capacity(n * 4);
    let mut isym: Vec<i32> = Vec::with_capacity(n * 4);
    let mut leaves: Vec<usize> = Vec::with_capacity(n);
    for s in 0..n {
        let id = iw.len();
        iw.push(weights[s]);
        il.push(-1);
        ir.push(-1);
        isym.push(s as i32);
        leaves.push(id);
    }
    leaves.sort_by(|&a, &b| iw[a].cmp(&iw[b]));
    let mut cur: Vec<usize> = leaves.clone();
    for _level in 2..=max_len {
        let mut pkgs: Vec<usize> = Vec::new();
        let mut i = 0usize;
        while i + 1 < cur.len() {
            let a = cur[i];
            let b = cur[i + 1];
            let id = iw.len();
            iw.push(iw[a] + iw[b]);
            il.push(a as i32);
            ir.push(b as i32);
            isym.push(-1);
            pkgs.push(id);
            i += 2;
        }
        let mut next: Vec<usize> = Vec::with_capacity(leaves.len() + pkgs.len());
        let (mut x, mut y) = (0usize, 0usize);
        while x < leaves.len() && y < pkgs.len() {
            if iw[leaves[x]] <= iw[pkgs[y]] {
                next.push(leaves[x]);
                x += 1;
            } else {
                next.push(pkgs[y]);
                y += 1;
            }
        }
        while x < leaves.len() {
            next.push(leaves[x]);
            x += 1;
        }
        while y < pkgs.len() {
            next.push(pkgs[y]);
            y += 1;
        }
        cur = next;
    }
    let mut counts = vec![0u32; n];
    let take = cur.len().min(2 * n - 2);
    let mut stack: Vec<usize> = cur[..take].to_vec();
    while let Some(id) = stack.pop() {
        if isym[id] >= 0 {
            counts[isym[id] as usize] += 1;
        } else {
            stack.push(il[id] as usize);
            stack.push(ir[id] as usize);
        }
    }
    counts
}

#[inline]
fn reverse_bits(mut v: u32, bits: usize) -> u32 {
    let mut r = 0u32;
    for _ in 0..bits {
        r = (r << 1) | (v & 1);
        v >>= 1;
    }
    r
}

struct Huffman {
    lengths: Vec<u8>,
    codes: Vec<u32>,
    /// Some(sym) when the code has exactly one used symbol (consumes 0 bits per symbol).
    single: Option<usize>,
}

fn build_huffman(freqs: &[u64], max_len: usize) -> Huffman {
    let n = freqs.len();
    let used: Vec<usize> = (0..n).filter(|&i| freqs[i] > 0).collect();
    let mut lengths = vec![0u8; n];
    let mut codes = vec![0u32; n];
    if used.is_empty() {
        lengths[0] = 1; // empty code: coded as a single-symbol code (symbol 0)
        return Huffman { lengths, codes, single: Some(0) };
    }
    if used.len() == 1 {
        lengths[used[0]] = 1;
        return Huffman { lengths, codes, single: Some(used[0]) };
    }
    let weights: Vec<u64> = used.iter().map(|&s| freqs[s]).collect();
    let lens = package_merge_lengths(&weights, max_len);
    for (i, &s) in used.iter().enumerate() {
        lengths[s] = lens[i] as u8;
    }
    // Canonical code assignment: shorter codes first, then ascending symbol.
    let mut bl = vec![0u32; max_len + 1];
    for &s in &used {
        bl[lengths[s] as usize] += 1;
    }
    let mut next_code = vec![0u32; max_len + 1];
    let mut code: u32 = 0;
    for bits in 1..=max_len {
        code = (code + bl[bits - 1]) << 1;
        next_code[bits] = code;
    }
    for s in 0..n {
        let l = lengths[s] as usize;
        if l == 0 {
            continue;
        }
        let c = next_code[l];
        next_code[l] += 1;
        codes[s] = reverse_bits(c, l);
    }
    Huffman { lengths, codes, single: None }
}

fn write_symbol(bw: &mut BitWriter, h: &Huffman, sym: usize) {
    if h.single.is_some() {
        return; // single-symbol code consumes no bits
    }
    bw.write(h.codes[sym], h.lengths[sym] as u32);
}

fn write_prefix_code(bw: &mut BitWriter, h: &Huffman) {
    let used: Vec<usize> = (0..h.lengths.len()).filter(|&i| h.lengths[i] > 0).collect();

    // Simple code: 1 or 2 symbols (both length 1), symbol values must be <= 255.
    if used.len() <= 2 && used.iter().all(|&s| s < 256) {
        bw.write(1, 1);
        bw.write(if used.len() == 2 { 1 } else { 0 }, 1); // num_symbols - 1
        if used.len() <= 1 {
            let s = if used.len() == 1 { used[0] } else { 0 };
            if s <= 1 {
                bw.write(0, 1);
                bw.write(s as u32, 1);
            } else {
                bw.write(1, 1);
                bw.write(s as u32, 8);
            }
        } else {
            let (s0, s1) = (used[0], used[1]);
            if s0 <= 1 {
                bw.write(0, 1);
                bw.write(s0 as u32, 1);
            } else {
                bw.write(1, 1);
                bw.write(s0 as u32, 8);
            }
            bw.write(s1 as u32, 8);
        }
        return;
    }

    // Normal code: the code lengths themselves are prefix-coded.
    let mut seq_sym: Vec<u8> = Vec::new();
    let mut seq_extra: Vec<u32> = Vec::new();
    let mut seq_bits: Vec<u32> = Vec::new();
    let n = h.lengths.len();
    let mut i = 0usize;
    while i < n {
        let v = h.lengths[i];
        let mut run = 1usize;
        while i + run < n && h.lengths[i + run] == v {
            run += 1;
        }
        if v == 0 {
            let mut left = run;
            while left > 0 {
                if left >= 11 {
                    let take = left.min(138);
                    seq_sym.push(18);
                    seq_extra.push((take - 11) as u32);
                    seq_bits.push(7);
                    left -= take;
                } else if left >= 3 {
                    let take = left.min(10);
                    seq_sym.push(17);
                    seq_extra.push((take - 3) as u32);
                    seq_bits.push(3);
                    left -= take;
                } else {
                    seq_sym.push(0);
                    seq_extra.push(0);
                    seq_bits.push(0);
                    left -= 1;
                }
            }
        } else {
            seq_sym.push(v);
            seq_extra.push(0);
            seq_bits.push(0);
            let mut left = run - 1;
            while left >= 3 {
                let take = left.min(6);
                seq_sym.push(16);
                seq_extra.push((take - 3) as u32);
                seq_bits.push(2);
                left -= take;
            }
            while left > 0 {
                seq_sym.push(v);
                seq_extra.push(0);
                seq_bits.push(0);
                left -= 1;
            }
        }
        i += run;
    }
    let mut cl_freq = [0u64; 19];
    for &s in &seq_sym {
        cl_freq[s as usize] += 1;
    }
    let cl = build_huffman(&cl_freq, CL_CODE_LIMIT);

    bw.write(0, 1); // normal code
    let mut num = 4usize;
    for k in 0..19 {
        if cl.lengths[CL_ORDER[k]] != 0 {
            num = num.max(k + 1);
        }
    }
    bw.write((num - 4) as u32, 4);
    for k in 0..num {
        bw.write(cl.lengths[CL_ORDER[k]] as u32, 3);
    }
    bw.write(0, 1); // max_symbol flag: 0 = full alphabet follows
    for k in 0..seq_sym.len() {
        let s = seq_sym[k] as usize;
        bw.write(cl.codes[s], cl.lengths[s] as u32);
        if seq_bits[k] > 0 {
            bw.write(seq_extra[k], seq_bits[k]);
        }
    }
}

// ------------------------------------------------------------------ encoder

#[inline]
fn hash4(a: u32, b: u32, c: u32, d: u32) -> usize {
    let mut h = a.wrapping_mul(0x1e35a7bd) ^ b.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35) ^ d.wrapping_mul(0x27d4eb2f);
    h = (h ^ (h >> 15)).wrapping_mul(0x2545f491);
    ((h >> 16) & 0xffff) as usize
}

/// Encode an RGB (w*h*3) or RGBA (w*h*4) buffer as a lossless WebP file.
pub fn encode_webp(width: usize, height: usize, input: &[u8]) -> Result<Vec<u8>, String> {
    encode_webp_opts(width, height, input, true)
}

pub fn encode_webp_opts(width: usize, height: usize, input: &[u8], subtract_green: bool) -> Result<Vec<u8>, String> {
    if width == 0 || height == 0 {
        return Err(format!("encodeWebp: bad dimensions {}x{}", width, height));
    }
    if width > 16384 || height > 16384 {
        return Err("encodeWebp: dimensions exceed 16384".into());
    }
    let n = width * height;
    let rgba = input.len() == n * 4;
    if !rgba && input.len() != n * 3 {
        return Err(format!("encodeWebp: input must be {} (RGB) or {} (RGBA) bytes (got {})", n * 3, n * 4, input.len()));
    }

    // Pack pixels as 0xAARRGGBB (after the optional subtract-green transform).
    let mut px: Vec<u32> = vec![0u32; n];
    let mut alpha_used = false;
    if rgba {
        for i in 0..n {
            let o = i * 4;
            let (r, g, b, a) = (input[o] as i32, input[o + 1] as i32, input[o + 2] as i32, input[o + 3]);
            if a != 255 {
                alpha_used = true;
            }
            let rr = if subtract_green { ((r - g) & 0xff) as u32 } else { r as u32 };
            let bb = if subtract_green { ((b - g) & 0xff) as u32 } else { b as u32 };
            px[i] = ((a as u32) << 24) | (rr << 16) | ((g as u32) << 8) | bb;
        }
    } else {
        for i in 0..n {
            let o = i * 3;
            let (r, g, b) = (input[o] as i32, input[o + 1] as i32, input[o + 2] as i32);
            let rr = if subtract_green { ((r - g) & 0xff) as u32 } else { r as u32 };
            let bb = if subtract_green { ((b - g) & 0xff) as u32 } else { b as u32 };
            px[i] = (0xff00_0000u32) | (rr << 16) | ((g as u32) << 8) | bb;
        }
    }

    // ---- LZ77 tokenisation -------------------------------------------------
    let mut g_freq = [0u64; 280];
    let mut r_freq = [0u64; 256];
    let mut b_freq = [0u64; 256];
    let mut a_freq = [0u64; 256];
    let mut d_freq = [0u64; 40];
    let mut tok_len: Vec<u16> = Vec::with_capacity(4096);
    let mut tok_val: Vec<u32> = Vec::with_capacity(4096);

    let mut head: Vec<u32> = vec![0u32; 1 << HASH_BITS]; // index+1 (0 = empty)
    let mut prev: Vec<u32> = vec![0u32; n];
    let dmap = make_distance_coder(width);

    let mut i = 0usize;
    while i < n {
        let mut best_len = 0usize;
        let mut best_dist = 0i64;
        // Fast path: horizontal run of the same pixel (distance 1).
        if i > 0 && px[i] == px[i - 1] {
            let lim = MAX_MATCH.min(n - i);
            let mut l = 1usize;
            while l < lim && px[i + l] == px[i] {
                l += 1;
            }
            best_len = l;
            best_dist = 1;
        }
        if best_len < MAX_MATCH && i + 4 <= n {
            let h = hash4(px[i], px[i + 1], px[i + 2], px[i + 3]);
            let mut cand: i64 = head[h] as i64 - 1;
            prev[i] = head[h];
            head[h] = (i + 1) as u32;
            let mut chain = MAX_CHAIN;
            let lim = MAX_MATCH.min(n - i);
            while cand >= 0 && chain > 0 {
                chain -= 1;
                let c = cand as usize;
                let dist = (i - c) as i64;
                if dist > MAX_DISTANCE {
                    break;
                }
                if i + best_len < n && px[c + best_len] == px[i + best_len] && px[c] == px[i] {
                    let mut l = 0usize;
                    while l < lim && px[c + l] == px[i + l] {
                        l += 1;
                    }
                    if l > best_len {
                        best_len = l;
                        best_dist = dist;
                        if l >= MAX_MATCH {
                            break;
                        }
                    }
                }
                cand = prev[c] as i64 - 1;
            }
        }
        if best_len >= MIN_MATCH {
            tok_len.push(best_len as u16);
            tok_val.push(best_dist as u32);
            let lp = lz_prefix_for(best_len as i64);
            g_freq[256 + lp] += 1;
            let dcode = dist_code(&dmap, best_dist);
            d_freq[lz_prefix_for(dcode)] += 1;
            // Index skipped positions: long matches only index first 2 + last 4.
            let mut ins = |j: usize| {
                if j + 4 <= n {
                    let hh = hash4(px[j], px[j + 1], px[j + 2], px[j + 3]);
                    prev[j] = head[hh];
                    head[hh] = (j + 1) as u32;
                }
            };
            if best_len <= 8 {
                for k in 1..best_len {
                    ins(i + k);
                }
            } else {
                ins(i + 1);
                ins(i + 2);
                ins(i + best_len - 4);
                ins(i + best_len - 3);
                ins(i + best_len - 2);
                ins(i + best_len - 1);
            }
            i += best_len;
        } else {
            let p = px[i];
            tok_len.push(0);
            tok_val.push(p);
            g_freq[((p >> 8) & 0xff) as usize] += 1;
            r_freq[((p >> 16) & 0xff) as usize] += 1;
            b_freq[(p & 0xff) as usize] += 1;
            a_freq[(p >> 24) as usize] += 1;
            i += 1;
        }
    }

    // ---- Huffman codes ------------------------------------------------------
    let gh = build_huffman(&g_freq, MAX_CODE_LEN);
    let rh = build_huffman(&r_freq, MAX_CODE_LEN);
    let bh = build_huffman(&b_freq, MAX_CODE_LEN);
    let ah = build_huffman(&a_freq, MAX_CODE_LEN);
    let dh = build_huffman(&d_freq, MAX_CODE_LEN);

    // ---- Bitstream ----------------------------------------------------------
    let mut bw = BitWriter::new((tok_len.len() + 1024).max(4096));
    bw.write((width - 1) as u32, 14);
    bw.write((height - 1) as u32, 14);
    bw.write(if alpha_used { 1 } else { 0 }, 1);
    bw.write(0, 3); // version
    if subtract_green {
        bw.write(1, 1); // transform present
        bw.write(2, 2); // SUBTRACT_GREEN_TRANSFORM
    }
    bw.write(0, 1); // end of transforms
    bw.write(0, 1); // no colour cache
    bw.write(0, 1); // no meta prefix codes

    write_prefix_code(&mut bw, &gh);
    write_prefix_code(&mut bw, &rh);
    write_prefix_code(&mut bw, &bh);
    write_prefix_code(&mut bw, &ah);
    write_prefix_code(&mut bw, &dh);

    for t in 0..tok_len.len() {
        let len = tok_len[t] as usize;
        if len == 0 {
            let p = tok_val[t];
            write_symbol(&mut bw, &gh, ((p >> 8) & 0xff) as usize);
            write_symbol(&mut bw, &rh, ((p >> 16) & 0xff) as usize);
            write_symbol(&mut bw, &bh, (p & 0xff) as usize);
            write_symbol(&mut bw, &ah, (p >> 24) as usize);
        } else {
            let dist = tok_val[t] as i64;
            let lp = lz_prefix_for(len as i64);
            write_symbol(&mut bw, &gh, 256 + lp);
            let lb = lz_extra(lp);
            if lb > 0 {
                bw.write((len as i64 - 1 - lz_offset(lp) as i64) as u32, lb);
            }
            let dcode = dist_code(&dmap, dist);
            let dp = lz_prefix_for(dcode);
            write_symbol(&mut bw, &dh, dp);
            let db = lz_extra(dp);
            if db > 0 {
                bw.write((dcode - 1 - lz_offset(dp) as i64) as u32, db);
            }
        }
    }
    let bits = bw.finish();

    // ---- RIFF/WEBP container ------------------------------------------------
    // RIFF chunks are word-aligned: an odd-sized VP8L payload gets one 0 pad byte.
    let mut payload = Vec::with_capacity(bits.len() + 1);
    payload.push(0x2f);
    payload.extend_from_slice(&bits);
    let pad = payload.len() & 1;
    let mut body = Vec::with_capacity(8 + payload.len() + pad);
    body.extend_from_slice(b"VP8L");
    body.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    body.extend_from_slice(&payload);
    if pad == 1 {
        body.push(0);
    }
    let mut file = Vec::with_capacity(12 + body.len());
    file.extend_from_slice(b"RIFF");
    file.extend_from_slice(&((4 + body.len()) as u32).to_le_bytes());
    file.extend_from_slice(b"WEBP");
    file.extend_from_slice(&body);
    Ok(file)
}
