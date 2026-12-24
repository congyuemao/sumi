//! Valid documents and files to damage. Small on purpose: in a small file
//! most random faults hit structure, in a large one they hit pixels.

use super::Layout;
use sumi_core::linework::{FigureKind, PenCurve, PenNode, PenStyle};
use sumi_core::{
    BinaryColor, Color, Command, Document, Editor, Foreign, Fringe, Layer, Outcome, PaperTexture,
    RawBlock, VectorKind,
};

/// Spans two tiles horizontally, so tile edges are part of every test.
pub const SIZE: (u32, u32) = (270, 40);

fn added(outcome: Outcome) -> u32 {
    match outcome {
        Outcome::LayerAdded { layer } => layer,
        _ => panic!("expected a new layer"),
    }
}

/// Two raster layers, a folder in a folder, a mask on a layer and on a
/// folder. No vector content: the file is a few hundred bytes.
pub fn plain() -> Document {
    let mut doc = Document::new(SIZE.0, SIZE.1, Some(Color([240, 230, 220]))).unwrap();
    for x in 0..40 {
        doc.layers[0].set_pixel(240 + x % 30, x, [0.25, 0.0, 0.5, 0.5]);
    }
    let mut top = Layer::new(doc.alloc_id(), "Ink 墨");
    for y in 0..32 {
        for x in 32..64 {
            top.set_pixel(x, y, [0.0, 0.25, 0.0, 0.5]);
        }
    }
    let mut mask = sumi_core::LayerMask::new();
    mask.hide_mut().set(33, 1, 0.5);
    mask.hide_mut().set(268, 39, 1.0);
    top.mask = Some(mask.clone());
    top.props.clipping = true;
    top.props.opacity = 0.4;
    let mut inner = Layer::folder(doc.alloc_id(), "inner", vec![top]);
    inner.props.pass_through = true;
    let mut outer = Layer::folder(doc.alloc_id(), "outer", vec![inner]);
    outer.mask = Some(mask);
    doc.layers.push(outer);
    doc
}

/// Every kind of layer and property the `.sai2` writer knows, made through
/// the same commands the program uses.
pub fn everything() -> Document {
    let mut ed = Editor::new(plain());
    let raster = ed.document().layers[0].id;
    let ink = {
        let layers = ed.document().walk();
        layers.iter().find(|l| l.props.name == "Ink 墨").unwrap().id
    };
    let mut run = |command| ed.apply(command).unwrap();
    run(Command::SetPaper {
        layer: raster,
        paper: Some(PaperTexture {
            name: "No such paper".into(),
            strength: 40,
            scale: 150,
            flag: 0,
        }),
    });
    run(Command::SetLayerEffect {
        layer: raster,
        fringe: Some(Fringe {
            kind: "watr".into(),
            width: 3,
            strength: 60,
        }),
        binary: None,
    });
    run(Command::SetLayerEffect {
        layer: ink,
        fringe: None,
        binary: Some(BinaryColor {
            threshold: 50,
            extra: 0,
        }),
    });
    let pen = added(run(Command::AddPenLayer {
        name: Some("pen".into()),
        above: None,
        parent: None,
    }));
    run(Command::PenPath {
        layer: pen,
        nodes: vec![
            PenNode::at(10.0, 5.0),
            PenNode::at(100.0, 35.0),
            PenNode::at(262.0, 8.0),
        ],
        closed: false,
        style: PenStyle::default(),
        curve: PenCurve::Normal,
        symmetry: None,
    });
    let shape = added(run(Command::AddShapeLayer {
        name: Some("shape".into()),
        above: None,
        parent: None,
    }));
    run(Command::AddFigure {
        layer: shape,
        kind: FigureKind::Ellipse,
        rect: [20.0, 4.0, 90.0, 30.0],
        color: Color([10, 90, 200]),
        symmetry: None,
    });
    run(Command::AddTextLayer {
        name: Some("text".into()),
        above: None,
        parent: None,
        x: 120.0,
        y: 6.0,
        text: "Ab".into(),
        font: "Arial".into(),
        size: 14.0,
        color: Color::BLACK,
        bold: false,
        italic: false,
        vertical: false,
    });
    run(Command::AddGridLayer {
        name: Some("grid".into()),
        above: None,
        parent: None,
        points: 3,
        grid: None,
    });
    run(Command::AddPerspectiveRulerLayer {
        name: Some("perspective".into()),
        above: None,
        parent: None,
        points: 2,
        ruler: None,
    });
    run(Command::AddSymmetryRulerLayer {
        name: Some("symmetry".into()),
        above: None,
        parent: None,
        ruler: None,
    });
    let mut doc = ed.document().clone();
    let block = |tag: &[u8; 4], data: &[u8]| RawBlock {
        tag: *tag,
        data: data.into(),
    };
    // Data sumi does not understand and has to carry along.
    let mut foreign = Layer::new(doc.alloc_id(), "foreign");
    foreign.foreign = Some(Foreign {
        kind: VectorKind::Other,
        tag: *b"what",
        blocks: vec![block(b"what", &[1, 2, 3, 4, 5, 6, 7, 8])],
    });
    foreign.file_extra.nested = vec![block(b"nest", &[9, 9, 9, 9])];
    doc.layers.push(foreign);
    doc.file_extra.blocks.push((block(b"glob", &[7; 12]), 900));
    doc
}

