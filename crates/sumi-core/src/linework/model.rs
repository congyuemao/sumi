//! The objects of a SAI 2 linework layer (钢笔图层, `liwk`) or shape layer
//! (形状图层, `shap`) and their `.sai2` block format.
//!
//! Four levels, each with its own non-zero u32 id: a shape (one pen line
//! or one filled figure, holds the style) has paths; a path has control
//! points (nodes); a node has pressure points (extra pressure values
//! between this node and the next). Node coordinates and handles are
//! relative to the path's `offset`.

pub const MAX_PATH_NODES: usize = 100_000;

/// A point in canvas pixels.
pub type Pt = [f64; 2];

/// Which kind of vector layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineworkKind {
    /// 钢笔图层: objects tagged `strk`, style = ink.
    Ink,
    /// 形状图层: objects tagged `shap`, style = fill.
    Shape,
}

/// An unknown style property, kept as read (tag + body).
#[derive(Clone, Debug, PartialEq)]
pub struct RawProp {
    pub tag: [u8; 4],
    pub body: Vec<u8>,
}

/// SAI's 32-byte `symm` property. Coordinates and angles are doubles;
/// the renderer merely copies the coordinates in four 32-bit chunks.
#[derive(Clone, Debug, PartialEq)]
pub struct LineSymmetry {
    pub center: Pt,
    /// Radians from +x to the local x axis. Mirroring negates local x,
    /// so the mirror axis is this angle + PI/2.
    pub angle: f64,
    /// Zero disables symmetry. sumi supports 1..=20 divisions.
    pub count: i32,
    /// Any nonzero byte enables reflection; retain the exact byte.
    pub mirror: u8,
    /// Uninterpreted padding, preserved byte for byte.
    pub reserved: [u8; 3],
}

impl LineSymmetry {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        let double = |i| f64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        Self {
            center: [double(0), double(8)],
            angle: double(16),
            count: i32::from_le_bytes(bytes[24..28].try_into().unwrap()),
            mirror: bytes[28],
            reserved: bytes[29..32].try_into().unwrap(),
        }
    }

    pub fn to_bytes(&self) -> [u8; 32] {
        let mut bytes = [0; 32];
        for (i, value) in [self.center[0], self.center[1], self.angle]
            .into_iter()
            .enumerate()
        {
            bytes[i * 8..i * 8 + 8].copy_from_slice(&value.to_le_bytes());
        }
        bytes[24..28].copy_from_slice(&self.count.to_le_bytes());
        bytes[28] = self.mirror;
        bytes[29..].copy_from_slice(&self.reserved);
        bytes
    }

    /// Invalid imported rulers are retained but do not multiply rendering work.
    pub fn copies(&self) -> usize {
        if !(1..=20).contains(&self.count)
            || !self.angle.is_finite()
            || self.center.iter().any(|v| !v.is_finite())
        {
            return 1;
        }
        self.count as usize * if self.mirror != 0 { 2 } else { 1 }
    }

    /// SAI 2024 places the original first. Mirrored rulers alternate unflipped
    /// and flipped copies.
    pub fn transform(&self, p: Pt, copy: usize) -> Pt {
        if copy == 0 || copy >= self.copies() {
            return p;
        }
        let mirrored = self.mirror != 0;
        let k = if mirrored { copy / 2 } else { copy };
        let (s, c) = (-self.angle).sin_cos();
        let x = p[0] - self.center[0];
        let y = p[1] - self.center[1];
        let local_y = s * x + c * y;
        let local_x = (c * x - s * y) * if mirrored && copy % 2 == 1 { -1.0 } else { 1.0 };
        let (s, c) =
            (self.angle + std::f64::consts::TAU * k as f64 / f64::from(self.count)).sin_cos();
        [
            self.center[0] + c * local_x - s * local_y,
            self.center[1] + s * local_x + c * local_y,
        ]
    }

    /// Convert supported rulers to sumi's f32 geometry (rounded to f32).
    pub fn to_symmetry(&self) -> Option<crate::symmetry::Symmetry> {
        if !(1..=20).contains(&self.count)
            || !self.angle.is_finite()
            || self.center.iter().any(|v| !(*v as f32).is_finite())
        {
            return None;
        }
        let center = self.center.map(|v| v as f32);
        let angle =
            (self.angle + std::f64::consts::FRAC_PI_2).rem_euclid(std::f64::consts::TAU) as f32;
        Some(if self.count == 1 && self.mirror != 0 {
            crate::symmetry::Symmetry::Line { center, angle }
        } else {
            crate::symmetry::Symmetry::Point {
                center,
                angle,
                divisions: self.count as u8,
                mirror: self.mirror != 0,
            }
        })
    }
}

