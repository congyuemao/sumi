use super::bitmap::BmpLayout;
use super::layer_bmp::layer_asset_bmp;
use super::{Assets, Hairs, ImageType, Kind, Texture, asset_stem, assets};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn environment_roots() -> Vec<PathBuf> {
    std::env::var_os("SUMI_SAI_ASSETS")
        .map(|v| {
            v.to_string_lossy()
                .split(';')
                .filter(|p| !p.is_empty())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

fn managed_root() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("SUMI_SELFTEST") {
        return Some(PathBuf::from(path).join("assets"));
    }
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_DATA_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .map(|p| p.join("sumi/assets"))
}

/// Choose the write destination without creating it or probing SAI's default folder.
pub fn write_root() -> Result<PathBuf, crate::Notice> {
    write_root_for(&assets())
}

fn write_root_for(state: &Assets) -> Result<PathBuf, crate::Notice> {
    let external = outside_builtin();
    if let Some(roots) = &state.roots {
        return roots.iter().find(|p| external(p)).cloned().ok_or_else(|| {
            crate::Notice::keyed("请先设置素材文件夹。", "Set an asset folder first.", &[])
        });
    }
    default_write_roots()
        .into_iter()
        .find(external)
        .ok_or_else(|| {
            crate::Notice::keyed(
                "找不到可用的素材文件夹。",
                "No usable asset folder was found.",
                &[],
            )
        })
}

fn normalized_root(path: &Path) -> PathBuf {
    let normalized = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_owned());
    #[cfg(windows)]
    if let Some(s) = normalized.to_str() {
        return PathBuf::from(s.to_lowercase());
    }
    normalized
}

fn outside_builtin() -> impl Fn(&PathBuf) -> bool {
    let builtin = super::builtin::builtin_root().map(|p| normalized_root(&p));
    move |p| builtin.as_ref().is_none_or(|b| normalized_root(p) != *b)
}

fn default_write_roots() -> Vec<PathBuf> {
    let mut out = environment_roots();
    if out.is_empty() {
        out.extend(managed_root());
    }
    out
}

/// The folder sumi keeps the user's own assets in while no other folder is
/// chosen. It may not exist yet.
pub fn own_root() -> Option<PathBuf> {
    default_write_roots().into_iter().next()
}

fn default_roots() -> Vec<PathBuf> {
    let mut out = default_write_roots();
    if let Some(home) = std::env::var_os("USERPROFILE") {
        out.push(
            PathBuf::from(home).join("Documents/SYSTEMAX Software Development/SAIv2/settings"),
        );
    }
    out
}
fn existing_roots(state: &Assets) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = state
        .roots
        .clone()
        .unwrap_or_else(default_roots)
        .into_iter()
        .filter(|p| p.is_dir())
        .filter(outside_builtin())
        .collect();
    // sumi's own assets come last, whatever the settings: SAI's assets of
    // the same name win, and nothing is ever written there
    if BUILTIN.load(std::sync::atomic::Ordering::Relaxed)
        && let Some(builtin) = builtin_root()
    {
        roots.push(builtin.clone());
    }
    roots
}

/// Whether sumi's built-in assets are searched (always, except in
/// sumi-core's own unit tests, which check exact root lists).
static BUILTIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(!cfg!(test));

/// Search sumi's built-in assets or not (tests).
pub fn use_builtin(on: bool) {
    BUILTIN.store(on, std::sync::atomic::Ordering::Relaxed);
    refresh();
}

/// The built-in assets' folder, written on first use (`None` when it can't
/// be written: then there are no built-in assets).
fn builtin_root() -> Option<&'static PathBuf> {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(dir) = ROOT.get() {
        return Some(dir);
    }
    let dir = super::builtin::builtin_root()?;
    if let Err(e) = super::builtin::install(&dir) {
        eprintln!("sumi: built-in assets unavailable ({}): {e}", dir.display());
        return None;
    }
    Some(ROOT.get_or_init(|| dir))
}
/// Search existing roots: environment paths followed by SAI settings by default.
pub fn roots() -> Vec<PathBuf> {
    existing_roots(&assets())
}
/// Replace settings and invalidate both caches atomically with asset loading.
pub fn set_roots(roots: Vec<PathBuf>) {
    let mut state = assets();
    state.roots = Some(roots);
    invalidate(&mut state);
}