fn u32_at(b: &[u8], at: usize) -> usize {
    b.get(at..at + 4)
        .map_or(0, |s| u32::from_le_bytes(s.try_into().unwrap()) as usize)
}

/// Header, table, layer records with their nested blocks, and the first
/// words of every other block.
pub fn sai2_layout(file: &[u8]) -> Layout {
    let mut fields: Vec<usize> = (0x10..0x40).step_by(4).collect();
    let count = u32_at(file, 0x20);
    for entry in 0..count {
        let at = 64 + entry * 16;
        fields.extend([at, at + 4, at + 8, at + 12]);
        let start = u32_at(file, at + 8);
        let long: &[&[u8]] = &[b"liwk", b"shap", b"text", b"grid", b"pers", b"symm"];
        let words = if &file[at..at + 4] == b"layr" {
            let mut o = start + 56;
            while u32_at(file, o) != 0 {
                let len = u32_at(file, o + 4);
                fields.extend([o, o + 4]);
                fields.extend((o + 8..o + 8 + len.min(24)).step_by(4));
                o += 8 + len;
            }
            14
        } else if long.contains(&&file[at..at + 4]) {
            80
        } else {
            12
        };
        fields.extend((0..words).map(|i| start + i * 4));
    }
    fields.retain(|&at| at + 4 <= file.len());
    Layout {
        fields,
        big_endian: false,
    }
}

/// PSD numbers are big-endian and unaligned, so every byte before the pixel
/// data is a candidate.
pub fn psd_layout(file: &[u8]) -> Layout {
    Layout {
        fields: (0..file.len().min(2400)).collect(),
        big_endian: true,
    }
}

/// One layer record for [`psd_file`]. All channels hold `value`.
pub struct PsdRecord {
    /// top, left, bottom, right
    pub rect: [i32; 4],
    pub channels: Vec<i16>,
    pub value: u8,
    /// `lsct` type: 0 layer, 1/2 folder, 3 the end marker below a folder.
    pub section: u32,
    /// Mask rectangle and the value outside it.
    pub mask: Option<([i32; 4], u8)>,
}

impl PsdRecord {
    pub fn layer(rect: [i32; 4]) -> Self {
        Self {
            rect,
            channels: vec![-1, 0, 1, 2],
            value: 200,
            section: 0,
            mask: None,
        }
    }

    pub fn section(section: u32) -> Self {
        Self {
            section,
            ..Self::layer([0; 4])
        }
    }
}

/// A PSD as other programs write it: 8 or 16 bits, RGB or gray, any of the
/// four compressions. sumi's own writer only makes 8-bit RGB with RLE.
pub struct PsdFile {
    pub size: (u32, u32),
    pub depth: u16,
    pub gray: bool,
    pub compression: u16,
    pub records: Vec<PsdRecord>,
}

impl PsdFile {
    fn channel(&self, rows: usize, cols: usize, value: u8, planes: usize) -> Vec<u8> {
        let row_bytes = cols * usize::from(self.depth / 8);
        let mut out = self.compression.to_be_bytes().to_vec();
        match self.compression {
            0 => out.resize(2 + rows * planes * row_bytes, value),
            1 => {
                let mut row = Vec::new();
                let mut left = row_bytes;
                while left > 0 {
                    let n = left.min(128);
                    row.extend([(1i32 - n as i32) as i8 as u8, value]);
                    left -= n;
                }
                for _ in 0..rows * planes {
                    out.extend((row.len() as u16).to_be_bytes());
                }
                for _ in 0..rows * planes {
                    out.extend(&row);
                }
            }
            _ => {
                use std::io::Write;
                let mut z = flate2::write::ZlibEncoder::new(&mut out, flate2::Compression::best());
                // A constant plane; with prediction only the first differs.
                let line = if self.compression == 3 && row_bytes > 0 {
                    let mut line = vec![0; row_bytes];
                    line[0] = value;
                    line
                } else {
                    vec![value; row_bytes]
                };
                for _ in 0..rows * planes {
                    z.write_all(&line).unwrap();
                }
                z.finish().unwrap();
            }
        }
        out
    }