impl From<crate::symmetry::Symmetry> for LineSymmetry {
    fn from(value: crate::symmetry::Symmetry) -> Self {
        use crate::symmetry::Symmetry;
        let (center, angle, count, mirror) = match value.normalized() {
            Symmetry::Line { center, angle } => (center, angle, 1, true),
            Symmetry::Point {
                center,
                angle,
                divisions,
                mirror,
            } => (center, angle, i32::from(divisions), mirror),
        };
        Self {
            center: center.map(f64::from),
            angle: f64::from(angle) - std::f64::consts::FRAC_PI_2,
            count,
            mirror: u8::from(mirror),
            reserved: [0; 3],
        }
    }
}

/// The style of a pen line (`scol`, `inkd`, `inko`).
#[derive(Clone, Debug, PartialEq)]
pub struct InkStyle {
    /// `scol`: u16 blue, green, red, alpha (0x4000 = 1.0), premultiplied
    /// like a layer pixel, as 8 bytes in file order.
    pub color: [u8; 8],
    /// `inkd`: brush size (diameter at full pressure, ≤ 5000), density
    /// (≤ 1), then three numbers ≤ 1 (min density?, sharpness?, 1−x?) and
    /// the hardness step 0..=4 (4 = hardest).
    pub size: f32,
    pub density: f32,
    pub params: [f32; 3],
    pub hardness: u32,
    /// `inko` stores density amplification, two flags (bytes 4 and 5), and bytes
    /// 6 and 7. Byte 6 is a percentage (0..=100).
    /// Its exact effect is unconfirmed. Flag 0 indicates that the percentage is
    /// set (a file with flag 0 and byte 6 = 0 means 100). Flag 1 selects a
    /// density amplifier mode.
    pub amplify: f32,
    pub flags: [bool; 2],
    pub inko_tail: [u8; 2],
    /// Which of `inkd` / `inko` the file had (missing ones are not written
    /// back, so files round-trip byte for byte).
    pub has_inkd: bool,
    pub has_inko: bool,
    pub symmetry: Option<LineSymmetry>,
    /// Unknown properties, written after the known ones.
    pub extra: Vec<RawProp>,
}

impl Default for InkStyle {
    /// SAI's defaults for missing properties: size and density 1, hardness
    /// 4, first `inko` flag set.
    fn default() -> Self {
        InkStyle {
            color: [0, 0, 0, 0, 0, 0, 0, 0x40],
            size: 1.0,
            density: 1.0,
            params: [0.0, 1.0, 0.0],
            hardness: 4,
            amplify: 0.0,
            flags: [true, false],
            inko_tail: [0, 0],
            has_inkd: true,
            has_inko: true,
            symmetry: None,
            extra: Vec::new(),
        }
    }
}

/// A shape's style.
#[derive(Clone, Debug, PartialEq)]
pub enum Style {
    Ink(InkStyle),
    /// `fcol`: fill color, same 8-byte layout as `scol`. `extra` as above.
    Fill {
        color: [u8; 8],
        symmetry: Option<LineSymmetry>,
        extra: Vec<RawProp>,
    },
}

/// How a path's handles are made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CurveType {
    /// 0: SAI 2's smooth curve (handles recomputed from the points).
    Normal,
    /// 1: cubic Bézier, handles as stored.
    Bezier,
    /// 2: "Ver.1 Compatible" (handles recomputed, SAI 1 rule).
    Ver1,
    Other(u8),
}

/// A pressure value part way along the segment from a node to the next.
#[derive(Clone, Debug, PartialEq)]
pub struct PressurePoint {
    pub id: u32,
    /// Fraction of the segment's arc length, 0..=1.
    pub pos: f64,
    /// Width pressure (0..=5); the independent density pressure follows.
    pub weight: f32,
    /// Density pressure (0..=1), selected independently of width pressure.
    pub second: f32,
    /// Bytes 16..20 of the record, meaning unknown.
    pub rest: [u8; 4],
}

/// A node of a path. Coordinates are relative to the path's offset.
#[derive(Clone, Debug, PartialEq)]
pub struct ControlPoint {
    pub id: u32,
    pub point: Pt,
    pub handle_in: Pt,
    pub handle_out: Pt,
    pub weight: f32,
    pub second: f32,
    /// A sharp corner: both handles sit on the point.
    pub pointed: bool,
    /// Original bytes 56, 58 and 59. Byte 56 is the deformation anchor flag.
    pub rest: [u8; 3],
    /// Sorted by `pos`.
    pub pressure: Vec<PressurePoint>,
}

impl ControlPoint {
    /// SAI 2024 toggles byte 56 of the point record to set or clear the deformation anchor.
    pub fn deform_anchor(&self) -> bool {
        self.rest[0] != 0
    }

