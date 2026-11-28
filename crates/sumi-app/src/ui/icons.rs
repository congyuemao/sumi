//! Pixel icons, drawn for sumi in SAI 2's style and at SAI's sizes (not
//! copied from SAI). Each icon is a text pixel map; all of them go into one
//! texture atlas sampled with nearest filtering. Like SAI's, the bitmaps
//! do not grow with the interface scale.
//!
//! Monochrome icons use `#` (full), `+` (2/3) and `-` (1/3 coverage) and are
//! tinted when drawn; coloured icons carry their own palette.

use eframe::egui::{
    self, Color32, ColorImage, Context, Painter, Pos2, Rect, TextureHandle, TextureOptions, pos2,
    vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    App,
    Undo,
    Redo,
    Deselect,
    Invert,
    Eye,
    RotateCcw,
    RotateCw,
    Flip,
    Document,
    LockAlpha,
    LockPaint,
    LockMove,
    LockAll,
    PenLayer,
    LayerNew,
    LayerNewPen,
    LayerNewFolder,
    LayerRuler,
    LayerNewMask,
    LayerTransfer,
    LayerMerge,
    LayerClear,
    LayerDelete,
    LayerApplyMask,
    EyeRow,
    ToolSelect,
    ToolLasso,
    ToolWand,
    ToolShape,
    ToolText,
    ToolMove,
    ToolZoom,
    ToolRotate,
    ToolHand,
    ToolPicker,
    SwapColors,
    Pressure,
    GPencil,
    GAirbrush,
    GBrush,
    GWater,
    GMarker,
    GEraser,
    GSelPen,
    GSelEraser,
    GBucket,
    GGradient,
    GBlur,
    GFx,
    GScatter,
    /// Preferences, recall and record underneath the tool settings.
    ToolOptions,
    ToolRecall,
    ToolRecord,
}

impl Icon {
    pub const ALL: [Icon; 54] = [
        Icon::App,
        Icon::Undo,
        Icon::Redo,
        Icon::Deselect,
        Icon::Invert,
        Icon::Eye,
        Icon::RotateCcw,
        Icon::RotateCw,
        Icon::Flip,
        Icon::Document,
        Icon::LockAlpha,
        Icon::LockPaint,
        Icon::LockMove,
        Icon::LockAll,
        Icon::PenLayer,
        Icon::LayerNew,
        Icon::LayerNewPen,
        Icon::LayerNewFolder,
        Icon::LayerRuler,
        Icon::LayerNewMask,
        Icon::LayerTransfer,
        Icon::LayerMerge,
        Icon::LayerClear,
        Icon::LayerDelete,
        Icon::LayerApplyMask,
        Icon::EyeRow,
        Icon::ToolSelect,
        Icon::ToolLasso,
        Icon::ToolWand,
        Icon::ToolShape,
        Icon::ToolText,
        Icon::ToolMove,
        Icon::ToolZoom,
        Icon::ToolRotate,
        Icon::ToolHand,
        Icon::ToolPicker,
        Icon::SwapColors,
        Icon::Pressure,
        Icon::GPencil,
        Icon::GAirbrush,
        Icon::GBrush,
        Icon::GWater,
        Icon::GMarker,
        Icon::GEraser,
        Icon::GSelPen,
        Icon::GSelEraser,
        Icon::GBucket,
        Icon::GGradient,
        Icon::GBlur,
        Icon::GFx,
        Icon::GScatter,
        Icon::ToolOptions,
        Icon::ToolRecall,
        Icon::ToolRecord,
    ];
}

struct Map {
    rows: &'static [&'static str],
    /// Colours for letters; `#`, `+`, `-` are white with falling alpha.
    palette: &'static [(char, u32)],
    mirror: bool,
}

const UNDO: &[&str] = &[
    "....######..",
    "...########.",
    "..###....###",
    "..##......##",
    "#####.....##",
    ".###......##",
    "..#.......##",
    "..........#+",
    "............",
    "............",
    ".###########",
];

const DESELECT: &[&str] = &[
    "##.##.##.##.##",
    "#............#",
    "..............",
    "#.....#......#",
    "#....###.....#",
    "....#####.....",
    "#...#####....#",
    "#....###.....#",
    "......#.......",
    "#............#",
    "#............#",
    "##.##.##.##.##",
];

const INVERT: &[&str] = &[
    "##.##.##.##.##.",
    "#.............#",
    "......#.#......",
    "#...#.....#...#",
    "#..............",
    "...#.......#..#",
    "#..............",
    "#..#.......#..#",
    "...............",
    "#...#.....#...#",
    "#.....#.#......",
    "...............",
    "##.##.##.##.##.",
];

