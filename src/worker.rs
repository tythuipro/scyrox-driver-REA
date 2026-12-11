//! Background HID worker thread.
//!
//! All USB HID I/O runs here on a dedicated thread; the GUI only talks to
//! it over `std::sync::mpsc` channels and never blocks. A fresh device
//! open per operation mirrors the Python GUI worker (no stale handles
//! survive a polling-rate re-enumeration), and mutating commands are
//! followed by a read-back snapshot (best-effort) so the UI resyncs.

use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use crate::device::{open_device, Device, DeviceState, HidTransport};
use crate::protocol::*;

#[derive(Debug, Clone)]
pub enum Command {
    Refresh,
    SetReportRate(u16),
    SetDpiGrade(u8),
    SetDpiValue { grade: u8, value: u16 },
    SetDpiCount(u8),
    SetDebounce(u8),
    SetLod(Lod),
    SetSleep(SleepTime),
    SetBool { setting: BoolSetting, on: bool },
    SetAngle(i8),
    SetSensorMode(SensorMode),
    SetProfile(u8),
    FactoryReset,
    Pair,
    WriteKey { index: u8, triple: [u8; 3] },
    WriteMacro {
        slot: usize,
        name: String,
        events: Vec<MacroEvent>,
        assign_button: Option<usize>,
    },
    /// Lazy-load all 16 macro slots (624 packets) only when Buttons tab opens.
    LoadMacros,
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Progress text; `reconnecting` drives the UI status badge.
    Status { text: String, reconnecting: bool },
    Snapshot(Box<DeviceState>),
    MacrosLoaded(Vec<MacroData>),
    /// Terminal success for the current operation.
    Done(String),
    /// Terminal failure for the current operation.
    Failed(String),
}

fn send_status(tx: &Sender<Event>, text: &str) {
    let reconnecting = text.contains("Reconnecting") || text.contains("reconnecting");
    let _ = tx.send(Event::Status {
        text: text.to_string(),
        reconnecting,
    });
}

pub fn spawn_worker(
    cmd_rx: Receiver<Command>,
    ev_tx: Sender<Event>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        // Persistent connection: open once (probe + cache path), reuse for
        // every command, drop only on failure so the next command reopens.
        let mut held: Option<(String, Device<HidTransport>)> = None;
        while let Ok(command) = cmd_rx.recv() {
            if held.is_none() {
                let status_tx = ev_tx.clone();
                let notify: Box<dyn FnMut(&str) + Send> = Box::new(move |s: &str| {
                    send_status(&status_tx, s);
                });
                match open_device(None, None, 200, notify) {
                    Ok(pair) => held = Some(pair),
                    Err(e) => {
                        let _ = ev_tx.send(Event::Failed(format!(
                            "{e}\nWake/move the mouse and retry. If it persists: install 99-scyrox.rules (sudo cp 99-scyrox.rules /etc/udev/rules.d/ && sudo udevadm control --reload-rules && sudo udevadm trigger), replug the dongle, check ls -l /dev/hidraw* (needs OPEN OK for your user)."
                        )));
                        continue;
                    }
                }
            }
            let (label, dev) = held.as_mut().unwrap();
            let label = label.clone();
            match run_command(&command, dev, &label, &ev_tx) {
                Ok(msg) => {
                    let _ = ev_tx.send(Event::Done(msg));
                }
                Err(e) => {
                    let _ = ev_tx.send(Event::Failed(e.0));
                    held = None;
                }
            }
        }
    })
}

fn run_command(command: &Command, dev: &mut Device<HidTransport>, label: &str, ev_tx: &Sender<Event>) -> Result<String> {
    match command {
        Command::Refresh => {
            let state = dev.read_all(label.to_string(), false)?;
            emit_snapshot(ev_tx, &state);
            Ok("Read OK".to_string())
        }
        Command::LoadMacros => {
            let macros = dev.read_macros()?;
            let _ = ev_tx.send(Event::MacrosLoaded(macros));
            Ok("Macros loaded".to_string())
        }
        other => {
            let full = matches!(other, Command::WriteMacro { .. });
            let msg = apply_one(dev, other)?;
            refresh_best_effort(dev, label, ev_tx, full);
            Ok(msg)
        }
    }
}