    /// Toggle by the parity of the stored byte: an even byte (including the
    /// cleared 0) becomes 1 and an odd byte becomes 0. Only 0 and 1 make this
    /// a plain on/off switch; an even non-zero byte from a file, already an
    /// anchor, stays one (becomes 1).
    pub fn toggle_deform_anchor(&mut self) {
        self.rest[0] = u8::from(self.rest[0].is_multiple_of(2));
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub id: u32,
    /// Id of the next path in the layer's overall stacking order (0 =
    /// last). Kept as read; [`relink`] recomputes it.
    pub next_in_layer: u32,
    pub offset: Pt,
    pub curve: CurveType,
    pub closed: bool,
    /// Header bytes 2, 3 (meaning unknown).
    pub rest: [u8; 2],
    pub points: Vec<ControlPoint>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub id: u32,
    /// Id of the next shape in stacking order (0 = last). Kept as read;
    /// [`relink`] recomputes it.
    pub next: u32,
    pub style: Style,
    pub paths: Vec<Path>,
}

// Consume a remaining slice so even untrusted u32 lengths cannot overflow
// a cursor offset. Fixed-size reads copy only after the bounds check.
struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], String> {
        if len > self.0.len() {
            return Err("Truncated linework block".into());
        }
        let (head, tail) = self.0.split_at(len);
        self.0 = tail;
        Ok(head)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], String> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_le_bytes(self.array()?))
    }

    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_le_bytes(self.array()?))
    }

    fn point(&mut self) -> Result<Pt, String> {
        Ok([self.f64()?, self.f64()?])
    }
}

fn object_tag(kind: LineworkKind) -> [u8; 4] {
    match kind {
        LineworkKind::Ink => *b"strk",
        LineworkKind::Shape => *b"shap",
    }
}

fn read_style(r: &mut Reader<'_>, kind: LineworkKind) -> Result<Style, String> {
    let mut ink = InkStyle {
        has_inkd: false,
        has_inko: false,
        ..InkStyle::default()
    };
    let mut fill = [0; 8];
    loop {
        let tag = r.array()?;
        if tag == [0; 4] {
            break;
        }
        let len = r.u32()? as usize;
        let body = r.take(len)?;
        let mut prop = Reader(body);
        match (kind, &tag, len) {
            (LineworkKind::Ink, b"scol", 8) => ink.color = prop.array()?,
            (LineworkKind::Shape, b"fcol", 8) => fill = prop.array()?,
            (_, b"symm", 32) => ink.symmetry = Some(LineSymmetry::from_bytes(prop.array()?)),
            (LineworkKind::Ink, b"inkd", 24) => {
                ink.size = prop.f32()?;
                ink.density = prop.f32()?;
                for value in &mut ink.params {
                    *value = prop.f32()?;
                }
                ink.hardness = prop.u32()?;
                ink.has_inkd = true;
            }
            (LineworkKind::Ink, b"inko", 8) => {
                ink.amplify = prop.f32()?;
                let flags: [u8; 4] = prop.array()?;
                ink.flags = [flags[0] != 0, flags[1] != 0];
                ink.inko_tail = [flags[2], flags[3]];
                ink.has_inko = true;
            }
            _ => ink.extra.push(RawProp {
                tag,
                body: body.to_vec(),
            }),
        }
    }
    Ok(match kind {
        LineworkKind::Ink => Style::Ink(ink),
        LineworkKind::Shape => Style::Fill {
            color: fill,
            symmetry: ink.symmetry,
            extra: ink.extra,
        },
    })
}

fn read_path(r: &mut Reader<'_>, id: u32) -> Result<Path, String> {
    let _owner = r.u32()?;
    let next_in_layer = r.u32()?;
    let _next_in_shape = r.u32()?;
    let offset = r.point()?;
    let header: [u8; 4] = r.array()?;
    let curve = match header[0] {
        0 => CurveType::Normal,
        1 => CurveType::Bezier,
        2 => CurveType::Ver1,
        n => CurveType::Other(n),
    };
    let mut points = Vec::new();
    loop {
        let id = r.u32()?;
        if id == 0 {
            break;
        }
        if points.len() == MAX_PATH_NODES {
            return Err(format!("More than {MAX_PATH_NODES} nodes in a path"));
        }
        let point = r.point()?;
        let handle_in = r.point()?;
        let handle_out = r.point()?;
        let weight = r.f32()?;
        let second = r.f32()?;
        let tail: [u8; 4] = r.array()?;
        points.push(ControlPoint {
            id,
            point,
            handle_in,
            handle_out,
            weight,
            second,
            pointed: tail[1] != 0,
            rest: [tail[0], tail[2], tail[3]],
            pressure: Vec::new(),
        });
    }
    loop {
        let node_id = r.u32()?;
        if node_id == 0 {
            break;
        }
        let target = points.iter_mut().find(|p| p.id == node_id);
        let mut pressure = Vec::new();
        loop {
            let id = r.u32()?;
            if id == 0 {
                break;
            }
            if target.is_none() {
                r.take(20)?;
                continue;
            }
            pressure.push(PressurePoint {
                id,
                pos: r.f64()?,
                weight: r.f32()?,
                second: r.f32()?,
                rest: r.array()?,
            });
        }
        if let Some(node) = target {
            pressure.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            node.pressure = pressure;
        }
    }
    Ok(Path {
        id,
        next_in_layer,
        offset,
        curve,
        closed: header[1] != 0,
        rest: [header[2], header[3]],
        points,
    })
}