const EYE: &[&str] = &[
    "....#..#..#....",
    ".....#.#.#.....",
    "...#########...",
    "..##.......##..",
    ".##...###...##.",
    "##...##.##...##",
    "##...#####...##",
    ".##...###...##.",
    "..##.......##..",
    "...#########...",
    ".....#.#.#.....",
    "....#..#..#....",
];

const ROTATE_CCW: &[&str] = &[
    ".....#####...",
    "....#######..",
    "...###...###.",
    "..###.....###",
    "#####......##",
    ".###.......##",
    "..#........##",
    "..........###",
    "....##...###.",
    "....#######..",
    ".....#####...",
];

const FLIP: &[&str] = &[
    "...#...........",
    "..##...........",
    ".##############",
    "###############",
    ".##############",
    "..##...........",
    "...#...........",
    "...........#...",
    "...........##..",
    "##############.",
    "###############",
    "##############.",
    "...........##..",
];

const DOCUMENT: &[&str] = &[
    "kkkkkkkkk.....",
    "kwwwwwwwkk....",
    "kwbbbbbbkwk...",
    "kwbbbbbbkwwk..",
    "kwbbbbbbkkkkk.",
    "kwbbbbbbbbbwk.",
    "kwbbbbbbbbbwk.",
    "kwbbbbbggbbwk.",
    "kwbbbbggggbwk.",
    "kwbbbggggggwk.",
    "kwggggggggggk.",
    "kwggggggggggk.",
    "kwddddddddddk.",
    "kwddddddddddk.",
    "kwwwwwwwwwwwk.",
    "kkkkkkkkkkkkk.",
];

const APP: &[&str] = &[
    "................",
    ".ffffffffffffff.",
    ".fllllllllllllf.",
    ".flllllkklllllf.",
    ".fllllkkkkllllf.",
    ".fllllkkkkllllf.",
    ".flllkkkkkklllf.",
    ".flllkkwkkkkllf.",
    ".fllkkwkkkkkklf.",
    ".fllkkwkkkkkklf.",
    ".fllkkkkkkkkklf.",
    ".flllkkkkkkkllf.",
    ".fllllkkkkklllf.",
    ".fllllllllllllf.",
    ".ffffffffffffff.",
    "................",
];

const LOCK_ALPHA: &[&str] = &[
    "mmmmmmmmmmx",
    "mwwwcccwwwx",
    "mwwwcccwwwx",
    "mwwwcccwwwx",
    "mcccwwwcccx",
    "mcccwwwcccx",
    "mcccwwwcccx",
    "mwwwcccwwwx",
    "mwwwcccwwwx",
    "mwwwcccwwwx",
    "xxxxxxxxxxx",
];

const LOCK_PAINT: &[&str] = &[
    "..........dd",
    ".........kdd",
    "........kwwd",
    ".......kwwk.",
    "......kwwk..",
    ".....kwwk...",
    "....kwwk....",
    "...kwwk.....",
    "..kwwk......",
    ".kwwk.......",
    ".mwk........",
    "mm..........",
];

const LOCK_MOVE: &[&str] = &[
    "......k......",
    ".....kkk.....",
    "....kkkkk....",
    "......k......",
    "..k...k...k..",
    ".kk...k...kk.",
    "kkkkkkkkkkkkk",
    ".kk...k...kk.",
    "..k...k...k..",
    "......k......",
    "....kkkkk....",
    ".....kkk.....",
    "......k......",
];

const LOCK_ALL: &[&str] = &[
    "...........",
    "...nnlnn...",
    "..nll.lln..",
    "..l.....l..",
    "..l.....l..",
    "ddddddddddd",
    "dllllllllld",
    "dnnnnbnnnnd",
    "dnnnnbnnnnd",
    "dnnnnbnnnnd",
    "dnnnnnnnnnd",
    "xxxxxxxxxxx",
];

const PEN_LAYER: &[&str] = &[
    "...........",
    "...........",
    ".........dd",
    "........kdd",
    ".......kwwd",
    "......kwwk.",
    ".....kwwk..",
    "....kwwk...",
    "...kwwk....",
    "..kwwk.....",
    ".kwwk......",
    ".kwk.......",
    "kk.........",
];

