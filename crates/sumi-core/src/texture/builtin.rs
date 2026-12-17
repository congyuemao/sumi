//! sumi's own default assets, generated in code: the same roles and names
//! as the assets SAI 2 installs (so the factory tools and SAI tools that
//! name them work without SAI), with sumi's own images. Nothing here comes
//! from SAI's files; only their overall brightness and contrast were used
//! as a target, so the factory tools look about as strong as in SAI.
//!
//! The files are written once to a folder of their own (see
//! [`builtin_root`]) that is always the last asset root: SAI's assets of the
//! same name, when installed, win.

use std::fmt::Write as _;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::Texture;

/// Bumped whenever the generated images change; each version has its own
/// folder, so an older sumi's folder is left alone.
pub const VERSION: u32 = 2;

/// One generated file: folder (a [`super::Kind`] folder), file name, bytes.
pub struct File {
    pub folder: &'static str,
    pub name: String,
    pub bytes: Vec<u8>,
}

/// The folder the built-in assets live in (created by [`install`]).
pub fn builtin_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SUMI_BUILTIN_ASSETS") {
        return Some(PathBuf::from(dir));
    }
    if cfg!(test) {
        return Some(
            std::env::temp_dir()
                .join(format!("sumi-builtin-test-{}", std::process::id()))
                .join(format!("v{VERSION}")),
        );
    }
    let base = if let Some(path) = std::env::var_os("SUMI_SELFTEST") {
        PathBuf::from(path)
    } else {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
            .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))?
            .join("sumi")
    };
    Some(base.join("builtin").join(format!("v{VERSION}")))
}

/// Write the built-in assets to `dir`, repairing any that are missing or
/// damaged. The `complete` marker lists every file with its size and hash,
/// so a start-up with an intact set only reads the files back; the images
/// are generated again only when something does not match.
pub fn install(dir: &Path) -> std::io::Result<()> {
    let done = dir.join("complete");
    if std::fs::read_to_string(&done).is_ok_and(|m| manifest_matches(dir, &m)) {
        return Ok(());
    }
    let mut manifest = marker() + "\n";
    for f in files() {
        let folder = dir.join(f.folder);
        let target = folder.join(&f.name);
        if !std::fs::read(&target).is_ok_and(|bytes| bytes == f.bytes) {
            std::fs::create_dir_all(&folder)?;
            replace_file(&target, &f.bytes)?;
        }
        let _ = writeln!(
            manifest,
            "{}/{}\t{}\t{:016x}",
            f.folder,
            f.name,
            f.bytes.len(),
            fnv1a(&f.bytes)
        );
    }
    replace_file(&done, manifest.as_bytes())
}

fn marker() -> String {
    format!("sumi built-in assets v{VERSION}")
}

/// Whether the marker is this version's manifest and every file it lists
/// still has the size and hash written at install time.
fn manifest_matches(dir: &Path, manifest: &str) -> bool {
    let mut lines = manifest.lines();
    if lines.next() != Some(marker().as_str()) {
        return false;
    }
    let mut any = false;
    for line in lines {
        let mut parts = line.split('\t');
        let (Some(name), Some(size), Some(hash), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return false;
        };
        let (Ok(size), Ok(hash)) = (size.parse::<u64>(), u64::from_str_radix(hash, 16)) else {
            return false;
        };
        let path = dir.join(name);
        if !std::fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() == size)
            || !std::fs::read(&path).is_ok_and(|bytes| fnv1a(&bytes) == hash)
        {
            return false;
        }
        any = true;
    }
    any
}

/// 64-bit FNV-1a: enough to notice a damaged file, not a security check.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

