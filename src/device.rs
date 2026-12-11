//! Device layer: transport trait, HID transport (hidapi), and the strongly
//! typed settings API ported method-for-method from `scyrox.py:Device`.
//!
//! Reconnect behaviour mirrors Python: `transact` catches write/read
//! failures, drops the stale handle, waits for USB re-enumeration (poll
//! with backoff), reopens, and resends once. `set_report_rate_hz`
//! additionally verifies by reading the rate back after reconnecting,
//! because a rate change resets the receiver and its ACK may never arrive.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use crate::protocol::*;

/// One open HID collection.
pub trait Transport {
    fn write_packet(&mut self, pkt: &[u8; PACKET_LEN]) -> Result<()>;
    /// Returns raw report bytes as read (may include or strip the Report ID
    /// byte depending on platform/hidapi build); `None` on timeout.
    fn read_packet(&mut self, timeout_ms: i32) -> Result<Option<Vec<u8>>>;
    fn close(&mut self);
    fn reconnectable(&self) -> bool {
        false
    }
    /// Drop the stale handle and reopen after re-enumeration.
    fn reconnect(&mut self, _notify: &mut dyn FnMut(&str)) -> Result<()> {
        err("device disconnected and no reconnect available")
    }
}

#[derive(Debug, Clone)]
pub struct DeviceState {
    pub device_label: String,
    pub rate_code: u8,
    pub rate_hz: Option<u16>,
    pub grade: u8,
    pub dpi_count: u8,
    pub dpi_values: Vec<DpiEntry>,
    pub debounce: u8,
    pub lod_code: u8,
    pub lod: Option<Lod>,
    pub sleep_code: u8,
    pub sleep_seconds: u16,
    pub snap: bool,
    pub ripple: bool,
    pub motion_sync: bool,
    pub twenty_k: bool,
    pub competition: bool,
    pub sensor_mode: u8,
    pub angle: i8,
    pub keys: Vec<KeyRecord>,
    pub macros: Vec<MacroData>,
    pub macros_included: bool,
    pub battery: BatteryInfo,
    pub charging: bool,
    pub version_raw: String,
    pub version_ascii: String,
}

pub struct Device<T: Transport> {
    pub transport: T,
    pub encrypted: bool,
    pub retries: u32,
    pub timeout_ms: i32,
    pub unsolicited: Vec<[u8; MAX_PAYLOAD]>,
    /// Progress/reconnect notifications (UI status line / badge).
    pub notify: Box<dyn FnMut(&str) + Send>,
}

#[allow(dead_code)]
impl<T: Transport> Device<T> {
    pub fn new(transport: T) -> Self {
        Device {
            transport,
            encrypted: false,
            retries: 3,
            timeout_ms: 500,
            unsolicited: Vec::new(),
            notify: Box::new(|_| {}),
        }
    }

    pub fn close(&mut self) {
        self.transport.close();
    }

    pub fn reconnect(&mut self) -> Result<()> {
        let mut notify = |s: &str| (self.notify)(s);
        self.transport.reconnect(&mut notify)
    }

    fn read_raw(&mut self, timeout_ms: i32) -> Option<Vec<u8>> {
        match self.transport.read_packet(timeout_ms) {
            Ok(Some(raw)) if !raw.is_empty() => {
                let mut raw = raw;
                if raw.len() == PACKET_LEN - 1 {
                    // hidapi stripped the report id
                    let mut fixed = vec![REPORT_ID];
                    fixed.extend_from_slice(&raw);
                    raw = fixed;
                }
                if raw.len() != PACKET_LEN {
                    (self.notify)(&format!("ignore {}-byte report", raw.len()));
                    return None;
                }
                Some(raw)
            }
            Ok(_) => None,
            Err(e) => {
                (self.notify)(&format!("read failed ({e}); treating as timeout"));
                None
            }
        }
    }

    pub fn transact(
        &mut self,
        pkt: &[u8; PACKET_LEN],
        expect_cmd: u8,
        expect_addr: Option<u16>,
    ) -> Result<([u8; MAX_PAYLOAD], [u8; PACKET_LEN])> {
        let extra = if self.transport.reconnectable() { 1 } else { 0 };
        let attempts = self.retries + extra;
        let mut reconnected = false;
        for attempt in 0..attempts {
            match self.transport.write_packet(pkt) {
                Ok(()) => {}
                Err(e) => {
                    (self.notify)(&format!("write failed ({e}); will reconnect"));
                    if self.transport.reconnectable() && !reconnected {
                        reconnected = true;
                        self.reconnect()?;
                        continue;
                    }
                    return err(format!("hid write failed: {e}"));
                }
            }
            let mut ignores = 0;
            while ignores < 50 {
                let Some(resp) = self.read_raw(self.timeout_ms) else {
                    break;
                };
                ignores += 1;
                let parsed = match parse_response(&resp) {
                    Ok(p) => p,
                    Err(e) => {
                        (self.notify)(&format!("ignore bad packet: {e}"));
                        continue;
                    }
                };
                if parsed.command == cmd::STATUS_PUSH {
                    self.unsolicited.push(parsed.payload);
                    (self.notify)(&format!("status push: {}", hex(&parsed.payload)));
                    continue;
                }
                if parsed.command != expect_cmd {
                    (self.notify)(&format!("ignore cmd {}", parsed.command));
                    continue;
                }
                if let Some(want) = expect_addr {
                    if parsed.addr != want {
                        (self.notify)(&format!("ignore addr {:#x} != {:#x}", parsed.addr, want));
                        continue;
                    }
                }
                let mut raw = [0u8; PACKET_LEN];
                raw.copy_from_slice(&resp);
                return Ok((parsed.payload, raw));
            }
            // Timed out this attempt; on the last pre-reconnect attempt the
            // device may have reset mid-request: reconnect and resend.
            if self.transport.reconnectable()
                && !reconnected
                && attempt + 1 == self.retries
                && self.retries > 0
            {
                reconnected = true;
                (self.notify)("no response; reconnecting after possible re-enumeration");
                self.reconnect()?;
            }
        }
        err(format!(
            "no valid response for cmd {expect_cmd} (retries={})",
            self.retries
        ))
    }

