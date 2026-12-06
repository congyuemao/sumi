use sumi_core::document::{EffectColor, SourceKind};
use sumi_core::layer::{BinaryColor, Fringe, Layer, LayerMask, PaperTexture};
use sumi_core::tile::{ONE, TILE, Tile};
use sumi_core::{BlendMode, Color, Document};
use sumi_gpu::{Compositor, Error, PowerPreference, check_supported};

const MODES: [BlendMode; 34] = BlendMode::MENU;

struct Random(u64);
impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as u32
    }
    fn unit(&mut self) -> f32 {
        (self.next() % 65537) as f32 / 65536.0
    }
}

fn random_doc(seed: u64, n: usize, background: Option<Color>) -> Document {
    // Cropped edges, multiple tiles, missing/negative/outside tiles, and alpha
    // from zero and one storage quantum through opaque.
    let mut d = Document::new(269, 259, background).unwrap();
    d.layers.clear();
    let mut rng = Random(seed);
    for i in 0..n {
        let mut l = Layer::new(i as u32 + 1, "random");
        l.props.blend = MODES[i % MODES.len()];
        l.props.opacity = if i % 7 == 6 { 0.0 } else { rng.unit() };
        l.props.visible = i % 11 != 10;
        for key in [(-1, 0), (0, 0), (1, 0), (0, 1), (1, 1), (9, 9)] {
            if rng.next().is_multiple_of(5) {
                continue;
            }
            let mut t = Tile::transparent();
            for (j, px) in t.raw_mut().iter_mut().enumerate() {
                let a = match j % 13 {
                    0 => 0,
                    1 => 1,
                    2 => ONE,
                    _ => (rng.next() % (u32::from(ONE) + 1)) as u16,
                };
                *px = [
                    (rng.next() % (u32::from(a) + 1)) as u16,
                    (rng.next() % (u32::from(a) + 1)) as u16,
                    (rng.next() % (u32::from(a) + 1)) as u16,
                    a,
                ];
            }
            l.tiles.insert(key, t);
        }
        d.layers.push(l);
    }
    d
}

fn matches(gpu: &[u8], cpu: &[u8]) -> u8 {
    assert_eq!(gpu.len(), cpu.len());
    let (at, delta) = gpu
        .iter()
        .zip(cpu)
        .enumerate()
        .map(|(i, (&a, &b))| (i, a.abs_diff(b)))
        .max_by_key(|x| x.1)
        .unwrap();
    assert!(
        delta <= 1,
        "channel {at}: GPU {:?}, CPU {:?}, delta {delta}",
        &gpu[at / 4 * 4..at / 4 * 4 + 4],
        &cpu[at / 4 * 4..at / 4 * 4 + 4]
    );
    delta
}

