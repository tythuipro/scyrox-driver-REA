//! ScyRox HID wire protocol, ported from `scyrox.py` (reverse engineered
//! from the official `HIDUsb.dll`; see README.md for evidence).
//!
//! 17-byte numbered HID reports, Report ID 0x08:
//! ```text
//! [0]    0x08                     Report ID (also first wire byte)
//! [1]    command
//! [2]    0x00                     (always 0 on the wire)
//! [3]    addr high / 0            flash commands (7/8); else 0
//! [4]    addr low  / 0
//! [5]    payload length           (bit 7 = encrypted-link flag, normally clear)
//! [6..15] payload                 (max 10 bytes/packet)
//! [16]   checksum = (0x55 - sum(bytes[0..15])) & 0xff
//! ```
//! Flash records are value byte(s) followed by that same checksum byte
//! over the value bytes only.

use serde::{Deserialize, Serialize};

pub const VID: u16 = 0x3554;
/// USB PIDs from shipped `usersetting/Config.ini` [Option] (base64-decoded):
/// 0xF5F6/0xF515 USB, 0xF5F4/0xF517 wireless, 0xF5F7 8K wireless.
pub const PIDS: [u16; 5] = [0xF5F6, 0xF515, 0xF5F4, 0xF517, 0xF5F7];
pub const REPORT_ID: u8 = 0x08;
pub const PACKET_LEN: usize = 17;
pub const MAX_PAYLOAD: usize = 10;

/// Wire command byte (byte 1).
// All DLL commands are ported even where the GUI does not send them yet.
#[allow(dead_code)]
pub mod cmd {
    pub const READ_CID_MID: u8 = 0x01;
    pub const SET_PC_DRIVER_STATUS: u8 = 0x02;
    pub const READ_ONLINE: u8 = 0x03;
    pub const READ_BATTERY: u8 = 0x04;
    pub const ENTER_DONGLE_PAIR_ONLY_CID: u8 = 0x05;
    pub const READ_DONGLE_PAIR_STATUS: u8 = 0x06;
    pub const WRITE_FLASH: u8 = 0x07;
    pub const READ_FLASH: u8 = 0x08;
    pub const SET_CLEAR_SETTING: u8 = 0x09;
    pub const STATUS_PUSH: u8 = 0x0A;
    pub const SET_VID_PID: u8 = 0x0B;
    pub const ENTER_USB_UPDATE_MODE: u8 = 0x0D;
    pub const READ_CONFIG: u8 = 0x0E;
    pub const SET_CURRENT_CONFIG: u8 = 0x0F;
    pub const ENTER_MTK_MODE: u8 = 0x11;
    pub const READ_VERSION: u8 = 0x12;
    pub const SET_LONG_RANGE_MODE: u8 = 0x16;
    pub const GET_LONG_RANGE_MODE: u8 = 0x17;
    pub const SET_MOUSE_SERIAL_NUMBER: u8 = 0x1F;
    pub const GET_MOUSE_SERIAL_NUMBER: u8 = 0x20;
    pub const GET_RSSI: u8 = 0x2B;
}