    // ---- flash records ------------------------------------------------------
    pub fn read_flash(&mut self, mut addr: u16, mut length: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(length);
        while length > 0 {
            let n = length.min(MAX_PAYLOAD);
            let pkt = build_read_flash(addr, n, self.encrypted)?;
            let (payload, _) = self.transact(&pkt, cmd::READ_FLASH, Some(addr))?;
            out.extend_from_slice(&payload[..n]);
            addr = addr.wrapping_add(n as u16);
            length -= n;
        }
        Ok(out)
    }

    pub fn write_flash_record(&mut self, addr: u16, record: &[u8]) -> Result<()> {
        let pkt = build_write_flash(addr, record, self.encrypted)?;
        let (_, resp) = self.transact(&pkt, cmd::WRITE_FLASH, Some(addr))?;
        if resp != pkt {
            (self.notify)("warning: write echo differs from request");
        }
        Ok(())
    }

    pub fn read_u8_record(&mut self, addr: u16) -> Result<u8> {
        let raw = self.read_flash(addr, 2)?;
        if raw.len() < 2 || raw[1] != checksum(&raw[..1]) {
            return err(format!(
                "record checksum mismatch at {addr:#x}: {}",
                hex(&raw)
            ));
        }
        Ok(raw[0])
    }

    pub fn write_u8_record(&mut self, addr: u16, value: u8) -> Result<()> {
        self.write_flash_record(addr, &record_u8(value))
    }

    fn get_u8(&mut self, addr: u16) -> Result<u8> {
        self.read_u8_record(addr)
    }

    fn set_u8(&mut self, addr: u16, value: u8) -> Result<()> {
        self.write_u8_record(addr, value)
    }

    pub fn get_bool(&mut self, setting: BoolSetting) -> Result<bool> {
        Ok(self.get_u8(setting.addr())? != 0)
    }

    pub fn set_bool(&mut self, setting: BoolSetting, on: bool) -> Result<()> {
        self.set_u8(setting.addr(), if on { 1 } else { 0 })
    }

    // ---- settings -----------------------------------------------------------
    pub fn get_report_rate_code(&mut self) -> Result<u8> {
        self.read_u8_record(flash::REPORT_RATE)
    }

    pub fn get_report_rate_hz(&mut self) -> Result<Option<u16>> {
        Ok(ReportRate::from_code(self.get_report_rate_code()?).map(|r| r.hz()))
    }

    /// Write polling rate. The receiver resets/re-enumerates on this change,
    /// so the ACK may never arrive: on failure, reconnect and verify by
    /// reading the rate back.
    pub fn set_report_rate_hz(&mut self, hz: u16) -> Result<()> {
        let rate = ReportRate::from_hz(hz)
            .ok_or_else(|| ScyroxError(format!("hz must be one of {:?}", REPORT_RATES.iter().map(|r| r.hz()).collect::<Vec<_>>())))?;
        match self.write_u8_record(flash::REPORT_RATE, rate.code()) {
            Ok(()) => Ok(()),
            Err(e) => {
                if !self.transport.reconnectable() {
                    return Err(e);
                }
                (self.notify)("rate write unacknowledged; reconnecting to verify");
                self.reconnect()?;
                let readback = self.get_report_rate_code()?;
                if readback != rate.code() {
                    return err(format!(
                        "rate write failed: readback code {readback} != target {}",
                        rate.code()
                    ));
                }
                (self.notify)("rate change verified after reconnect");
                Ok(())
            }
        }
    }

    pub fn get_current_dpi_grade(&mut self) -> Result<u8> {
        self.read_u8_record(flash::CURRENT_DPI)
    }

    pub fn set_current_dpi_grade(&mut self, grade: u8) -> Result<()> {
        if grade > 7 {
            return err("grade 0..7");
        }
        self.write_u8_record(flash::CURRENT_DPI, grade)
    }

    pub fn get_lod(&mut self) -> Result<Option<Lod>> {
        Ok(Lod::from_code(self.get_u8(flash::LOD)?))
    }

    pub fn get_lod_code(&mut self) -> Result<u8> {
        self.get_u8(flash::LOD)
    }

    pub fn set_lod(&mut self, lod: Lod) -> Result<()> {
        self.set_u8(flash::LOD, lod.code())
    }

