use ab_glyph::{Font, FontVec};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, OnceLock},
};
use ttf_parser::{
    GlyphId, Tag,
    gsub::{SingleSubstitution, SubstitutionSubtable},
    opentype_layout::{Feature, LayoutTable},
};

#[cfg(windows)]
pub(super) fn directories() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| r"C:\Windows".into()))
            .join("Fonts"),
    ];
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        dirs.push(PathBuf::from(local).join(r"Microsoft\Windows\Fonts"));
    }
    dirs
}

pub(super) fn files() -> Vec<PathBuf> {
    #[cfg(windows)]
    let mut paths: Vec<_> = directories()
        .into_iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    #[cfg(not(windows))]
    let mut paths: Vec<PathBuf> = std::process::Command::new("fc-list")
        .args(["-f", "%{file}\n"])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default();
    paths.retain(|p| {
        p.extension().is_some_and(|s| {
            matches!(
                s.to_string_lossy().to_ascii_lowercase().as_str(),
                "ttf" | "otf" | "ttc" | "otc"
            )
        })
    });
    paths.sort();
    paths.dedup();
    paths
}

fn family(face: &ttf_parser::Face<'_>) -> Option<String> {
    let name = face
        .names()
        .into_iter()
        .filter(|n| n.name_id == 1)
        .filter_map(|n| {
            let rank = match (n.platform_id, n.language_id) {
                (ttf_parser::PlatformId::Windows, 0x409) => 0,
                (ttf_parser::PlatformId::Windows, _) => 1,
                _ => 2,
            };
            Some((rank, n.to_string()?))
        })
        .min_by_key(|(rank, _)| *rank)?
        .1;
    Some(String::from_utf16_lossy(
        &name.encode_utf16().take(31).collect::<Vec<_>>(),
    ))
}

pub(super) struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub index: u32,
    pub bold: bool,
    pub italic: bool,
}
pub(super) fn index() -> &'static Vec<Entry> {
    static INDEX: OnceLock<Vec<Entry>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut entries = Vec::new();
        for path in files() {
            let Some(bytes) = index_bytes(&path) else {
                continue;
            };
            entries.extend(entries_of(&path, &bytes));
        }
        sort_entries(&mut entries);
        entries
    })
}

/// Builds the font index on a background thread, so that the first use
/// (the text tool's font list, a text layer) does not wait for it.
pub fn warm_up() {
    let _ = std::thread::Builder::new()
        .name("font index".into())
        .spawn(|| {
            index();
        });
}

fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by_key(|e| {
        (
            e.name.to_lowercase(),
            e.bold,
            e.italic,
            e.path.clone(),
            e.index,
        )
    });
}

/// The index entries of one font file (every face of a collection).
pub(super) fn entries_of(path: &std::path::Path, bytes: &[u8]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for index in 0..ttf_parser::fonts_in_collection(bytes).unwrap_or(1) {
        let Ok(face) = ttf_parser::Face::parse(bytes, index) else {
            continue;
        };
        let t = face.tables();
        if t.glyf.is_none() && t.cff.is_none() && t.cff2.is_none() {
            continue;
        }
        if let Some(name) = family(&face).filter(|n| !n.is_empty() && !n.starts_with('@')) {
            entries.push(Entry {
                name,
                path: path.to_path_buf(),
                index,
                bold: face.is_bold(),
                italic: face.is_italic(),
            });
        }
    }
    entries
}

/// The tables [`entries_of`] looks at: the ones `Face::parse` needs, the
/// names, the style flags and the CFF outlines' headers. The `glyf` table
/// is only checked for presence and stays zero.
const INDEX_TABLES: [&[u8; 4]; 8] = [
    b"head", b"hhea", b"maxp", b"name", b"OS/2", b"post", b"CFF ", b"CFF2",
];