/// Invalidate samples after a filesystem edit, preserving the configured roots.
pub fn refresh() {
    invalidate(&mut assets());
}

fn invalidate(state: &mut Assets) {
    state.textures.clear();
    state.bristles.clear();
    bristle_files().clear();
    GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Changes whenever the roots change: caches of sampled values elsewhere
/// (layer paper) key on it.
pub fn generation() -> u64 {
    GENERATION.load(std::sync::atomic::Ordering::Relaxed)
}

/// Write a new BMP under the active writable root without replacing a file.
/// A selection supplies both the crop and per-pixel coverage. An unselected
/// image uses the painted bounds, or the complete canvas for a bristle grid.
pub fn create_from_layer(
    doc: &crate::Document,
    layer: crate::LayerId,
    kind: Kind,
    mode: ImageType,
    name: &str,
) -> crate::Result<PathBuf> {
    use std::io::Write;
    // Layer names often carry stray spaces; creation trims them as before.
    let name = asset_stem(name.trim())?;
    let bmp = layer_asset_bmp(doc, layer, kind, mode)?;
    let mut state = assets();
    let folder = write_root_for(&state)
        .map_err(crate::Error::Notice)?
        .join(kind.folders()[0]);
    if find_path(&existing_roots(&state), kind, name).is_some() {
        return Err(crate::Notice::keyed(
            "素材“{name}”已存在",
            "An asset named “{name}” already exists",
            &[("name", &name)],
        )
        .into());
    }
    std::fs::create_dir_all(&folder)?;
    let target = folder.join(format!("{name}.bmp"));
    let mut f = std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&target)?;
    if let Err(err) = f.write_all(&bmp).and_then(|()| f.sync_all()) {
        drop(f);
        std::fs::remove_file(&target)?;
        return Err(err.into());
    }
    invalidate(&mut state);
    Ok(target)
}

/// Compare digit runs without parsing integers, allowing arbitrarily long numbers.
pub(super) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut a, mut b) = (a.as_str(), b.as_str());
    while !a.is_empty() && !b.is_empty() {
        let na = a.bytes().take_while(u8::is_ascii_digit).count();
        let nb = b.bytes().take_while(u8::is_ascii_digit).count();
        let order = if na > 0 && nb > 0 {
            let (da, db) = (
                a[..na].trim_start_matches('0'),
                b[..nb].trim_start_matches('0'),
            );
            let order = da.len().cmp(&db.len()).then_with(|| da.cmp(db));
            a = &a[na..];
            b = &b[nb..];
            order
        } else {
            let ca = a.chars().next().expect("nonempty string");
            let cb = b.chars().next().expect("nonempty string");
            a = &a[ca.len_utf8()..];
            b = &b[cb.len_utf8()..];
            ca.cmp(&cb)
        };
        if !order.is_eq() {
            return order;
        }
    }
    a.len().cmp(&b.len())
}
fn files(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if !e.file_type().ok()?.is_file() || !p.extension()?.eq_ignore_ascii_case("bmp") {
                return None;
            }
            Some((p.file_stem()?.to_str()?.to_owned(), p))
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    out
}
/// Sumi historically listed scatter images up to 4096 (the limit SAI's texts gave).
/// Keep existing assets available. New files follow the 2024 loader's 1024 limit.
fn picker_visibility(kind: Kind, path: &Path) -> Option<bool> {
    if kind == Kind::Bristle {
        return read_bristle(path).map(|_| true);
    }
    let mut file = std::fs::File::open(path).ok()?;
    let bmp = BmpLayout::from_file(&mut file)?;
    // A valid large BMP can already be referenced by a painting. The size
    // limit only controls whether it is offered for a new selection.
    Some(match kind {
        Kind::BrushTexture => bmp.width.max(bmp.height) <= 1024,
        Kind::Scatter => bmp.width.max(bmp.height) <= 4096,
        _ => true,
    })
}