    pub fn get_sleep_seconds(&mut self) -> Result<u16> {
        let v = self.get_u8(flash::SLEEP_A)?;
        Ok(SleepTime::from_code(v).map(|s| s.seconds()).unwrap_or(v as u16 * 10))
    }

    pub fn get_sleep_code(&mut self) -> Result<u8> {
        self.get_u8(flash::SLEEP_A)
    }

    pub fn set_sleep_seconds(&mut self, seconds: u16) -> Result<()> {
        let s = SleepTime::from_seconds(seconds)
            .ok_or_else(|| ScyroxError(format!("sleep must be one of {:?}", SLEEPS.iter().map(|s| s.seconds()).collect::<Vec<_>>())))?;
        self.set_u8(flash::SLEEP_A, s.code())?;
        self.set_u8(flash::SLEEP_B, s.code())
    }

    pub fn set_sleep(&mut self, sleep: SleepTime) -> Result<()> {
        self.set_sleep_seconds(sleep.seconds())
    }

    // Mouse Angle Mode: signed byte @0xbd, companion +16=1 @0xbf.
    pub fn get_angle_mode(&mut self) -> Result<i8> {
        let v = self.get_u8(flash::ANGLE_MODE)?;
        Ok(v as i8)
    }

    pub fn set_angle_mode(&mut self, value: i8) -> Result<()> {
        if !(-30..=30).contains(&value) {
            return err("angle -30..30");
        }
        self.set_u8(flash::ANGLE_MODE, value as u8)?;
        self.set_u8(flash::ANGLE_MODE_ON, 1)
    }

    // Sensor mode group: enable=(mode!=0) @0x52, mode @0x4c.
    pub fn get_sensor_mode(&mut self) -> Result<u8> {
        self.get_u8(flash::SENSOR_MODE)
    }

    pub fn set_sensor_mode(&mut self, mode: SensorMode) -> Result<()> {
        self.set_u8(flash::SENSOR_MODE_ENABLE, if mode.code() != 0 { 1 } else { 0 })?;
        self.set_u8(flash::SENSOR_MODE, mode.code())
    }

    pub fn get_dpi_count(&mut self) -> Result<u8> {
        self.get_u8(flash::DPI_COUNT)
    }

    pub fn set_dpi_count(&mut self, count: u8) -> Result<()> {
        if !(1..=8).contains(&count) {
            return err("count 1..8");
        }
        self.set_u8(flash::DPI_COUNT, count)
    }

    pub fn get_debounce(&mut self) -> Result<u8> {
        self.read_u8_record(flash::DEBOUNCE)
    }

    /// Key Response Time (debounce ms). Device record allows 0..255;
    /// the official UI spinbox range is 0..20.
    pub fn set_debounce(&mut self, ms: u8) -> Result<()> {
        self.write_u8_record(flash::DEBOUNCE, ms)
    }

    // ---- DPI values -----------------------------------------------------------
    // Sensor regs @0x0c+i*4: [reg_x, reg_y, byte2, chk], DPI = (reg+1)*50.
    // LED colour @0x2c+i*4. Display u16 page @0x1b00+i*6 (often unwritten).
    pub fn get_dpi_values(&mut self) -> Result<Vec<DpiEntry>> {
        let regs = self.read_flash(flash::DPI_REGS, 32)?;
        let cols = self.read_flash(flash::DPI_COLORS, 32)?;
        let raw = self.read_flash(flash::DPI_VALUES, 48)?;
        let mut out = Vec::with_capacity(8);
        for i in 0..8usize {
            let rrec = &regs[i * 4..(i + 1) * 4];
            let crec = &cols[i * 4..(i + 1) * 4];
            let rec = &raw[i * 6..(i + 1) * 6];
            let reg_ok = rrec.len() == 4 && rrec[3] == checksum(&rrec[..3]);
            let ok = rec.len() == 6 && rec[5] == checksum(&rec[..5]);
            out.push(DpiEntry {
                grade: i,
                reg_x: rrec[0],
                reg_y: rrec[1],
                dpi: if reg_ok {
                    Some((rrec[0] as u16 + 1) * 50)
                } else {
                    None
                },
                dpi_y: if reg_ok {
                    Some((rrec[1] as u16 + 1) * 50)
                } else {
                    None
                },
                color: Some([crec[0], crec[1], crec[2]]),
                a: u16::from_le_bytes([rec[0], rec[1]]),
                b: u16::from_le_bytes([rec[2], rec[3]]),
                flag: rec[4],
                checksum_ok: ok,
                reg_checksum_ok: reg_ok,
            });
        }
        Ok(out)
    }