/// Flash (NVRAM) addresses, verified in HIDUsb.dll.
#[allow(dead_code)]
pub mod flash {
    pub const REPORT_RATE: u16 = 0x0000; // u8 record: rate code, checksum
    pub const DPI_COUNT: u16 = 0x0002; // u8 record, default 6
    pub const CURRENT_DPI: u16 = 0x0004; // u8 record: grade index 0..7
    pub const DPI_REGS: u16 = 0x000C; // stride 4: [reg_x, reg_y, byte2, chk]; DPI=(reg+1)*50
    pub const DPI_COLORS: u16 = 0x002C; // stride 4: [r, g, b, chk] LED colour per grade
    pub const SENSOR_MODE: u16 = 0x004C; // u8 record (struct+0x90); see SensorMode
    pub const SENSOR_MODE_ENABLE: u16 = 0x0052; // u8 record (struct+0x93)
    pub const KEYS: u16 = 0x0060; // 16 records, stride 4: [type, code, sub, chk]
    pub const LOD: u16 = 0x000A;
    pub const DEBOUNCE: u16 = 0x00A9; // Key Response Time, parser default 8
    pub const RIPPLE: u16 = 0x00AB; // inferred, see README
    pub const SLEEP_A: u16 = 0x00AD;
    pub const ANGLE_SNAPPING: u16 = 0x00AF;
    pub const MOTION_SYNC: u16 = 0x00B1; // inferred
    pub const TWENTY_K: u16 = 0x00B5; // inferred
    pub const SLEEP_B: u16 = 0x00B7;
    pub const COMPETITION: u16 = 0x00B9; // inferred ("Highest Performance")
    pub const ANGLE_MODE: u16 = 0x00BD; // signed byte, -30..30
    pub const ANGLE_MODE_ON: u16 = 0x00BF; // companion byte, written 1
    pub const MACROS: u16 = 0x0300; // 16 records, stride 0x180
    pub const DPI_VALUES: u16 = 0x1B00; // 8 records, stride 6: u16,u16,u8,chk
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScyroxError(pub String);

impl std::fmt::Display for ScyroxError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}
impl std::error::Error for ScyroxError {}

pub type Result<T> = std::result::Result<T, ScyroxError>;

pub fn err<T>(msg: impl Into<String>) -> Result<T> {
    Err(ScyroxError(msg.into()))
}

pub fn checksum(data: &[u8]) -> u8 {
    let mut sum = 0u8;
    for &b in data {
        sum = sum.wrapping_add(b);
    }
    0x55u8.wrapping_sub(sum)
}

fn seal(mut pkt: [u8; PACKET_LEN]) -> [u8; PACKET_LEN] {
    pkt[16] = checksum(&pkt[..16]);
    pkt
}

pub fn build_generic(command: u8, payload: &[u8], encrypted: bool) -> Result<[u8; PACKET_LEN]> {
    if payload.len() > MAX_PAYLOAD {
        return err("payload max 10 bytes");
    }
    let mut pkt = [0u8; PACKET_LEN];
    pkt[0] = REPORT_ID;
    pkt[1] = command;
    pkt[5] = payload.len() as u8 | if encrypted { 0x80 } else { 0 };
    pkt[6..6 + payload.len()].copy_from_slice(payload);
    Ok(seal(pkt))
}

pub fn build_read_flash(addr: u16, length: usize, encrypted: bool) -> Result<[u8; PACKET_LEN]> {
    if !(1..=MAX_PAYLOAD).contains(&length) {
        return err("read length 1..10");
    }
    let mut pkt = [0u8; PACKET_LEN];
    pkt[0] = REPORT_ID;
    pkt[1] = cmd::READ_FLASH;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = addr as u8;
    pkt[5] = length as u8 | if encrypted { 0x80 } else { 0 };
    Ok(seal(pkt))
}

pub fn build_write_flash(addr: u16, record: &[u8], encrypted: bool) -> Result<[u8; PACKET_LEN]> {
    if record.is_empty() || record.len() > MAX_PAYLOAD {
        return err("record length 1..10");
    }
    let mut pkt = [0u8; PACKET_LEN];
    pkt[0] = REPORT_ID;
    pkt[1] = cmd::WRITE_FLASH;
    pkt[3] = (addr >> 8) as u8;
    pkt[4] = addr as u8;
    pkt[5] = record.len() as u8 | if encrypted { 0x80 } else { 0 };
    pkt[6..6 + record.len()].copy_from_slice(record);
    Ok(seal(pkt))
}

pub fn record_u8(value: u8) -> [u8; 2] {
    [value, checksum(&[value])]
}

pub fn record_bytes(values: &[u8]) -> Vec<u8> {
    let mut out = values.to_vec();
    out.push(checksum(values));
    out
}

pub fn check_packet(pkt: &[u8]) -> bool {
    pkt.len() == PACKET_LEN && pkt[0] == REPORT_ID && pkt[16] == checksum(&pkt[..16])
}

/// Parsed response: (command, flash addr or 0 for generic cmds, payload bytes 6..15).
pub struct Parsed {
    pub command: u8,
    pub addr: u16,
    pub payload: [u8; MAX_PAYLOAD],
}