#[test]
fn gpu_matches_cpu_and_invalidates_cached_tiles() {
    let _turn = sumi_gpu::device_test_lock();
    let mut gpu = match Compositor::new(PowerPreference::LowPower) {
        Ok(g) => g,
        Err(Error::NoAdapter(e)) => {
            eprintln!("SKIP GPU correctness: no adapter: {e}");
            return;
        }
        Err(e) => panic!("GPU initialization failed: {e}"),
    };
    eprintln!("GPU correctness adapter: {:?}", gpu.adapter_info());
    let fresh = random_doc(19, 2, Some(Color([91, 133, 201])));
    matches(&gpu.render_rgba8(&fresh).unwrap(), &fresh.render_rgba8());
    let mut worst = 0;
    for (seed, n, bg) in [
        (1, 1, None),
        (7, 5, None),
        (19, 10, Some(Color([91, 133, 201]))),
        (77, 17, None),
        (401, 50, None),
    ] {
        let d = random_doc(seed, n, bg);
        let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
        let display = gpu.render_tiles_premul8(&d, &keys).unwrap();
        let reference = d.render_tiles_premul8(&keys, None, None);
        for (actual, expected) in display.iter().zip(&reference) {
            matches(actual, expected);
        }
        eprintln!("Comparing seed {seed}, {n} layers, background {bg:?}");
        if seed == 19 {
            for end in 0..=n {
                let mut prefix = d.clone();
                prefix.layers.truncate(end);
                gpu.clear_cache();
                let a = gpu.render_rgba8(&prefix).unwrap();
                let b = prefix.render_rgba8();
                // Regression for Intel/DX12 texture initialization: repeated
                // allocation + full upload must not expose stale heap pixels.
                worst = worst.max(matches(&a, &b));
            }
        }
        worst = worst.max(matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8()));
        matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
        assert_eq!(gpu.stats().uploaded_tiles, 0);
    }
    let mut d = random_doc(53, 5, None);
    for layer in &mut d.layers {
        layer
            .tiles
            .entry((0, 0))
            .or_insert_with(|| Tile::filled([0.1, 0.2, 0.3, 0.5]));
    }
    // Ensure a uniquely owned source becomes COW while held by the GPU cache.
    d.layers[0]
        .tiles
        .insert((0, 0), Tile::filled([0.2, 0.1, 0.3, 0.5]));
    gpu.render_rgba8(&d).unwrap();
    for _ in 0..3 {
        d.layers[0].tiles.get_mut(&(0, 0)).unwrap().raw_mut()[0][0] += 1_000;
        matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
        assert_eq!(gpu.stats().uploaded_tiles, 1);
        assert_eq!(gpu.stats().uploaded_bytes, (TILE * TILE * 8) as u64);
    }
    // Metadata changes and reordering must not upload any pixels.
    d.layers.reverse();
    d.layers[1].props.visible = false;
    d.layers[2].props.opacity = 0.003;
    d.layers[3].props.blend = BlendMode::Overlay;
    d.background = Some(Color([13, 17, 23]));
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    assert_eq!(gpu.stats().uploaded_tiles, 0);
    d.layers[4].tiles.remove(&(0, 0));
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    assert_eq!(gpu.stats().uploaded_tiles, 0);
    // Reuse a freed slot; duplicates and partial edge requests.
    d.layers[4]
        .tiles
        .insert((0, 0), Tile::filled([0.2, 0.2, 0.2, 0.5]));
    let keys = [(1, 1), (0, 0), (1, 1)];
    for (a, b) in gpu
        .render_tiles_rgba8(&d, &keys)
        .unwrap()
        .iter()
        .zip(d.render_tiles_rgba8(&keys, None))
    {
        matches(a, &b);
    }
    assert_eq!(gpu.stats().uploaded_tiles, 1);
    // Adding a layer grows the atlas through a GPU copy, not source uploads.
    let mut added = Layer::new(1000, "new layer");
    added
        .tiles
        .insert((0, 0), Tile::filled([0.1, 0.3, 0.2, 0.7]));
    d.layers.push(added);
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    assert_eq!(gpu.stats().uploaded_tiles, 1);
    d.layers.pop();
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    assert_eq!(gpu.stats().uploaded_tiles, 0);
    assert!(gpu.render_tiles_rgba8(&d, &[]).unwrap().is_empty());
    assert!(matches!(
        gpu.render_tiles_rgba8(&d, &[(-1, 0)]),
        Err(Error::Unsupported(_))
    ));
    d.layers.clear();
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    d.background = None;
    matches(&gpu.render_rgba8(&d).unwrap(), &d.render_rgba8());
    eprintln!("GPU random reference comparisons: maximum channel difference {worst}/255");
}