    pub fn set_dpi_value(&mut self, grade: u8, value: u16, value_b: Option<u16>) -> Result<()> {
        if grade > 7 {
            return err("grade 0..7");
        }
        if !(50..=12800).contains(&value) || (value - 50) % 50 != 0 {
            return err("value must be 50..12800 in steps of 50 on this sensor family");
        }
        let addr = flash::DPI_REGS + grade as u16 * 4;
        let rrec = self.read_flash(addr, 4)?;
        if rrec.len() < 4 {
            return err("short dpi reg record");
        }
        let reg = (value / 50 - 1) as u8;
        let reg_b = value_b.map(|v| (v / 50 - 1) as u8).unwrap_or(reg);
        let mut triple = rrec[..3].to_vec();
        triple[0] = reg;
        triple[1] = reg_b;
        self.write_flash_record(addr, &record_bytes(&triple))?;
        // Display u16 record: preserve when valid, else initialise.
        let daddr = flash::DPI_VALUES + grade as u16 * 6;
        let rec = self.read_flash(daddr, 6)?;
        if rec.len() < 6 {
            return err("short dpi record");
        }
        let mut five = rec[..5].to_vec();
        if rec[5] != checksum(&five) {
            (self.notify)("warning: dpi u16 record checksum invalid; initializing b=value flag=0");
            five[2..4].copy_from_slice(&value.to_le_bytes());
            five[4] = 0;
        }
        five[0..2].copy_from_slice(&value.to_le_bytes());
        if let Some(vb) = value_b {
            five[2..4].copy_from_slice(&vb.to_le_bytes());
        }
        self.write_flash_record(daddr, &record_bytes(&five))
    }

    // ---- keys / macros ---------------------------------------------------------
    pub fn read_keys(&mut self) -> Result<Vec<KeyRecord>> {
        let raw = self.read_flash(flash::KEYS, 64)?;
        let mut out = Vec::with_capacity(16);
        for i in 0..16usize {
            let rec = &raw[i * 4..(i + 1) * 4];
            out.push(KeyRecord {
                index: i,
                type_: rec[0],
                code: rec[1],
                sub: rec[2],
                checksum_ok: rec[3] == checksum(&rec[..3]),
            });
        }
        Ok(out)
    }

    pub fn write_key(&mut self, index: u8, triple: [u8; 3]) -> Result<()> {
        if index > 15 {
            return err("key index 0..15");
        }
        let addr = flash::KEYS + index as u16 * 4;
        self.write_flash_record(addr, &record_bytes(&triple))
    }

    pub fn read_macro(&mut self, index: usize) -> Result<MacroData> {
        if index > 15 {
            return err("macro 0..15");
        }
        let raw = self.read_flash(flash::MACROS + index as u16 * 0x180, 0x180)?;
        let nlen = raw[0] as usize;
        let name = if (1..=30).contains(&nlen) {
            String::from_utf8_lossy(&raw[1..1 + nlen]).into_owned()
        } else {
            String::new()
        };
        let count = raw[0x1F] as usize;
        let valid = (2..=70).contains(&count)
            && raw.len() >= 0x20 + count * 5 + 1
            && raw[0x20 + count * 5] == checksum(&raw[0x1F..0x20 + count * 5]);
        let mut events = Vec::new();
        if valid {
            for i in 0..count {
                let e = &raw[0x20 + i * 5..0x20 + (i + 1) * 5];
                let action = MacroAction::from_bits(e[0]);
                let (kind, code) = if e[1] == 0 && (e[0] & 0x0F) != 0 {
                    (MacroEventKind::Mouse, (e[0] & 0x0F) as u16)
                } else {
                    (MacroEventKind::Key, e[1] as u16)
                };
                events.push(MacroEvent {
                    action,
                    kind,
                    code,
                    b2: e[2],
                    delay: u16::from_be_bytes([e[3], e[4]]),
                });
            }
        }
        Ok(MacroData {
            index,
            name,
            count: if valid { count } else { 0 },
            valid,
            events,
        })
    }

    pub fn write_macro(&mut self, index: usize, name: &str, events: &[MacroEvent]) -> Result<()> {
        if index > 15 {
            return err("macro 0..15");
        }
        if events.len() > 70 {
            return err("macro max 70 events");
        }
        let mut raw = vec![0u8; 0x180];
        let nb: Vec<u8> = name.bytes().take(30).collect();
        raw[0] = nb.len() as u8;
        raw[1..1 + nb.len()].copy_from_slice(&nb);
        raw[0x1F] = events.len() as u8;
        for (i, ev) in events.iter().enumerate() {
            let base = 0x20 + i * 5;
            match ev.kind {
                MacroEventKind::Mouse => {
                    raw[base] = ev.action.bits() | (ev.code as u8 & 0x0F);
                    raw[base + 1] = 0;
                    raw[base + 2] = 0;
                }
                MacroEventKind::Key => {
                    raw[base] = ev.action.bits();
                    raw[base + 1] = ev.code as u8;
                    raw[base + 2] = ev.b2;
                }
            }
            raw[base + 3..base + 5].copy_from_slice(&ev.delay.to_be_bytes());
        }
        let chk = checksum(&raw[0x1F..0x20 + events.len() * 5].to_vec());
        raw[0x20 + events.len() * 5] = chk;
        let addr = flash::MACROS + index as u16 * 0x180;
        for off in (0..0x180).step_by(MAX_PAYLOAD) {
            let end = (off + MAX_PAYLOAD).min(0x180);
            self.write_flash_record(addr + off as u16, &raw[off..end])?;
        }
        Ok(())
    }

    // ---- generic commands / profile / reset / pairing -------------------------
    pub fn query(&mut self, command: u8, payload: &[u8]) -> Result<[u8; MAX_PAYLOAD]> {
        let pkt = build_generic(command, payload, self.encrypted)?;
        let (data, _) = self.transact(&pkt, command, None)?;
        Ok(data)
    }