pub fn parse_response(pkt: &[u8]) -> Result<Parsed> {
    if pkt.len() != PACKET_LEN {
        return err(format!("short packet {}", pkt.len()));
    }
    if pkt[0] != REPORT_ID {
        return err(format!("bad report id {:#x}", pkt[0]));
    }
    if pkt[16] != checksum(&pkt[..16]) {
        return err("bad packet checksum");
    }
    let addr = if pkt[1] == cmd::READ_FLASH || pkt[1] == cmd::WRITE_FLASH {
        ((pkt[3] as u16) << 8) | pkt[4] as u16
    } else {
        0
    };
    let mut payload = [0u8; MAX_PAYLOAD];
    payload.copy_from_slice(&pkt[6..16]);
    Ok(Parsed {
        command: pkt[1],
        addr,
        payload,
    })
}

// ---- report rate -----------------------------------------------------------
// Code -> Hz verified from SensorRate UI handlers (125..8000 highlighted
// labels) and live cross-checks: code 4 = 250 Hz, code 1 = 1000 Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportRate {
    Hz125,
    Hz250,
    Hz500,
    Hz1000,
    Hz2000,
    Hz4000,
    Hz8000,
}

pub const REPORT_RATES: [ReportRate; 7] = [
    ReportRate::Hz125,
    ReportRate::Hz250,
    ReportRate::Hz500,
    ReportRate::Hz1000,
    ReportRate::Hz2000,
    ReportRate::Hz4000,
    ReportRate::Hz8000,
];

impl ReportRate {
    pub fn code(self) -> u8 {
        match self {
            ReportRate::Hz125 => 8,
            ReportRate::Hz250 => 4,
            ReportRate::Hz500 => 2,
            ReportRate::Hz1000 => 1,
            ReportRate::Hz2000 => 16,
            ReportRate::Hz4000 => 32,
            ReportRate::Hz8000 => 64,
        }
    }
    pub fn hz(self) -> u16 {
        match self {
            ReportRate::Hz125 => 125,
            ReportRate::Hz250 => 250,
            ReportRate::Hz500 => 500,
            ReportRate::Hz1000 => 1000,
            ReportRate::Hz2000 => 2000,
            ReportRate::Hz4000 => 4000,
            ReportRate::Hz8000 => 8000,
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        REPORT_RATES.iter().copied().find(|r| r.code() == code)
    }
    pub fn from_hz(hz: u16) -> Option<Self> {
        REPORT_RATES.iter().copied().find(|r| r.hz() == hz)
    }
}

// ---- LOD / sleep / sensor mode --------------------------------------------
/// Encoding verified in SensorLOD handler: combo [0.7mm, 1mm, 2mm] -> [3, 1, 2].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lod {
    Mm07,
    Mm1,
    Mm2,
}

pub const LODS: [Lod; 3] = [Lod::Mm07, Lod::Mm1, Lod::Mm2];

impl Lod {
    pub fn code(self) -> u8 {
        match self {
            Lod::Mm07 => 3,
            Lod::Mm1 => 1,
            Lod::Mm2 => 2,
        }
    }
    pub fn mm(self) -> f32 {
        match self {
            Lod::Mm07 => 0.7,
            Lod::Mm1 => 1.0,
            Lod::Mm2 => 2.0,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Lod::Mm07 => "0.7mm",
            Lod::Mm1 => "1mm",
            Lod::Mm2 => "2mm",
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        LODS.iter().copied().find(|l| l.code() == code)
    }
    pub fn from_mm(mm: f32) -> Option<Self> {
        LODS.iter().copied().find(|l| l.mm() == mm)
    }
}

/// Sleep codes = seconds / 10, written to flash 0xad and 0xb7.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SleepTime {
    Sec10,
    Sec30,
    Min1,
    Min5,
    Min10,
    Min30,
}

pub const SLEEPS: [SleepTime; 6] = [
    SleepTime::Sec10,
    SleepTime::Sec30,
    SleepTime::Min1,
    SleepTime::Min5,
    SleepTime::Min10,
    SleepTime::Min30,
];