const LAYER_NEW: &[&str] = &[
    ".ggggggggg.....",
    ".gwwwwwwwgg....",
    ".gwwwwwwwgsg...",
    ".gwwwwwwwgssg..",
    ".gwwwwwwwggggg.",
    ".gwwwwwwwppppd.",
    ".gwwwwwwpppppd.",
    ".gwwwwwppppppd.",
    ".gwwwwpppppppd.",
    ".gwwwppppppppd.",
    ".gwwpppppppppd.",
    ".gwppppppppppd.",
    ".gpppppppppppd.",
    ".gpppppppppppd.",
    ".gpppppppppppd.",
    ".gpppppppppppd.",
    ".gdddddddddddd.",
];

const LAYER_NEW_PEN: &[&str] = &[
    ".ggggggggg.......",
    ".gwwwwwwwgg....k.",
    ".gwwwwwwwgsg..kdd",
    ".gwwwwwwwgssgkwkd",
    ".gwwwwwwwgggkwkdk",
    ".gwwwwwwwppkwkwk.",
    ".gwwwwwwppkwkwk..",
    ".gwwwwwppkwkwk...",
    ".gwwwwppkwkwkd...",
    ".gwwwppkwkwkpd...",
    ".gwwppkwkwkppd...",
    ".gwppkwkwkpppd...",
    ".gppkwkwkppppd...",
    ".gppmkwkpppppd...",
    ".gpmppkppppppd...",
    ".gpppppppppppd...",
    ".gdddddddddddd...",
];

const LAYER_NEW_FOLDER: &[&str] = &[
    ".ggggggggggggg.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gllmlllllllld.",
    ".gdddddddddddd.",
];

const LAYER_RULER: &[&str] = &[
    "...................",
    "............q......",
    "...........qwq.....",
    "..........qwssq....",
    ".........qwssqsq...",
    "........qwqsssslk..",
    ".......qwssssslk...",
    "......qwqsssslk....",
    ".....qwssqsslk.....",
    "....qwqsssslk......",
    "...qwssssslk.......",
    "..qwqsssslk........",
    ".qwssqsslk.........",
    "..qsssslk..........",
    "...qsslk....kkkkk..",
    "....qlk......kkk...",
    ".....k........k....",
    "...................",
    "...................",
];

const LAYER_NEW_MASK: &[&str] = &[
    "ggggggggg........",
    "gwwwwwwwgg.......",
    "gwwwwwwwglg......",
    "gwwwwwwwgggg.....",
    "gwkllllllwwd.....",
    "gwkklllllwwd.....",
    "gwkkkllllwwd.....",
    "gwkkkklllwwd.....",
    "gwkkkkkllwwdppp..",
    "gwkkkkkklwwdpkp..",
    "gwkkkkkkkwpppkppp",
    "gwwwwwwwwwpkkkkkp",
    "gppppppppppppkppp",
    "ddddddddd.ddpkp..",
    "............ppp..",
];

const LAYER_TRANSFER: &[&str] = &[
    "...ddddddddddd.",
    "..dwwwqwwwwwd..",
    ".dwwwqkqwwwd...",
    "dwpppppkppd....",
    "dddddddddd.....",
    ".........k.....",
    ".........k.....",
    ".........k.....",
    ".......kkkkk...",
    "........kkk....",
    ".........k.....",
    "...............",
    "....ddddddddddd",
    "...dwwwqwwwwwd.",
    "..dwwwqkqwwwd..",
    ".dwpppppkppd...",
    ".dddddddddd....",
];

const LAYER_MERGE: &[&str] = &[
    ".................",
    "...kk.......kk...",
    "...kk.......kk...",
    "....kk.....kk....",
    ".....kk...kk.....",
    "......kk.kk......",
    ".......kkk.......",
    "........k........",
    "......kkkkk......",
    ".......kkk.......",
    "....ddd.k.ddd.ddd",
    "...dwwwpppppppd..",
    "..dwwppppppppd...",
    ".dppppppppppd....",
    ".dddddddd.ddd....",
];

const LAYER_CLEAR: &[&str] = &[
    "ggggggggg.......",
    "gwwwwwwwgg......",
    "gwwwwwwwgsg.....",
    "gwwwwwwwgssg....",
    "gwwwwwwwggggg...",
    "gwwwwwwpppppd...",
    "gwwwwwpppppkd...",
    "gwwwwpppppkpd...",
    "gwwwpppppkpsd...",
    "gwwpppppkpsps.k.",
    "gwpppppkpnpsdk..",
    "gpppppkpnpnpk...",
    "gppppkpnpnpkd...",
    "gpppppnpnpkpd...",
    "gppppppnpkppd...",
    "gpppppppkpppd...",
    "gdddddddddddd...",
];