    /// Onboard profile 0..3 via cmd 0x0f (UsbServer_SetCurrentConfig).
    pub fn set_profile(&mut self, index: u8) -> Result<()> {
        if index > 3 {
            return err("profile 0..3");
        }
        self.query(cmd::SET_CURRENT_CONFIG, &[index])?;
        Ok(())
    }

    /// cmd 0x09 SetClearSetting. Device resets; reconnect afterwards.
    pub fn factory_reset(&mut self) -> Result<()> {
        let pkt = build_generic(cmd::SET_CLEAR_SETTING, b"", self.encrypted)?;
        match self.transact(&pkt, cmd::SET_CLEAR_SETTING, None) {
            Ok(_) => {}
            Err(_) => {} // reset drops the link; reconnect below
        }
        if self.transport.reconnectable() {
            self.reconnect()?;
        }
        Ok(())
    }

    pub fn get_battery(&mut self) -> Result<BatteryInfo> {
        Ok(BatteryInfo::parse(&self.query(cmd::READ_BATTERY, b"")?))
    }

    pub fn get_version(&mut self) -> Result<([u8; MAX_PAYLOAD], String)> {
        let data = self.query(cmd::READ_VERSION, b"")?;
        let ascii: String = data
            .iter()
            .map(|&c| if (32..127).contains(&c) { c as char } else { '.' })
            .collect();
        Ok((data, ascii))
    }

    pub fn online_status(&mut self) -> Result<[u8; MAX_PAYLOAD]> {
        self.query(cmd::READ_ONLINE, b"")
    }

    /// cmd 0x05 EnterDonglePairOnlyCid (no payload in this build).
    pub fn pair_start(&mut self) -> Result<[u8; MAX_PAYLOAD]> {
        self.query(cmd::ENTER_DONGLE_PAIR_ONLY_CID, b"")
    }

    /// cmd 0x06 ReadDonglePairStatus.
    pub fn pair_status(&mut self) -> Result<[u8; MAX_PAYLOAD]> {
        self.query(cmd::READ_DONGLE_PAIR_STATUS, b"")
    }

    pub fn charging_from_unsolicited(&self) -> bool {
        self.unsolicited.iter().any(|p| p[0] & 0x40 != 0)
    }

    pub fn read_macros(&mut self) -> Result<Vec<MacroData>> {
        let mut macros = Vec::with_capacity(16);
        for i in 0..16 {
            macros.push(self.read_macro(i)?);
        }
        Ok(macros)
    }