impl SleepTime {
    pub fn code(self) -> u8 {
        (self.seconds() / 10) as u8
    }
    pub fn seconds(self) -> u16 {
        match self {
            SleepTime::Sec10 => 10,
            SleepTime::Sec30 => 30,
            SleepTime::Min1 => 60,
            SleepTime::Min5 => 300,
            SleepTime::Min10 => 600,
            SleepTime::Min30 => 1800,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SleepTime::Sec10 => "10 seconds",
            SleepTime::Sec30 => "30 seconds",
            SleepTime::Min1 => "1 minute",
            SleepTime::Min5 => "5 minutes",
            SleepTime::Min10 => "10 minutes",
            SleepTime::Min30 => "30 minutes",
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        SLEEPS.iter().copied().find(|s| s.code() == code)
    }
    pub fn from_seconds(seconds: u16) -> Option<Self> {
        SLEEPS.iter().copied().find(|s| s.seconds() == seconds)
    }
}

/// Sensor mode group (struct +0x90/+0x93): setter writes enable = (mode != 0)
/// at 0x52 and mode at 0x4c. Labels inferred from ModeSelectDes (LP/HP/corded).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SensorMode {
    Lp,
    Hp,
    Corded,
}

pub const SENSOR_MODES: [SensorMode; 3] = [SensorMode::Lp, SensorMode::Hp, SensorMode::Corded];

impl SensorMode {
    pub fn code(self) -> u8 {
        match self {
            SensorMode::Lp => 0,
            SensorMode::Hp => 1,
            SensorMode::Corded => 2,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            SensorMode::Lp => "LP",
            SensorMode::Hp => "HP",
            SensorMode::Corded => "Corded",
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        SENSOR_MODES.iter().copied().find(|m| m.code() == code)
    }
}

/// Boolean u8-record settings. Ripple / Motion Sync / 20K / Competition are
/// inferred from the DLL parser/setter layout (see README confidence notes);
/// Angle Snapping encoding is verified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BoolSetting {
    AngleSnapping,
    Ripple,
    MotionSync,
    TwentyK,
    Competition,
}

impl BoolSetting {
    pub fn addr(self) -> u16 {
        match self {
            BoolSetting::AngleSnapping => flash::ANGLE_SNAPPING,
            BoolSetting::Ripple => flash::RIPPLE,
            BoolSetting::MotionSync => flash::MOTION_SYNC,
            BoolSetting::TwentyK => flash::TWENTY_K,
            BoolSetting::Competition => flash::COMPETITION,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            BoolSetting::AngleSnapping => "Angle Snapping",
            BoolSetting::Ripple => "Ripple Control",
            BoolSetting::MotionSync => "Motion Sync",
            BoolSetting::TwentyK => "20K",
            BoolSetting::Competition => "Highest Performance",
        }
    }
    pub fn inferred(self) -> bool {
        !matches!(self, BoolSetting::AngleSnapping)
    }
}

// ---- battery ---------------------------------------------------------------
/// mV thresholds from shipped `usersetting/Config.ini` BatteryParam
/// (3050..4110 mV), interpreted as 0%..100% in 5% steps.
pub const BATTERY_MV_THRESHOLDS: [u16; 21] = [
    3050, 3170, 3230, 3300, 3600, 3660, 3720, 3760, 3800, 3840, 3880, 3920, 3940, 3960, 3980, 4000,
    4020, 4040, 4060, 4080, 4110,
];