#[test]
fn unsupported_documents_are_rejected_without_a_device() {
    let mut base = Document::new(3, 5, None).unwrap();
    base.layers[0]
        .tiles
        .insert((0, 0), Tile::filled([0.2, 0.3, 0.4, 0.5]));
    // every blend mode, folders, masks, clipping and pass-through are done
    for blend in BlendMode::MENU {
        let mut d = base.clone();
        d.layers[0].props.blend = blend;
        assert!(check_supported(&d).is_ok(), "{blend:?}");
    }
    for variant in 0..4 {
        let mut d = base.clone();
        let l = &mut d.layers[0];
        match variant {
            0 => {
                let inner = l.clone();
                l.tiles.clear();
                l.children = Some(vec![inner]);
            }
            1 => l.mask = Some(LayerMask::default()),
            2 => l.props.clipping = true,
            _ => {
                let inner = l.clone();
                l.tiles.clear();
                l.children = Some(vec![inner]);
                l.props.pass_through = true;
            }
        }
        assert!(check_supported(&d).is_ok(), "variant {variant}");
    }
    // so are a raster layer's effects (worked out on the CPU)
    for variant in 0..3 {
        let mut d = base.clone();
        let l = &mut d.layers[0];
        match variant {
            0 => {
                l.props.paper = Some(PaperTexture {
                    name: "paper".into(),
                    strength: 50,
                    scale: 100,
                    flag: 0,
                })
            }
            1 => {
                l.props.fringe = Some(Fringe {
                    kind: "watr".into(),
                    width: 2,
                    strength: 50,
                })
            }
            _ => {
                l.props.binary = Some(BinaryColor {
                    threshold: 50,
                    extra: 0,
                })
            }
        }
        assert!(check_supported(&d).is_ok(), "effect {variant}");
    }
    // and paper on a folder (in the shader)
    let mut d = base.clone();
    let inner = d.layers[0].clone();
    let l = &mut d.layers[0];
    l.tiles.clear();
    l.children = Some(vec![inner]);
    l.props.paper = Some(PaperTexture {
        name: "paper".into(),
        strength: 50,
        scale: 100,
        flag: 0,
    });
    assert!(check_supported(&d).is_ok());
}

/// Like [`matches`], but a few pixels in ten thousand may differ more: the
/// modes that jump at a threshold (hard mix's `b + s >= 1`, darker/lighter
/// color's luminosity comparison) flip on differences of 1e-5, such as a
/// mask stored at 1/32768 steps on the GPU. Seen once in 39 random trees
/// (one pixel of 262144, 2026-11-21).
fn mostly_matches(gpu: &[u8], cpu: &[u8]) -> u8 {
    assert_eq!(gpu.len(), cpu.len());
    let pixels = gpu.len() / 4;
    let off = gpu
        .chunks(4)
        .zip(cpu.chunks(4))
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 1))
        .count();
    assert!(
        off * 10_000 <= pixels,
        "{off} of {pixels} pixels differ by more than 1"
    );
    gpu.chunks(4)
        .zip(cpu.chunks(4))
        .flat_map(|(a, b)| a.iter().zip(b.iter()).map(|(x, y)| x.abs_diff(*y)))
        .filter(|&d| d <= 1)
        .max()
        .unwrap_or(0)
}

/// A random tree: raster layers, normal and pass-through folders, clipping
/// (folders clipping too), masks, every blend mode, hidden and 0 % layers,
/// water fringes, binary color, paper (when SAI's textures are installed).
fn random_tree(rng: &mut Random, next: &mut u32, depth: usize) -> Vec<Layer> {
    let n = 2 + rng.next() as usize % 5;
    (0..n)
        .map(|_| {
            *next += 1;
            let mut l = Layer::new(*next, "random");
            l.props.blend = MODES[rng.next() as usize % MODES.len()];
            l.props.opacity = if rng.next().is_multiple_of(9) {
                0.0
            } else {
                0.2 + rng.unit() * 0.8
            };
            l.props.visible = !rng.next().is_multiple_of(10);
            l.props.clipping = rng.next().is_multiple_of(4);
            if depth < 3 && rng.next().is_multiple_of(4) {
                l.children = Some(random_tree(rng, next, depth + 1));
                l.props.pass_through = rng.next().is_multiple_of(2);
            } else {
                for key in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if rng.next().is_multiple_of(3) {
                        continue;
                    }
                    let mut t = Tile::transparent();
                    let c = [rng.unit(), rng.unit(), rng.unit()];
                    for (j, px) in t.raw_mut().iter_mut().enumerate() {
                        let a = match j % 11 {
                            0 => 0,
                            1 => ONE,
                            _ => ((j * 37 % 251) as u32 * u32::from(ONE) / 250) as u16,
                        };
                        let a32 = f32::from(a);
                        *px = [
                            (c[0] * a32) as u16,
                            (c[1] * a32) as u16,
                            (c[2] * a32) as u16,
                            a,
                        ];
                    }
                    l.tiles.insert(key, t);
                }
            }
            if rng.next().is_multiple_of(5) {
                let mut m = LayerMask::default();
                for key in [(0, 0), (1, 1)] {
                    for (j, v) in m.hide_mut().tile_mut(key).iter_mut().enumerate() {
                        *v = (j % 509) as f32 / 400.0;
                    }
                }
                l.mask = Some(m);
            }
            if l.children.is_none() {
                effect(&mut l, rng);
            } else if rng.next().is_multiple_of(3) {
                l.props.paper = Some(PaperTexture {
                    name: paper_name().unwrap(),
                    strength: (rng.next() % 101) as u16,
                    scale: 30 + (rng.next() % 300) as u16,
                    flag: 0,
                });
            }
            l
        })
        .collect()
}