    /// Full snapshot, same read order as the Python GUI "read" job.
    pub fn read_all(&mut self, device_label: String, include_macros: bool) -> Result<DeviceState> {
        let rate_code = self.get_report_rate_code()?;
        let grade = self.get_current_dpi_grade()?;
        let dpi_count = self.get_dpi_count()?;
        let dpi_values = self.get_dpi_values()?;
        let debounce = self.get_debounce()?;
        let lod_code = self.get_lod_code()?;
        let sleep_code = self.get_sleep_code()?;
        let snap = self.get_bool(BoolSetting::AngleSnapping)?;
        let ripple = self.get_bool(BoolSetting::Ripple)?;
        let motion_sync = self.get_bool(BoolSetting::MotionSync)?;
        let twenty_k = self.get_bool(BoolSetting::TwentyK)?;
        let competition = self.get_bool(BoolSetting::Competition)?;
        let sensor_mode = self.get_sensor_mode()?;
        let angle = self.get_angle_mode()?;
        let keys = self.read_keys()?;
        let macros = if include_macros {
            self.read_macros()?
        } else {
            (0..16)
                .map(|i| MacroData { index: i, name: String::new(), count: 0, valid: false, events: Vec::new() })
                .collect()
        };
        let battery = self.get_battery()?;
        let charging = self.charging_from_unsolicited();
        let (version, version_ascii) = self.get_version()?;
        Ok(DeviceState {
            device_label,
            rate_code,
            rate_hz: ReportRate::from_code(rate_code).map(|r| r.hz()),
            grade,
            dpi_count,
            dpi_values,
            debounce,
            lod_code,
            lod: Lod::from_code(lod_code),
            sleep_code,
            sleep_seconds: SleepTime::from_code(sleep_code)
                .map(|s| s.seconds())
                .unwrap_or(sleep_code as u16 * 10),
            snap,
            ripple,
            motion_sync,
            twenty_k,
            competition,
            sensor_mode,
            angle,
            keys,
            macros,
            macros_included: include_macros,
            battery,
            charging,
            version_raw: hex(&version),
            version_ascii,
        })
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---- hidapi transport ---------------------------------------------------------
pub struct HidTransport {
    device: Option<hidapi::HidDevice>,
    pid: Option<u16>,
    path_substr: Option<String>,
    probe_timeout_ms: i32,
}

impl HidTransport {
    pub fn new(
        device: hidapi::HidDevice,
        pid: Option<u16>,
        path_substr: Option<String>,
        probe_timeout_ms: i32,
    ) -> Self {
        HidTransport {
            device: Some(device),
            pid,
            path_substr,
            probe_timeout_ms,
        }
    }

    fn with_device<R>(
        &mut self,
        f: impl FnOnce(&mut hidapi::HidDevice) -> R,
    ) -> Result<R> {
        match self.device.as_mut() {
            Some(d) => Ok(f(d)),
            None => err("hid device closed"),
        }
    }
}

impl Transport for HidTransport {
    fn write_packet(&mut self, pkt: &[u8; PACKET_LEN]) -> Result<()> {
        // hidapi on Linux expects the Report ID as the first byte for
        // numbered reports, same as the Python hidapi path.
        let n = self.with_device(|d| d.write(pkt))?;
        match n {
            Ok(_) => Ok(()),
            Err(e) => err(format!("hid write failed: {e}")),
        }
    }

    fn read_packet(&mut self, timeout_ms: i32) -> Result<Option<Vec<u8>>> {
        let mut buf = [0u8; PACKET_LEN];
        // Never pass a blocking-forever timeout here; caller passes >=1ms
        // (or 0 = non-blocking in Rust hidapi).
        let n = self.with_device(|d| d.read_timeout(&mut buf, timeout_ms.max(0)))?;
        match n {
            Ok(0) => Ok(None),
            Ok(n) => Ok(Some(buf[..n].to_vec())),
            Err(e) => err(format!("hid read failed: {e}")),
        }
    }

    fn close(&mut self) {
        self.device = None;
    }

    fn reconnectable(&self) -> bool {
        true
    }

    fn reconnect(&mut self, notify: &mut dyn FnMut(&str)) -> Result<()> {
        self.close();
        notify("Reconnecting…");
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut delay = Duration::from_millis(250);
        let mut last: Option<ScyroxError> = None;
        while Instant::now() < deadline {
            match open_first(self.pid, self.path_substr.as_deref(), self.probe_timeout_ms) {
                Ok((_, transport)) => {
                    self.device = transport.device;
                    notify("reconnected after re-enumeration");
                    return Ok(());
                }
                Err(e) => {
                    last = Some(e);
                    notify("Reconnecting…");
                }
            }
            std::thread::sleep(delay);
            delay = (delay * 2).min(Duration::from_secs(2));
        }
        err(format!(
            "device did not re-enumerate within 10s: {}",
            last.map(|e| e.0).unwrap_or_else(|| "unknown".into())
        ))
    }
}

struct Candidate {
    label: String,
    path: std::ffi::CString,
    path_str: String,
    vendor_first: bool,
}

fn find_candidates(api: &hidapi::HidApi) -> Vec<Candidate> {
    let mut out = Vec::new();
    for info in api.device_list() {
        if info.vendor_id() != VID || !PIDS.contains(&info.product_id()) {
            continue;
        }
        let product = info.product_string().unwrap_or("ScyRox");
        out.push(Candidate {
            label: format!("{product:?} pid=0x{:04x}", info.product_id()),
            path_str: info.path().to_string_lossy().into_owned(),
            path: info.path().to_owned(),
            vendor_first: info.usage_page() >= 0xFF00,
        });
    }
    out.sort_by_key(|c| if c.vendor_first { 0 } else { 1 });
    // Same hidraw node appears once per collection; probe each path once.
    out.dedup_by(|a, b| a.path_str == b.path_str);
    out
}

/// Open path, try a read-only flash read; true if the protocol answers.
/// Port of `probe_device`.
pub fn probe_device(path: &std::ffi::CStr, timeout_ms: i32, api: &hidapi::HidApi) -> bool {
    let dev = match api.open_path(path) {
        Ok(d) => d,
        Err(_) => return false,
    };
    let mut buf = [0u8; PACKET_LEN];
    for _ in 0..8 {
        match dev.read_timeout(&mut buf, 1) {
            Ok(0) => break,
            _ => {}
        }
    }
    let pkt = match build_read_flash(flash::REPORT_RATE, 2, false) {
        Ok(p) => p,
        Err(_) => return false,
    };
    if dev.write(&pkt).is_err() {
        return false;
    }
    for _ in 0..50 {
        let n = match dev.read_timeout(&mut buf, timeout_ms.max(1)) {
            Ok(n) if n > 0 => n,
            _ => return false,
        };
        let raw: Vec<u8> = if n == PACKET_LEN - 1 {
            let mut v = vec![REPORT_ID];
            v.extend_from_slice(&buf[..n]);
            v
        } else {
            buf[..n].to_vec()
        };
        let parsed = match parse_response(&raw) {
            Ok(p) => p,
            Err(_) => continue,
        };
        if parsed.command == cmd::STATUS_PUSH {
            continue;
        }
        if parsed.command != cmd::READ_FLASH || parsed.addr != flash::REPORT_RATE {
            continue;
        }
        let code = parsed.payload[0];
        if parsed.payload[1] != checksum(&parsed.payload[..1]) {
            return false;
        }
        return ReportRate::from_code(code).is_some() || code != 0;
    }
    false
}

fn device_path_cache_file() -> Option<PathBuf> {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return Some(PathBuf::from(x).join("scyrox/device-path.txt"));
        }
    }
    std::env::var("HOME").ok().map(|h| PathBuf::from(h).join(".config/scyrox/device-path.txt"))
}

fn cached_device_path() -> Option<String> {
    let f = device_path_cache_file()?;
    let txt = std::fs::read_to_string(f).ok()?;
    let t = txt.trim();
    if t.is_empty() { None } else { Some(t.to_string()) }
}