const LAYER_DELETE: &[&str] = &[
    ".....ddddd.....",
    ".....d...d.....",
    "ddddddddddddddd",
    "dnnnnnnnnnnnnnd",
    "ddddddddddddddd",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..dsnssnssnsd..",
    "..ddddddddddd..",
];

const LAYER_APPLY_MASK: &[&str] = &[
    "...................",
    ".ggggggggg.........",
    ".gwwwwwwwgg........",
    ".gwwwwwwwglg.......",
    ".gwwwwwwwgggg......",
    ".gwkllllllwwd......",
    ".gwkklllllwwd......",
    ".gwkkkllllwwd......",
    ".gwkkkklllwwd....pp",
    ".gwkkkkkllwwd...pkk",
    ".gwkkkkkklwwd..pkkp",
    ".gwkkkkkkkppd.pkkp.",
    ".gwwwwwwwwkkppkkp..",
    ".gpppppppppkkkkp...",
    ".ddddddddd.pkkp....",
    "............pp.....",
    "...................",
];

const EYE_ROW: &[&str] = &[
    "....k..k..k....",
    ".....k.k.k.....",
    "...kkkkkkkkk...",
    "..kk.......kk..",
    ".kk...kkk...kk.",
    "kk...kk.kk...kk",
    "kk...kkkkk...kk",
    ".kk...kkk...kk.",
    "..kk.......kk..",
    "...kkkkkkkkk...",
];

const TOOL_SELECT: &[&str] = &[
    ".................",
    ".................",
    ".kkkkk.....kkkkk.",
    ".kwww.......wwwk.",
    ".kw...........wk.",
    ".k.............k.",
    "........q........",
    "........q........",
    "......qqwqq......",
    "........q........",
    "........q........",
    ".k.............k.",
    ".kw...........wk.",
    ".kwww.......wwwk.",
    ".kkkkk.....kkkkk.",
    ".................",
    ".................",
];

const TOOL_LASSO: &[&str] = &[
    "....kk.kk.k.....",
    "...kk.....k.k...",
    "..k.........k...",
    ".k...........kk.",
    "k...............",
    "k.............k.",
    ".k...........kk.",
    ".k..........kk..",
    "..kk.......kk...",
    "....kk.kk.k.....",
    ".....k..........",
    "....k...........",
    "....k...........",
    ".....kk.........",
];

const TOOL_WAND: &[&str] = &[
    "................",
    "..........l.l.l.",
    "............m...",
    "..........lmwml.",
    "............m...",
    "............l.l.",
    "..........bb....",
    ".........bb.....",
    "........bb......",
    ".......bb.......",
    "......bb........",
    ".....bb.........",
    "....bb..........",
    "...bb...........",
    "..bb............",
    ".bb.............",
];

const TOOL_SHAPE: &[&str] = &[
    "......xxx......",
    "......xwx......",
    "......xxx......",
    "....qqwwwq.....",
    "...qwwwwwwqq...",
    "xxxwwwwwwwwwxxx",
    "xwxwwwwwwwwwxwx",
    "xxxwwwwwwwwsxxx",
    "..qwwwwwwwssq..",
    "..qwwwwwssssq..",
    "..qwwwssssssq..",
    "..xxxsssssxxx..",
    "..xwxqqqqqxwx..",
    "..xxx.....xxx..",
    "...............",
];

const TOOL_TEXT: &[&str] = &[
    "...............",
    "...............",
    "...kk..........",
    "..qkkq.........",
    "..k..k.........",
    "..k..k....qkkq.",
    ".qk..kq......kk",
    ".kk..kk......qk",
    ".kkkkkk...qkkkk",
    ".kk..kk..qk..qk",
    ".k....k..kk..qk",
    "qk....kq.kk..kk",
    "kk....kk..kkk.k",
    "...............",
];

const TOOL_MOVE: &[&str] = &[
    "........b........",
    ".......bbb.......",
    "......bbbbb......",
    ".....bbbbbbb.....",
    "........b........",
    "...b....b....b...",
    "..bb....b....bb..",
    ".bbb....b....bbb.",
    "bbbbbbbbbbbbbbbbb",
    ".bbb....b....bbb.",
    "..bb....b....bb..",
    "...b....b....b...",
    "........b........",
    ".....bbbbbbb.....",
    "......bbbbb......",
    ".......bbb.......",
    "........b........",
];

const TOOL_ZOOM: &[&str] = &[
    ".....xx........",
    "...xxxxxx......",
    "..xssssssx.....",
    ".xssssssssx....",
    ".xssssssssx....",
    "xxssssssssxx...",
    "xxssssssssxx...",
    ".xssssssssx....",
    ".xssssssssx....",
    "..xssssssbb....",
    "...xxxxxxbbb...",
    ".....xx...bbb..",
    "...........bbb.",
    "............bbb",
    ".............b.",
];

