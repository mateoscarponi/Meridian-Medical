//! Bakes the hero spine's geometry into `public/spine/spine.bin`.
//!
//! The source is an anatomical spine model (C1 to the coccyx, with the intervertebral discs) generated
//! from signed distance fields, meshed, and baked with ambient occlusion and curvature per vertex. It
//! comes as a JSON manifest plus one binary file compressed with the meshoptimizer codec
//! (`spine.json` + `spine.bin`). This tool, run once on a developer machine:
//!
//!   1. decodes every part (meshopt vertex/index codecs and the octahedral normal filter),
//!   2. keeps only the bones and discs (the source also has faint "glass" shapes: left out),
//!   3. places each part in model space with its matrix (millimetres, y up, the front of the body +z),
//!   4. simplifies each mesh to what the hero needs (it is drawn ~700 px long, so detail under a tenth
//!      of a millimetre is invisible), optimizes it for the vertex cache and fetch,
//!   5. writes one compact file the browser decodes in Rust/WASM (src/components/spine3d.rs).
//!
//! Output format (little endian):
//!   "MSPN", u32 version (1), u32 part count, f32 min[3], f32 max[3]   (model bounds, mm)
//!   per part, 24 bytes: u8 kind (0 bone, 1 disc), u8 zone (0 cervical .. 3 sacrum), u16 0,
//!                       u32 vertex count, u32 index count, u32 vertex bytes, u32 index bytes, u32 0
//!   then, per part, its meshopt-encoded vertex buffer and index buffer (u32 indices).
//!   Vertex (16 bytes): u16 x, y, z (quantized over the model bounds), u16 0,
//!                      i16 x, y (octahedral unit normal, snorm),
//!                      u8 ambient occlusion, u8 curvature (0.5 = flat), u8 kind (255 disc), u8 0.
//!
//! Usage: cargo run --release -- <dir with spine.json and spine.bin> <output file> [error mm]
//!   (the site uses 0.15 for spine.bin and 0.35 for spine-lite.bin, loaded on touch screens)

use meshoptimizer as mo;
use serde_json::Value;
use std::{env, fs};

struct Part {
    kind: u8,
    zone: u8,
    pos: Vec<[f32; 3]>,
    nrm: Vec<[f32; 3]>,
    ao: Vec<[u8; 2]>,
    idx: Vec<u32>,
}

fn range(v: &Value) -> (usize, usize) {
    (v[0].as_u64().unwrap() as usize, v[1].as_u64().unwrap() as usize)
}