fn store_device_path(path: &str) {
    if let Some(f) = device_path_cache_file() {
        if let Some(parent) = f.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(f, path);
    }
}

fn open_first(
    pid: Option<u16>,
    path_substr: Option<&str>,
    probe_timeout_ms: i32,
) -> Result<(String, HidTransport)> {
    let api = hidapi::HidApi::new().map_err(|e| ScyroxError(format!("hidapi init failed: {e}")))?;
    let mut cands = find_candidates(&api);
    // Cache-first: probe the last successful path before scanning all.
    let preferred = path_substr.map(|s| s.to_string()).or_else(cached_device_path);
    if let Some(pref) = &preferred {
        cands.sort_by_key(|c| if &c.path_str == pref { 0 } else { 1 });
    }
    if let Some(pid) = pid {
        cands.retain(|c| c.label.contains(&format!("pid=0x{pid:04x}")));
    }
    if let Some(sub) = path_substr {
        cands.retain(|c| c.path_str.contains(sub));
    }
    for c in &cands {
        if probe_device(&c.path, probe_timeout_ms, &api) {
            let dev = api
                .open_path(&c.path)
                .map_err(|e| ScyroxError(format!("open {} failed: {e}", c.path_str)))?;
            store_device_path(&c.path_str);
            return Ok((
                format!("{} path={:?}", c.label, c.path_str),
                HidTransport::new(dev, pid, path_substr.map(|s| s.to_string()), probe_timeout_ms),
            ));
        }
    }
    err("no responsive ScyRox HID interface found (the vendor interface MI_01 must answer cmd 8; wake/move the mouse)")
}

/// Enumerate + probe + open. Returns (device label, Device with reconnect).
pub fn open_device(
    pid: Option<u16>,
    path_substr: Option<String>,
    probe_timeout_ms: i32,
    notify: Box<dyn FnMut(&str) + Send>,
) -> Result<(String, Device<HidTransport>)> {
    let (label, transport) = open_first(pid, path_substr.as_deref(), probe_timeout_ms)?;
    let mut dev = Device::new(transport);
    dev.timeout_ms = 200;
    dev.notify = notify;
    Ok((label, dev))
}