const TOOL_ROTATE: &[&str] = &[
    "......kbbbb....",
    ".....kbb.bbbb..",
    "...........bbb.",
    ".....kk.....bb.",
    "..kkkwb.....bb.",
    "kkwwwwsb....bb.",
    "kwwwwwsb..bbbbb",
    ".kwwwwsb...bbb.",
    ".kwwwwwsb...b..",
    "..kwwwwsb......",
    "..kwwwwwsb.....",
    "..kwwwwsbb.....",
    "...ksbbb.......",
    "...bb..........",
];

const TOOL_HAND: &[&str] = &[
    "......kk.......",
    "...kk.kwk......",
    "..kwwkkwk.kk...",
    "..kwwkkwkkwwk..",
    "..kwwkkwkkwwk..",
    "..kwwkkwkkwwk..",
    "..kwwkkwkkwwkkk",
    "..kwwwwwwwwwkwk",
    "kk.kwwwwwwwwwwk",
    "kwkkwwwwwwwwwwk",
    "kwwkwwwwwwwwwwk",
    ".kwwwwwwwwwwwk.",
    "..kwwwwwwwwwwk.",
    "...kwwwwwwwwk..",
    "....kwwwwwwk...",
    ".....kwwwwk....",
    ".....kkkkkk....",
];

const TOOL_PICKER: &[&str] = &[
    "...........bbb.",
    "..........bbbbb",
    ".........bbbbbb",
    ".........bbbbbb",
    "..........bbbbb",
    ".........gwbbb.",
    "........gwg....",
    ".......gwg.....",
    "......gwg......",
    ".....gwg.......",
    "....gwg........",
    "...gwg.........",
    "..gwg..........",
    ".gwg...........",
    "g.g............",
];

const SWAP_COLORS: &[&str] = &[
    ".............",
    "kkkkk..kkkk..",
    "kqqqk.....k..",
    "kqqqk.....k..",
    "kqqqk...k.k.k",
    "kkkkk....kkk.",
    "..........k..",
    "..k.....qqqqq",
    ".kkk....qwwwq",
    "k.k.k...qwwwq",
    "..k.....qwwwq",
    "..kkkk..qqqqq",
    ".............",
];

const PRESSURE: &[&str] = &[
    ".........dd",
    "........kdd",
    ".......kwwd",
    "......kwwk.",
    ".....kwwk..",
    "....kwwk...",
    "...kwwk....",
    "..kwwk.....",
    ".kwwk..bbbb",
    ".mwk....bb.",
    "mm......b..",
];

const G_PENCIL: &[&str] = &[
    "............dd",
    "...........kdd",
    "..........kwwd",
    ".........kwwk.",
    "........kwwk..",
    ".......kwwk...",
    "......kwwk....",
    ".....kwwk.....",
    "....kwwk......",
    "...kwwk.......",
    "..kwwk........",
    ".kwwk.........",
    ".mwk..........",
    "mm............",
];

const G_AIRBRUSH: &[&str] = &[
    "..............dd",
    ".............kdd",
    "............klld",
    "...........kllk.",
    "..........kllk..",
    ".........kllk...",
    "........kllk....",
    ".......kllk.....",
    "......kllk......",
    "...k.kllk.......",
    ".k...glk........",
    "..k.gg..........",
    "....k...........",
    ".k..............",
    "...k............",
    "k...............",
];

const G_BRUSH: &[&str] = &[
    "................",
    ".............dd.",
    "............bdd.",
    "...........bkkd.",
    "..........bkkb..",
    ".........bkkb...",
    "........bkkb....",
    ".......bkkb.....",
    "......bkkb......",
    ".....bkkb.......",
    "....bkkb........",
    "...bkkb.........",
    "..bkkb..........",
    "..bkb...........",
    ".bb.............",
    "................",
];

const G_WATER: &[&str] = &[
    ".............kk.",
    "............kswk",
    "...........kwwk.",
    "..........kwwk..",
    ".........kwwk...",
    "........kwwk....",
    ".......ksck.....",
    "......kclb......",
    "....bkckb.......",
    "...bkdkb........",
    "...bkkb.........",
    "..bkb...........",
    ".bb.....cmmmml..",
    ".....cmmmmmmmml.",
    "..lmmmmmmmmmc...",
    "...cmmmmc.......",
];