// Bristle validity depends on pixel content. Share the decoded grid with the
// picker by exact candidate path, including when two roots have the same stem.
fn bristle_files() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Hairs>> {
    static FILES: std::sync::OnceLock<std::sync::Mutex<HashMap<PathBuf, Hairs>>> =
        std::sync::OnceLock::new();
    FILES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn read_bristle(path: &Path) -> Option<Hairs> {
    let mut cache = bristle_files();
    if let Some(hairs) = cache.get(path) {
        return Some(hairs.clone());
    }
    let hairs = Arc::new(super::bitmap::read_bristle_file(path)?);
    cache.insert(path.to_owned(), hairs.clone());
    Some(hairs)
}

fn candidates(roots: &[PathBuf], kind: Kind) -> impl Iterator<Item = (usize, String, PathBuf)> {
    roots.iter().enumerate().flat_map(move |(index, root)| {
        kind.folders().iter().flat_map(move |folder| {
            files(&root.join(folder))
                .into_iter()
                .map(move |(name, path)| (index, name, path))
        })
    })
}

/// List immediate BMP stems across roots; first root and folder win duplicates.
/// Case folding and natural numeric order are independent of the system locale.
pub fn names(kind: Kind) -> Vec<String> {
    let mut out: Vec<_> = picker_names(&roots(), kind)
        .into_values()
        .map(|(_, name)| name)
        .collect();
    out.sort_by(|a, b| natural_cmp(a, b).then_with(|| a.cmp(b)));
    out
}

pub(super) fn picker_names(roots: &[PathBuf], kind: Kind) -> HashMap<String, (usize, String)> {
    let mut found = HashMap::new();
    for (index, name, path) in candidates(roots, kind) {
        if let std::collections::hash_map::Entry::Vacant(e) = found.entry(name.to_lowercase())
            && let Some(visible) = picker_visibility(kind, &path)
        {
            e.insert(visible.then_some((index, name)));
        }
    }
    found
        .into_iter()
        .filter_map(|(key, value)| Some((key, value?)))
        .collect()
}
fn named_candidates<'a>(
    roots: &'a [PathBuf],
    kind: Kind,
    name: &str,
) -> impl Iterator<Item = PathBuf> + use<'a> {
    let key = name.to_lowercase();
    candidates(roots, kind).filter_map(move |(_, n, p)| (n.to_lowercase() == key).then_some(p))
}
fn find_path(roots: &[PathBuf], kind: Kind, name: &str) -> Option<PathBuf> {
    named_candidates(roots, kind, name).find(|p| picker_visibility(kind, p).is_some())
}
/// Resolve a stem in immediate asset folders, respecting root precedence.
pub fn path(kind: Kind, name: &str) -> Option<PathBuf> {
    find_path(&roots(), kind, name)
}
/// Cache successful loads by kind and name; missing or unreadable files can be retried.
pub fn texture(kind: Kind, name: &str) -> Option<Arc<Texture>> {
    let mut state = assets();
    let key = (kind, name.to_lowercase());
    if let Some(t) = state.textures.get(&key) {
        return Some(t.clone());
    }
    let t = named_candidates(&existing_roots(&state), kind, name).find_map(|p| {
        if kind == Kind::Bristle {
            read_bristle(&p)?;
        }
        let bytes = std::fs::read(p).ok()?;
        Texture::from_bmp(&bytes).map(Arc::new)
    })?;
    state.textures.insert(key, t.clone());
    Some(t)
}
/// Cache normalized bristle positions using the same root precedence as textures.
pub fn bristle(name: &str) -> Option<Arc<Vec<(f32, f32)>>> {
    let mut state = assets();
    let key = name.to_lowercase();
    if let Some(h) = state.bristles.get(&key) {
        return Some(h.clone());
    }
    let h = named_candidates(&existing_roots(&state), Kind::Bristle, name)
        .find_map(|p| read_bristle(&p))?;
    state.bristles.insert(key, h.clone());
    Some(h)
}