#[allow(dead_code)]
pub fn list_candidates() -> Vec<String> {
    match hidapi::HidApi::new() {
        Ok(api) => find_candidates(&api)
            .iter()
            .map(|c| format!("{} path={:?}", c.label, c.path_str))
            .collect(),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::VecDeque;
    use std::rc::Rc;

    struct FakeState {
        flash: Vec<u8>,
        queue: VecDeque<Vec<u8>>,
        die_on_rate_write: bool,
        reconnects: usize,
    }

    /// Flash-backed fake honouring records/checksums like the firmware,
    /// mirroring tests/test_protocol.py FakeDevice.
    #[derive(Clone)]
    struct FakeTransport {
        state: Rc<RefCell<FakeState>>,
    }

    impl FakeTransport {
        fn new() -> Self {
            let mut flash = vec![0u8; 0x2000];
            // Valid zero u8 records in the settings page so read_all works.
            for addr in (0..0x300).step_by(2) {
                flash[addr..addr + 2].copy_from_slice(&record_u8(0));
            }
            flash[0..2].copy_from_slice(&record_u8(1)); // 1000 Hz
            flash[4..6].copy_from_slice(&record_u8(2)); // current grade 2
            for (i, v) in [400u16, 800, 1600, 3200, 6400, 6400, 6000, 8000]
                .iter()
                .copied()
                .enumerate()
            {
                let mut rec = v.to_le_bytes().to_vec();
                rec.extend_from_slice(&v.to_le_bytes());
                rec.push(1);
                let rec = record_bytes(&rec);
                flash[0x1B00 + i * 6..0x1B00 + i * 6 + 6].copy_from_slice(&rec);
                let reg = (v / 50 - 1) as u8;
                let rrec = record_bytes(&[reg, reg, 0]);
                flash[0x0C + i * 4..0x0C + i * 4 + 4].copy_from_slice(&rrec);
            }
            FakeTransport {
                state: Rc::new(RefCell::new(FakeState {
                    flash,
                    queue: VecDeque::new(),
                    die_on_rate_write: false,
                    reconnects: 0,
                })),
            }
        }
    }

    impl Transport for FakeTransport {
        fn write_packet(&mut self, pkt: &[u8; PACKET_LEN]) -> Result<()> {
            assert!(check_packet(pkt), "bad outgoing checksum");
            let mut st = self.state.borrow_mut();
            if st.die_on_rate_write
                && pkt[1] == cmd::WRITE_FLASH
                && pkt[3] == 0
                && pkt[4] == 0
            {
                st.die_on_rate_write = false;
                return err("device gone (simulated re-enumeration)");
            }
            let parsed = parse_response(pkt).unwrap();
            let mut resp = [0u8; PACKET_LEN];
            resp[0] = REPORT_ID;
            match parsed.command {
                cmd::READ_FLASH => {
                    let n = (pkt[5] & 0x7F) as usize;
                    let addr = parsed.addr as usize;
                    resp[1] = cmd::READ_FLASH;
                    resp[3] = pkt[3];
                    resp[4] = pkt[4];
                    resp[6..6 + n].copy_from_slice(&st.flash[addr..addr + n]);
                }
                cmd::WRITE_FLASH => {
                    let n = (pkt[5] & 0x7F) as usize;
                    let addr = parsed.addr as usize;
                    st.flash[addr..addr + n].copy_from_slice(&parsed.payload[..n]);
                    resp = *pkt; // firmware echoes the whole packet
                }
                cmd::READ_BATTERY => {
                    resp[1] = cmd::READ_BATTERY;
                    resp[6..8].copy_from_slice(&3900u16.to_le_bytes());
                }
                other => {
                    // generic echo for profile/version/etc. tests
                    resp[1] = other;
                    if other == cmd::SET_CURRENT_CONFIG {
                        resp[6] = parsed.payload[0];
                    }
                }
            }
            resp[16] = checksum(&resp[..16]);
            st.queue.push_back(resp.to_vec());
            Ok(())
        }

        fn read_packet(&mut self, _timeout_ms: i32) -> Result<Option<Vec<u8>>> {
            Ok(self.state.borrow_mut().queue.pop_front())
        }

        fn close(&mut self) {}

        fn reconnectable(&self) -> bool {
            true
        }

        fn reconnect(&mut self, _notify: &mut dyn FnMut(&str)) -> Result<()> {
            self.state.borrow_mut().reconnects += 1;
            Ok(())
        }
    }

    fn make() -> Device<FakeTransport> {
        let fake = FakeTransport::new();
        let mut d = Device::new(fake);
        d.retries = 2;
        d.timeout_ms = 10;
        d
    }

    #[test]
    fn report_rate_roundtrip_and_reconnect() {
        let fake = FakeTransport::new();
        fake.state.borrow_mut().die_on_rate_write = true;
        let mut d = Device::new(fake.clone());
        d.retries = 2;
        d.timeout_ms = 10;
        d.set_report_rate_hz(250).unwrap();
        assert!(fake.state.borrow().reconnects > 0, "reconnect not used");
        assert_eq!(d.get_report_rate_code().unwrap(), 4);
        d.set_report_rate_hz(8000).unwrap();
        assert_eq!(d.get_report_rate_hz().unwrap(), Some(8000));
    }

    #[test]
    fn sensor_settings_and_macros() {
        let mut d = make();
        d.set_lod(Lod::Mm2).unwrap();
        assert_eq!(d.get_lod().unwrap(), Some(Lod::Mm2));
        d.set_sleep_seconds(300).unwrap();
        assert_eq!(d.get_sleep_seconds().unwrap(), 300);
        d.set_angle_mode(-12).unwrap();
        assert_eq!(d.get_angle_mode().unwrap(), -12);
        d.set_bool(BoolSetting::AngleSnapping, true).unwrap();
        assert!(d.get_bool(BoolSetting::AngleSnapping).unwrap());
        d.set_bool(BoolSetting::Ripple, true).unwrap();
        assert!(d.get_bool(BoolSetting::Ripple).unwrap());
        d.set_sensor_mode(SensorMode::Corded).unwrap();
        assert_eq!(d.get_sensor_mode().unwrap(), 2);
        d.write_key(3, [1, 16, 0]).unwrap();
        let keys = d.read_keys().unwrap();
        assert_eq!(keys[3].triple(), [1, 16, 0]);
        d.write_macro(
            0,
            "Test",
            &[
                MacroEvent::key(MacroAction::Down, 4, 10),
                MacroEvent::key(MacroAction::Up, 4, 50),
            ],
        )
        .unwrap();
        let m = d.read_macro(0).unwrap();
        assert!(m.valid && m.name == "Test" && m.count == 2);
        assert_eq!(m.events[0].action, MacroAction::Down);
        assert_eq!(m.events[0].code, 4);
        assert_eq!(m.events[1].delay, 50);
    }

    #[test]
    fn dpi_grade_and_values() {
        let mut d = make();
        assert_eq!(d.get_current_dpi_grade().unwrap(), 2);
        d.set_current_dpi_grade(5).unwrap();
        assert_eq!(d.get_current_dpi_grade().unwrap(), 5);
        let vals = d.get_dpi_values().unwrap();
        assert_eq!(
            vals.iter().map(|v| v.a).collect::<Vec<_>>(),
            vec![400, 800, 1600, 3200, 6400, 6400, 6000, 8000]
        );
        assert_eq!(
            vals.iter().map(|v| v.dpi).collect::<Vec<_>>(),
            vec![
                Some(400),
                Some(800),
                Some(1600),
                Some(3200),
                Some(6400),
                Some(6400),
                Some(6000),
                Some(8000)
            ]
        );
        d.set_dpi_value(1, 900, None).unwrap();
        let after = d.get_dpi_values().unwrap();
        assert_eq!(after[1].a, 900);
        assert_eq!(after[1].b, 800); // preserved
    }

    #[test]
    fn battery_and_read_all() {
        let mut d = make();
        let b = d.get_battery().unwrap();
        assert_eq!(b.mv, Some(3900));
        assert_eq!(b.percent_from_mv, Some(50));
        let state = d.read_all("fake".into(), true).unwrap();
        assert_eq!(state.rate_hz, Some(1000));
        assert_eq!(state.grade, 2);
        assert_eq!(state.keys.len(), 16);
        assert_eq!(state.macros.len(), 16);
    }
}