pub fn battery_percent_from_mv(mv: u16) -> u8 {
    let idx = BATTERY_MV_THRESHOLDS.iter().filter(|&&t| mv >= t).count() as i32 - 1;
    (idx * 5).clamp(0, 100) as u8
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BatteryInfo {
    pub percent_first_byte: Option<u8>,
    pub mv: Option<u16>,
    pub percent_from_mv: Option<u8>,
    pub raw: [u8; MAX_PAYLOAD],
}

impl BatteryInfo {
    /// Mirrors the Python heuristics: raw always reported; first byte as
    /// direct percent when <= 100 (observed live: 95 on the tested dongle);
    /// else first plausible LE mV window at offsets 0,2,4,6,8.
    pub fn parse(payload: &[u8; MAX_PAYLOAD]) -> Self {
        let mut info = BatteryInfo {
            raw: *payload,
            ..Default::default()
        };
        if payload[0] <= 100 {
            info.percent_first_byte = Some(payload[0]);
        }
        for off in (0..MAX_PAYLOAD - 1).step_by(2) {
            let mv = u16::from_le_bytes([payload[off], payload[off + 1]]);
            if (2800..=4300).contains(&mv) {
                info.mv = Some(mv);
                info.percent_from_mv = Some(battery_percent_from_mv(mv));
                break;
            }
        }
        info
    }
    pub fn percent(self) -> Option<u8> {
        self.percent_first_byte.or(self.percent_from_mv)
    }
}

// ---- buttons / keys ---------------------------------------------------------
/// Programmable physical buttons, flash 0x60 + i*4 records [type, code, sub].
/// Order/names from the Python GUI (idx 3 = rear side, idx 4 = front side).
pub const PHYSICAL_BUTTONS: [&str; 6] = [
    "Left Click",
    "Right Click",
    "Wheel Click",
    "Rear Side (Forward)",
    "Front Side (Firepower)",
    "Bottom (DPI)",
];

/// Remappable functions: name -> (type, code, sub). "Macro" is special:
/// written as [6, button_index, macro_slot] (see GUI send path).
pub const FUNCTIONS: [(&str, [u8; 3]); 14] = [
    ("Left Click", [1, 1, 0]),
    ("Right Click", [1, 2, 0]),
    ("Wheel Click", [1, 4, 0]),
    ("Back", [1, 8, 0]),
    ("Forward", [1, 16, 0]),
    ("Disable", [0, 0, 0]),
    ("Scroll Left", [3, 1, 0]),
    ("Scroll Right", [3, 2, 0]),
    ("DPI Loop", [2, 1, 0]),
    ("DPI Switch", [2, 2, 0]),
    ("DPI Lock", [2, 3, 0]),
    ("Firepower", [4, 10, 0]),
    ("Polling Rate Switch", [7, 0, 0]),
    ("Macro", [6, 0, 0]),
];

pub fn function_name(triple: [u8; 3]) -> Option<&'static str> {
    FUNCTIONS.iter().find(|(_, t)| *t == triple).map(|(n, _)| *n)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyRecord {
    pub index: usize,
    pub type_: u8,
    pub code: u8,
    pub sub: u8,
    pub checksum_ok: bool,
}

impl KeyRecord {
    pub fn triple(self) -> [u8; 3] {
        [self.type_, self.code, self.sub]
    }
}

// ---- macros -----------------------------------------------------------------
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroAction {
    Down,
    Up,
    Press,
}

impl MacroAction {
    pub fn bits(self) -> u8 {
        match self {
            MacroAction::Down => 0x80,
            MacroAction::Up => 0x40,
            MacroAction::Press => 0x00,
        }
    }
    pub fn from_bits(b: u8) -> Self {
        match b & 0xC0 {
            0x80 => MacroAction::Down,
            0x40 => MacroAction::Up,
            _ => MacroAction::Press,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            MacroAction::Down => "down",
            MacroAction::Up => "up",
            MacroAction::Press => "press",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MacroEventKind {
    Key,
    Mouse,
}

/// One 5-byte macro event: [action|code_lo, b1, b2, delay_hi, delay_lo].
/// For mouse events `code` is the button bit (stored in code_lo, b1=b2=0);
/// for key events `code` is the HID usage (b1) and `b2` is preserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacroEvent {
    pub action: MacroAction,
    pub kind: MacroEventKind,
    pub code: u16,
    pub b2: u8,
    pub delay: u16,
}

impl MacroEvent {
    pub fn key(action: MacroAction, hid_usage: u8, delay: u16) -> Self {
        MacroEvent {
            action,
            kind: MacroEventKind::Key,
            code: hid_usage as u16,
            b2: 0,
            delay,
        }
    }
    pub fn mouse(action: MacroAction, button_bit: u16, delay: u16) -> Self {
        MacroEvent {
            action,
            kind: MacroEventKind::Mouse,
            code: button_bit,
            b2: 0,
            delay,
        }
    }
    pub fn describe(self) -> String {
        match self.kind {
            MacroEventKind::Mouse => format!("{} mouse btn {} (+{}ms)", self.action.label(), self.code, self.delay),
            MacroEventKind::Key => {
                if self.code == 0 {
                    format!("{} delay-only (+{}ms)", self.action.label(), self.delay)
                } else {
                    format!("{} key {} (+{}ms)", self.action.label(), self.code, self.delay)
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroData {
    pub index: usize,
    pub name: String,
    pub count: usize,
    pub valid: bool,
    pub events: Vec<MacroEvent>,
}

/// Cycle/loop options recorded by the editor. No loop field exists in the
/// flash macro record (verified in `MacroKeyToBuffer`), so these stay in a
/// local JSON sidecar and do not transfer to the mouse yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoopMode {
    #[serde(rename = "until_released")]
    UntilReleased,
    #[serde(rename = "until_any")]
    UntilAnyKeyPressed,
    #[serde(rename = "until_again")]
    UntilPressedAgain,
    #[serde(rename = "times")]
    CycleTimes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoopSettings {
    pub mode: LoopMode,
    pub times: u8,
    pub interval: u8,
}

impl Default for LoopSettings {
    fn default() -> Self {
        LoopSettings {
            mode: LoopMode::CycleTimes,
            times: 1,
            interval: 10,
        }
    }
}

// ---- DPI ---------------------------------------------------------------------
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpiEntry {
    pub grade: usize,
    pub dpi: Option<u16>,
    pub dpi_y: Option<u16>,
    pub reg_x: u8,
    pub reg_y: u8,
    pub color: Option<[u8; 3]>,
    pub a: u16,
    pub b: u16,
    pub flag: u8,
    pub checksum_ok: bool,
    pub reg_checksum_ok: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_layout() {
        let p = build_read_flash(0x1B00, 10, false).unwrap();
        assert_eq!(p[0], 8);
        assert_eq!(p[1], 8);
        assert_eq!(p[3], 0x1B);
        assert_eq!(p[4], 0x00);
        assert_eq!(p[5], 10);
        assert!(check_packet(&p));
        assert_eq!(record_u8(8), [8, (0x55u8).wrapping_sub(8)]);
        let w = build_write_flash(0, &record_u8(1), false).unwrap();
        assert_eq!(w[1], 7);
        assert_eq!(w[5], 2);
        assert!(check_packet(&w));
    }

    #[test]
    fn bad_checksum_detected() {
        let mut bad = build_read_flash(0, 1, false).unwrap();
        bad[6] ^= 0xFF;
        assert!(!check_packet(&bad));
    }

    #[test]
    fn rate_codes_roundtrip() {
        assert_eq!(ReportRate::from_hz(250).unwrap().code(), 4);
        assert_eq!(ReportRate::from_code(1).unwrap().hz(), 1000);
        assert_eq!(ReportRate::from_code(64).unwrap().hz(), 8000);
        assert_eq!(ReportRate::from_hz(125).unwrap().code(), 8);
    }

    #[test]
    fn lod_sleep_sensor_encodings() {
        assert_eq!(Lod::Mm07.code(), 3);
        assert_eq!(Lod::Mm1.code(), 1);
        assert_eq!(Lod::Mm2.code(), 2);
        assert_eq!(SleepTime::Min5.code(), 30);
        assert_eq!(SleepTime::from_code(180).unwrap().seconds(), 1800);
        assert_eq!(SensorMode::Corded.code(), 2);
    }

    #[test]
    fn battery_mv() {
        let mut p = [0u8; 10];
        p[0..2].copy_from_slice(&3900u16.to_le_bytes());
        let info = BatteryInfo::parse(&p);
        assert_eq!(info.mv, Some(3900));
        assert_eq!(info.percent_from_mv, Some(50));
    }
}