fn replace_file(target: &Path, bytes: &[u8]) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let (part, mut file) = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let part = target.with_extension(format!("{}.{}.part", std::process::id(), id));
        match std::fs::File::create_new(&part) {
            Ok(file) => break (part, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = file.write_all(bytes);
    drop(file);
    let result = result.and_then(|()| std::fs::rename(&part, target));
    if result.is_err() {
        let _ = std::fs::remove_file(part);
    }
    result
}

/// Every built-in asset, generated (deterministic: same bytes every time).
pub fn files() -> Vec<File> {
    let gray = |folder: &'static str, name: &str, t: Texture| File {
        folder,
        name: format!("{name}.bmp"),
        bytes: t.to_bmp(),
    };
    let mut out = vec![
        gray("papertex", "图画纸", drawing_paper(11)),
        gray("papertex", "画布", canvas(12)),
        gray("papertex", "水彩1", watercolor_paper(13, 24.0, 29.0)),
        gray("papertex", "水彩2", watercolor_paper(14, 40.0, 48.0)),
        gray("brushtex", "图画纸", drawing_paper(21)),
        gray("brushtex", "画布", canvas(22)),
        gray("brushtex", "sumi 石墨", graphite()),
        gray("brushtex", "sumi 棉纸", cotton()),
        gray("brushtex", "sumi 砂纸", pastel()),
        gray("brushfom/blotmap", "sumi 湿边", wet_edge()),
        gray("brushfom/blotmap", "渗化", bleed(31, false)),
        gray("brushfom/blotmap", "渗化和杂色", bleed(32, true)),
        gray("brushfom/brshape", "水彩洇染", watercolor_blot(41)),
        gray("scatter", "星", star()),
    ];
    for (name, points) in [
        ("圆笔", round_bristles()),
        ("平笔", flat_bristles()),
        ("平面", line_bristles()),
        ("sumi 榛形", filbert()),
        ("sumi 斜头", chisel()),
    ] {
        out.push(File {
            folder: "brushfom/bristle",
            name: format!("{name}.bmp"),
            bytes: super::layer_bmp::bristle_bmp(&points).expect("1 to 63 hairs"),
        });
    }
    out.push(File {
        folder: "scatter",
        name: "星.ini".into(),
        bytes: STAR_INI.as_bytes().to_vec(),
    });
    out.push(File {
        folder: "brushfom/brshape",
        name: "水彩洇染.ini".into(),
        bytes: BLOT_INI.as_bytes().to_vec(),
    });
    out
}

/// sumi's settings for its star picture (read like SAI's scatter `.ini`).
const STAR_INI: &str = "\
; sumi built-in scatter picture: a five-pointed star
[Parameters]
Density = 60
AngleControl = 0
Angle = +0
AngleJitter = 15
Scaling = 50
SizeJitter = 50
Spacing = 50
Scattering = 100
";

/// sumi's settings for its watercolor blot shape.
const BLOT_INI: &str = "\
; sumi built-in brush shape: a watercolor blot with a darker rim
[Parameters]
Density = 60
AngleControl = 0
AngleJitter = 100
Scaling = 100
SizeJitter = 20
Spacing = 30
Scattering = 0
";

// ---------------------------------------------------------------------------
// noise

