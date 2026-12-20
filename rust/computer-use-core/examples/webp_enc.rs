//! Encode a raw RGB/RGBA dump into a lossless WebP file.
//! usage: webp-enc <in.raw> <width> <height> <out.webp>
use std::fs;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 5 {
        eprintln!("usage: webp-enc <in.raw> <width> <height> <out.webp>");
        std::process::exit(2);
    }
    let w: usize = args[2].parse().expect("width");
    let h: usize = args[3].parse().expect("height");
    let data = fs::read(&args[1]).expect("read input");
    let t0 = std::time::Instant::now();
    let out = computer_use_core::webp::encode_webp(w, h, &data).expect("encode");
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    fs::write(&args[4], &out).expect("write output");
    println!("{} bytes in {:.1} ms", out.len(), ms);
}