    pub fn bytes(&self) -> Vec<u8> {
        let (w, h) = self.size;
        let colors = if self.gray { 1u16 } else { 3 };
        let mut out = b"8BPS\0\x01\0\0\0\0\0\0".to_vec();
        out.extend(colors.to_be_bytes());
        out.extend(h.to_be_bytes());
        out.extend(w.to_be_bytes());
        out.extend(self.depth.to_be_bytes());
        out.extend((if self.gray { 1u16 } else { 3 }).to_be_bytes());
        out.extend([0; 8]); // no colour data, no resources
        let mut info = (self.records.len() as i16).to_be_bytes().to_vec();
        let mut data = Vec::new();
        for r in &self.records {
            for v in r.rect {
                info.extend(v.to_be_bytes());
            }
            let mut channels = r.channels.clone();
            channels.retain(|&c| !self.gray || c <= 0);
            if r.mask.is_some() {
                channels.push(-2);
            }
            info.extend((channels.len() as u16).to_be_bytes());
            for c in channels {
                let rect = if c == -2 { r.mask.unwrap().0 } else { r.rect };
                let (rows, cols) = (rect[2] - rect[0], rect[3] - rect[1]);
                let body = self.channel(rows as usize, cols as usize, r.value, 1);
                info.extend(c.to_be_bytes());
                info.extend((body.len() as u32).to_be_bytes());
                data.extend(body);
            }
            info.extend(b"8BIMnorm\xff\0\x08\0");
            let mut extra = Vec::new();
            if let Some((rect, default)) = r.mask {
                extra.extend(20u32.to_be_bytes());
                for v in rect {
                    extra.extend(v.to_be_bytes());
                }
                extra.extend([default, 0, 0, 0]);
            } else {
                extra.extend([0; 4]);
            }
            extra.extend([0; 4]); // blending ranges
            extra.extend(b"\x03abc");
            if r.section != 0 {
                extra.extend(b"8BIMlsct\0\0\0\x04");
                extra.extend(r.section.to_be_bytes());
            }
            info.extend((extra.len() as u32).to_be_bytes());
            info.extend(extra);
        }
        info.extend(data);
        if !info.len().is_multiple_of(2) {
            info.push(0);
        }
        if self.records.is_empty() {
            out.extend([0; 4]);
        } else if self.depth == 16 {
            // Photoshop puts 16-bit layers in a tagged block instead.
            info.resize(info.len().next_multiple_of(4), 0);
            out.extend((info.len() as u32 + 20).to_be_bytes());
            out.extend([0; 8]);
            out.extend(b"8BIMLr16");
            out.extend((info.len() as u32).to_be_bytes());
            out.extend(info);
        } else {
            out.extend((info.len() as u32 + 8).to_be_bytes());
            out.extend((info.len() as u32).to_be_bytes());
            out.extend(info);
            out.extend([0; 4]); // no global mask
        }
        out.extend(self.channel(h as usize, w as usize, 90, usize::from(colors)));
        out
    }
}

/// A PNG of the given colour type and depth with arbitrary samples.
pub fn png(color: u8, depth: u8) -> Vec<u8> {
    use std::io::Write;
    let (w, h) = (21u32, 13u32);
    let samples = [1, 0, 3, 1, 2, 0, 4][usize::from(color)];
    let row = (w as usize * samples * usize::from(depth)).div_ceil(8);
    let mut file = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |tag: &[u8; 4], data: &[u8]| {
        file.extend((data.len() as u32).to_be_bytes());
        file.extend(tag);
        file.extend(data);
        file.extend([0; 4]);
    };
    let mut head = w.to_be_bytes().to_vec();
    head.extend(h.to_be_bytes());
    head.extend([depth, color, 0, 0, 0]);
    chunk(b"IHDR", &head);
    if color == 3 {
        let colors = 1usize << depth;
        chunk(
            b"PLTE",
            &(0..colors * 3).map(|i| i as u8).collect::<Vec<_>>(),
        );
        chunk(b"tRNS", &vec![128; colors.min(3)]);
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    for y in 0..h as usize {
        z.write_all(&[(y % 5) as u8]).unwrap();
        z.write_all(&(0..row).map(|x| (x * 7 + y * 3) as u8).collect::<Vec<_>>())
            .unwrap();
    }
    let data = z.finish().unwrap();
    let (a, b) = data.split_at(data.len() / 2);
    chunk(b"IDAT", a);
    chunk(b"IDAT", b);
    chunk(b"IEND", &[]);
    fix_png(&mut file);
    file
}

/// Makes every chunk checksum right again, so that damage gets past the
/// checksum into the code behind it.
pub fn fix_png(file: &mut [u8]) {
    let mut at = 8;
    while let Some(head) = file.get(at..at + 8) {
        let len = u32::from_be_bytes(head[..4].try_into().unwrap()) as usize;
        let Some(end) = at.checked_add(8 + len).filter(|e| e + 4 <= file.len()) else {
            return;
        };
        let mut crc = flate2::Crc::new();
        crc.update(&file[at + 4..end]);
        let sum = crc.sum().to_be_bytes();
        file[end..end + 4].copy_from_slice(&sum);
        at = end + 4;
    }
}
