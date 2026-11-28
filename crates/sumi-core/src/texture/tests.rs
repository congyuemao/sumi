#[test]
fn gray_bmp_round_trip() {
    let t = super::Texture {
        width: 3,
        height: 2,
        gray: vec![0, 10, 20, 200, 254, 255],
    };
    let back = super::Texture::from_bmp(&t.to_bmp()).unwrap();
    assert_eq!((back.width, back.height, back.gray), (3, 2, t.gray));
}

use super::*;

fn bmp8(w: usize, h: usize, px: &[u8]) -> Vec<u8> {
    let row = w.div_ceil(4) * 4;
    let off = 14 + 40 + 1024;
    let mut b = vec![0u8; off + row * h];
    b[0..2].copy_from_slice(b"BM");
    b[10..14].copy_from_slice(&(off as u32).to_le_bytes());
    b[14..18].copy_from_slice(&40u32.to_le_bytes());
    b[18..22].copy_from_slice(&(w as i32).to_le_bytes());
    b[22..26].copy_from_slice(&(h as i32).to_le_bytes());
    b[28..30].copy_from_slice(&8u16.to_le_bytes());

    for i in 0..256 {
        b[54 + i * 4] = 255 - i as u8;
    }
    for y in 0..h {
        for x in 0..w {
            b[off + (h - 1 - y) * row + x] = px[y * w + x];
        }
    }
    b
}

#[test]
fn bmp_takes_color_index_and_flips_rows() {
    let t = Texture::from_bmp(&bmp8(3, 2, &[1, 2, 3, 4, 5, 6])).unwrap();
    assert_eq!((t.width, t.height, t.gray), (3, 2, vec![1, 2, 3, 4, 5, 6]));
}

#[test]
fn full_scale_repeats_texture_exactly() {
    let t = Texture {
        width: 4,
        height: 2,
        gray: (0..8).collect(),
    };
    let v = sample(&t, 100, -2, 0, 8, 3);
    assert_eq!(&v[0..8], &[2, 3, 0, 1, 2, 3, 0, 1]);
    assert_eq!(&v[8..16], &[6, 7, 4, 5, 6, 7, 4, 5]);
    assert_eq!(&v[16..24], &v[0..8]);

    let t = Texture {
        width: 2,
        height: 1,
        gray: vec![0, 200],
    };
    let v = sample(&t, 200, 0, 0, 4, 1);
    assert!(v.iter().any(|&g| g > 0 && g < 200), "{v:?}");
}

#[test]
fn dark_paper_thickens_light_paper_lightens() {
    let one = 0x4000;
    let px = [one / 4, one / 2, one / 4, one / 2];

    let mid = apply_q14(px, 128, 100);
    assert!((0..4).all(|i| (mid[i] - px[i]).abs() <= 16), "{mid:?}");
    assert_eq!(apply_q14(px, 0, 0), px);
    let dark = apply_q14(px, 0, 100);
    assert!(dark[3] > px[3], "{dark:?}");
    let light = apply_q14(px, 255, 100);
    assert_eq!(light[3], px[3]);
    assert!(light[0] > px[0] && light[0] <= light[3], "{light:?}");

    assert_eq!(apply_q14([0; 4], 0, 100), [0; 4]);
}

#[cfg(test)]
mod asset_tests {
    use super::*;
    use crate::texture::layer_bmp::layer_asset_bmp;