/// A small, fixed hash (no dependency, same on every machine).
fn hash(x: i64, y: i64, seed: u32) -> f32 {
    let mut h = (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (y as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ u64::from(seed).wrapping_mul(0x1656_67B1_9E37_79F9);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    (h >> 40) as f32 / (1u64 << 24) as f32
}

/// Tileable value noise on a `size`-pixel square with `cells` cells a side.
fn value_noise(size: usize, cells: usize, seed: u32, out: &mut [f32], amp: f32) {
    let cell = size as f32 / cells as f32;
    let lattice =
        |i: i64, j: i64| hash(i.rem_euclid(cells as i64), j.rem_euclid(cells as i64), seed);
    let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
    for y in 0..size {
        let fy = y as f32 / cell;
        let (j, ty) = (fy.floor() as i64, smooth(fy.fract()));
        for x in 0..size {
            let fx = x as f32 / cell;
            let (i, tx) = (fx.floor() as i64, smooth(fx.fract()));
            let top = lattice(i, j) * (1.0 - tx) + lattice(i + 1, j) * tx;
            let bottom = lattice(i, j + 1) * (1.0 - tx) + lattice(i + 1, j + 1) * tx;
            out[y * size + x] += (top * (1.0 - ty) + bottom * ty) * amp;
        }
    }
}

/// Fractal noise: octaves of (cells, amplitude).
fn fbm(size: usize, seed: u32, octaves: &[(usize, f32)]) -> Vec<f32> {
    let mut v = vec![0.0; size * size];
    for (k, &(cells, amp)) in octaves.iter().enumerate() {
        value_noise(size, cells, seed.wrapping_add(k as u32 * 7919), &mut v, amp);
    }
    v
}

/// Map values to 8 bits with the given mean and standard deviation.
fn to_texture(size: usize, v: &[f32], mean: f32, sd: f32) -> Texture {
    let n = v.len() as f32;
    let m = v.iter().sum::<f32>() / n;
    let s = (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / n)
        .sqrt()
        .max(1e-6);
    Texture {
        width: size,
        height: size,
        gray: v
            .iter()
            .map(|x| ((x - m) / s * sd + mean).round().clamp(0.0, 255.0) as u8)
            .collect(),
    }
}

// ---------------------------------------------------------------------------
// the images

/// Fine tooth with short fibres. Wrap the horizontal neighbours within
/// each row so that strokes can cross either edge of a tile.
fn graphite() -> Texture {
    const N: usize = 256;
    let mut v = fbm(N, 201, &[(53, 0.30), (137, 0.7), (256, 1.0)]);
    for (y, row) in v.as_chunks_mut::<N>().0.iter_mut().enumerate() {
        for (x, p) in row.iter_mut().enumerate() {
            let fibre = |dx: i64| hash((x as i64 + dx).rem_euclid(N as i64), y as i64, 204);
            *p += 0.35 * (fibre(-1) + fibre(0) + fibre(1));
        }
    }
    to_texture(N, &v, 144.0, 51.0)
}

/// Fine pulp above the larger irregular pockets of cold-pressed paper.
fn cotton() -> Texture {
    let v = fbm(256, 211, &[(13, 0.25), (39, 0.8), (91, 0.7), (256, 0.44)]);
    to_texture(256, &v, 149.0, 52.0)
}

/// Clusters of abrasive grains with occasional deep pores.
fn pastel() -> Texture {
    let mut v = fbm(256, 221, &[(29, 0.5), (83, 0.9), (171, 0.7), (256, 1.0)]);
    for p in &mut v {
        *p -= (1.25 - *p).max(0.0) * 0.8;
    }
    to_texture(256, &v, 125.0, 73.0)
}

fn wet_edge() -> Texture {
    let v = fbm(
        256,
        231,
        &[(11, 0.55), (30, 1.0), (65, 0.75), (128, 0.44), (256, 0.30)],
    );
    to_texture(256, &v, 96.0, 49.0)
}

/// Fine, even paper grain.
fn drawing_paper(seed: u32) -> Texture {
    let v = fbm(512, seed, &[(128, 0.5), (256, 1.0), (512, 0.8), (64, 0.25)]);
    to_texture(512, &v, 122.0, 40.0)
}

/// Woven canvas: over-and-under threads with uneven thickness.
fn canvas(seed: u32) -> Texture {
    const SIZE: usize = 512;
    const PITCH: f32 = 8.0;
    let wobble = fbm(SIZE, seed, &[(32, 1.0), (64, 0.5)]);
    let grain = fbm(SIZE, seed + 1, &[(256, 1.0), (512, 0.6)]);
    let mut v = vec![0.0; SIZE * SIZE];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let w = wobble[y * SIZE + x] - 0.9;
            let (fx, fy) = (x as f32 / PITCH + w * 0.3, y as f32 / PITCH - w * 0.3);
            // which thread lies on top alternates like a plain weave
            let over = (fx.floor() as i64 + fy.floor() as i64).rem_euclid(2) == 0;
            let across = (std::f32::consts::PI * fx.rem_euclid(1.0)).sin();
            let down = (std::f32::consts::PI * fy.rem_euclid(1.0)).sin();
            let thread = if over { down } else { across };
            v[y * SIZE + x] = thread.powf(0.6) + grain[y * SIZE + x] * 0.35;
        }
    }
    to_texture(SIZE, &v, 116.0, 60.0)
}