const G_MARKER: &[&str] = &[
    "................",
    ".............kk.",
    "............kkk.",
    "...........kwwk.",
    "..........kwwk..",
    ".........kwwk...",
    "........kwwk....",
    ".......kwwk.....",
    "......kwwk......",
    ".....kwwk.......",
    "....kwwk........",
    "...kwwk.........",
    "..kwwk..........",
    ".kwwk...........",
    ".kwk............",
    "kk..............",
];

const G_ERASER: &[&str] = &[
    "................",
    "..........kk....",
    ".........knnk...",
    "........knnnnk..",
    ".......knnnnnnk.",
    "......knnnnnnnnk",
    ".....knnnnnnnnk.",
    "....kwwnnnnnnk..",
    "...kwwwwnnnnk...",
    "..kwwwwwwnnk....",
    ".kwwwwwwwwk.....",
    "kwwwwwwwwk......",
    ".kwwwwwwk.......",
    "..kwwwwk........",
    "...kwwk.........",
    "....kk..........",
];

const G_SEL_PEN: &[&str] = &[
    "................",
    ".bb....uuu......",
    ".b..uu.....uu...",
    ".bb........dd...",
    "..........kdd...",
    "..u......kwwd.u.",
    "........kwwk....",
    ".......kwwk.....",
    ".u....kwwk.....u",
    ".u...kwwk......u",
    ".u..kwwk.......u",
    "....mwk.........",
    "..umm.........u.",
    "...u.........u..",
    "................",
    "......u...u.....",
];

const G_SEL_ERASER: &[&str] = &[
    "................",
    ".bb....uuu......",
    ".b..uu.....uu...",
    ".bb......k.n....",
    "........k.n.n...",
    "..u....k.n.n..u.",
    "......k.w.n.n...",
    ".....k.w.w.n....",
    ".u..k.w.w.w.n..u",
    ".u.k.w.w.w.w...u",
    ".u..w.w.w.w.k..u",
    ".....w.w.w.k....",
    "..u...w.w.k...u.",
    "...u.........u..",
    "................",
    "......u...u.....",
];

const G_BUCKET: &[&str] = &[
    "................",
    "........k.......",
    ".......ksk......",
    "......kssskk....",
    ".....kssssssk...",
    "....ksssssswwk..",
    "...ksssssswwwwk.",
    "....ksssswwwwwwk",
    ".....ksswwwwwwk.",
    "......kwwwwwwk..",
    ".......kkwwwk...",
    ".........kwk....",
    "...b......k.....",
    "bbbbbbb.........",
    "bbbbbbb.........",
    "...b............",
];

const G_GRADIENT: &[&str] = &[
    ".......ggg.......",
    "......gppsg......",
    "....ggppsslgg....",
    "...gpppsllmmtq...",
    ".ggppssllmttgdqk.",
    "gpppsslmmtggddxkk",
    ".ggsllmttggdxxkk.",
    "...gmmttgddxxk...",
    "....gqggddxkk....",
    "......qdxxk......",
    ".......kkk.......",
];

const G_BLUR: &[&str] = &[
    "................",
    "................",
    "........llllll..",
    ".......llmmmmll.",
    "......llmttttmll",
    "......lmtgqqgtml",
    "......lmtqqqqtml",
    "..kkk.lmtqqqqtml",
    ".kkkkklmtgqqgtml",
    ".kkkkkllmttttmll",
    ".kkkkk.llmmmmll.",
    "..kkk...llllll..",
    "................",
    "................",
    "................",
    "................",
];

const G_FX: &[&str] = &[
    "..............dd",
    ".............kdd",
    "............kwwd",
    "...........kwwk.",
    "..........kwwk..",
    ".........kwwk...",
    "........kwwk....",
    ".......kwwk.....",
    "......kwwk......",
    ".....kwwk.......",
    ".....mwk........",
    "..g.mm..........",
    ".gwg............",
    "..g.............",
    ".....g..........",
    "g...............",
];

const G_SCATTER: &[&str] = &[
    "................",
    "..........b.....",
    "...b.....bbb....",
    "..bbb.....b.....",
    "...b............",
    "................",
    "......b.........",
    ".....bbb........",
    "....bbbbb....b..",
    ".....bbb....bbb.",
    "......b......b..",
    "..........b.....",
    "...b.....bbb....",
    "..bbb...bbbbb...",
    "...b.....bbb....",
    "..........b.....",
];