/// Read a complete layer block, retaining file order and ignoring padding
/// after the layer terminator. Pressure points are sorted by position.
pub fn parse(data: &[u8], kind: LineworkKind) -> Result<Vec<Shape>, String> {
    let mut r = Reader(data);
    let mut shapes = Vec::new();
    loop {
        let tag = r.array()?;
        if tag == [0; 4] {
            return Ok(shapes);
        }
        if tag != object_tag(kind) {
            return Err("Unexpected object tag in linework block".into());
        }
        let len = r.u32()? as usize;
        let mut object = Reader(r.take(len)?);
        let id = object.u32()?;
        if id == 0 {
            return Err("Shape ID must be non-zero".into());
        }
        let next = object.u32()?;
        let style = read_style(&mut object, kind)?;
        let mut paths = Vec::new();
        loop {
            let path_id = object.u32()?;
            if path_id == 0 {
                break;
            }
            paths.push(read_path(&mut object, path_id)?);
        }
        shapes.push(Shape {
            id,
            next,
            style,
            paths,
        });
    }
}

fn property(out: &mut Vec<u8>, tag: [u8; 4], body: &[u8]) {
    out.extend(tag);
    out.extend(
        u32::try_from(body.len())
            .expect("Property length exceeds u32")
            .to_le_bytes(),
    );
    out.extend_from_slice(body);
}

/// Write objects in slice order without alignment padding.
/// Valid models have non-zero IDs, a style matching `kind`, and default
/// values for omitted ink properties. `Other` curve codes must exceed 2;
/// extra properties must not shadow recognized properties of valid length.
/// Object and property bodies must fit in a u32 length.
pub fn write(shapes: &[Shape], kind: LineworkKind) -> Vec<u8> {
    let mut out = Vec::new();
    for shape in shapes {
        let mut body = Vec::new();
        body.extend(shape.id.to_le_bytes());
        body.extend(shape.next.to_le_bytes());
        let extra = match &shape.style {
            Style::Ink(ink) => {
                property(&mut body, *b"scol", &ink.color);
                if ink.has_inkd {
                    let mut data = Vec::with_capacity(24);
                    for v in [
                        ink.size,
                        ink.density,
                        ink.params[0],
                        ink.params[1],
                        ink.params[2],
                    ] {
                        data.extend(v.to_le_bytes());
                    }
                    data.extend(ink.hardness.to_le_bytes());
                    property(&mut body, *b"inkd", &data);
                }
                if ink.has_inko {
                    let mut data = ink.amplify.to_le_bytes().to_vec();
                    data.extend([
                        u8::from(ink.flags[0]),
                        u8::from(ink.flags[1]),
                        ink.inko_tail[0],
                        ink.inko_tail[1],
                    ]);
                    property(&mut body, *b"inko", &data);
                }
                &ink.extra
            }
            Style::Fill { color, extra, .. } => {
                property(&mut body, *b"fcol", color);
                extra
            }
        };
        let symmetry = match &shape.style {
            Style::Ink(ink) => &ink.symmetry,
            Style::Fill { symmetry, .. } => symmetry,
        };
        if let Some(symmetry) = symmetry {
            property(&mut body, *b"symm", &symmetry.to_bytes());
        }
        for prop in extra {
            property(&mut body, prop.tag, &prop.body);
        }
        body.extend([0; 4]);
        for (index, path) in shape.paths.iter().enumerate() {
            let next = shape.paths.get(index + 1).map_or(0, |p| p.id);
            for id in [path.id, shape.id, path.next_in_layer, next] {
                body.extend(id.to_le_bytes());
            }
            for v in path.offset {
                body.extend(v.to_le_bytes());
            }
            let curve = match path.curve {
                CurveType::Normal => 0,
                CurveType::Bezier => 1,
                CurveType::Ver1 => 2,
                CurveType::Other(n) => n,
            };
            body.extend([curve, u8::from(path.closed), path.rest[0], path.rest[1]]);
            for node in &path.points {
                body.extend(node.id.to_le_bytes());
                for v in node
                    .point
                    .iter()
                    .chain(&node.handle_in)
                    .chain(&node.handle_out)
                {
                    body.extend(v.to_le_bytes());
                }
                body.extend(node.weight.to_le_bytes());
                body.extend(node.second.to_le_bytes());
                body.extend([
                    node.rest[0],
                    u8::from(node.pointed),
                    node.rest[1],
                    node.rest[2],
                ]);
            }
            body.extend([0; 4]);
            for node in path.points.iter().filter(|p| !p.pressure.is_empty()) {
                body.extend(node.id.to_le_bytes());
                for pressure in &node.pressure {
                    body.extend(pressure.id.to_le_bytes());
                    body.extend(pressure.pos.to_le_bytes());
                    body.extend(pressure.weight.to_le_bytes());
                    body.extend(pressure.second.to_le_bytes());
                    body.extend(pressure.rest);
                }
                body.extend([0; 4]);
            }
            body.extend([0; 4]);
        }
        body.extend([0; 4]);
        property(&mut out, object_tag(kind), &body);
    }
    out.extend([0; 4]);
    out
}