/// Cold-pressed watercolor paper: rounded bumps about `bump` pixels across
/// (cellular noise), with a little fine grain.
fn watercolor_paper(seed: u32, bump: f32, sd: f32) -> Texture {
    const SIZE: usize = 512;
    let mut v = bumps(SIZE, bump, seed);
    let small = bumps(SIZE, bump * 0.45, seed + 3);
    let grain = fbm(SIZE, seed + 7, &[(256, 1.0), (512, 0.7)]);
    for ((v, s), g) in v.iter_mut().zip(&small).zip(&grain) {
        *v += s * 0.35 + g * 0.12;
    }
    to_texture(SIZE, &v, 107.0 + (sd - 29.0) * 1.2, sd)
}

/// Tileable rounded bumps: 1 at a bump's top, falling to 0 at its rim
/// (distance to the nearest of one jittered point per cell).
fn bumps(size: usize, bump: f32, seed: u32) -> Vec<f32> {
    let cells = ((size as f32 / bump).round() as usize).max(1);
    let cell = size as f32 / cells as f32;
    let point = |i: i64, j: i64| {
        let (ci, cj) = (i.rem_euclid(cells as i64), j.rem_euclid(cells as i64));
        (
            (i as f32 + 0.15 + 0.7 * hash(ci, cj, seed)) * cell,
            (j as f32 + 0.15 + 0.7 * hash(ci, cj, seed ^ 0x5bd1)) * cell,
        )
    };
    let mut out = vec![0.0; size * size];
    for y in 0..size {
        let j = (y as f32 / cell).floor() as i64;
        for x in 0..size {
            let i = (x as f32 / cell).floor() as i64;
            let mut nearest = f32::MAX;
            for dj in -1..=1 {
                for di in -1..=1 {
                    let (px, py) = point(i + di, j + dj);
                    let (dx, dy) = (x as f32 + 0.5 - px, y as f32 + 0.5 - py);
                    nearest = nearest.min(dx * dx + dy * dy);
                }
            }
            let d = (nearest.sqrt() / cell).min(1.0);
            out[y * size + x] = (1.0 - d * d).max(0.0);
        }
    }
    out
}

/// Bleeding edge mottling for brush shapes (`noise` adds fine speckle).
fn bleed(seed: u32, noise: bool) -> Texture {
    let mut v = fbm(256, seed, &[(8, 1.0), (16, 0.6), (32, 0.35), (64, 0.2)]);
    if noise {
        value_noise(256, 256, seed + 99, &mut v, 0.45);
    }
    to_texture(
        256,
        &v,
        if noise { 66.0 } else { 69.0 },
        if noise { 23.0 } else { 30.0 },
    )
}