/// Greys of the layer-panel icons.
const GRAYS: &[(char, u32)] = &[
    ('k', 0x404040),
    ('d', 0x6f6f6f),
    ('g', 0x808080),
    ('m', 0xa6a6a6),
    ('n', 0xa8a8a8),
    ('l', 0xd0d0d0),
    ('c', 0xcccccc),
    ('s', 0xe6e6e6),
    ('w', 0xffffff),
    ('x', 0x525252),
    ('e', 0x4b4b4b),
    ('f', 0x7e7e7e),
    ('b', 0x000000),
    ('p', 0xf0f0f0),
    ('t', 0x949494),
    ('u', 0x8080ff),
    ('q', 0x606060),
];

const TOOL_RECALL: &[&str] = &[
    "............",
    "#####.......",
    "#...#.......",
    "#####....#..",
    "#####...##..",
    "#####..#####",
    "#####...##..",
    "#####....#..",
    "##.##.......",
    "#...#.......",
    "............",
];

const TOOL_RECORD: &[&str] = &[
    "..............",
    ".#####........",
    ".#...#........",
    ".#####....#...",
    ".#####....#...",
    ".#####..#####.",
    ".#####....#...",
    ".#####....#...",
    ".##.##........",
    ".#...#........",
    "..............",
    "..............",
];

fn map(icon: Icon) -> Map {
    const NONE: &[(char, u32)] = &[];
    let mono = |rows| Map {
        rows,
        palette: NONE,
        mirror: false,
    };
    let gray = |rows| Map {
        rows,
        palette: GRAYS,
        mirror: false,
    };
    match icon {
        Icon::LockAlpha => gray(LOCK_ALPHA),
        Icon::LockPaint => gray(LOCK_PAINT),
        Icon::LockMove => gray(LOCK_MOVE),
        Icon::LockAll => gray(LOCK_ALL),
        Icon::PenLayer => gray(PEN_LAYER),
        Icon::LayerNew => gray(LAYER_NEW),
        Icon::LayerNewPen => gray(LAYER_NEW_PEN),
        Icon::LayerNewFolder => gray(LAYER_NEW_FOLDER),
        Icon::LayerRuler => gray(LAYER_RULER),
        Icon::LayerNewMask => gray(LAYER_NEW_MASK),
        Icon::LayerTransfer => gray(LAYER_TRANSFER),
        Icon::LayerMerge => gray(LAYER_MERGE),
        Icon::LayerClear => gray(LAYER_CLEAR),
        Icon::LayerDelete => gray(LAYER_DELETE),
        Icon::LayerApplyMask => gray(LAYER_APPLY_MASK),
        Icon::EyeRow => gray(EYE_ROW),
        Icon::ToolSelect => gray(TOOL_SELECT),
        Icon::ToolLasso => gray(TOOL_LASSO),
        Icon::ToolWand => gray(TOOL_WAND),
        Icon::ToolShape => gray(TOOL_SHAPE),
        Icon::ToolText => gray(TOOL_TEXT),
        Icon::ToolMove => gray(TOOL_MOVE),
        Icon::ToolZoom => gray(TOOL_ZOOM),
        Icon::ToolRotate => gray(TOOL_ROTATE),
        Icon::ToolHand => gray(TOOL_HAND),
        Icon::ToolPicker => gray(TOOL_PICKER),
        Icon::SwapColors => gray(SWAP_COLORS),
        Icon::Pressure => gray(PRESSURE),
        Icon::GPencil => gray(G_PENCIL),
        Icon::GAirbrush => gray(G_AIRBRUSH),
        Icon::GBrush => gray(G_BRUSH),
        Icon::GWater => gray(G_WATER),
        Icon::GMarker => gray(G_MARKER),
        Icon::GEraser => gray(G_ERASER),
        Icon::GSelPen => gray(G_SEL_PEN),
        Icon::GSelEraser => gray(G_SEL_ERASER),
        Icon::GBucket => gray(G_BUCKET),
        Icon::GGradient => gray(G_GRADIENT),
        Icon::GBlur => gray(G_BLUR),
        Icon::GFx => gray(G_FX),
        Icon::GScatter => gray(G_SCATTER),
        // Original 13 x 11 window with two adjustment sliders.
        Icon::ToolOptions => mono(&[
            ".###########.",
            ".###########.",
            ".#.........#.",
            ".#..##.....#.",
            ".#.######..#.",
            ".#..##.....#.",
            ".#.....##..#.",
            ".#.######..#.",
            ".#.....##..#.",
            ".#.........#.",
            ".###########.",
        ]),
        Icon::ToolRecall => mono(TOOL_RECALL),
        Icon::ToolRecord => mono(TOOL_RECORD),
        Icon::App => Map {
            rows: APP,
            palette: &[
                ('f', 0x707884),
                ('l', 0xf4f0e6),
                ('k', 0x202020),
                ('w', 0x9a9a9a),
            ],
            mirror: false,
        },
        Icon::Undo => mono(UNDO),
        Icon::Redo => Map {
            mirror: true,
            ..mono(UNDO)
        },
        Icon::Deselect => mono(DESELECT),
        Icon::Invert => mono(INVERT),
        Icon::Eye => mono(EYE),
        Icon::RotateCcw => mono(ROTATE_CCW),
        Icon::RotateCw => Map {
            mirror: true,
            ..mono(ROTATE_CCW)
        },
        Icon::Flip => mono(FLIP),
        Icon::Document => Map {
            rows: DOCUMENT,
            palette: &[
                ('k', 0x404858),
                ('w', 0xffffff),
                ('b', 0x7ab4ee),
                ('g', 0xa8d048),
                ('d', 0xa07040),
            ],
            mirror: false,
        },
    }
}