/// Rebuild both stacking chains from slice order, including across empty shapes.
pub fn relink(shapes: &mut [Shape]) {
    let mut next_shape = 0;
    let mut next_path = 0;
    for shape in shapes.iter_mut().rev() {
        shape.next = next_shape;
        next_shape = shape.id;
        for path in shape.paths.iter_mut().rev() {
            path.next_in_layer = next_path;
            next_path = path.id;
        }
    }
}

fn next_id(ids: impl Iterator<Item = u32>) -> u32 {
    ids.max().unwrap_or(0).saturating_add(1)
}

/// One greater than the largest shape ID, or 1 for an empty layer.
/// Stays at u32::MAX when the ID space is exhausted (never in practice).
pub fn first_free_shape_id(shapes: &[Shape]) -> u32 {
    next_id(shapes.iter().map(|s| s.id))
}

/// One greater than the largest path ID, or 1 if there are no paths.
/// Saturates at u32::MAX.
pub fn first_free_path_id(shapes: &[Shape]) -> u32 {
    next_id(shapes.iter().flat_map(|s| &s.paths).map(|p| p.id))
}

/// One greater than the largest node ID, or 1 for an empty path.
/// Saturates at u32::MAX.
pub fn first_free_point_id(path: &Path) -> u32 {
    next_id(path.points.iter().map(|p| p.id))
}

/// One greater than the largest pressure ID, or 1 for an empty list.
/// Saturates at u32::MAX.
pub fn first_free_pressure_id(cp: &ControlPoint) -> u32 {
    next_id(cp.pressure.iter().map(|p| p.id))
}

/// Convert straight RGBA8 to rounded, premultiplied little-endian BGRA16.
pub fn color_from_rgba8(rgba: [u8; 4]) -> [u8; 8] {
    let mut out = [0; 8];
    let alpha = f64::from(rgba[3]) / 255.0;
    for (i, value) in [rgba[2], rgba[1], rgba[0], 255].into_iter().enumerate() {
        let channel = (f64::from(value) / 255.0 * alpha * 16384.0).round() as u16;
        out[i * 2..i * 2 + 2].copy_from_slice(&channel.to_le_bytes());
    }
    out
}