/// Maybe a layer effect on `l`.
fn effect(l: &mut Layer, rng: &mut Random) {
    match rng.next() % 6 {
        0 => {
            l.props.fringe = Some(Fringe {
                kind: "watr".into(),
                width: 1 + (rng.next() % 15) as u16,
                strength: (rng.next() % 101) as u16,
            })
        }
        1 => {
            l.props.binary = Some(BinaryColor {
                threshold: rng.next() % 101,
                extra: 0,
            })
        }
        2 => {
            if let Some(name) = paper_name() {
                l.props.paper = Some(PaperTexture {
                    name,
                    strength: 1 + (rng.next() % 100) as u16,
                    scale: 50 + (rng.next() % 200) as u16,
                    flag: 0,
                });
            }
        }
        _ => {}
    }
}

/// A paper texture: a generated one in a folder of this test process's own
/// (the asset folders are process-wide; no other test here uses them).
fn paper_name() -> Option<String> {
    static ROOT: std::sync::OnceLock<Option<std::path::PathBuf>> = std::sync::OnceLock::new();
    let root = ROOT.get_or_init(|| {
        let root = std::env::temp_dir().join("sumi-gpu-test-paper");
        let dir = root.join("papertex");
        std::fs::create_dir_all(&dir).ok()?;
        let (width, height) = (61, 47);
        let gray = (0..width * height)
            .map(|i| ((i * 37 + i / width * 11) % 256) as u8)
            .collect();
        let t = sumi_core::texture::Texture {
            width,
            height,
            gray,
        };
        std::fs::write(dir.join("test paper.bmp"), t.to_bmp()).ok()?;
        sumi_core::texture::set_roots(vec![root.clone()]);
        Some(root)
    });
    root.as_ref()?;
    sumi_core::texture::names(sumi_core::texture::Kind::Paper)
        .into_iter()
        .next()
}

fn gpu() -> Option<Compositor> {
    match Compositor::new(PowerPreference::LowPower) {
        Ok(g) => Some(g),
        Err(Error::NoAdapter(e)) => {
            eprintln!("SKIP GPU test: no adapter: {e}");
            None
        }
        Err(e) => panic!("GPU initialization failed: {e}"),
    }
}

#[test]
fn gpu_matches_cpu_on_layer_trees() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = gpu() else { return };
    // as the window does: the deep-stack pipeline compiled on another thread
    assert!(!gpu.has_deep());
    let builder = gpu.deep_builder();
    let pipeline = std::thread::spawn(move || builder.build())
        .join()
        .unwrap()
        .unwrap();
    gpu.install_deep(pipeline);
    assert!(gpu.has_deep());
    let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
    let mut worst = 0;
    let mut deep = 0;
    for seed in 1..40u64 {
        let mut rng = Random(seed * 7919);
        let mut d = Document::new(269, 259, (seed % 2 == 0).then_some(Color::WHITE)).unwrap();
        let mut next = 1;
        d.layers = random_tree(&mut rng, &mut next, 0);
        deep += keys
            .iter()
            .filter(|&&k| sumi_gpu::needs_deep(&d.tile_program(k, None).unwrap()))
            .count();
        let display = gpu.render_tiles_premul8(&d, &keys).unwrap();
        let reference = d.render_tiles_premul8(&keys, None, None);
        for (actual, expected) in display.iter().zip(&reference) {
            worst = worst.max(mostly_matches(actual, expected));
        }
        worst = worst.max(mostly_matches(
            &gpu.render_rgba8(&d).unwrap(),
            &d.render_rgba8(),
        ));
        // nothing changed: nothing uploaded
        gpu.render_tiles_premul8(&d, &keys).unwrap();
        assert_eq!(gpu.stats().uploaded_tiles, 0, "seed {seed}");
    }
    assert!(deep > 10, "{deep} tiles with deep folder stacks");
    eprintln!("GPU layer trees: maximum channel difference {worst}/255");
}