/// A font file as [`entries_of`] needs it: the file's length, with only the
/// table directories and [`INDEX_TABLES`] read and everything else zero.
/// The system's font files add up to hundreds of MB; reading them whole
/// made start-up wait about a quarter of a second, much longer from a cold
/// disk. `None` when the file cannot be read.
pub(super) fn index_bytes(path: &std::path::Path) -> Option<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    let mut bytes = vec![0u8; len];
    // Ranges past the end are cut off; the parser then rejects the face,
    // as it would with the whole file.
    let mut fill = |bytes: &mut [u8], start: usize, count: usize| -> Option<()> {
        let end = start.saturating_add(count).min(bytes.len());
        if start >= end {
            return Some(());
        }
        file.seek(SeekFrom::Start(start as u64)).ok()?;
        file.read_exact(&mut bytes[start..end]).ok()
    };
    let be32 = |b: &[u8], at: usize| {
        b.get(at..at + 4)
            .map_or(0, |v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize)
    };
    let be16 = |b: &[u8], at: usize| {
        b.get(at..at + 2)
            .map_or(0, |v| u16::from_be_bytes([v[0], v[1]]) as usize)
    };
    fill(&mut bytes, 0, 12)?;
    let faces: Vec<usize> = if bytes.get(..4) == Some(b"ttcf") {
        let count = be32(&bytes, 8);
        fill(&mut bytes, 12, count.saturating_mul(4))?;
        (0..count.min(len / 4))
            .map(|i| be32(&bytes, 12 + 4 * i))
            .collect()
    } else {
        vec![0]
    };
    for face in faces {
        fill(&mut bytes, face, 12)?;
        let tables = be16(&bytes, face.saturating_add(4));
        let records = face.saturating_add(12);
        fill(&mut bytes, records, tables * 16)?;
        for t in 0..tables {
            let record = records + 16 * t;
            let Some(tag) = bytes.get(record..record + 4) else {
                break;
            };
            if INDEX_TABLES.iter().any(|want| want.as_slice() == tag) {
                let (offset, length) = (be32(&bytes, record + 8), be32(&bytes, record + 12));
                fill(&mut bytes, offset, length)?;
            }
        }
    }
    Some(bytes)
}

pub(super) struct Face {
    pub font: FontVec,
    pub bold: bool,
    pub italic: bool,
    vertical_advances: Option<Vec<Option<u16>>>,
    vertical_forms: Option<VerticalForms>,
}

const VERT: Tag = Tag::from_bytes(b"vert");
const VRT2: Tag = Tag::from_bytes(b"vrt2");

struct VerticalForms {
    face_index: u32,
    glyphs: Mutex<HashMap<(Tag, GlyphId), Option<GlyphId>>>,
}

// Sumi has no language field in a run. Use the script's default language
// first; shared CJK punctuation follows Han. Exact GDI selection is unconfirmed.
fn vertical_script(ch: char) -> Tag {
    Tag::from_bytes(match ch as u32 {
        0x3040..=0x30ff | 0x31f0..=0x31ff | 0x1b000..=0x1b16f => b"kana",
        0x1100..=0x11ff | 0x3130..=0x318f | 0xa960..=0xa97f | 0xac00..=0xd7ff => b"hang",
        0x3100..=0x312f | 0x31a0..=0x31bf => b"bopo",
        0xa000..=0xa4cf => b"yi  ",
        _ => b"hani",
    })
}

fn apply_vertical_feature(
    gsub: LayoutTable<'_>,
    feature: Feature<'_>,
    id: GlyphId,
) -> Option<GlyphId> {
    let mut glyph = id;
    // Feature indices need not be sorted. OpenType applies the selected
    // lookups in LookupList order.
    let mut indices: Vec<_> = feature.lookup_indices.into_iter().collect();
    indices.sort_unstable();
    indices.dedup();
    for index in indices {
        let Some(lookup) = gsub.lookups.get(index) else {
            continue;
        };
        // Subtables within a lookup are alternatives; successive lookups compose.
        let next = lookup
            .subtables
            .into_iter::<SubstitutionSubtable<'_>>()
            .find_map(|subtable| {
                let SubstitutionSubtable::Single(single) = subtable else {
                    return None;
                };
                let i = single.coverage().get(glyph)?;
                match single {
                    SingleSubstitution::Format1 { delta, .. } => {
                        Some(GlyphId(glyph.0.wrapping_add_signed(delta)))
                    }
                    SingleSubstitution::Format2 { substitutes, .. } => substitutes.get(i),
                }
            });
        if let Some(next) = next {
            glyph = next;
        }
    }
    (glyph != id).then_some(glyph)
}