/// A watercolor blot: an irregular round shape, lighter inside with a
/// stronger rim, on black.
fn watercolor_blot(seed: u32) -> Texture {
    const SIZE: usize = 256;
    let edge = fbm(SIZE, seed, &[(4, 1.0), (8, 0.5), (16, 0.25)]);
    let inner = fbm(SIZE, seed + 5, &[(16, 1.0), (32, 0.5)]);
    let c = SIZE as f32 / 2.0;
    let mut gray = vec![0u8; SIZE * SIZE];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let angle = dy.atan2(dx);
            // radius wobbles with the angle (sampled around a circle)
            let (sx, sy) = (
                (c + angle.cos() * c * 0.5) as usize % SIZE,
                (c + angle.sin() * c * 0.5) as usize % SIZE,
            );
            let radius = c * (0.62 + 0.22 * (edge[sy * SIZE + sx] / 1.75 - 0.5));
            let r = (dx * dx + dy * dy).sqrt() / radius;
            let value = if r >= 1.0 {
                0.0
            } else {
                // a darker band near the rim, the pooled pigment of a dried blot
                let rim = ((r - 0.78) / 0.22).clamp(0.0, 1.0);
                let body = 0.45 + 0.2 * inner[y * SIZE + x] / 1.5;
                let edge_soft = ((1.0 - r) / 0.03).clamp(0.0, 1.0);
                (body + (0.95 - body) * rim) * edge_soft
            };
            gray[y * SIZE + x] = (value * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
    Texture {
        width: SIZE,
        height: SIZE,
        gray,
    }
}

/// A five-pointed star, white on black, antialiased.
fn star() -> Texture {
    const SIZE: usize = 256;
    const SUB: usize = 4;
    let c = SIZE as f32 / 2.0;
    let (outer, inner) = (c * 0.96, c * 0.96 * 0.42);
    let points: Vec<(f32, f32)> = (0..10)
        .map(|k| {
            let r = if k % 2 == 0 { outer } else { inner };
            let a = -std::f32::consts::FRAC_PI_2 + k as f32 * std::f32::consts::PI / 5.0;
            (c + r * a.cos(), c + r * a.sin())
        })
        .collect();
    let inside = |px: f32, py: f32| {
        // even-odd rule
        let mut hit = false;
        let mut j = points.len() - 1;
        for i in 0..points.len() {
            let (xi, yi) = points[i];
            let (xj, yj) = points[j];
            if (yi > py) != (yj > py) && px < (xj - xi) * (py - yi) / (yj - yi) + xi {
                hit = !hit;
            }
            j = i;
        }
        hit
    };
    let mut gray = vec![0u8; SIZE * SIZE];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let mut n = 0;
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let px = x as f32 + (sx as f32 + 0.5) / SUB as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SUB as f32;
                    n += usize::from(inside(px, py));
                }
            }
            gray[y * SIZE + x] = (n * 255 / (SUB * SUB)) as u8;
        }
    }
    Texture {
        width: SIZE,
        height: SIZE,
        gray,
    }
}

/// 63×63 bristle grids: 255 (white) except 0 (black) at each hair.
fn bristles(hairs: impl IntoIterator<Item = (f32, f32)>) -> Vec<u8> {
    let mut points = vec![255u8; 63 * 63];
    for (x, y) in hairs {
        let (x, y) = (x.round() as i64, y.round() as i64);
        if (0..63).contains(&x) && (0..63).contains(&y) {
            points[y as usize * 63 + x as usize] = 0;
        }
    }
    points
}

/// Offsets across the stroke and along it. Stagger the two ranks and
/// taper their ends so the tip leaves a rounded, slightly slanted cap.
fn filbert() -> Vec<u8> {
    bristles(
        [
            (-24, 0),
            (-20, 4),
            (-17, 7),
            (-14, 9),
            (-11, 11),
            (-8, 13),
            (-5, 12),
            (-2, 14),
            (1, 13),
            (4, 12),
            (7, 11),
            (10, 9),
            (13, 8),
            (16, 6),
            (19, 2),
            (22, -1),
            (26, -3),
            (-18, -2),
            (-13, -5),
            (-9, -6),
            (-4, -9),
            (0, -10),
            (5, -9),
            (9, -10),
            (14, -8),
            (18, -5),
        ]
        .into_iter()
        .map(|(x, y)| ((31 + x) as f32, (31 + y) as f32)),
    )
}

/// A marker nib with a fixed slant. Two staggered rows give it thickness
/// even when the stroke runs exactly parallel to the long edge.
fn chisel() -> Vec<u8> {
    bristles((-11..=11).map(|i: i32| {
        let x = i as f32 * 2.0;
        (
            31.0 + x,
            31.0 + x * 0.42 + if i % 2 == 0 { 2.0 } else { -2.0 },
        )
    }))
}

/// A round brush: hairs spread over a disk (sunflower spiral).
fn round_bristles() -> Vec<u8> {
    let n = 28;
    let golden = std::f32::consts::PI * (3.0 - 5f32.sqrt());
    bristles((0..n).map(|k| {
        let r = 27.0 * ((k as f32 + 0.5) / n as f32).sqrt();
        let a = k as f32 * golden;
        (31.0 + r * a.cos(), 31.0 + r * a.sin())
    }))
}