fn decode_part(info: &Value, bin: &[u8], wide: bool, oct: bool) -> Part {
    let n = info["vertexCount"].as_u64().unwrap() as usize;
    let ic = info["indexCount"].as_u64().unwrap() as usize;
    let slice = |k: &str| {
        let (o, l) = range(&info[k]);
        &bin[o..o + l]
    };
    let min: Vec<f64> = info["min"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let max: Vec<f64> = info["max"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let m: Vec<f64> = info["matrix"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();

    let mut qp = vec![0u8; n * 8];
    let src = slice("pos");
    mo::decode_vertex_buffer(&mut qp, n, 8, src, src.len()).expect("positions");
    let ns = if wide { 8 } else { 4 };
    let mut qn = vec![0u8; n * ns];
    let src = slice("nrm");
    mo::decode_vertex_buffer(&mut qn, n, ns, src, src.len()).expect("normals");
    if oct {
        mo::decode_filter_oct(&mut qn, n, ns).expect("oct filter");
    }
    let mut idx = vec![0u32; ic];
    let src = slice("idx");
    if info["indexSize"].as_u64() == Some(2) {
        let mut i16s = vec![0u16; ic];
        mo::decode_index_buffer(&mut i16s, ic, src, src.len()).expect("indices");
        for (d, s) in idx.iter_mut().zip(i16s) {
            *d = s as u32;
        }
    } else {
        mo::decode_index_buffer(&mut idx, ic, src, src.len()).expect("indices");
    }
    let mut ao = vec![[255u8, 128u8]; n];
    if info.get("ao").is_some() {
        let mut raw = vec![0u8; n * 4];
        let src = slice("ao");
        mo::decode_vertex_buffer(&mut raw, n, 4, src, src.len()).expect("ao");
        for v in 0..n {
            ao[v] = [raw[v * 4], raw[v * 4 + 1]];
        }
    }

    let mut pos = Vec::with_capacity(n);
    let mut nrm = Vec::with_capacity(n);
    for v in 0..n {
        let q = |c: usize| u16::from_le_bytes([qp[v * 8 + c * 2], qp[v * 8 + c * 2 + 1]]) as f64;
        let p: Vec<f64> = (0..3).map(|c| min[c] + q(c) / 65535.0 * (max[c] - min[c])).collect();
        // column-major part frame -> model
        pos.push([0, 1, 2].map(|r| (m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]) as f32));
        let nc = |c: usize| {
            if wide {
                i16::from_le_bytes([qn[v * 8 + c * 2], qn[v * 8 + c * 2 + 1]]) as f64
            } else {
                qn[v * 4 + c] as i8 as f64
            }
        };
        let (x, y, z) = (nc(0), nc(1), nc(2));
        let w = [0, 1, 2].map(|r| m[r] * x + m[4 + r] * y + m[8 + r] * z);
        let l = (w[0] * w[0] + w[1] * w[1] + w[2] * w[2]).sqrt().max(1e-12);
        nrm.push(w.map(|c| (c / l) as f32));
    }
    let zone = match info["zone"].as_str() {
        Some("cervical") => 0,
        Some("thoracic") => 1,
        Some("lumbar") => 2,
        _ => 3,
    };
    let kind = if info["kind"].as_str() == Some("disc") { 1 } else { 0 };
    Part { kind, zone, pos, nrm, ao, idx }
}

/// unit vector -> octahedral snorm16 pair
fn oct(n: [f32; 3]) -> [i16; 2] {
    let s = n[0].abs() + n[1].abs() + n[2].abs();
    let (mut x, mut y) = (n[0] / s, n[1] / s);
    if n[2] < 0.0 {
        let (ox, oy) = (x, y);
        x = (1.0 - oy.abs()) * if ox >= 0.0 { 1.0 } else { -1.0 };
        y = (1.0 - ox.abs()) * if oy >= 0.0 { 1.0 } else { -1.0 };
    }
    [(x.clamp(-1.0, 1.0) * 32767.0).round() as i16, (y.clamp(-1.0, 1.0) * 32767.0).round() as i16]
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: spine-bake <source dir> <output file> [error mm]");
        std::process::exit(2);
    }
    let error: f32 = args.get(3).map(|s| s.parse().expect("error mm")).unwrap_or(0.12);
    let manifest: Value = serde_json::from_slice(&fs::read(format!("{}/spine.json", args[1])).expect("spine.json")).expect("json");
    let bin = fs::read(format!("{}/spine.bin", args[1])).expect("spine.bin");
    let wide = manifest["nrmBits"].as_u64() == Some(16);
    let oct_filter = manifest["nrmFilter"].as_str() == Some("OCTAHEDRAL");

    let parts: Vec<Part> = manifest["parts"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| matches!(p["kind"].as_str(), Some("bone") | Some("disc")))
        .map(|p| decode_part(p, &bin, wide, oct_filter))
        .collect();

    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in &parts {
        for v in &p.pos {
            for c in 0..3 {
                lo[c] = lo[c].min(v[c]);
                hi[c] = hi[c].max(v[c]);
            }
        }
    }

    let mut header: Vec<u8> = Vec::new();
    let mut blobs: Vec<u8> = Vec::new();
    let (mut tin, mut tout, mut vout) = (0usize, 0usize, 0usize);
    for p in &parts {
        let n = p.pos.len();
        // simplify on positions, keeping the shading (normals) and the baked occlusion in the error
        let flat: Vec<f32> = p.pos.iter().flatten().copied().collect();
        let attrs: Vec<f32> = p
            .nrm
            .iter()
            .zip(&p.ao)
            .flat_map(|(nm, a)| [nm[0], nm[1], nm[2], a[0] as f32 / 255.0, a[1] as f32 / 255.0])
            .collect();
        let weights = [0.25f32, 0.25, 0.25, 0.4, 0.15];
        let mut simplified = vec![0u32; p.idx.len()];
        let count = mo::simplify_with_attributes(
            &mut simplified,
            &p.idx,
            p.idx.len(),
            &flat,
            n,
            12,
            &attrs,
            20,
            &weights,
            5,
            None,
            0,
            error,
            mo::SIMPLIFY_ERROR_ABSOLUTE,
            None,
        )
        .expect("simplify");
        simplified.truncate(count);
        let mut cached = vec![0u32; count];
        mo::optimize_vertex_cache(&mut cached, &simplified, count, n).expect("vcache");

        // the 16-byte vertices
        let mut verts = vec![0u8; n * 16];
        for v in 0..n {
            let o = &mut verts[v * 16..v * 16 + 16];
            for c in 0..3 {
                let q = ((p.pos[v][c] - lo[c]) / (hi[c] - lo[c]) * 65535.0).round().clamp(0.0, 65535.0) as u16;
                o[c * 2..c * 2 + 2].copy_from_slice(&q.to_le_bytes());
            }
            let on = oct(p.nrm[v]);
            o[8..10].copy_from_slice(&on[0].to_le_bytes());
            o[10..12].copy_from_slice(&on[1].to_le_bytes());
            o[12] = p.ao[v][0];
            o[13] = p.ao[v][1];
            o[14] = if p.kind == 1 { 255 } else { 0 };
        }
        let mut fetched = vec![0u8; n * 16];
        let unique = mo::optimize_vertex_fetch(&mut fetched, &mut cached, count, &verts, n, 16).expect("vfetch");
        fetched.truncate(unique * 16);

        let mut venc = vec![0u8; mo::encode_vertex_buffer_bound(unique, 16).unwrap()];
        let vl = { let cap = venc.len(); mo::encode_vertex_buffer(&mut venc, cap, &fetched, unique, 16) }.expect("encode v");
        venc.truncate(vl);
        let mut ienc = vec![0u8; mo::encode_index_buffer_bound(count, unique).unwrap()];
        let il = { let cap = ienc.len(); mo::encode_index_buffer(&mut ienc, cap, &cached, count) }.expect("encode i");
        ienc.truncate(il);

        header.extend([p.kind, p.zone, 0, 0]);
        for x in [unique as u32, count as u32, vl as u32, il as u32, 0] {
            header.extend(x.to_le_bytes());
        }
        blobs.extend(&venc);
        blobs.extend(&ienc);
        tin += p.idx.len() / 3;
        tout += count / 3;
        vout += unique;
    }

    let mut out: Vec<u8> = Vec::new();
    out.extend(b"MSPN");
    out.extend(1u32.to_le_bytes());
    out.extend((parts.len() as u32).to_le_bytes());
    for c in lo.iter().chain(hi.iter()) {
        out.extend(c.to_le_bytes());
    }
    out.extend(header);
    out.extend(blobs);
    fs::write(&args[2], &out).expect("write");
    println!(
        "{} parts, triangles {} -> {}, vertices {}, {} bytes, bounds {:?} .. {:?}",
        parts.len(),
        tin,
        tout,
        vout,
        out.len(),
        lo,
        hi
    );
}