#[test]
fn gpu_does_layer_effects_and_follows_their_changes() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = gpu() else { return };
    let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
    let mut d = random_doc(9, 3, Some(Color::WHITE));
    let check = |gpu: &mut Compositor, d: &Document| {
        let display = gpu.render_tiles_premul8(d, &keys).unwrap();
        for (actual, expected) in display
            .iter()
            .zip(&d.render_tiles_premul8(&keys, None, None))
        {
            matches(actual, expected);
        }
    };
    d.layers[1].props.fringe = Some(Fringe {
        kind: "watr".into(),
        width: 8,
        strength: 80,
    });
    d.layers[2].props.binary = Some(BinaryColor {
        threshold: 40,
        extra: 0,
    });
    if let Some(name) = paper_name() {
        d.layers[0].props.paper = Some(PaperTexture {
            name,
            strength: 70,
            scale: 100,
            flag: 0,
        });
    } else {
        panic!("the test paper texture was not found");
    }
    check(&mut gpu, &d);
    // nothing changed: nothing worked out or uploaded again
    gpu.render_tiles_premul8(&d, &keys).unwrap();
    assert_eq!(gpu.stats().uploaded_tiles, 0);
    // a change in one tile reaches its fringed neighbours
    let t = d.layers[1].tiles.get_mut(&(0, 0)).unwrap();
    t.raw_mut()[255 * 256 + 255] = [0, 0, 0, 0];
    check(&mut gpu, &d);
    assert!(gpu.stats().uploaded_tiles >= 2, "{:?}", gpu.stats());
    // so does a change of the settings, or of the document's 效果颜色
    d.layers[2].props.binary.as_mut().unwrap().threshold = 70;
    check(&mut gpu, &d);
    assert!(gpu.stats().uploaded_tiles >= 1);
    d.effect_color = sumi_core::document::EffectColor::Deep;
    check(&mut gpu, &d);
    assert!(gpu.stats().uploaded_tiles >= 1);
}