/// A flat brush: hairs in a wide, thin ellipse.
fn flat_bristles() -> Vec<u8> {
    let mut hairs = Vec::new();
    for row in 0..4 {
        let y = 31.0 + (row as f32 - 1.5) * 3.0;
        let half = 28.0 - (row as f32 - 1.5).abs() * 4.0;
        for k in 0..10 {
            let x =
                31.0 - half + k as f32 * (2.0 * half / 9.0) + if row % 2 == 0 { 0.0 } else { 1.5 };
            hairs.push((x, y));
        }
    }
    bristles(hairs)
}

/// A flat face: one even line of hairs.
fn line_bristles() -> Vec<u8> {
    bristles((0..31).map(|k| {
        (
            1.0 + k as f32 * 2.0,
            31.0 + if k % 2 == 0 { 0.0 } else { 1.0 },
        )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_assets_are_valid_and_stable() {
        let a = files();
        let b = files();
        assert_eq!(a.len(), 21);
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.bytes, y.bytes, "{} is deterministic", x.name);
        }
        for f in &a {
            if f.name.ends_with(".bmp") && f.folder != "brushfom/bristle" {
                let t = Texture::from_bmp(&f.bytes).expect("readable");
                let n = t.gray.len() as f32;
                let mean = t.gray.iter().map(|&v| f32::from(v)).sum::<f32>() / n;
                assert!((10.0..200.0).contains(&mean), "{} mean {mean}", f.name);
            }
        }
        for name in [
            "圆笔.bmp",
            "平笔.bmp",
            "平面.bmp",
            "sumi 榛形.bmp",
            "sumi 斜头.bmp",
        ] {
            let f = a.iter().find(|f| f.name == name).unwrap();
            let hairs = super::super::hairs_from_bmp(&f.bytes).expect("bristle grid");
            assert!((1..=63).contains(&hairs.len()), "{name}: {}", hairs.len());
        }
    }

    #[test]
    fn install_writes_a_complete_set_once() {
        let dir = std::env::temp_dir().join(format!("sumi-builtin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        install(&dir).unwrap();
        assert!(dir.join("papertex/画布.bmp").is_file());
        assert!(dir.join("scatter/星.ini").is_file());
        let stamp = std::fs::metadata(dir.join("papertex/画布.bmp"))
            .unwrap()
            .modified()
            .unwrap();
        install(&dir).unwrap();
        let again = std::fs::metadata(dir.join("papertex/画布.bmp"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(stamp, again, "a complete set is not rewritten");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// `SUMI_BUILTIN_DUMP=<dir> cargo test -p sumi-core -- --ignored dump_builtin`
/// writes the built-in assets to look at.
#[cfg(test)]
#[test]
#[ignore]
fn dump_builtin() {
    if let Some(dir) = std::env::var_os("SUMI_BUILTIN_DUMP") {
        install(Path::new(&dir)).unwrap();
    }
}

#[cfg(test)]
mod without_sai {
    use super::super::{Kind, bristle, names, path, set_roots, texture, use_builtin};

    #[test]
    fn built_in_assets_stand_in_when_no_folder_has_any() {
        let _guard = super::super::ROOT_TEST.lock().unwrap();
        use_builtin(true);
        set_roots(vec![]);
        let papers = names(Kind::Paper);
        for name in ["图画纸", "画布", "水彩1", "水彩2"] {
            assert!(papers.iter().any(|n| n == name), "{name} in {papers:?}");
            assert!(texture(Kind::Paper, name).is_some(), "{name} loads");
        }
        assert!(texture(Kind::BrushTexture, "画布").is_some());
        assert!(texture(Kind::Blot, "渗化").is_some());
        assert!(texture(Kind::BrushShape, "水彩洇染").is_some());
        assert!(texture(Kind::Scatter, "星").is_some());
        for name in ["圆笔", "平笔", "平面"] {
            assert!(bristle(name).is_some_and(|h| !h.is_empty()), "{name}");
        }
        // the scatter tool's default picture comes with its settings
        let (scatter, _, _) = crate::scatter::preset_for("星").expect("星.ini");
        assert_eq!(scatter.shape, "星");
        assert!(scatter.scattering > 0.0, "{scatter:?}");
        assert!(path(Kind::Scatter, "星").is_some());
        use_builtin(false);
        set_roots(vec![]);
    }
}