fn vertical_substitute(gsub: LayoutTable<'_>, script: Tag, id: GlyphId) -> Option<GlyphId> {
    // Sumi prefers dedicated upright forms (vert); try vrt2 on the original
    // glyph if vert has no mapping. GDI's feature preference is unconfirmed.
    let languages = [script, Tag::from_bytes(b"DFLT")]
        .into_iter()
        .filter_map(|tag| gsub.scripts.find(tag))
        .flat_map(|s| s.default_language.into_iter().chain(s.languages));
    for lang in languages {
        let features = || {
            lang.required_feature
                .into_iter()
                .chain(lang.feature_indices)
                .filter_map(|i| gsub.features.get(i))
        };
        if features().any(|f| matches!(f.tag, VERT | VRT2)) {
            return [VERT, VRT2].into_iter().find_map(|tag| {
                features()
                    .filter(|f| f.tag == tag)
                    .find_map(|f| apply_vertical_feature(gsub, f, id))
            });
        }
    }
    [VERT, VRT2].into_iter().find_map(|tag| {
        gsub.features
            .into_iter()
            .filter(|f| f.tag == tag)
            .find_map(|f| apply_vertical_feature(gsub, f, id))
    })
}

impl Face {
    pub fn has_vertical_forms(&self) -> bool {
        self.vertical_forms.is_some()
    }

    pub fn vertical_glyph(&self, ch: char, id: ab_glyph::GlyphId) -> Option<ab_glyph::GlyphId> {
        let forms = self.vertical_forms.as_ref()?;
        let script = vertical_script(ch);
        let glyph = GlyphId(id.0);
        let mut cache = forms.glyphs.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .entry((script, glyph))
            .or_insert_with(|| {
                let face = ttf_parser::Face::parse(self.font.as_slice(), forms.face_index).ok()?;
                vertical_substitute(face.tables().gsub?, script, glyph)
                    .filter(|g| g.0 != 0 && g.0 < face.number_of_glyphs())
            })
            .map(|g| ab_glyph::GlyphId(g.0))
    }

    pub fn vertical_advance(&self, id: ab_glyph::GlyphId, size: f32) -> Option<f32> {
        let advance = (*self.vertical_advances.as_ref()?.get(usize::from(id.0))?)?;
        Some(f32::from(advance) * size / self.font.height_unscaled())
    }
}