fn pixel(m: &Map, c: char) -> Color32 {
    match c {
        '#' => Color32::WHITE,
        '+' => Color32::from_white_alpha(170),
        '-' => Color32::from_white_alpha(85),
        _ => m
            .palette
            .iter()
            .find(|(k, _)| *k == c)
            .map(|(_, v)| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, *v as u8))
            .unwrap_or(Color32::TRANSPARENT),
    }
}

/// The icon atlas: one texture, a UV rect per icon.
pub struct Icons {
    tex: TextureHandle,
    places: Vec<(Icon, Rect, [usize; 2])>,
    /// Whole-pixel enlargement (1 or 2) for large interface scales.
    pub zoom: f32,
}

impl Icons {
    pub fn new(ctx: &Context) -> Icons {
        let maps: Vec<(Icon, Map)> = Icon::ALL.iter().map(|&i| (i, map(i))).collect();
        let w: usize = maps
            .iter()
            .map(|(_, m)| m.rows[0].chars().count() + 1)
            .sum();
        let h: usize = maps.iter().map(|(_, m)| m.rows.len()).max().unwrap_or(1);
        let mut img = ColorImage::filled([w, h], Color32::TRANSPARENT);
        let mut x0 = 0;
        let mut places = Vec::new();
        for (icon, m) in &maps {
            let iw = m.rows[0].chars().count();
            for (y, row) in m.rows.iter().enumerate() {
                for (x, c) in row.chars().enumerate() {
                    let x = if m.mirror { iw - 1 - x } else { x };
                    img[(x0 + x, y)] = pixel(m, c);
                }
            }
            let uv = Rect::from_min_max(
                pos2(x0 as f32 / w as f32, 0.0),
                pos2((x0 + iw) as f32 / w as f32, m.rows.len() as f32 / h as f32),
            );
            places.push((*icon, uv, [iw, m.rows.len()]));
            x0 += iw + 1;
        }
        let tex = ctx.load_texture("sumi-icons", img, TextureOptions::NEAREST);
        Icons {
            tex,
            places,
            zoom: 1.0,
        }
    }

    pub fn size(&self, icon: Icon) -> egui::Vec2 {
        self.places
            .iter()
            .find(|(i, ..)| *i == icon)
            .map_or(egui::Vec2::ZERO, |(_, _, s)| {
                vec2(s[0] as f32, s[1] as f32) * self.zoom
            })
    }

    /// Draw `icon` with its top-left at `at` (whole pixels), tinted.
    pub fn draw(&self, p: &Painter, icon: Icon, at: Pos2, tint: Color32) {
        if let Some((_, uv, s)) = self.places.iter().find(|(i, ..)| *i == icon) {
            let rect = Rect::from_min_size(at.round(), vec2(s[0] as f32, s[1] as f32) * self.zoom);
            p.image(self.tex.id(), rect, *uv, tint);
        }
    }

    /// Draw `icon` centred in `rect`.
    pub fn draw_in(&self, p: &Painter, icon: Icon, rect: Rect, tint: Color32) {
        let s = self.size(icon);
        let at = rect.center() - s / 2.0;
        self.draw(p, icon, pos2(at.x.floor(), at.y.floor()), tint);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_are_rectangular_and_use_known_pixels() {
        for icon in Icon::ALL {
            let m = map(icon);
            let w = m.rows[0].chars().count();
            for row in m.rows {
                assert_eq!(row.chars().count(), w, "{icon:?}: {row}");
                for c in row.chars() {
                    assert!(
                        ".#+-".contains(c) || m.palette.iter().any(|(k, _)| *k == c),
                        "{icon:?}: unknown pixel {c}"
                    );
                }
            }
        }
    }
}