    struct Fixture {
        dir: PathBuf,
        previous: Option<Vec<PathBuf>>,
    }
    impl Fixture {
        fn new() -> Self {
            let id = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let dir =
                std::env::temp_dir().join(format!("sumi-texture-{}-{id}", std::process::id()));
            std::fs::create_dir(&dir).unwrap();
            let previous = assets().roots.clone();
            Self { dir, previous }
        }
        fn write(&self, root: &str, folder: &str, name: &str, bytes: &[u8]) -> PathBuf {
            let dir = self.dir.join(root).join(folder);
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        }
    }
    impl Drop for Fixture {
        fn drop(&mut self) {
            let mut state = assets();
            state.roots = self.previous.take();
            state.textures.clear();
            state.bristles.clear();
            drop(state);
            std::fs::remove_dir_all(&self.dir).expect("remove test fixture");
        }
    }
    #[test]
    fn registration_uses_current_layer_and_soft_selection() {
        use ImageType::*;
        let mut doc = crate::Document::new(12, 8, Some(crate::Color([255, 255, 255]))).unwrap();
        let hidden = doc.layers[0].id;
        doc.layer_mut(hidden).unwrap().set_pixel(2, 1, [1.0; 4]);
        let id = doc.alloc_id();
        doc.layers.push(crate::Layer::new(id, "source"));
        let src = doc.layer_mut(id).unwrap();
        src.set_pixel(2, 1, [0.0, 0.0, 0.0, 1.0]);
        src.set_pixel(3, 1, [1.0; 4]);
        src.set_pixel(4, 1, [0.25, 0.0, 0.0, 0.5]);
        src.set_pixel(10, 5, [0.0, 0.0, 0.0, 1.0]);
        let mut mask = crate::selection::Mask::new();
        mask.set(2, 1, 0.5);
        mask.set(4, 1, 1.0);
        doc.restore_selection(Arc::new(mask));

        let samples = |kind, mode| {
            let bmp = layer_asset_bmp(&doc, id, kind, mode).unwrap();
            let tex = Texture::from_bmp(&bmp).unwrap();
            assert_eq!((tex.width, tex.height), (3, 1));
            tex.gray
        };
        assert_eq!(samples(Kind::BrushShape, Alpha), [128, 0, 128]);
        assert_eq!(samples(Kind::Scatter, BlackOnWhite), [128, 0, 109]);
        assert_eq!(samples(Kind::Scatter, WhiteOnBlack), [0, 0, 19]);
        for kind in [Kind::Paper, Kind::BrushTexture, Kind::Blot] {
            assert_eq!(samples(kind, Alpha), [127, 255, 127]);
        }
        doc.restore_selection(Arc::new(crate::selection::Mask::new()));
        let bmp = layer_asset_bmp(&doc, id, Kind::Paper, BlackOnWhite).unwrap();
        let tex = Texture::from_bmp(&bmp).unwrap();
        assert_eq!((tex.width, tex.height), (9, 5));
        assert_eq!((tex.gray[0], tex.gray[1]), (0, 255));
    }

    #[test]
    fn new_assets_follow_reader_limits_and_bristle_grid() {
        use ImageType::*;
        for kind in [
            Kind::Paper,
            Kind::BrushTexture,
            Kind::Blot,
            Kind::BrushShape,
            Kind::Scatter,
        ] {
            assert!(kind.validate_asset_size(1024, 1).is_ok());
            assert!(kind.validate_asset_size(1, 1024).is_ok());
            assert!(kind.validate_asset_size(1025, 1).is_err());
            assert!(kind.validate_asset_size(1, 1025).is_err());
            assert!(kind.validate_asset_size(0, 1).is_err());
            assert!(!kind.image_types().contains(&Argb));
        }
        let mut doc = crate::Document::new(63, 63, None).unwrap();
        let id = doc.layers[0].id;
        assert!(layer_asset_bmp(&doc, id, Kind::Scatter, Argb).is_err());
        assert!(layer_asset_bmp(&doc, id, Kind::Paper, Alpha).is_err());
        let black = [0.0, 0.0, 0.0, 1.0];
        doc.layer_mut(id).unwrap().set_pixel(31, 31, black);
        doc.layer_mut(id)
            .unwrap()
            .set_pixel(32, 31, [0.01, 0.01, 0.01, 1.0]);
        let bmp = layer_asset_bmp(&doc, id, Kind::Bristle, BlackOnWhite).unwrap();
        assert_eq!(le16(&bmp, 28), Some(24));
        assert_eq!(hairs_from_bmp(&bmp).unwrap(), [(0.0, 0.0)]);
        assert!(layer_asset_bmp(&doc, id, Kind::Bristle, Alpha).is_err());
        for x in 0..63 {
            doc.layer_mut(id).unwrap().set_pixel(x, 0, black);
        }
        assert!(layer_asset_bmp(&doc, id, Kind::Bristle, BlackOnWhite).is_err());
        assert!(Kind::Bristle.validate_asset_size(63, 62).is_err());
    }