type CachedFont = Option<Arc<Face>>;
pub(super) type FontKey = (String, bool, bool);
pub(super) fn font(name: &str, bold: bool, italic: bool) -> CachedFont {
    static CACHE: OnceLock<Mutex<HashMap<FontKey, CachedFont>>> = OnceLock::new();
    let key = (name.to_lowercase(), bold, italic);
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache
        .entry(key.clone())
        .or_insert_with(|| {
            // SAI requests weight 700 / italic from GDI. Prefer a real matching
            // face; use a partial match before synthesizing missing styles.
            let e = index()
                .iter()
                .filter(|e| e.name.to_lowercase() == key.0)
                .min_by_key(|e| {
                    let unwanted = u8::from(e.bold && !bold) + u8::from(e.italic && !italic);
                    let missing = u8::from(bold && !e.bold) + u8::from(italic && !e.italic);
                    unwanted * 3 + missing
                })?;
            let bytes = std::fs::read(&e.path).ok()?;
            let face = ttf_parser::Face::parse(&bytes, e.index).ok()?;
            let vertical_forms = face
                .tables()
                .gsub
                .filter(|g| g.features.into_iter().any(|f| matches!(f.tag, VERT | VRT2)))
                .map(|_| VerticalForms {
                    face_index: e.index,
                    glyphs: Mutex::default(),
                });
            let vertical_advances = face.tables().vmtx.map(|_| {
                (0..face.number_of_glyphs())
                    .map(|id| face.glyph_ver_advance(ttf_parser::GlyphId(id)))
                    .collect()
            });
            #[cfg_attr(windows, allow(unused_mut, reason = "changed elsewhere only"))]
            let mut outlines = FontVec::try_from_vec_and_index(bytes, e.index).ok()?;
            #[cfg_attr(windows, allow(unused_mut, reason = "changed elsewhere only"))]
            let mut is_bold = e.bold;
            // Linux distributions ship Noto Sans CJK as one variable font
            // whose default weight is Thin.
            #[cfg(not(windows))]
            {
                use ab_glyph::VariableFont as _;
                if outlines.set_variation(b"wght", if bold { 700.0 } else { 400.0 }) {
                    is_bold |= bold;
                }
            }
            Some(Arc::new(Face {
                font: outlines,
                bold: is_bold,
                italic: e.italic,
                vertical_advances,
                vertical_forms,
            }))
        })
        .clone()
}

/// Try the preferred families first, then the other installed families.
/// A styled face can have fewer glyphs than its regular face.
pub(super) fn find_fallback<T>(
    bold: bool,
    italic: bool,
    mut lookup: impl FnMut(&str, bool, bool) -> Option<T>,
) -> Option<T> {
    let mut family = |name: &str| {
        lookup(name, bold, italic).or_else(|| {
            if bold || italic {
                lookup(name, false, false)
            } else {
                None
            }
        })
    };
    [
        "Segoe UI",
        "Arial",
        "Microsoft YaHei",
        "SimSun",
        "Noto Sans CJK SC",
        "DejaVu Sans",
    ]
    .into_iter()
    .find_map(&mut family)
    .or_else(|| system_fonts().iter().find_map(|name| family(name)))
}

/// The family (and style actually used) that covers `ch`, by the same order
/// as [`fallback`]. Cached per character, so the hinted Windows path creates
/// one GDI font for a missing character instead of probing every family.
#[cfg(windows)]
pub(super) fn fallback_family(ch: char, bold: bool, italic: bool) -> Option<FontKey> {
    type Families = HashMap<(char, bool, bool), Option<FontKey>>;
    static CACHE: OnceLock<Mutex<Families>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache
        .entry((ch, bold, italic))
        .or_insert_with(|| {
            find_fallback(bold, italic, |name, bold, italic| {
                font(name, bold, italic)
                    .filter(|f| f.font.glyph_id(ch).0 != 0)
                    .map(|_| (name.to_owned(), bold, italic))
            })
        })
        .clone()
}

pub(super) fn fallback(ch: char, bold: bool, italic: bool) -> CachedFont {
    type FallbackKey = (char, bool, bool);
    static CACHE: OnceLock<Mutex<HashMap<FallbackKey, CachedFont>>> = OnceLock::new();
    let mut cache = CACHE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    cache
        .entry((ch, bold, italic))
        .or_insert_with(|| {
            find_fallback(bold, italic, |name, bold, italic| {
                font(name, bold, italic).filter(|f| f.font.glyph_id(ch).0 != 0)
            })
        })
        .clone()
}

/// How far below the middle of its line a font puts the baseline, in ems.
pub fn baseline_below_middle(bytes: &[u8], index: u32) -> Option<f32> {
    let face = ttf_parser::Face::parse(bytes, index).ok()?;
    let sum = f32::from(face.ascender()) + f32::from(face.descender());
    Some(sum / 2.0 / f32::from(face.units_per_em()))
}

/// Installed outline families, in case-insensitive alphabetical order.
pub fn system_fonts() -> Vec<String> {
    let mut names: Vec<_> = index().iter().map(|e| e.name.clone()).collect();
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}