/// Convert premultiplied BGRA16 to rounded straight RGBA8, clamping channels.
pub fn color_to_rgba8(c: &[u8; 8]) -> [u8; 4] {
    let channel = |i| u16::from_le_bytes([c[i], c[i + 1]]).min(0x4000);
    let alpha = channel(6);
    if alpha == 0 {
        return [0; 4];
    }
    let straight = |i| {
        (f64::from(channel(i)) * 255.0 / f64::from(alpha))
            .round()
            .min(255.0) as u8
    };
    [
        straight(4),
        straight(2),
        straight(0),
        (f64::from(alpha) * 255.0 / 16384.0).round() as u8,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor_point(byte: u8) -> ControlPoint {
        ControlPoint {
            id: 1,
            point: [0.0; 2],
            handle_in: [0.0; 2],
            handle_out: [0.0; 2],
            weight: 0.0,
            second: 0.0,
            pointed: false,
            rest: [byte, 22, 33],
            pressure: Vec::new(),
        }
    }

    #[test]
    fn deform_anchor_toggles_by_parity() {
        for (before, after) in [(0, 1), (1, 0), (2, 1), (3, 0), (254, 1), (255, 0)] {
            let mut p = anchor_point(before);
            p.toggle_deform_anchor();
            assert_eq!(p.rest, [after, 22, 33], "{before}");
        }
        let mut p = anchor_point(0);
        p.toggle_deform_anchor();
        assert!(p.deform_anchor());
        p.toggle_deform_anchor();
        assert!(!p.deform_anchor());
    }

    #[test]
    fn hand_built_symmetry_round_trips_ink_and_fill() {
        let mut raw = [0; 32];
        raw[..8].copy_from_slice(&123.123456789_f64.to_le_bytes());
        raw[8..16].copy_from_slice(&(-47.75_f64).to_le_bytes());
        raw[16..24].copy_from_slice(&0.37_f64.to_le_bytes());
        raw[24..28].copy_from_slice(&3_i32.to_le_bytes());
        raw[28..].copy_from_slice(&[0x81, 0x12, 0x34, 0x56]);
        for kind in [LineworkKind::Ink, LineworkKind::Shape] {
            let mut body = Vec::new();
            body.extend(1_u32.to_le_bytes());
            body.extend(0_u32.to_le_bytes());
            property(
                &mut body,
                if kind == LineworkKind::Ink {
                    *b"scol"
                } else {
                    *b"fcol"
                },
                &[0; 8],
            );
            property(&mut body, *b"symm", &raw);
            property(&mut body, *b"zzzz", &[9, 8, 7]);
            body.extend([0; 8]); // style and paths terminators
            let mut bytes = Vec::new();
            property(&mut bytes, object_tag(kind), &body);
            bytes.extend([0; 4]);
            let shapes = parse(&bytes, kind).unwrap();
            let symmetry = match &shapes[0].style {
                Style::Ink(ink) => ink.symmetry.as_ref().unwrap(),
                Style::Fill { symmetry, .. } => symmetry.as_ref().unwrap(),
            };
            assert_eq!(symmetry.center, [123.123456789, -47.75]);
            assert_eq!(symmetry.angle, 0.37);
            assert_eq!(symmetry.count, 3);
            assert_eq!(symmetry.copies(), 6);
            assert_eq!(symmetry.to_bytes(), raw);
            assert_eq!(write(&shapes, kind), bytes);
        }
        // Preserve even non-finite payload bits without rendering extra copies.
        raw[..8].copy_from_slice(&0x7ff8_1234_5678_9abc_u64.to_le_bytes());
        let s = LineSymmetry::from_bytes(raw);
        assert_eq!(s.to_bytes(), raw);
        assert_eq!(s.copies(), 1);
        assert!(s.to_symmetry().is_none());
    }

    #[test]
    fn symmetry_geometry_and_ruler_conversion() {
        use crate::symmetry::Symmetry;
        let rulers = [
            Symmetry::Line {
                center: [31.0, 47.0],
                angle: 0.37,
            },
            Symmetry::Point {
                center: [31.0, 47.0],
                angle: 0.37,
                divisions: 3,
                mirror: true,
            },
            Symmetry::Point {
                center: [31.0, 47.0],
                angle: 0.37,
                divisions: 2,
                mirror: false,
            },
        ];
        for ruler in rulers {
            let s = LineSymmetry::from(ruler);
            let images = ruler.images(60.0, 21.0);
            let back = s.to_symmetry().unwrap().images(60.0, 21.0);
            assert_eq!(s.copies(), images.len());
            for i in 0..s.copies() {
                let q = s.transform([60.0, 21.0], i);
                let index = if s.mirror != 0 {
                    i / 2 + i % 2 * s.count as usize
                } else {
                    i
                };
                for expected in [images[index], back[index]] {
                    assert!((q[0] - f64::from(expected.x)).abs() < 1e-4);
                    assert!((q[1] - f64::from(expected.y)).abs() < 1e-4);
                }
            }
        }
        let s = LineSymmetry {
            center: [10.0, 20.0],
            angle: 0.0,
            count: 1,
            mirror: 1,
            reserved: [0; 3],
        };
        assert_eq!(s.transform([14.0, 23.0], 1), [6.0, 23.0]);
        for count in [0, -1, i32::MAX] {
            assert_eq!(LineSymmetry { count, ..s.clone() }.copies(), 1);
        }
    }

    fn fixture() -> Vec<Shape> {
        let node = ControlPoint {
            id: 7,
            point: [12.0, -3.0],
            handle_in: [12.0, -3.0],
            handle_out: [12.0, -3.0],
            weight: 0.5,
            second: 0.75,
            pointed: true,
            rest: [11, 22, 33],
            pressure: vec![
                PressurePoint {
                    id: 8,
                    pos: 0.75,
                    weight: 0.25,
                    second: 0.5,
                    rest: [1, 2, 3, 4],
                },
                PressurePoint {
                    id: 2,
                    pos: 0.25,
                    weight: 0.5,
                    second: 1.0,
                    rest: [5, 6, 7, 8],
                },
            ],
        };
        let path = Path {
            id: 15,
            next_in_layer: 41,
            offset: [100.0, 200.0],
            curve: CurveType::Bezier,
            closed: true,
            rest: [44, 55],
            points: vec![node],
        };
        vec![
            Shape {
                id: 9,
                next: 3,
                style: Style::Ink(InkStyle {
                    size: 12.0,
                    density: 0.75,
                    params: [0.1, 0.2, 0.3],
                    hardness: 2,
                    has_inko: false,
                    extra: vec![RawProp {
                        tag: *b"test",
                        body: vec![3, 2, 1],
                    }],
                    ..InkStyle::default()
                }),
                paths: vec![path.clone()],
            },
            Shape {
                id: 3,
                next: 0,
                style: Style::Ink(InkStyle {
                    amplify: 0.5,
                    flags: [false, true],
                    ..InkStyle::default()
                }),
                paths: vec![Path {
                    id: 41,
                    next_in_layer: 0,
                    curve: CurveType::Ver1,
                    ..path
                }],
            },
        ]
    }

    fn sorted(mut shapes: Vec<Shape>) -> Vec<Shape> {
        for node in shapes
            .iter_mut()
            .flat_map(|s| &mut s.paths)
            .flat_map(|p| &mut p.points)
        {
            node.pressure.sort_by(|a, b| a.pos.total_cmp(&b.pos));
        }
        shapes
    }

    #[test]
    fn ink_round_trip_and_layout() {
        let shapes = fixture();
        let bytes = write(&shapes, LineworkKind::Ink);
        let back = parse(&bytes, LineworkKind::Ink).unwrap();
        assert_eq!(back, sorted(shapes));
        let canonical = write(&back, LineworkKind::Ink);
        assert_eq!(
            write(
                &parse(&canonical, LineworkKind::Ink).unwrap(),
                LineworkKind::Ink
            ),
            canonical
        );
        assert_eq!(&bytes[..4], b"strk");
        let object = &bytes[8..];
        assert_eq!(&object[..4], &9u32.to_le_bytes());
        assert_eq!(&object[8..12], b"scol");
        assert_eq!(&object[24..28], b"inkd");
        assert_eq!(&object[56..60], b"test");
        // 8 ID bytes + 16 scol + 32 inkd + 11 unknown + 4 terminator.
        let path = &object[71..];
        assert_eq!(&path[..4], &15u32.to_le_bytes());
        assert_eq!(&path[4..8], &9u32.to_le_bytes());
        assert_eq!(&path[8..12], &41u32.to_le_bytes());
        assert_eq!(&path[12..16], &[0; 4]);
        assert_eq!(&path[16..24], &100f64.to_le_bytes());
        assert_eq!(&path[24..32], &200f64.to_le_bytes());
        assert_eq!(&path[32..36], &[1, 1, 44, 55]);
        assert_eq!(&path[36..40], &7u32.to_le_bytes());
        let node = &path[40..100];
        assert_eq!(&node[..8], &12f64.to_le_bytes());
        assert_eq!(&node[16..24], &12f64.to_le_bytes());
        assert_eq!(&node[40..48], &(-3f64).to_le_bytes());
        assert_eq!(&node[48..52], &0.5f32.to_le_bytes());
        assert_eq!(&node[52..56], &0.75f32.to_le_bytes());
        assert_eq!(&node[56..], &[11, 1, 22, 33]);
        assert_eq!(&path[108..112], &8u32.to_le_bytes());
        assert_eq!(&path[112..120], &0.75f64.to_le_bytes());
        assert_eq!(&path[128..132], &[1, 2, 3, 4]);
    }

    #[test]
    fn fill_round_trip_all_curve_codes_and_path_links() {
        let mut shapes = sorted(fixture());
        shapes.truncate(1);
        shapes[0].style = Style::Fill {
            symmetry: None,
            color: color_from_rgba8([198, 104, 103, 128]),
            extra: vec![RawProp {
                tag: *b"inkd",
                body: vec![0; 24],
            }],
        };
        for (i, curve) in [CurveType::Normal, CurveType::Ver1, CurveType::Other(99)]
            .into_iter()
            .enumerate()
        {
            let mut path = shapes[0].paths[0].clone();
            path.id = 20 + i as u32;
            path.curve = curve;
            shapes[0].paths.push(path);
        }
        let bytes = write(&shapes, LineworkKind::Shape);
        assert_eq!(&bytes[..4], b"shap");
        assert_eq!(&bytes[16..20], b"fcol");
        // Path begins after IDs, fcol, unknown inkd, and style terminator.
        assert_eq!(&bytes[80..84], &20u32.to_le_bytes());
        let back = parse(&bytes, LineworkKind::Shape).unwrap();
        assert_eq!(back, shapes);
        assert_eq!(write(&back, LineworkKind::Shape), bytes);
    }

    #[test]
    fn malformed_lengths_tags_truncation_and_padding() {
        for kind in [LineworkKind::Ink, LineworkKind::Shape] {
            let mut shapes = fixture();
            if kind == LineworkKind::Shape {
                for shape in &mut shapes {
                    shape.style = Style::Fill {
                        symmetry: None,
                        color: [0; 8],
                        extra: vec![],
                    };
                }
            }
            let bytes = write(&shapes, kind);
            for len in 0..bytes.len() {
                assert!(parse(&bytes[..len], kind).is_err(), "prefix {len}");
            }
            let mut padded = bytes.clone();
            padded.extend([255; 9]);
            assert_eq!(parse(&bytes, kind), parse(&padded, kind));
            let mut wrong = bytes.clone();
            wrong[..4].copy_from_slice(b"nope");
            assert!(parse(&wrong, kind).is_err());
            for offset in [4, 20] {
                let mut huge = bytes.clone();
                huge[offset..offset + 4].copy_from_slice(&u32::MAX.to_le_bytes());
                assert!(parse(&huge, kind).is_err());
            }
            let mut zero_id = bytes;
            zero_id[8..12].fill(0);
            assert!(parse(&zero_id, kind).is_err());
        }
        assert_eq!(parse(&[0; 4], LineworkKind::Ink).unwrap(), vec![]);
    }

    #[test]
    fn missing_and_wrong_length_properties() {
        let extras = vec![
            RawProp {
                tag: *b"symm",
                body: vec![5; 31],
            },
            RawProp {
                tag: *b"symm",
                body: vec![6; 33],
            },
            RawProp {
                tag: *b"inkd",
                body: vec![1; 23],
            },
            RawProp {
                tag: *b"inko",
                body: vec![2; 7],
            },
            RawProp {
                tag: *b"scol",
                body: vec![3; 9],
            },
            RawProp {
                tag: *b"fcol",
                body: vec![4; 8],
            },
        ];
        let shapes = vec![Shape {
            id: 1,
            next: 0,
            paths: vec![],
            style: Style::Ink(InkStyle {
                has_inkd: false,
                has_inko: false,
                extra: extras,
                ..InkStyle::default()
            }),
        }];
        let bytes = write(&shapes, LineworkKind::Ink);
        assert_eq!(parse(&bytes, LineworkKind::Ink).unwrap(), shapes);
        assert_eq!(
            write(
                &parse(&bytes, LineworkKind::Ink).unwrap(),
                LineworkKind::Ink
            ),
            bytes
        );
    }

    #[test]
    fn unknown_pressure_node_is_skipped() {
        let mut shapes = sorted(fixture());
        let mut bytes = write(&shapes, LineworkKind::Ink);
        // First path: 8 outer header + 71 style/IDs; pressure node follows
        // 36 path header + 64 node bytes + 4 node terminator.
        bytes[183..187].copy_from_slice(&999u32.to_le_bytes());
        shapes[0].paths[0].points[0].pressure.clear();
        assert_eq!(parse(&bytes, LineworkKind::Ink).unwrap(), shapes);
    }

    #[test]
    fn node_limit() {
        let mut shapes = fixture();
        shapes.truncate(1);
        let path = &mut shapes[0].paths[0];
        let mut node = path.points[0].clone();
        node.pressure.clear();
        path.points = (1..=100_000)
            .map(|id| ControlPoint { id, ..node.clone() })
            .collect();
        assert!(parse(&write(&shapes, LineworkKind::Ink), LineworkKind::Ink).is_ok());
        shapes[0].paths[0].points.push(ControlPoint {
            id: 100_001,
            ..node
        });
        assert_eq!(
            parse(&write(&shapes, LineworkKind::Ink), LineworkKind::Ink).unwrap_err(),
            "More than 100000 nodes in a path"
        );
    }

    #[test]
    fn relink_and_free_ids() {
        assert_eq!(first_free_shape_id(&[]), 1);
        assert_eq!(first_free_path_id(&[]), 1);
        relink(&mut []);
        let mut shapes = fixture();
        shapes.insert(
            1,
            Shape {
                id: 20,
                next: 123,
                style: Style::Ink(InkStyle::default()),
                paths: vec![],
            },
        );
        let mut path = shapes[0].paths[0].clone();
        path.id = 50;
        shapes[0].paths.push(path);
        relink(&mut shapes);
        assert_eq!(
            shapes.iter().map(|s| s.next).collect::<Vec<_>>(),
            [20, 3, 0]
        );
        assert_eq!(
            shapes
                .iter()
                .flat_map(|s| &s.paths)
                .map(|p| p.next_in_layer)
                .collect::<Vec<_>>(),
            [50, 41, 0]
        );
        assert_eq!(first_free_shape_id(&shapes), 21);
        assert_eq!(first_free_path_id(&shapes), 51);
        let path = &mut shapes[0].paths[0];
        assert_eq!(first_free_point_id(path), 8);
        assert_eq!(first_free_pressure_id(&path.points[0]), 9);
        path.points[0].pressure.clear();
        assert_eq!(first_free_pressure_id(&path.points[0]), 1);
        path.points.clear();
        assert_eq!(first_free_point_id(path), 1);
    }

    #[test]
    fn exhausted_ids_do_not_wrap() {
        assert_eq!(next_id([u32::MAX].into_iter()), u32::MAX);
    }

    #[test]
    fn colors() {
        assert_eq!(
            color_to_rgba8(&[0xd9, 0x19, 0x1a, 0x1a, 0xb1, 0x31, 0, 0x40]),
            [198, 104, 103, 255]
        );
        assert_eq!(
            color_from_rgba8([255, 0, 0, 255]),
            [0, 0, 0, 0, 0, 64, 0, 64]
        );
        assert_eq!(color_from_rgba8([255, 128, 64, 0]), [0; 8]);
        assert_eq!(
            color_to_rgba8(&[255, 255, 255, 255, 255, 255, 0, 0]),
            [0; 4]
        );
        assert_eq!(color_to_rgba8(&[255; 8]), [255; 4]);
        assert_eq!(
            color_to_rgba8(&[0, 64, 0, 64, 0, 64, 0, 32]),
            [255, 255, 255, 128]
        );
        for alpha in [1, 64, 128, 254, 255] {
            for value in 0..=255 {
                let rgba = [value, 255 - value, value / 2, alpha];
                let back = color_to_rgba8(&color_from_rgba8(rgba));
                assert_eq!(back[3], alpha);
                for i in 0..3 {
                    assert!(back[i].abs_diff(rgba[i]) <= 2);
                }
            }
        }
    }
}