/// Device operation only (no read-back refresh).
fn apply_one(dev: &mut Device<HidTransport>, command: &Command) -> Result<String> {
    match command {
        Command::Refresh => err("refresh inside batch"),
        Command::LoadMacros => err("load macros inside batch"),
        Command::SetReportRate(hz) => {
            dev.set_report_rate_hz(*hz)?;
            Ok(format!("Polling rate set to {hz} Hz"))
        }
        Command::SetDpiGrade(grade) => {
            dev.set_current_dpi_grade(*grade)?;
            Ok(format!("DPI grade {}", grade + 1))
        }
        Command::SetDpiValue { grade, value } => {
            dev.set_dpi_value(*grade, *value, None)?;
            Ok(format!("DPI grade {} set to {value}", grade + 1))
        }
        Command::SetDpiCount(count) => {
            dev.set_dpi_count(*count)?;
            Ok(format!("Active DPI stages: {count}"))
        }
        Command::SetDebounce(ms) => {
            dev.set_debounce(*ms)?;
            Ok(format!("Key Response Time: {ms}"))
        }
        Command::SetLod(lod) => {
            dev.set_lod(*lod)?;
            Ok(format!("LOD {}", lod.label()))
        }
        Command::SetSleep(sleep) => {
            dev.set_sleep(*sleep)?;
            Ok(format!("Sleep {}", sleep.label()))
        }
        Command::SetBool { setting, on } => {
            dev.set_bool(*setting, *on)?;
            Ok(format!("{} {}", setting.label(), if *on { "ON" } else { "OFF" }))
        }
        Command::SetAngle(angle) => {
            dev.set_angle_mode(*angle)?;
            Ok(format!("Mouse Angle Mode: {angle}"))
        }
        Command::SetSensorMode(mode) => {
            dev.set_sensor_mode(*mode)?;
            Ok(format!("Sensor Mode {}", mode.label()))
        }
        Command::SetProfile(index) => {
            dev.set_profile(*index)?;
            Ok(format!("Profile {}", index + 1))
        }
        Command::FactoryReset => {
            dev.factory_reset()?;
            Ok("Factory reset done".to_string())
        }
        Command::Pair => {
            dev.pair_start()?;
            let mut status = [0u8; MAX_PAYLOAD];
            for _ in 0..10 {
                match dev.pair_status() {
                    Ok(s) => {
                        status = s;
                        if s[0] != 0 {
                            break;
                        }
                    }
                    Err(_) => break,
                }
                std::thread::sleep(Duration::from_millis(400));
            }
            Ok(format!(
                "Pairing started. Status byte: 0x{:02x} (payload {})",
                status[0],
                crate::device::hex(&status)
            ))
        }
        Command::WriteKey { index, triple } => {
            dev.write_key(*index, *triple)?;
            Ok(format!(
                "{} -> {}",
                PHYSICAL_BUTTONS[*index as usize],
                function_name(*triple).unwrap_or("Custom")
            ))
        }
        Command::WriteMacro {
            slot,
            name,
            events,
            assign_button,
        } => {
            dev.write_macro(*slot, name, events)?;
            if let Some(b) = assign_button {
                dev.write_key(*b as u8, [6, *b as u8, *slot as u8])?;
            }
            Ok(format!("Macro {slot} saved"))
        }
    }
}

fn refresh_best_effort(dev: &mut Device<HidTransport>, label: &str, ev_tx: &Sender<Event>, full: bool) {
    match dev.read_all(label.to_string(), full) {
        Ok(state) => emit_snapshot(ev_tx, &state),
        Err(_) => {} // applied already; UI keeps optimistic local state
    }
}

fn emit_snapshot(ev_tx: &Sender<Event>, state: &DeviceState) {
    let _ = ev_tx.send(Event::Snapshot(Box::new(state.clone())));
}
