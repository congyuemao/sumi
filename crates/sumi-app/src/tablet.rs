//! Ordered tablet samples for the main window: WinTab on Windows, XInput 2
//! on Linux.

#[cfg(windows)]
mod wintab;
#[cfg(target_os = "linux")]
mod xinput;

/// dwExtraInfo on mouse events promoted by sumi's own Ver.1 WinTab worker.
#[cfg(windows)]
pub(crate) const LEGACY_MOUSE_TAG: usize = 0x5355_4d57;

use crate::i18n::{tr, trf};
use crate::ui::config::TabletApi;
use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PenPhase {
    Hover,
    Down,
    Move,
    Up,
    Leave,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PenPacket {
    /// Position in physical client pixels of the main HWND.
    pub pos: egui::Pos2,
    pub pressure: f32,
    /// Clockwise degrees from the screen's positive X axis.
    pub tip_angle: Option<f32>,
    pub phase: PenPhase,
    pub eraser: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Packet {
    pub status: u32,
    pub cursor: u32,
    pub buttons: u32,
    pub pressure: u32,
    pub client_pos: Option<egui::Pos2>,
    pub tip_angle: Option<f32>,
}

const TPS_PROXIMITY: u32 = 0x0001;
const TPS_QUEUE_ERR: u32 = 0x0002;
const TPS_INVERT: u32 = 0x0010;

#[derive(Clone, Copy, Debug)]
pub(crate) struct PressureRange {
    min: i32,
    max: i32,
}

impl PressureRange {
    #[cfg(any(windows, test))]
    fn new(min: i32, max: i32) -> Result<Self, TabletError> {
        if min < 0 || max <= min {
            return Err(TabletError::PressureRange { min, max });
        }
        Ok(Self { min, max })
    }

    fn scale(self, value: u32) -> f32 {
        ((f64::from(value) - f64::from(self.min)) / f64::from(self.max - self.min)).clamp(0.0, 1.0)
            as f32
    }
}

#[derive(Clone, Copy, Debug)]
struct Sample {
    pressure: f32,
    eraser: bool,
    cursor: u32,
}

impl Sample {
    fn from_packet(packet: Packet, range: PressureRange) -> Option<Self> {
        let pressure = range.scale(packet.pressure);
        if packet.status & TPS_PROXIMITY != 0 || (pressure == 0.0 && packet.buttons == 0) {
            return None;
        }
        Some(Self {
            pressure,
            // Cursor numbers are driver-defined, not universal tip/eraser IDs.
            // TPS_INVERT reports the end; keep its cursor identity with it.
            eraser: packet.status & TPS_INVERT != 0,
            cursor: packet.cursor,
        })
    }
}

/// The fallback can remain visible across a language change. Keep the
/// driver information and resolve the interface text when it is displayed.
#[derive(Clone, Debug)]
pub(crate) enum TabletError {
    Message(fn() -> &'static str),
    System(String),
    #[cfg_attr(not(windows), allow(dead_code, reason = "only WinTab reports one"))]
    PressureRange {
        min: i32,
        max: i32,
    },
    #[cfg(windows)]
    Library(String),
    #[cfg(windows)]
    MissingSymbol(String),
    #[cfg(windows)]
    WindowHandle(String),
}

impl std::fmt::Display for TabletError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Message(text) => f.write_str(text()),
            Self::System(error) => f.write_str(error),
            Self::PressureRange { min, max } => f.write_str(&trf(
                "WTInfoW 返回无效笔压范围 {min}..{max}",
                &[("min", min), ("max", max)],
            )),
            #[cfg(windows)]
            Self::Library(error) => {
                f.write_str(&trf("无法加载 wintab32.dll：{error}", &[("error", error)]))
            }
            #[cfg(windows)]
            Self::MissingSymbol(symbol) => {
                f.write_str(&trf("wintab32.dll 缺少 {symbol}", &[("symbol", symbol)]))
            }
            #[cfg(windows)]
            Self::WindowHandle(error) => {
                f.write_str(&trf("无法取得主窗口 HWND：{error}", &[("error", error)]))
            }
        }
    }
}