    #[test]
    fn created_asset_is_selectable_and_never_overwrites() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let root = f.dir.join("managed");
        let other = f.dir.join("library");
        f.write("library", "scatter", "Old.bmp", &solid(17));
        set_roots(vec![root.clone(), other]);
        let mut doc = crate::Document::new(4, 4, None).unwrap();
        let id = doc.layers[0].id;
        doc.layer_mut(id)
            .unwrap()
            .set_pixel(2, 2, [0.0, 0.0, 0.0, 0.75]);
        let create = |name| create_from_layer(&doc, id, Kind::Scatter, ImageType::Alpha, name);
        assert!(create("old").is_err());
        for invalid in [
            "../outside",
            "sub\\name",
            "a:b",
            "..",
            "con.txt",
            "",
            "bad.",
        ] {
            assert!(create(invalid).is_err(), "{invalid:?}");
        }
        let rev = generation();
        let dest = create("My stamp 2").unwrap();
        assert_eq!(dest, root.join("scatter/My stamp 2.bmp"));
        assert_ne!(rev, generation());
        assert_eq!(names(Kind::Scatter), ["My stamp 2", "Old"]);
        let bytes = std::fs::read(&dest).unwrap();
        assert_eq!(texture(Kind::Scatter, "my stamp 2").unwrap().gray, [191]);
        assert!(create("MY STAMP 2").is_err());
        assert_eq!(std::fs::read(dest).unwrap(), bytes);
        assert_eq!(texture(Kind::Scatter, "Old").unwrap().gray, [17]);
    }

    fn solid(v: u8) -> Vec<u8> {
        Texture {
            width: 1,
            height: 1,
            gray: vec![v],
        }
        .to_bmp()
    }
    fn rgb(w: usize, h: i32, bits: usize, pixels: &[[u8; 3]]) -> Vec<u8> {
        let row = (w * bits).div_ceil(32) * 4;
        let height = h.unsigned_abs() as usize;
        let mut out = vec![0; 54 + row * height];
        out[..2].copy_from_slice(b"BM");
        out[10..14].copy_from_slice(&54u32.to_le_bytes());
        out[14..18].copy_from_slice(&40u32.to_le_bytes());
        out[18..22].copy_from_slice(&(w as i32).to_le_bytes());
        out[22..26].copy_from_slice(&h.to_le_bytes());
        out[26..28].copy_from_slice(&1u16.to_le_bytes());
        out[28..30].copy_from_slice(&(bits as u16).to_le_bytes());
        for y in 0..height {
            let src = if h > 0 { height - 1 - y } else { y };
            for x in 0..w {
                let o = 54 + src * row + x * (bits / 8);
                out[o..o + 3].copy_from_slice(&pixels[y * w + x]);
            }
        }
        out
    }
    #[test]
    fn roots_search_names_and_cache_invalidation() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let first = f.write("a", "papertex", "Paper 2.BmP", &solid(2));
        f.write("b", "papertex", "paper 2.bmp", &solid(22));
        f.write("a", "papertex", "Paper 10.bmp", &solid(10));
        f.write("b", "papertex", "Paper 3.bmp", &solid(3));
        f.write("a", "papertex/bak", "backup.bmp", &solid(0));
        f.write("a", "papertex", "ignored.png", &solid(0));
        std::fs::create_dir(f.dir.join("a/papertex/directory.bmp")).unwrap();
        f.write("a", "brushtex", "Paper 2.bmp", &solid(99));
        let nested = f.write("a", "brushfom/blotmap", "Shape.bmp", &solid(1));
        f.write("a", "blotmap", "Shape.bmp", &solid(2));
        f.write("b", "brushfom/blotmap", "Shape.bmp", &solid(3));
        for (kind, folder) in [
            (Kind::BrushShape, "brshape"),
            (Kind::Scatter, "scatter"),
            (Kind::Bristle, "bristle"),
        ] {
            let bytes = if kind == Kind::Bristle {
                rgb(63, 63, 24, &vec![[0; 3]; 63 * 63])
            } else {
                solid(1)
            };
            let p = f.write("a", folder, "Fallback.BMP", &bytes);
            set_roots(vec![f.dir.join("a")]);
            assert_eq!(path(kind, "fallback"), Some(p));
        }
        set_roots(vec![
            f.dir.join("missing"),
            f.dir.join("a"),
            f.dir.join("b"),
        ]);
        assert_eq!(roots(), vec![f.dir.join("a"), f.dir.join("b")]);
        assert_eq!(names(Kind::Paper), ["Paper 2", "Paper 3", "Paper 10"]);
        assert_eq!(path(Kind::Paper, "paper 2"), Some(first));
        assert_eq!(path(Kind::Blot, "Shape"), Some(nested));
        assert!(path(Kind::Paper, "bak/backup").is_none());
        let a = texture(Kind::Paper, "Paper 2").unwrap();
        assert_eq!(a.gray, [2]);
        assert!(Arc::ptr_eq(&a, &texture(Kind::Paper, "paper 2").unwrap()));
        assert_eq!(texture(Kind::BrushTexture, "Paper 2").unwrap().gray, [99]);
        assert!(texture(Kind::Paper, "new").is_none());
        f.write("a", "papertex", "new.bmp", b"invalid");
        assert!(texture(Kind::Paper, "new").is_none());
        f.write("a", "papertex", "new.bmp", &solid(5));
        assert_eq!(texture(Kind::Paper, "new").unwrap().gray, [5]);
        set_roots(vec![f.dir.join("b")]);
        assert_eq!(texture(Kind::Paper, "Paper 2").unwrap().gray, [22]);
        set_roots(vec![]);
        assert!(roots().is_empty());
        assert!(texture(Kind::Paper, "Paper 2").is_none());
    }
    #[test]
    fn native_group_order_moves_and_reloads_without_moving_bitmaps() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let source = f.write("r", "brushfom/brshape", "Water.bmp", &solid(90));
        f.write("r", "brushfom/blotmap", "Water.bmp", &solid(4));
        f.write("r", "brushfom/brshape", "Other.bmp", &solid(5));
        f.write(
            "r",
            "brushfom",
            "_0.saiaset",
            b".\n0=2\n1=1\n.\nbshp,Other\n.\n--EOF--\n",
        );
        f.write(
            "r",
            "brushfom",
            "_1.saiagrp",
            b"name=U:A\nextra=I:1\n.\nbrsl,Absent\nbshp,water\nblot,Water\n.\n--EOF--\n",
        );
        f.write("r", "brushfom", "_2.saiagrp", b"name=U:B\n.\n.\n--EOF--\n");
        let root = f.dir.join("r");
        set_roots(vec![root.clone()]);
        let kind = Kind::BrushShape;
        let initial = groups(kind);
        assert_eq!(
            initial.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(),
            ["B", "A", ""]
        );
        assert_eq!(initial[1].items, ["Water"]);
        assert_eq!(initial[2].items, ["Other"]);

        create_group(kind, "中文").unwrap();
        assert!(create_group(Kind::Blot, "中文").is_err());
        move_to_group(kind, "WATER", "中文").unwrap();
        let native = root.join("brushfom");
        assert_eq!(
            std::fs::read_to_string(native.join("_3.saiagrp")).unwrap(),
            "name=U:中文\n.\nbshp,Water\n.\n--EOF--\n"
        );
        assert_eq!(
            std::fs::read_to_string(native.join("_1.saiagrp")).unwrap(),
            "name=U:A\nextra=I:1\n.\nbrsl,Absent\nblot,Water\n.\n--EOF--\n"
        );
        assert_eq!(
            std::fs::read_to_string(native.join("bak/_1.saiagrp")).unwrap(),
            "name=U:A\nextra=I:1\n.\nbrsl,Absent\nbshp,water\nblot,Water\n.\n--EOF--\n"
        );
        set_roots(vec![root]);
        assert_eq!(path(kind, "Water"), Some(source));
        assert_eq!(groups(kind)[2].items, ["Water"]);
        assert_eq!(groups(Kind::Blot)[1].items, ["Water"]);
        move_to_group(kind, "Water", "").unwrap();
        assert_eq!(groups(kind).last().unwrap().items, ["Other", "Water"]);
        remove_group_membership(kind, "Water").unwrap();
        assert!(
            !std::fs::read_to_string(native.join("_0.saiaset"))
                .unwrap()
                .contains("bshp,Water")
        );
    }

    #[test]
    fn corrupt_group_is_reported_and_blocks_catalog_writes() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let broken = f.write("managed", "papertex", "_2.saiagrp", b"truncated");
        set_roots(vec![f.dir.join("managed")]);
        let (_, warnings) = groups_with_warnings(Kind::Paper);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("_2.saiagrp"));
        assert!(create_group(Kind::Paper, "New").is_err());
        assert_eq!(std::fs::read(broken).unwrap(), b"truncated");
        assert!(!f.dir.join("managed/papertex/_1.saiagrp").exists());
    }

    #[test]
    fn writable_root_can_organize_fallbacks_and_recovers_truncated_records() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let bmp = f.write("fallback", "papertex", "Wash.bmp", &solid(7));
        let primary = f.write(
            "fallback",
            "papertex",
            "_1.saiagrp",
            b"name=U:Old\n.\nptex,Wash\n",
        );
        let backup = b"name=U:Old\n.\nptex,Wash\n.\n--EOF--\n";
        let backup_path = f.write("fallback", "papertex/bak", "_1.saiagrp", backup);
        let managed = f.dir.join("new");
        set_roots(vec![managed.clone(), f.dir.join("fallback")]);
        assert_eq!(write_root().unwrap(), managed);
        assert_eq!(groups(Kind::Paper)[0].items, ["Wash"]);
        assert!(!managed.exists());
        create_group(Kind::Paper, "Local").unwrap();
        move_to_group(Kind::Paper, "Wash", "Local").unwrap();
        assert_eq!(groups(Kind::Paper)[0].items, ["Wash"]);
        move_to_group(Kind::Paper, "Wash", "").unwrap();
        assert_eq!(groups(Kind::Paper).last().unwrap().items, ["Wash"]);
        assert_eq!(path(Kind::Paper, "Wash"), Some(bmp));
        assert_eq!(
            std::fs::read_to_string(primary).unwrap(),
            "name=U:Old\n.\nptex,Wash\n"
        );
        assert_eq!(std::fs::read(backup_path).unwrap(), backup);
    }

    #[test]
    fn rgb_bmp_gray_orientation_and_invalid_input() {
        for bits in [24, 32] {
            for h in [2, -2] {
                let b = rgb(1, h, bits, &[[0, 0, 255], [255, 0, 0]]);
                assert_eq!(Texture::from_bmp(&b).unwrap().gray, [77, 29]);
                for end in 0..b.len() {
                    assert!(Texture::from_bmp(&b[..end]).is_none());
                }
            }
        }
        let mut b = solid(1);
        b[10..14].copy_from_slice(&(-1i32).to_le_bytes());
        assert!(Texture::from_bmp(&b).is_none());
        b = solid(1);
        b[22..26].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(Texture::from_bmp(&b).is_none());
        b = solid(1);
        b[28..30].copy_from_slice(&16u16.to_le_bytes());
        assert!(Texture::from_bmp(&b).is_none());
    }
    #[test]
    fn bristle_coordinates_threshold_limit_and_cache() {
        let _guard = ROOT_TEST.lock().unwrap();
        let f = Fixture::new();
        let mut pixels = vec![[255; 3]; 63 * 63];
        pixels[0] = [0; 3];
        pixels[31 * 63 + 31] = [127; 3];
        pixels[62 * 63 + 62] = [0; 3];
        pixels[1] = [0, 128, 0];
        for bits in [24, 32] {
            for h in [63, -63] {
                assert_eq!(
                    hairs_from_bmp(&rgb(63, h, bits, &pixels)).unwrap(),
                    [(-1., -1.), (0., 0.), (1., 1.)]
                );
            }
        }
        let bytes = rgb(63, 63, 24, &pixels);
        f.write("a", "brushfom/bristle", "Hair.bmp", &bytes);
        f.write(
            "b",
            "bristle",
            "Hair.bmp",
            &rgb(63, 63, 32, &vec![[0; 3]; 63 * 63]),
        );
        set_roots(vec![f.dir.join("a")]);
        let a = bristle("hair").unwrap();
        assert_eq!(a.len(), 3);
        assert!(Arc::ptr_eq(&a, &bristle("Hair").unwrap()));
        set_roots(vec![f.dir.join("b")]);
        assert_eq!(bristle("Hair").unwrap().len(), 63);
        assert!(hairs_from_bmp(&rgb(63, 63, 24, &vec![[255; 3]; 63 * 63])).is_none());
        assert!(hairs_from_bmp(&bytes[..bytes.len() - 1]).is_none());
        assert!(hairs_from_bmp(&solid(0)).is_none());
        let mut bad = bytes;
        bad[22..26].copy_from_slice(&i32::MIN.to_le_bytes());
        assert!(hairs_from_bmp(&bad).is_none());
    }
    #[test]
    fn sampling_area_bilinear_and_block_boundaries() {
        let t = Texture {
            width: 4,
            height: 2,
            gray: vec![0, 40, 80, 120, 160, 200, 240, 255],
        };
        assert_eq!(sample(&t, 50, 0, 0, 2, 1), [100, 173]);
        let pair = Texture {
            width: 2,
            height: 1,
            gray: vec![0, 200],
        };
        assert_eq!(sample(&pair, 200, 0, 0, 4, 1), [50, 50, 150, 150]);
        for scale in [10, 56, 100, 137, 500] {
            let full = sample(&t, scale, -35, -33, 70, 3);
            for y in 0..3 {
                for x in 0..70 {
                    assert_eq!(
                        full[y * 70 + x],
                        sample(&t, scale, -35 + x as i32, -33 + y as i32, 1, 1)[0]
                    );
                }
            }
        }
        assert_eq!(sample(&t, 0, 0, 0, 3, 1), sample(&t, 10, 0, 0, 3, 1));
        assert_eq!(sample(&t, 600, 0, 0, 3, 1), sample(&t, 500, 0, 0, 3, 1));
    }
    #[test]
    fn effect_tags_modes_and_float_wrapper() {
        for fx in 0..5 {
            assert_eq!(fx_of(&fx_tag(fx)), fx);
            let p = [4096, 8192, 4096, 8192];
            assert_eq!(apply_q14_fx(p, 0, 0, fx), p);
            assert_eq!(apply_q14_fx([0; 4], 255, 100, fx), [0; 4]);
            assert_eq!(apply_q14_fx(p, 0, 200, fx), apply_q14_fx(p, 0, 100, fx));
            let mut floats = [[0.25, 0.5, 0.25, 0.5], [0.; 4], [0.1; 4]];
            apply(&mut floats, &[0, 255], 100, fx);
            assert_eq!(
                floats[0],
                apply_q14_fx(p, 0, 100, fx).map(|v| v as f32 / 16384.)
            );
            assert_eq!(floats[1], [0.; 4]);
            assert_eq!(floats[2], [0.1; 4]);
        }
        assert_eq!(fx_of(b"????"), 0);
        assert_eq!(fx_tag(255), *b"ver1");
        let p = [4096, 8192, 4096, 8192];
        let expected = [
            [3584, 11264, 3584, 12288],
            [4096, 12288, 4096, 12288],
            [1024, 6144, 1024, 8192],
            [5120, 12288, 5120, 12288],
            [2048, 7168, 2048, 12288],
        ];
        for fx in 0..5 {
            assert_eq!(apply_q14_fx(p, 0, 100, fx), expected[fx as usize]);
        }
    }
}