/// A folder's paper is done in the shader with `texture::apply_q14_fx`'s
/// integer steps: every effect color, strengths from none to full, every
/// alpha level of the content, clipping onto it and a mask after it.
#[test]
fn gpu_applies_folder_paper_like_the_cpu() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = gpu() else { return };
    let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
    let colors = [
        EffectColor::Normal,
        EffectColor::Vivid,
        EffectColor::Deep,
        EffectColor::Multiply,
        EffectColor::Ver1,
    ];
    let mut worst = 0;
    for (i, color) in colors.into_iter().enumerate() {
        for strength in [0, 1, 37, 100] {
            for background in [None, Some(Color::WHITE)] {
                let mut d = random_doc(31 + i as u64, 6, background);
                d.effect_color = color;
                let children = std::mem::take(&mut d.layers);
                let mut f = Layer::new(100, "papered");
                f.children = Some(children);
                f.props.paper = Some(PaperTexture {
                    name: paper_name().unwrap(),
                    strength,
                    scale: 70,
                    flag: 0,
                });
                f.props.blend = MODES[i * 5 % MODES.len()];
                if strength == 37 {
                    let mut m = LayerMask::default();
                    for (j, v) in m.hide_mut().tile_mut((0, 0)).iter_mut().enumerate() {
                        *v = (j % 300) as f32 / 299.0;
                    }
                    f.mask = Some(m);
                }
                let mut under = Layer::new(101, "under");
                under
                    .tiles
                    .insert((0, 0), Tile::filled([0.3, 0.2, 0.1, 0.6]));
                under
                    .tiles
                    .insert((1, 1), Tile::filled([0.0, 0.5, 0.5, 1.0]));
                let mut clip = Layer::new(102, "clip");
                clip.props.clipping = true;
                clip.props.blend = BlendMode::Multiply;
                clip.tiles
                    .insert((0, 0), Tile::filled([0.1, 0.4, 0.2, 0.8]));
                // the folder as a base with a clipping layer, then as one
                // clipping onto `under`
                d.layers = if strength == 100 {
                    f.props.clipping = true;
                    vec![under, f]
                } else {
                    vec![under, f, clip]
                };
                let program = d.tile_program((0, 0), None).unwrap();
                // 0 % is no paper, on the CPU too
                assert_eq!(
                    program
                        .ops
                        .iter()
                        .any(|o| matches!(o, sumi_core::document::Op::Paper { .. })),
                    strength > 0
                );
                let display = gpu.render_tiles_premul8(&d, &keys).unwrap();
                let reference = d.render_tiles_premul8(&keys, None, None);
                for (actual, expected) in display.iter().zip(&reference) {
                    worst = worst.max(matches(actual, expected));
                }
                // the paper shows (it is not a no-op that matches trivially)
                if strength == 37 {
                    d.layers[1].props.paper = None;
                    let plain = d.render_tiles_premul8(&keys, None, None);
                    let changed = plain[0]
                        .iter()
                        .zip(&reference[0])
                        .filter(|(a, b)| a.abs_diff(**b) > 2)
                        .count();
                    assert!(changed > 1000, "{color:?}: {changed}");
                }
            }
        }
    }
    eprintln!("GPU folder paper: maximum channel difference {worst}/255");
}

#[test]
fn gpu_shows_the_stroke_preview() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = gpu() else { return };
    let mut d = random_doc(5, 4, Some(Color::WHITE));
    let layer = d.layers[2].id;
    let tiles = [((0, 0), Tile::filled([0.1, 0.5, 0.2, 0.8]))]
        .into_iter()
        .collect();
    let mut mask = std::collections::HashMap::new();
    mask.insert((1, 1), vec![0.5f32; TILE * TILE].into_boxed_slice());
    d.layers[2].mask = Some(LayerMask::default());
    let preview = sumi_core::document::StrokePreview {
        layer,
        tiles: &tiles,
        mask: &mask,
    };
    let keys = [(0, 0), (1, 1)];
    let display = gpu
        .render_tiles_premul8_with(&d, &keys, Some(&preview), None)
        .unwrap();
    let reference = d.render_tiles_premul8(&keys, Some(&preview), None);
    for (actual, expected) in display.iter().zip(&reference) {
        matches(actual, expected);
    }
    // the preview ends: the layer's own pixels again
    let display = gpu.render_tiles_premul8(&d, &keys).unwrap();
    for (actual, expected) in display
        .iter()
        .zip(&d.render_tiles_premul8(&keys, None, None))
    {
        matches(actual, expected);
    }
}