pub(crate) trait PacketSource {
    fn range(&self) -> PressureRange;
    fn packets(&mut self) -> Result<Vec<Packet>, TabletError>;
    fn enable(&mut self, enabled: bool) -> Result<(), TabletError>;
    /// Whether there is a tablet to read from.
    fn connected(&self) -> bool {
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Coordinates {
    pub relative: bool,
    pub speed: u16,
    pub min_pressure: f32,
}

impl Default for Coordinates {
    fn default() -> Self {
        Self {
            relative: false,
            speed: 100,
            min_pressure: 0.0,
        }
    }
}

#[derive(Default)]
pub(crate) struct Tablet {
    requested: Option<TabletApi>,
    source: Option<Box<dyn PacketSource>>,
    /// The source gives pressures only and the mouse events give positions:
    /// true for XInput 2 and the pressure-only fixture, false for a located
    /// fixture. WinTab always has positions.
    without_positions: Option<bool>,
    /// Linux: the source is the X server's, there is no choice of API.
    xinput: bool,
    enabled: bool,
    current: Option<Sample>,
    sample: Option<Sample>,
    /// Pressures of the contact packets of the last poll, in order, so the
    /// frame's pointer moves can each get their own (not one per frame).
    contacts: Vec<f32>,
    frames: Vec<PenPacket>,
    coordinates: Coordinates,
    touching: bool,
    /// The last poll returned packets: the pen is near the tablet.
    near: bool,
    fallback: Option<TabletError>,
}

impl Tablet {
    pub fn configure(&mut self, relative: bool, speed: u16, min_pressure: f32) {
        let coordinates = Coordinates {
            relative,
            speed: speed.clamp(20, 200),
            min_pressure: min_pressure.clamp(0.0, 0.5),
        };
        if self.coordinates != coordinates {
            self.coordinates = coordinates;
            if self.requested == Some(TabletApi::WinTabVer1) {
                self.requested = None;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn configured_coordinates(&self) -> Coordinates {
        self.coordinates
    }

    /// Poll as in a focused window; the phases of the packets it gave.
    #[cfg(all(test, windows))]
    pub(crate) fn polled_phases(&mut self) -> Vec<PenPhase> {
        self.poll(true);
        self.frames.iter().map(|p| p.phase).collect()
    }

    pub fn frame_packets(&self) -> &[PenPacket] {
        &self.frames
    }

    pub fn active(&self) -> bool {
        self.source.is_some()
    }

    /// Older synthetic events supply egui positions alongside WinTab pressure.
    pub fn pressure_only(&self) -> bool {
        self.active() && self.without_positions == Some(true)
    }

    pub fn force(&self) -> Option<f32> {
        self.sample.map(|s| s.pressure)
    }

    /// Contact pressures of this frame, oldest first.
    pub fn frame_pressures(&self) -> &[f32] {
        &self.contacts
    }

    /// Worth polling every few milliseconds: the pen is near or touching.
    /// A pen coming back moves the cursor, which wakes the UI anyway.
    pub fn near(&self) -> bool {
        self.active() && (self.near || self.sample.is_some())
    }

    pub fn eraser(&self) -> bool {
        self.sample.is_some_and(|s| s.eraser)
    }

    pub fn status(&self) -> String {
        if self.xinput {
            return if self.source.as_ref().is_some_and(|s| s.connected()) {
                tr("数位板：XInput 2").into()
            } else {
                tr("数位板：未检测到笔压").into()
            };
        }
        if let Some(reason) = &self.fallback {
            trf(
                "数位板：Windows Ink（WinTab 回退：{reason}）",
                &[("reason", &reason)],
            )
        } else if self.active() && self.requested == Some(TabletApi::WinTabVer1) {
            tr("数位板：WinTab Ver.1（独立输入窗口）").into()
        } else if self.active() {
            tr("数位板：WinTab（主窗口）").into()
        } else {
            tr("数位板：Windows Ink").into()
        }
    }

    pub fn reset_sample(&mut self) {
        self.current = None;
        self.sample = None;
        self.contacts.clear();
        self.frames.clear();
        self.touching = false;
        self.near = false;
    }

    fn fail(&mut self, reason: TabletError) {
        self.source = None;
        self.enabled = false;
        self.reset_sample();
        if self.xinput {
            eprintln!("sumi: XInput 2: {reason}; no pen pressure");
        } else {
            eprintln!("sumi: WinTab: {reason}; falling back to Windows Ink");
        }
        self.fallback = Some(reason);
    }

    fn select(
        &mut self,
        requested: TabletApi,
        open: impl FnOnce() -> Result<Box<dyn PacketSource>, TabletError>,
    ) -> bool {
        if self.requested == Some(requested) {
            return false;
        }
        // Close before reopening so the old context cannot consume packets.
        self.source = None;
        self.enabled = false;
        self.reset_sample();
        self.fallback = None;
        self.requested = Some(requested);
        self.without_positions = None;
        if requested != TabletApi::WindowsInk {
            match open() {
                Ok(source) => self.source = Some(source),
                Err(reason) => self.fail(reason),
            }
        }
        true
    }

    pub fn update(&mut self, frame: &eframe::Frame, requested: TabletApi, focused: bool) -> bool {
        crate::ui::pen::begin_frame();
        let was_active = self.active();
        // The self-test feeds packets of its own.
        #[cfg(target_os = "linux")]
        if std::env::var_os("SUMI_SELFTEST").is_none() {
            // Opened once, at the first frame; the setting only concerns
            // Windows, and one copied from there must not switch this off.
            if self.requested.is_none() {
                self.xinput = true;
                self.select(TabletApi::WinTab, xinput::open);
                self.without_positions = Some(true);
            }
            self.poll(focused);
            return was_active != self.active();
        }
        #[cfg(windows)]
        let coordinates = self.coordinates;
        let changed = self.select(requested, || {
            #[cfg(windows)]
            {
                wintab::open(frame, requested, coordinates)
            }
            #[cfg(not(windows))]
            {
                let _ = frame;
                Err(TabletError::Message(|| tr("此平台不支持 WinTab")))
            }
        });
        self.poll(focused);
        changed || was_active != self.active()
    }

    fn poll(&mut self, focused: bool) {
        let Some(source) = &mut self.source else {
            return;
        };
        if self.enabled != focused {
            if let Err(reason) = source.enable(focused) {
                self.fail(reason);
                return;
            }
            self.enabled = focused;
        }
        if !focused {
            self.reset_sample();
            return;
        }
        let range = source.range();
        let packets = match source.packets() {
            Ok(packets) => packets,
            Err(reason) => {
                self.fail(reason);
                return;
            }
        };
        self.sample = self.current;
        self.near = !packets.is_empty();
        self.contacts.clear();
        self.frames.clear();
        let threshold = if self.requested == Some(TabletApi::WinTabVer1) {
            self.coordinates.min_pressure
        } else {
            0.0
        };
        for packet in packets {
            let pressure = range.scale(packet.pressure);
            let leaving = packet.status & TPS_PROXIMITY != 0;
            if packet.status & TPS_QUEUE_ERR != 0 {
                // A release (or hover ending a tapered stroke) may have been lost.
                // Leave ends the old gesture without advancing it to the new position.
                if !leaving && let Some(pos) = packet.client_pos {
                    self.frames.push(PenPacket {
                        pos,
                        pressure: 0.0,
                        tip_angle: None,
                        phase: PenPhase::Leave,
                        eraser: self.current.is_some_and(|s| s.eraser),
                    });
                }
                self.touching = false;
                self.sample = None;
            }
            let touching = !leaving && pressure > threshold;
            if let Some(pos) = packet.client_pos {
                let phase = if leaving {
                    PenPhase::Leave
                } else {
                    match (self.touching, touching) {
                        (false, false) => PenPhase::Hover,
                        (false, true) => PenPhase::Down,
                        (true, true) => PenPhase::Move,
                        (true, false) => PenPhase::Up,
                    }
                };
                self.frames.push(PenPacket {
                    pos,
                    pressure: if touching { pressure } else { 0.0 },
                    tip_angle: packet.tip_angle,
                    phase,
                    eraser: packet.status & TPS_INVERT != 0,
                });
            }
            self.touching = touching;
            self.current = Sample::from_packet(packet, range);
            if let Some(sample) = self.current {
                self.contacts.push(sample.pressure);
                self.sample = Some(sample);
            } else if packet.status & TPS_PROXIMITY != 0
                || self.sample.is_some_and(|s| s.cursor != packet.cursor)
            {
                self.sample = None;
            }
            // Retain the last contact for a down/up pair delivered in one
            // frame. The next frame sees hover, not that contact's pressure.
        }
    }
}

/// Also used by the executable self-test: no tablet or DLL is required.
pub(crate) struct FakeSource {
    pub packets: Vec<Packet>,
}

impl PacketSource for FakeSource {
    fn range(&self) -> PressureRange {
        PressureRange {
            min: 100,
            max: 1100,
        }
    }
    fn packets(&mut self) -> Result<Vec<Packet>, TabletError> {
        Ok(std::mem::take(&mut self.packets))
    }
    fn enable(&mut self, _enabled: bool) -> Result<(), TabletError> {
        Ok(())
    }
}

impl Tablet {
    pub(crate) fn fake(&mut self, packets: Vec<Packet>) {
        let pressure_only = packets.iter().all(|p| p.client_pos.is_none());
        if !pressure_only && self.without_positions == Some(false) && self.active() {
            self.source = Some(Box::new(FakeSource { packets }));
            return;
        }
        self.requested = None;
        self.select(TabletApi::WinTab, || Ok(Box::new(FakeSource { packets })));
        self.without_positions = Some(pressure_only);
    }
}

pub(crate) fn selftest() -> Vec<(&'static str, bool)> {
    let mut tablet = Tablet::default();
    let mut checks = Vec::new();
    #[cfg(windows)]
    let errors = wintab::selftest_errors();
    #[cfg(not(windows))]
    let errors = [
        Err(TabletError::System("wintab32.dll 不可用".into())), // i18n: keep
        Err(TabletError::System("WTOpenW 失败".into())),        // i18n: keep
    ];
    for (name, result) in ["WinTab missing DLL fallback", "WinTab failed open fallback"]
        .into_iter()
        .zip(errors)
    {
        tablet.requested = None;
        tablet.select(TabletApi::WinTab, || {
            result.map(|()| Box::new(FakeSource { packets: vec![] }) as _)
        });
        checks.push((
            name,
            !tablet.active()
                && tablet.status().contains("Windows Ink（WinTab 回退：") // i18n: keep
                && tablet.fallback.as_ref().is_some_and(|s| !s.to_string().is_empty()),
        ));
    }
    let tip = Packet {
        pressure: 600,
        buttons: 1,
        cursor: 7,
        ..Default::default()
    };
    tablet.fake(vec![tip]);
    tablet.poll(true);
    checks.push((
        "WinTab fake pressure",
        tablet.force() == Some(0.5) && !tablet.eraser(),
    ));
    tablet.fake(vec![Packet {
        status: TPS_INVERT,
        cursor: 42,
        ..tip
    }]);
    tablet.poll(true);
    checks.push((
        "WinTab fake eraser",
        tablet.eraser() && tablet.force() == Some(0.5),
    ));
    tablet.poll(false);
    checks.push((
        "WinTab focus clears pressure",
        tablet.force().is_none() && !tablet.eraser(),
    ));
    tablet.select(TabletApi::WindowsInk, || panic!("Ink must not load a DLL"));
    checks.push((
        "WinTab switch back to Ink",
        !tablet.active() && !tablet.status().contains("回退"), // i18n: keep
    ));
    checks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pressure_ranges() {
        let range = PressureRange::new(100, 1100).unwrap();
        for (raw, expected) in [
            (0, 0.0),
            (100, 0.0),
            (600, 0.5),
            (1100, 1.0),
            (u32::MAX, 1.0),
        ] {
            assert_eq!(range.scale(raw), expected);
        }
        assert!(PressureRange::new(1, 1).is_err());
        assert!(PressureRange::new(2, 1).is_err());
        assert!(PressureRange::new(-1, 1).is_err());
        assert_eq!(PressureRange::new(0, 8191).unwrap().scale(8191), 1.0);
    }

    #[test]
    fn packet_layout_and_mapping() {
        let range = PressureRange::new(100, 1100).unwrap();
        let tip = Packet {
            pressure: 600,
            cursor: 17,
            ..Default::default()
        };
        let sample = Sample::from_packet(tip, range).unwrap();
        assert_eq!(sample.pressure, 0.5);
        assert!(!sample.eraser);
        assert!(
            Sample::from_packet(
                Packet {
                    status: TPS_PROXIMITY | TPS_INVERT,
                    ..tip
                },
                range
            )
            .is_none()
        );
        assert!(Sample::from_packet(Packet::default(), range).is_none());
        assert_eq!(
            Sample::from_packet(
                Packet {
                    buttons: 1,
                    ..Default::default()
                },
                range
            )
            .unwrap()
            .pressure,
            0.0
        );
    }

    #[test]
    fn frame_contact_then_hover() {
        let mut tablet = Tablet::default();
        tablet.fake(vec![
            Packet {
                pressure: 350,
                ..Default::default()
            },
            Packet::default(),
        ]);
        tablet.poll(true);
        assert_eq!(tablet.force(), Some(0.25));
        tablet.poll(true);
        assert_eq!(tablet.force(), None);
        for (name, passed) in selftest() {
            assert!(passed, "{name}");
        }
    }

    #[test]
    fn another_cursor_or_proximity_does_not_inherit_pressure() {
        let contact = Packet {
            pressure: 600,
            cursor: 7,
            ..Default::default()
        };
        for end in [
            Packet {
                cursor: 42,
                ..Default::default()
            },
            Packet {
                status: TPS_PROXIMITY,
                ..contact
            },
        ] {
            let mut tablet = Tablet::default();
            tablet.fake(vec![contact, end]);
            tablet.poll(true);
            assert_eq!(tablet.force(), None);
            assert!(!tablet.eraser());
        }
    }

    #[test]
    fn packet_order_preserves_hover_angles_and_contact_edges() {
        let mut tablet = Tablet::default();
        let input = [
            (100, -90.0),
            (350, 45.0),
            (700, 179.0),
            (100, -179.0),
            (100, 0.0),
        ];
        let packets = input
            .into_iter()
            .enumerate()
            .map(|(i, (pressure, angle))| Packet {
                pressure,
                tip_angle: Some(angle),
                client_pos: Some(egui::pos2(i as f32, 50.0)),
                status: if i == 4 { TPS_PROXIMITY } else { TPS_INVERT },
                ..Default::default()
            })
            .collect();
        tablet.fake(packets);
        tablet.poll(true);
        let frames = tablet.frame_packets();
        assert_eq!(
            frames.iter().map(|p| p.phase).collect::<Vec<_>>(),
            [
                PenPhase::Hover,
                PenPhase::Down,
                PenPhase::Move,
                PenPhase::Up,
                PenPhase::Leave
            ]
        );
        for (i, p) in frames.iter().enumerate() {
            assert_eq!(p.pos.x, i as f32);
            assert_eq!(p.tip_angle, Some(input[i].1));
            assert_eq!(p.eraser, i < 4);
        }
        assert_eq!(frames[1].pressure, 0.25);
        assert_eq!(frames[4].pressure, 0.0);
        tablet.poll(true);
        assert!(tablet.frame_packets().is_empty());
    }

    #[test]
    fn legacy_packet_edges_use_the_same_tip_threshold_as_system_clicks() {
        let mut tablet = Tablet::default();
        tablet.configure(false, 100, 0.2);
        tablet.fake(
            [200, 300, 301, 850, 220]
                .into_iter()
                .map(|pressure| Packet {
                    pressure,
                    client_pos: Some(egui::pos2(10.0, 20.0)),
                    ..Default::default()
                })
                .collect(),
        );
        tablet.requested = Some(TabletApi::WinTabVer1);
        tablet.poll(true);
        let frames = tablet.frame_packets();
        assert_eq!(
            frames
                .iter()
                .map(|p| (p.phase, p.pressure))
                .collect::<Vec<_>>(),
            [
                (PenPhase::Hover, 0.0),
                (PenPhase::Hover, 0.0),
                (PenPhase::Down, 0.201),
                (PenPhase::Move, 0.75),
                (PenPhase::Up, 0.0)
            ]
        );
    }

    #[test]
    fn queue_error_finishes_before_dispatching_recovered_pressure() {
        let mut tablet = Tablet::default();
        let packet = |pressure, status| Packet {
            pressure,
            status,
            client_pos: Some(egui::Pos2::ZERO),
            ..Default::default()
        };
        tablet.fake(vec![
            packet(600, 0),
            packet(600, TPS_QUEUE_ERR),
            packet(100, TPS_QUEUE_ERR),
        ]);
        tablet.poll(true);
        let phases: Vec<_> = tablet.frame_packets().iter().map(|p| p.phase).collect();
        assert_eq!(
            phases,
            [
                PenPhase::Down,
                PenPhase::Leave,
                PenPhase::Down,
                PenPhase::Leave,
                PenPhase::Hover
            ]
        );
    }

    #[test]
    fn queue_loss_breaks_stroke_continuity() {
        let mut tablet = Tablet::default();
        let contact = Packet {
            pressure: 600,
            client_pos: Some(egui::pos2(10.0, 10.0)),
            ..Default::default()
        };
        tablet.fake(vec![contact]);
        tablet.poll(true);
        assert_eq!(tablet.frame_packets()[0].phase, PenPhase::Down);

        // The driver's queue lost input between these two contact packets.
        tablet.fake(vec![Packet {
            status: 0x0002, // TPS_QUEUE_ERR
            client_pos: Some(egui::pos2(90.0, 10.0)),
            ..contact
        }]);
        tablet.poll(true);
        let first = tablet.frame_packets().first().map(|p| p.phase);
        assert_ne!(
            first,
            Some(PenPhase::Move),
            "a lost release can separate two strokes"
        );
    }
}
