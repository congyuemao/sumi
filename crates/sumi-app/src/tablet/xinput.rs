//! Pen pressure on Linux.
//!
//! winit 0.30 reports a pen as a mouse there, without pressure. The X server
//! has it: a tablet's pressure is an axis named "Abs Pressure" of XInput 2,
//! whichever driver runs the tablet. This source listens to the raw events
//! on a connection of its own and passes on pressure only; positions stay
//! with winit's mouse events ([`super::Tablet::pressure_only`]). In a Wayland
//! session the window runs through XWayland, which offers the same axis.
//!
//! The way to find the axis follows GrazySAI's `pen.rs` (MIT).

use super::{Packet, PacketSource, PressureRange, TPS_INVERT, TabletError};
use std::collections::HashMap;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xinput::{
    self, ConnectionExt as _, DeviceClassData, DeviceType, Fp3232, RawButtonPressEvent, XIEventMask,
};
use x11rb::protocol::xproto::{ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Pressures are passed on in this many steps, whatever the tablet has.
const STEPS: i32 = 65535;

/// One end of a pen. Drivers list the tip and the eraser as two devices.
#[derive(Debug, PartialEq)]
struct Pen {
    axis: u16,
    min: f64,
    max: f64,
    eraser: bool,
    /// The last state: an event only carries the axes that changed.
    pressure: u32,
    touching: bool,
}

impl Pen {
    /// The state after an event with these axis values.
    fn event(&mut self, mask: &[u32], values: &[Fp3232], tip: Option<bool>) {
        if let Some(v) = axis_value(mask, values, self.axis) {
            let share = ((v - self.min) / (self.max - self.min)).clamp(0.0, 1.0);
            self.pressure = (share * f64::from(STEPS)).round() as u32;
        }
        if let Some(down) = tip {
            self.touching = down;
            if !down {
                // some drivers send no last zero when the pen leaves
                self.pressure = 0;
            }
        }
    }
}

pub(super) struct Source {
    conn: RustConnection,
    root: Window,
    pens: HashMap<u16, Pen>,
}

pub(super) fn open() -> Result<Box<dyn PacketSource>, TabletError> {
    let (conn, screen) = x11rb::connect(None).map_err(failed)?;
    let root = conn.setup().roots[screen].root;
    conn.xinput_xi_query_version(2, 2)
        .map_err(failed)?
        .reply()
        .map_err(failed)?;
    let pens = pens(&conn)?;
    Ok(Box::new(Source { conn, root, pens }))
}

fn failed(error: impl std::fmt::Display) -> TabletError {
    TabletError::System(error.to_string())
}

fn number(v: Fp3232) -> f64 {
    f64::from(v.integral) + f64::from(v.frac) / 4_294_967_296.0
}

/// The value of one axis. Values follow each other for the axes set in the
/// mask only.
fn axis_value(mask: &[u32], values: &[Fp3232], axis: u16) -> Option<f64> {
    let (word, bit) = (usize::from(axis / 32), axis % 32);
    let own = *mask.get(word)?;
    if own & (1 << bit) == 0 {
        return None;
    }
    let before = mask[..word].iter().map(|w| w.count_ones()).sum::<u32>()
        + (own & ((1 << bit) - 1)).count_ones();
    values.get(before as usize).copied().map(number)
}

/// The pens the X server knows now. libinput lists a pen only once it has
/// come near the tablet.
fn pens(conn: &RustConnection) -> Result<HashMap<u16, Pen>, TabletError> {
    let wanted = conn
        .intern_atom(false, b"Abs Pressure")
        .map_err(failed)?
        .reply()
        .map_err(failed)?
        .atom;
    let devices = conn
        .xinput_xi_query_device(xinput::Device::ALL)
        .map_err(failed)?
        .reply()
        .map_err(failed)?;
    let mut pens = HashMap::new();
    for device in devices.infos {
        // a master device repeats the axes of the pen used last
        if device.type_ != DeviceType::SLAVE_POINTER && device.type_ != DeviceType::FLOATING_SLAVE {
            continue;
        }
        let axis = device.classes.iter().find_map(|c| match &c.data {
            DeviceClassData::Valuator(v) if v.label == wanted => {
                Some((v.number, number(v.min), number(v.max)))
            }
            _ => None,
        });
        let Some((axis, min, max)) = axis.filter(|(_, min, max)| max > min) else {
            continue;
        };
        let name = String::from_utf8_lossy(&device.name).to_lowercase();
        pens.insert(
            device.deviceid,
            Pen {
                axis,
                min,
                max,
                eraser: name.contains("eraser"),
                pressure: 0,
                touching: false,
            },
        );
    }
    Ok(pens)
}

impl Source {
    fn listen(&self, on: bool) -> Result<(), TabletError> {
        let raw = if on {
            XIEventMask::RAW_MOTION
                | XIEventMask::RAW_BUTTON_PRESS
                | XIEventMask::RAW_BUTTON_RELEASE
        } else {
            XIEventMask::from(0u32)
        };
        let hierarchy = if on {
            XIEventMask::HIERARCHY
        } else {
            XIEventMask::from(0u32)
        };
        self.conn
            .xinput_xi_select_events(
                self.root,
                &[
                    // Every event is offered for the pen and once more for
                    // the pointer it moves; take the second only.
                    xinput::EventMask {
                        deviceid: xinput::Device::ALL_MASTER.into(),
                        mask: vec![raw],
                    },
                    xinput::EventMask {
                        deviceid: xinput::Device::ALL.into(),
                        mask: vec![hierarchy],
                    },
                ],
            )
            .map_err(failed)?
            .check()
            .map_err(failed)
    }

    fn pen_event(&mut self, e: &RawButtonPressEvent, down: Option<bool>) -> Option<Packet> {
        let id = if self.pens.contains_key(&e.sourceid) {
            e.sourceid
        } else {
            e.deviceid
        };
        let pen = self.pens.get_mut(&id)?;
        // button 1 is the tip; the others sit on the pen's side
        let tip = down.filter(|_| e.detail == 1);
        pen.event(&e.valuator_mask, &e.axisvalues, tip);
        Some(Packet {
            status: if pen.eraser { TPS_INVERT } else { 0 },
            cursor: u32::from(id),
            buttons: u32::from(pen.touching),
            pressure: pen.pressure,
            client_pos: None,
            tip_angle: None,
        })
    }
}

impl PacketSource for Source {
    fn range(&self) -> PressureRange {
        PressureRange { min: 0, max: STEPS }
    }

    fn connected(&self) -> bool {
        !self.pens.is_empty()
    }

    fn packets(&mut self) -> Result<Vec<Packet>, TabletError> {
        if !self.pens.is_empty() {
            // The window has the mouse events of this frame already. The
            // server answers this after it has sent the pressures that
            // belong to them; without it a stroke could begin at full
            // pressure because its first value was still on the way.
            self.conn.sync().map_err(failed)?;
        }
        let mut packets = Vec::new();
        while let Some(event) = self.conn.poll_for_event().map_err(failed)? {
            packets.extend(match event {
                Event::XinputRawMotion(e) => self.pen_event(&e, None),
                Event::XinputRawButtonPress(e) => self.pen_event(&e, Some(true)),
                Event::XinputRawButtonRelease(e) => self.pen_event(&e, Some(false)),
                Event::XinputHierarchy(_) => {
                    // a tablet came or went; keep the state of the others
                    let mut now = pens(&self.conn)?;
                    for (id, pen) in &mut now {
                        if let Some(old) = self.pens.remove(id) {
                            pen.pressure = old.pressure;
                            pen.touching = old.touching;
                        }
                    }
                    self.pens = now;
                    None
                }
                _ => None,
            });
        }
        Ok(packets)
    }

    /// The server sends the raw events of every window. A window in the
    /// background does not read them, so it must not ask for them.
    fn enable(&mut self, enabled: bool) -> Result<(), TabletError> {
        if enabled {
            self.pens = pens(&self.conn)?;
        }
        self.listen(enabled)?;
        while self.conn.poll_for_event().map_err(failed)?.is_some() {}
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(v: i32) -> Fp3232 {
        Fp3232 {
            integral: v,
            frac: 0,
        }
    }

    fn pen() -> Pen {
        Pen {
            axis: 2,
            min: 0.0,
            max: 8191.0,
            eraser: false,
            pressure: 0,
            touching: false,
        }
    }

    #[test]
    fn axis_values_are_packed() {
        // x, y and pressure
        let values = [fp(10), fp(20), fp(30)];
        assert_eq!(axis_value(&[0b111], &values, 2), Some(30.0));
        // y and pressure only
        assert_eq!(axis_value(&[0b110], &values, 2), Some(20.0));
        assert_eq!(axis_value(&[0b011], &values, 2), None);
        // an axis in the second word
        assert_eq!(axis_value(&[0b1, 0b10], &values, 33), Some(20.0));
        // malformed: more axes named than values given
        assert_eq!(axis_value(&[0b111], &values[..1], 2), None);
        assert_eq!(axis_value(&[], &values, 2), None);
    }

    #[test]
    fn pressure_stays_until_it_changes_and_ends_with_the_contact() {
        let mut p = pen();
        p.event(&[0b111], &[fp(1), fp(1), fp(8191)], Some(true));
        assert_eq!((p.pressure, p.touching), (65535, true));
        // moved sideways only
        p.event(&[0b001], &[fp(2)], None);
        assert_eq!(p.pressure, 65535);
        p.event(&[0b100], &[fp(4096)], None);
        assert_eq!(p.pressure, 32772);
        p.event(&[], &[], Some(false));
        assert_eq!((p.pressure, p.touching), (0, false));
    }
}