/// With a stroke cache, a preview is composited from the kept "below" and
/// "above" of each level plus its live part: the same as the CPU, for
/// layers at every depth of random trees, and the kept composites are
/// uploaded once (the next preview frame uploads only the preview).
#[test]
fn gpu_previews_through_kept_composites() {
    let _turn = sumi_gpu::device_test_lock();
    let Some(mut gpu) = gpu() else { return };
    let builder = gpu.deep_builder();
    let pipeline = std::thread::spawn(move || builder.build())
        .join()
        .unwrap()
        .unwrap();
    gpu.install_deep(pipeline);
    let keys = [(0, 0), (1, 0), (0, 1), (1, 1)];
    let mut worst = 0;
    let (mut loads, mut maps) = (0, 0);
    for seed in 1..10u64 {
        let mut rng = Random(seed * 6151);
        let mut d = Document::new(269, 259, (seed % 2 == 0).then_some(Color::WHITE)).unwrap();
        let mut next = 1;
        d.layers = random_tree(&mut rng, &mut next, 0);
        if seed % 3 == 0 {
            // all Normal: the layers above are kept as one image
            fn normal(layers: &mut [Layer]) {
                for l in layers {
                    l.props.blend = BlendMode::Normal;
                    l.props.pass_through = false;
                    if let Some(c) = &mut l.children {
                        normal(c);
                    }
                }
            }
            normal(&mut d.layers);
        } else if seed % 3 == 1 {
            // only linear modes: the layers above are kept as a map
            fn linear(layers: &mut [Layer], rng: &mut Random) {
                const LINEAR: [BlendMode; 5] = [
                    BlendMode::Normal,
                    BlendMode::Multiply,
                    BlendMode::Screen,
                    BlendMode::Exclusion,
                    BlendMode::HardLight,
                ];
                for l in layers {
                    l.props.blend = LINEAR[rng.next() as usize % LINEAR.len()];
                    if let Some(c) = &mut l.children {
                        linear(c, rng);
                    }
                }
            }
            linear(&mut d.layers, &mut rng);
        }
        let rasters: Vec<u32> = d
            .walk()
            .iter()
            .filter(|l| !l.is_folder())
            .map(|l| l.id)
            .collect();
        for &layer in [
            rasters[0],
            rasters[rasters.len() / 2],
            rasters[rasters.len() - 1],
        ]
        .iter()
        {
            let cache = d.stroke_cache(layer).unwrap();
            for frame in 0..2 {
                let tiles = [
                    ((0, 0), Tile::filled([0.1, 0.5, 0.2, 0.8])),
                    ((1, 1), Tile::filled([0.6 * rng.unit(), 0.3, 0.1, 0.6])),
                ]
                .into_iter()
                .collect();
                let mask = std::collections::HashMap::new();
                let preview = sumi_core::document::StrokePreview {
                    layer,
                    tiles: &tiles,
                    mask: &mask,
                };
                d.prepare_kept(&keys, Some(&preview), &cache);
                for &k in &keys {
                    let p = d.tile_program_cached(k, Some(&preview), &cache).unwrap();
                    for o in &p.ops {
                        match o {
                            sumi_core::document::Op::Load { .. } => loads += 1,
                            sumi_core::document::Op::Map { .. } => maps += 1,
                            _ => {}
                        }
                    }
                }
                let display = gpu
                    .render_tiles_premul8_with(&d, &keys, Some(&preview), Some(&cache))
                    .unwrap();
                let reference = d.render_tiles_premul8(&keys, Some(&preview), None);
                for (actual, expected) in display.iter().zip(&reference) {
                    worst = worst.max(mostly_matches(actual, expected));
                }
                if frame == 1 {
                    // only the previewed layer's own sources changed (with
                    // a water fringe, its neighbouring tiles too): nothing
                    // kept is uploaded again
                    let own: usize = keys
                        .iter()
                        .map(|&k| {
                            d.tile_program_cached(k, Some(&preview), &cache)
                                .unwrap()
                                .sources
                                .iter()
                                .filter(|s| {
                                    s.layer == layer && !matches!(s.kind(), SourceKind::Kept { .. })
                                })
                                .count()
                        })
                        .sum();
                    assert!(
                        gpu.stats().uploaded_tiles <= own,
                        "seed {seed} layer {layer}: {} uploads, {own} own sources",
                        gpu.stats().uploaded_tiles
                    );
                }
            }
        }
        // the preview over, the plain composite again
        let display = gpu.render_tiles_premul8(&d, &keys).unwrap();
        for (actual, expected) in display
            .iter()
            .zip(&d.render_tiles_premul8(&keys, None, None))
        {
            worst = worst.max(mostly_matches(actual, expected));
        }
    }
    assert!(
        loads > 25 && maps > 5,
        "{loads} kept loads, {maps} kept maps"
    );
    eprintln!("GPU previews through kept composites: maximum channel difference {worst}/255");
}
