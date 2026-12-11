//! egui GUI, modelled on the official Scyrox driver UI and the Python
//! PySide6 GUI (`scyrox_gui.py`). All HID I/O goes to the worker thread
//! in `worker.rs`; this file never touches hidapi directly.
//!
//! Palette: obsidian `#121216` background, `#1A1A22` cards with 1px
//! `#2A2A35` borders, `#F4E04D` Scyrox yellow accents, `#28E070` green
//! battery bar, `#E8E8ED` primary text, `#8E8E9A` muted labels.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::Instant;

use eframe::egui;
use egui::{
    Align2, Button, Color32, ComboBox, DragValue, Frame, Margin, Pos2, Rect, Rounding, Sense,
    Slider, Stroke, Ui, Vec2,
};

use crate::device::DeviceState;
use crate::protocol::*;
use crate::worker::{spawn_worker, Command, Event};

// OpenMouse design tokens (src/styles/tokens.css): runtime theme sets.
// Derived surfaces: surface-3 tint 9%, well shade 26%, line-1 tint 7%, line-2 tint 11% over ink-1.
#[derive(Debug, Clone, Copy)]
struct Theme {
    ink0: Color32,
    ink1: Color32,
    solid1: Color32,
    solid2: Color32,
    surface3: Color32,
    well: Color32,
    line1: Color32,
    line2: Color32,
    text1: Color32,
    text2: Color32,
    text3: Color32,
    text4: Color32,
    accent: Color32,
    on_accent: Color32,
    bad: Color32,
    warn: Color32,
}

const THEME_KEYS: [&str; 13] = [
    "emerald", "matt", "oled", "violet", "ice", "ember", "mono", "miku",
    "catppuccin-mocha", "catppuccin-macchiato", "catppuccin-frappe", "nier-automata", "light",
];

fn theme_display(key: &str) -> &'static str {
    match key {
        "emerald" => "Emerald",
        "matt" => "Matt",
        "oled" => "OLED",
        "violet" => "Violet",
        "ice" => "Ice",
        "ember" => "Ember",
        "mono" => "Mono",
        "miku" => "Miku",
        "catppuccin-mocha" => "Catppuccin Mocha",
        "catppuccin-macchiato" => "Catppuccin Macchiato",
        "catppuccin-frappe" => "Catppuccin Frappé",
        "nier-automata" => "NieR: Automata",
        "light" => "Light",
        _ => "Emerald",
    }
}

fn tc(hex: u32) -> Color32 {
    Color32::from_rgb(((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8)
}

fn tmix(base: Color32, over: (u8, u8, u8), a: f32) -> Color32 {
    let m = |b: u8, o: u8| (b as f32 * (1.0 - a) + o as f32 * a).round() as u8;
    Color32::from_rgb(m(base.r(), over.0), m(base.g(), over.1), m(base.b(), over.2))
}

impl Theme {
    #[allow(clippy::too_many_arguments)]
    fn make(
        ink0: u32, ink1: u32, solid1: u32, solid2: u32,
        tint: (u8, u8, u8), shade: (u8, u8, u8),
        text1: u32, text2: u32, text3: u32, text4: u32,
        accent: u32, on_accent: u32, bad: u32, warn: u32,
    ) -> Self {
        let (i0, i1) = (tc(ink0), tc(ink1));
        Theme {
            ink0: i0,
            ink1: i1,
            solid1: tc(solid1),
            solid2: tc(solid2),
            surface3: tmix(i1, tint, 0.09),
            well: tmix(i1, shade, 0.26),
            line1: tmix(i1, tint, 0.07),
            line2: tmix(i1, tint, 0.11),
            text1: tc(text1),
            text2: tc(text2),
            text3: tc(text3),
            text4: tc(text4),
            accent: tc(accent),
            on_accent: tc(on_accent),
            bad: tc(bad),
            warn: tc(warn),
        }
    }

    fn emerald() -> Self {
        Self::make(0x08090A, 0x0C0D0F, 0x141618, 0x1B1E21, (214, 228, 240), (0, 0, 0),
            0xEEF0F2, 0xAAB0B7, 0x7F858D, 0x565B63, 0x5DDE89, 0x07160E, 0xFF6B6B, 0xF2B84B)
    }

    fn by_name(name: &str) -> Self {
        match name {
            "matt" => Self::make(0x0A0908, 0x0F0D0C, 0x171513, 0x201D1A, (240, 226, 214), (0, 0, 0),
                0xF3EFEB, 0xB4ADA6, 0x8A827A, 0x5E5751, 0xF5975C, 0x1A0E06, 0xFF6F6B, 0xF2C14B),
            "oled" => {
                let mut t = Self::make(0x000000, 0x000000, 0x090909, 0x141414, (255, 255, 255), (0, 0, 0),
                    0xF2F2F2, 0xB8B8B8, 0x929292, 0x666666, 0xEEEEEE, 0x000000, 0xFF6B6B, 0xF2B84B);
                t.surface3 = tc(0x151515);
                t
            }
            "violet" => Self::make(0x09080C, 0x0E0C13, 0x16141D, 0x1F1C28, (222, 214, 255), (0, 0, 0),
                0xEFEDF7, 0xAFABC0, 0x847F97, 0x5B576C, 0xA78BFA, 0x130B25, 0xFF6F86, 0xF2C14B),
            "ice" => Self::make(0x07090B, 0x0A0E11, 0x121820, 0x19212B, (205, 228, 245), (0, 0, 0),
                0xEDF3F7, 0xA6B2BD, 0x7A8692, 0x535E69, 0x67D8FF, 0x06161D, 0xFF6F7A, 0xF2C14B),
            "ember" => Self::make(0x0B0807, 0x110C0A, 0x1A1411, 0x241C18, (255, 222, 205), (0, 0, 0),
                0xF6EFEB, 0xBBACA4, 0x8F8077, 0x625750, 0xFF9B62, 0x211006, 0xFF6B6B, 0xF2C14B),
            "mono" => Self::make(0x09090A, 0x0D0D0E, 0x161617, 0x1F1F21, (232, 232, 236), (0, 0, 0),
                0xF1F1F3, 0xABABB1, 0x808087, 0x58585E, 0xF1F1F3, 0x09090B, 0xFF7A7A, 0xE9C46A),
            "miku" => Self::make(0x061012, 0x0A1719, 0x102226, 0x162D32, (190, 240, 236), (0, 0, 0),
                0xE7F7F6, 0xA2C4C1, 0x739996, 0x4D6E6B, 0x39C5BB, 0x031413, 0xFF6F9A, 0xF2C96B),
            "catppuccin-mocha" => Self::make(0x11111B, 0x1E1E2E, 0x181825, 0x313244, (205, 214, 244), (8, 8, 16),
                0xCDD6F4, 0xBAC2DE, 0x9399B2, 0x6C7086, 0xCBA6F7, 0x1E1E2E, 0xF38BA8, 0xF9E2AF),
            "catppuccin-macchiato" => Self::make(0x181926, 0x24273A, 0x1E2030, 0x363A4F, (202, 211, 245), (8, 8, 16),
                0xCAD3F5, 0xB8C0E0, 0x939AB2, 0x737994, 0xC6A6F6, 0x1E2030, 0xED8796, 0xE5C94B),
            "catppuccin-frappe" => Self::make(0x232634, 0x303446, 0x292C3C, 0x414559, (198, 208, 245), (8, 8, 16),
                0xC6D0F5, 0xB5BFE2, 0xA5ADCE, 0x737994, 0xCA9EE6, 0x1E2030, 0xE78284, 0xE5C94B),
            "nier-automata" => Self::make(0x282620, 0x2F2D26, 0x36342C, 0x403E35, (209, 205, 183), (0, 0, 0),
                0xDAD6C0, 0xBDB9A4, 0xA4A08C, 0x7F7C6C, 0xD1CDB7, 0x2F2D26, 0xD47A65, 0xB5B096),
            "light" => {
                let i1 = tc(0xF2F2EF);
                Theme {
                    ink0: tc(0xFBFBF9),
                    ink1: i1,
                    solid1: tc(0xFFFFFF),
                    solid2: tc(0xFFFFFF),
                    surface3: tc(0xECECE8),
                    well: tmix(i1, (30, 30, 24), 0.045),
                    line1: tmix(i1, (30, 30, 24), 0.08),
                    line2: tmix(i1, (30, 30, 24), 0.13),
                    text1: tc(0x17181A),
                    text2: tc(0x45484E),
                    text3: tc(0x63676E),
                    text4: tc(0x9A9EA5),
                    accent: tc(0xC4581F),
                    on_accent: tc(0xFFFFFF),
                    bad: tc(0xC42B33),
                    warn: tc(0x8A5A00),
                }
            }
            _ => Self::emerald(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Overview,
    Performance,
    Buttons,
    Advanced,
    Profiles,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DelayMode {
    Auto,
    Default,
}

pub struct ScyroxApp {
    tx: Sender<Command>,
    rx: Receiver<Event>,
    tab: Tab,
    status: String,
    busy: bool,
    reconnecting: bool,
    connected: bool,
    snapshot: Option<Box<DeviceState>>,

    // Local mirrors of device state (optimistic UI state).
    profile: usize,
    rate_hz: u16,
    grade: usize,
    dpi_count: usize,
    dpi_values: [u16; 8],
    debounce: i32,
    angle: i32,
    motion_sync: bool,
    competition: bool,
    snap: bool,
    ripple: bool,
    twenty_k: bool,
    lod: Lod,
    sleep: SleepTime,
    sensor_mode: SensorMode,
    keys: [[u8; 3]; 6],
    macro_slots: [u8; 6],
    macros: Vec<MacroData>,
    macros_loaded: bool,
    macros_loading: bool,

    // Mouse diagram remap popup.
    selected_button: Option<usize>,
    popup_macro_slot: u8,

    // Macro editor.
    selected_macro: usize,
    macro_dirty: bool,
    macro_name: String,
    editor_events: Vec<MacroEvent>,
    selected_event: Option<usize>,
    recording: bool,
    recorder_focused: bool,
    recorder_rect: Rect,
    last_record: Option<Instant>,
    delay_mode: DelayMode,
    default_delay: u32,
    loop_settings: LoopSettings,
    insert_kind: String,
    insert_text: String,
    assign_button: usize,

    confirm_restore: bool,
    artwork_tex: Vec<Option<egui::TextureHandle>>,
    artwork_idx: usize,
    sidebar_collapsed: bool,
    help_open: bool,
    battery_history: Vec<(i64, u8)>,
    ascii_seed: (f32, f32),
    ascii_cache: Option<(usize, Vec<String>)>,
    app_start: Instant,
    theme_name: String,
    theme: Theme,
    sens_single: bool,
    diag_open: bool,
}

const DEFAULT_DPI: [u16; 8] = [400, 800, 1600, 3200, 6400, 6400, 6000, 8000];

fn config_dir() -> PathBuf {
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return PathBuf::from(x).join("scyrox");
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".config").join("scyrox");
    }
    PathBuf::from(".scyrox")
}

fn loop_settings_path() -> PathBuf {
    config_dir().join("macros.json")
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct UiPrefs {
    #[serde(default)]
    sidebar_collapsed: bool,
    #[serde(default = "default_artwork")]
    artwork: usize,
    #[serde(default)]
    theme: String,
}

fn default_artwork() -> usize {
    0
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs { sidebar_collapsed: false, artwork: 0, theme: String::new() }
    }
}

fn load_prefs() -> UiPrefs {
    std::fs::read_to_string(config_dir().join("ui.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_prefs(prefs: &UiPrefs) {
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(config_dir().join("ui.json"), serde_json::to_string(prefs).unwrap_or_default());
}

// --- ASCII field (OpenMouse shared/ascii.ts port) ---
const ASCII_RAMP: &str = " .:-=+*#%@";

fn ascii_seed_from_nanos() -> (f32, f32) {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u32)
        .unwrap_or(0x2545);
    ((n % 997) as f32 * 1.37, ((n / 997) % 991) as f32 * 0.73)
}

fn ascii_lattice(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9e3779b1) ^ (y as u32).wrapping_mul(0x85ebca77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b3c6d);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297a2d39);
    h ^= h >> 15;
    ((h & 0xffff) as f32) / 65535.0
}

fn ascii_smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

fn ascii_value_noise(x: f32, y: f32) -> f32 {
    let xf = x.floor();
    let yf = y.floor();
    let fx = ascii_smooth(x - xf);
    let fy = ascii_smooth(y - yf);
    let top = ascii_lattice(xf as i32, yf as i32) * (1.0 - fx) + ascii_lattice(xf as i32 + 1, yf as i32) * fx;
    let bot = ascii_lattice(xf as i32, yf as i32 + 1) * (1.0 - fx) + ascii_lattice(xf as i32 + 1, yf as i32 + 1) * fx;
    top * (1.0 - fy) + bot * fy
}

fn ascii_columns(viewport_width: f32) -> usize {
    let raw = (viewport_width * 0.42 / (11.0 * 0.6)) as i32;
    raw.clamp(24, 104) as usize
}

fn ascii_glow_rows(cols: usize, seed: (f32, f32)) -> Vec<String> {
    let rows = 40usize;
    let grid_rows = (14.0 * rows as f32 / (cols.max(1) as f32 * 0.43)).round().max(2.0);
    let ox = 1.02 * cols as f32;
    let oy = -0.04 * rows as f32;
    let radius = (0.62 * cols as f32) * 0.43;
    let len = ASCII_RAMP.len() as f32;
    let mut lines = Vec::with_capacity(rows);
    for y in 0..rows {
        let mut line = String::with_capacity(cols);
        for x in 0..cols {
            let dx = (x as f32 - ox) * 0.43;
            let dy = y as f32 - oy;
            let d = (dx * dx + dy * dy).sqrt() / radius;
            let glow = (1.0 - d).max(0.0).powf(1.1);
            let noise = ascii_value_noise(x as f32 / cols as f32 * 14.0 + seed.0, y as f32 / rows as f32 * grid_rows + seed.1);
            let jitter = (ascii_lattice(x as i32 + 7919, y as i32 - 104729) - 0.5) * 0.06;
            let level = glow * (0.6 + 0.4 * noise) + jitter;
            let idx = (level * len * 1.35).floor().clamp(0.0, len - 1.0) as usize;
            line.push(ASCII_RAMP.chars().nth(idx).unwrap_or(' '));
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

fn ascii_row_alpha(position: f32) -> f32 {
    let s = ((1.0 - position) / 0.45).clamp(0.0, 1.0);
    0.24 * s * s * (3.0 - 2.0 * s)
}

fn load_loop_settings() -> LoopSettings {
    std::fs::read_to_string(loop_settings_path())
        .ok()
        .and_then(|s| {
            serde_json::from_str::<serde_json::Value>(&s)
                .ok()
                .and_then(|v| v.get("loop").cloned())
                .and_then(|v| serde_json::from_value(v).ok())
        })
        .unwrap_or_default()
}

fn save_loop_settings(settings: &LoopSettings) {
    let _ = std::fs::create_dir_all(config_dir());
    let _ = std::fs::write(
        loop_settings_path(),
        serde_json::json!({ "loop": settings }).to_string(),
    );
}

/// egui Key -> USB HID usage, mirroring `qt_to_hid` in scyrox_gui.py.
fn key_to_hid(key: egui::Key) -> Option<u8> {
    use egui::Key::*;
    const LETTERS: [egui::Key; 26] = [
        A, B, C, D, E, F, G, H, I, J, K, L, M, N, O, P, Q, R, S, T, U, V, W, X, Y, Z,
    ];
    const NUMS: [egui::Key; 9] = [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
    const FKEYS: [egui::Key; 12] = [F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12];
    if let Some(i) = LETTERS.iter().position(|&k| k == key) {
        return Some(4 + i as u8);
    }
    if let Some(i) = NUMS.iter().position(|&k| k == key) {
        return Some(30 + i as u8);
    }
    if let Some(i) = FKEYS.iter().position(|&k| k == key) {
        return Some(57 + i as u8);
    }
    let usage = match key {
        Space => 44,
        Enter => 40,
        Escape => 41,
        Backspace => 42,
        Tab => 43,
        ArrowUp => 82,
        ArrowDown => 81,
        ArrowLeft => 80,
        ArrowRight => 79,
        Num0 => 39,
        _ => return None,
    };
    Some(usage)
}

fn char_to_hid(text: &str) -> Option<u8> {
    let mut chars = text.trim().chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let upper = c.to_ascii_uppercase();
    match upper {
        'A'..='Z' => Some(4 + (upper as u8 - b'A')),
        '1'..='9' => Some(30 + (upper as u8 - b'1')),
        '0' => Some(39),
        ' ' => Some(44),
        _ => None,
    }
}

impl ScyroxApp {
    fn new() -> Self {
        let (cmd_tx, cmd_rx) = channel::<Command>();
        let (ev_tx, ev_rx) = channel::<Event>();
        spawn_worker(cmd_rx, ev_tx);
        let mut app = ScyroxApp {
            tx: cmd_tx,
            rx: ev_rx,
            tab: Tab::Overview,
            status: "Starting…".to_string(),
            busy: false,
            reconnecting: false,
            connected: false,
            snapshot: None,
            profile: 0,
            rate_hz: 1000,
            grade: 2,
            dpi_count: 5,
            dpi_values: DEFAULT_DPI,
            debounce: 8,
            angle: 0,
            motion_sync: false,
            competition: false,
            snap: false,
            ripple: false,
            twenty_k: false,
            lod: Lod::Mm1,
            sleep: SleepTime::Min1,
            sensor_mode: SensorMode::Hp,
            keys: [[1, 1, 0], [1, 2, 0], [1, 4, 0], [1, 8, 0], [1, 16, 0], [2, 1, 0]],
            macro_slots: [0; 6],
            macros_loaded: false,
            macros_loading: false,
            macros: (0..16)
                .map(|i| MacroData {
                    index: i,
                    name: String::new(),
                    count: 0,
                    valid: false,
                    events: Vec::new(),
                })
                .collect(),
            selected_button: None,
            popup_macro_slot: 0,
            selected_macro: 0,
            macro_dirty: false,
            macro_name: "Macro-0".to_string(),
            editor_events: Vec::new(),
            selected_event: None,
            recording: false,
            recorder_focused: false,
            recorder_rect: Rect::ZERO,
            last_record: None,
            delay_mode: DelayMode::Auto,
            default_delay: 10,
            loop_settings: load_loop_settings(),
            insert_kind: "Key down".to_string(),
            insert_text: "A".to_string(),
            assign_button: 0,
            confirm_restore: false,
            artwork_tex: vec![None, None, None],
            artwork_idx: 0,
            sidebar_collapsed: false,
            help_open: false,
            battery_history: Vec::new(),
            ascii_seed: ascii_seed_from_nanos(),
            ascii_cache: None,
            app_start: Instant::now(),
            theme_name: String::new(),
            theme: Theme::emerald(),
            sens_single: false,
            diag_open: true,
        };
        match std::env::var("SCR_TAB").as_deref() {
            Ok("performance") => app.tab = Tab::Performance,
            Ok("buttons") => app.tab = Tab::Buttons,
            Ok("advanced") => app.tab = Tab::Advanced,
            Ok("profiles") => app.tab = Tab::Profiles,
            Ok("settings") => app.tab = Tab::Settings,
            _ => {}
        }
        let prefs = load_prefs();
        app.sidebar_collapsed = prefs.sidebar_collapsed;
        app.artwork_idx = prefs.artwork.min(2);
        app.theme_name = if prefs.theme.is_empty() { "emerald".to_string() } else { prefs.theme.clone() };
        app.theme = Theme::by_name(&prefs.theme);
        app.send(Command::Refresh, "Reading device…");
        app
    }

    fn send(&mut self, command: Command, status: &str) {
        self.busy = true;
        self.status = status.to_string();
        if self.tx.send(command).is_err() {
            self.busy = false;
            self.status = "Worker thread died".to_string();
        }
    }

    fn poll_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                Event::Status { text, reconnecting } => {
                    self.status = text;
                    self.reconnecting = reconnecting;
                }
                Event::Snapshot(state) => {
                    self.connected = true;
                    self.reconnecting = false;
                    self.apply_snapshot(&state);
                    self.snapshot = Some(state);
                }
                Event::Done(msg) => {
                    self.busy = false;
                    self.reconnecting = false;
                    self.status = msg;
                }
                Event::MacrosLoaded(macros) => {
                    self.macros = macros;
                    self.macros_loaded = true;
                    self.macros_loading = false;
                    if !self.macro_dirty {
                        self.load_macro_editor(self.selected_macro.min(15));
                    }
                }
                Event::Failed(msg) => {
                    self.macros_loading = false;
                    self.busy = false;
                    self.reconnecting = false;
                    self.status = format!("Error: {msg}");
                }
            }
        }
    }

    fn apply_snapshot(&mut self, s: &DeviceState) {
        if let Some(pct) = s.battery.percent() {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let push = match self.battery_history.last() {
                None => true,
                Some((t, p)) => *p != pct || now - *t >= 60,
            };
            if push {
                self.battery_history.push((now, pct));
                if self.battery_history.len() > 288 {
                    self.battery_history.remove(0);
                }
            }
        }
        if let Some(hz) = s.rate_hz {
            self.rate_hz = hz;
        }
        self.grade = s.grade as usize;
        self.dpi_count = (s.dpi_count as usize).clamp(1, 8);
        self.debounce = s.debounce as i32;
        self.angle = s.angle as i32;
        self.motion_sync = s.motion_sync;
        self.competition = s.competition;
        self.snap = s.snap;
        self.ripple = s.ripple;
        self.twenty_k = s.twenty_k;
        if let Some(l) = s.lod {
            self.lod = l;
        }
        if let Some(sl) = SleepTime::from_seconds(s.sleep_seconds) {
            self.sleep = sl;
        }
        if let Some(m) = SensorMode::from_code(s.sensor_mode) {
            self.sensor_mode = m;
        }
        for (i, e) in s.dpi_values.iter().enumerate().take(8) {
            let v = e.dpi.or(if e.a != 0 && e.a != 0xFFFF { Some(e.a) } else { None });
            if let Some(v) = v {
                self.dpi_values[i] = v;
            }
        }
        for (i, k) in s.keys.iter().take(6).enumerate() {
            self.keys[i] = k.triple();
            self.macro_slots[i] = k.sub;
        }
        if s.macros_included {
            self.macros = s.macros.clone();
            self.macros_loaded = true;
        }
        // Don't clobber unsaved macro edits on every background refresh.
        if !self.macro_dirty {
            self.load_macro_editor(self.selected_macro.min(15));
        }
    }

    fn load_macro_editor(&mut self, row: usize) {
        self.selected_macro = row;
        self.editor_events.clear();
        self.selected_event = None;
        if let Some(m) = self.macros.get(row) {
            self.macro_name = if m.valid && !m.name.is_empty() {
                m.name.clone()
            } else {
                format!("Macro-{row}")
            };
            if m.valid {
                self.editor_events = m.events.clone();
            }
        } else {
            self.macro_name = format!("Macro-{row}");
        }
    }

    // ---- recording ---------------------------------------------------------
    fn record_delay(&mut self) -> u16 {
        let now = Instant::now();
        let delay = match self.delay_mode {
            DelayMode::Auto => self
                .last_record
                .map(|t| now.duration_since(t).as_millis().min(u16::MAX as u128) as u16)
                .unwrap_or(0),
            DelayMode::Default => self.default_delay.min(u16::MAX as u32) as u16,
        };
        self.last_record = Some(now);
        delay
    }

    fn push_recorded(&mut self, mut ev: MacroEvent) {
        if !self.recording {
            return;
        }
        ev.delay = self.record_delay();
        self.macro_dirty = true;
        self.editor_events.push(ev);
        self.selected_event = Some(self.editor_events.len() - 1);
    }

    fn process_recorder_input(&mut self, ctx: &egui::Context) {
        if !self.recording || !self.recorder_focused {
            return;
        }
        let events = ctx.input(|i| i.events.clone());
        for ev in events {
            match ev {
                egui::Event::Key { key, pressed, repeat, .. } => {
                    if repeat {
                        continue;
                    }
                    if let Some(usage) = key_to_hid(key) {
                        let action = if pressed {
                            MacroAction::Down
                        } else {
                            MacroAction::Up
                        };
                        self.push_recorded(MacroEvent::key(action, usage, 0));
                    }
                }
                egui::Event::PointerButton { pos, button, pressed, .. } => {
                    if !pressed || !self.recorder_rect.contains(pos) {
                        continue;
                    }
                    let bit = match button {
                        egui::PointerButton::Primary => 1u16,
                        egui::PointerButton::Secondary => 2,
                        egui::PointerButton::Middle => 4,
                        _ => continue,
                    };
                    self.push_recorded(MacroEvent::mouse(MacroAction::Down, bit, 0));
                    self.push_recorded(MacroEvent::mouse(MacroAction::Up, bit, 0));
                }
                _ => {}
            }
        }
    }

    // ---- shared widgets ------------------------------------------------------
    /// OpenMouse segmented control: well + raised selected key (32px, r6).
    fn segmented<T: PartialEq + Copy>(
        th: Theme,
        ui: &mut Ui,
        id: &str,
        options: &[(String, T)],
        selected: T,
    ) -> Option<T> {
        let mut changed = None;
        Frame::default()
            .fill(th.well)
            .stroke(Stroke::new(1.0_f32, th.line1))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(4.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                    for (label, val) in options {
                        let sel = *val == selected;
                        let fill = if sel { th.solid2 } else { Color32::TRANSPARENT };
                        let col = if sel { th.text1 } else { th.text3 };
                        let resp = ui.add(
                            Button::new(egui::RichText::new(label.clone()).size(12.5).color(col))
                                .fill(fill)
                                .stroke(Stroke::new(1.0_f32, if sel { th.line2 } else { Color32::TRANSPARENT }))
                                .rounding(Rounding::same(6.0)),
                        );
                        if resp.clicked() && !sel {
                            changed = Some(*val);
                        }
                    }
                });
            });
        let _ = id;
        changed
    }

    /// OpenMouse switch: 36x20, thumb 16, accent track + dark thumb when on.
    fn om_switch(th: Theme, ui: &mut Ui, on: bool) -> bool {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(36.0, 20.0), Sense::click());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, Rounding::same(10.0), if on { th.accent } else { th.surface3 });
        let cx = if on { rect.right() - 10.0 } else { rect.left() + 10.0 };
        painter.circle_filled(
            Pos2::new(cx, rect.center().y),
            8.0,
            if on { th.on_accent } else { th.text2 },
        );
        resp.clicked()
    }

    fn om_button(th: Theme, ui: &mut Ui, text: &str, primary: bool) -> bool {
        let (fill, col) = if primary {
            (th.accent, th.on_accent)
        } else {
            (th.solid2, th.text1)
        };
        ui.add(
            Button::new(egui::RichText::new(text).size(12.5).strong().color(col))
                .fill(fill)
                .stroke(Stroke::new(1.0_f32, if primary { th.accent } else { th.line2 }))
                .rounding(Rounding::same(6.0)),
        )
        .clicked()
    }

    /// OpenMouse panel: solid-1 fill, lit edge, radius 10, padding 16.
    fn panel_tile(th: Theme, ui: &mut Ui, icon: &str) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::focusable_noninteractive());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, Rounding::same(8.0), Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), 36));
        painter.rect_stroke(rect, Rounding::same(8.0), Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), 90)));
        painter.text(rect.center(), Align2::CENTER_CENTER, icon, egui::FontId::proportional(15.0), th.accent);
    }

    fn panel(th: Theme, ui: &mut Ui, icon: &str, title: &str, add: impl FnOnce(&mut Ui)) {
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    if !icon.is_empty() {
                        Self::panel_tile(th, ui, icon);
                        ui.add_space(4.0);
                    }
                    ui.label(egui::RichText::new(title).size(15.0).strong().color(th.text1));
                });
                ui.add_space(8.0);
                add(ui);
            });
    }

    fn hairline(th: Theme, ui: &mut Ui) {
        let w = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::focusable_noninteractive());
        ui.painter_at(rect).rect_filled(rect, Rounding::ZERO, th.line1);
    }

    /// Setting row: title + description left, control right, min height 40.
    fn setting_row(th: Theme, ui: &mut Ui, title: &str, desc: &str, add: impl FnOnce(&mut Ui)) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(egui::RichText::new(title).size(13.0).color(th.text1));
                if !desc.is_empty() {
                    ui.label(egui::RichText::new(desc).size(12.0).color(th.text3));
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                add(ui);
            });
        });
        ui.add_space(4.0);
        Self::hairline(th, ui);
        ui.add_space(4.0);
    }

    fn stepper_i32(th: Theme, ui: &mut Ui, value: &mut i32, min: i32, max: i32, step: i32) -> bool {
        let mut changed = false;
        if ui
            .add(Button::new("−").fill(th.solid2).rounding(Rounding::same(6.0)))
            .clicked()
        {
            *value = (*value - step).clamp(min, max);
            changed = true;
        }
        let drag = ui.add(DragValue::new(value).speed(step as f64).range(min..=max));
        // Avoid one HID write per frame while dragging: commit on release.
        changed |= drag.drag_stopped() || (drag.lost_focus() && drag.changed());
        if ui
            .add(Button::new("+").fill(th.solid2).rounding(Rounding::same(6.0)))
            .clicked()
        {
            *value = (*value + step).clamp(min, max);
            changed = true;
        }
        changed
    }

    fn save_prefs_current(&self) {
        save_prefs(&UiPrefs {
            sidebar_collapsed: self.sidebar_collapsed,
            artwork: self.artwork_idx,
            theme: self.theme_name.clone(),
        });
    }

    fn device_texture(&self) -> Option<&egui::TextureHandle> {
        self.artwork_tex
            .get(self.artwork_idx)
            .and_then(|o| o.as_ref())
            .or_else(|| self.artwork_tex.iter().flatten().next())
    }

    fn device_name(&self) -> String {
        if let Some(s) = &self.snapshot {
            if let Some(rest) = s.device_label.strip_prefix('"') {
                if let Some(end) = rest.find('"') {
                    return rest[..end].to_string();
                }
            }
        }
        "No device".to_string()
    }

    fn battery_icon(th: Theme, ui: &mut Ui, pct: Option<u8>, charging: bool) {
        let (rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 12.0), Sense::focusable_noninteractive());
        let painter = ui.painter_at(rect);
        let outline = Rect::from_min_size(rect.min, Vec2::new(20.0, 12.0));
        painter.rect_stroke(outline, Rounding::same(3.0), Stroke::new(1.0_f32, th.text3));
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(outline.right() + 1.0, rect.center().y - 3.0), Vec2::new(2.0, 6.0)),
            Rounding::same(1.0),
            th.text3,
        );
        if let Some(p) = pct {
            let w = (outline.width() - 4.0) * (p as f32 / 100.0);
            if w > 1.0 {
                let col = if charging || p > 20 { th.accent } else { th.bad };
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(outline.left() + 2.0, outline.top() + 2.0), Vec2::new(w, outline.height() - 4.0)),
                    Rounding::same(2.0),
                    col,
                );
            }
        }
    }

    fn nav_row(th: Theme, ui: &mut Ui, icon: &str, label: &str, selected: bool) -> bool {
        let w = ui.available_width();
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
        let painter = ui.painter_at(rect);
        let fill = if selected {
            th.solid2
        } else if resp.hovered() {
            th.solid1
        } else {
            Color32::TRANSPARENT
        };
        painter.rect_filled(rect, Rounding::same(6.0), fill);
        let col = if selected { th.text1 } else { th.text2 };
        painter.text(
            Pos2::new(rect.left() + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            icon,
            egui::FontId::proportional(15.0),
            if selected { th.accent } else { th.text3 },
        );
        painter.text(
            Pos2::new(rect.left() + 34.0, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(13.0),
            col,
        );
        resp.clicked()
    }

    fn icon_row(th: Theme, ui: &mut Ui, icon: &str, label: &str, selected: bool) -> bool {
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(48.0, 36.0), Sense::click());
        let painter = ui.painter_at(rect);
        let fill = if selected { th.solid2 } else if resp.hovered() { th.solid1 } else { Color32::TRANSPARENT };
        painter.rect_filled(rect, Rounding::same(6.0), fill);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            icon,
            egui::FontId::proportional(15.0),
            if selected { th.accent } else { th.text3 },
        );
        resp.on_hover_text(label.to_string()).clicked()
    }

    fn sidebar_collapsed_panel(&mut self, ctx: &egui::Context) {
        let th = self.theme;
        egui::SidePanel::left("sidebar")
            .exact_width(68.0)
            .frame(Frame::default().fill(th.ink0).stroke(Stroke::new(1.0_f32, th.line1)).inner_margin(Margin::symmetric(10.0, 14.0)))
            .show(ctx, |ui| {
                ui.set_width(48.0);
                ui.vertical_centered(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::focusable_noninteractive());
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, Rounding::same(6.0), th.accent);
                    painter.text(rect.center(), Align2::CENTER_CENTER, "S", egui::FontId::proportional(16.0), th.on_accent);
                    ui.add_space(8.0);
                    if ui.add(Button::new("›").fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).on_hover_text("Expand sidebar").clicked() {
                        self.sidebar_collapsed = false;
                        self.save_prefs_current();
                    }
                    ui.add_space(16.0);
                    if Self::icon_row(th, ui, "▦", "Overview", self.tab == Tab::Overview) { self.tab = Tab::Overview; }
                    if Self::icon_row(th, ui, "∿", "Performance", self.tab == Tab::Performance) { self.tab = Tab::Performance; }
                    if Self::icon_row(th, ui, "◎", "Buttons", self.tab == Tab::Buttons) { self.tab = Tab::Buttons; }
                    if Self::icon_row(th, ui, "⚒", "Advanced", self.tab == Tab::Advanced) { self.tab = Tab::Advanced; }
                    if Self::icon_row(th, ui, "▣", "Profiles", self.tab == Tab::Profiles) { self.tab = Tab::Profiles; }
                    if Self::icon_row(th, ui, "⚙", "Settings", self.tab == Tab::Settings) { self.tab = Tab::Settings; }
                    ui.add_space(18.0);
                    let (thumb, resp) = ui.allocate_exact_size(Vec2::new(44.0, 44.0), Sense::click());
                    let painter = ui.painter_at(thumb);
                    painter.rect_filled(thumb, Rounding::same(6.0), th.well);
                    let c = rect.center();
        if let Some(tex) = self.device_texture() {
                        painter.image(tex.id(), thumb.shrink(3.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    } else {
                        painter.add(egui::Shape::ellipse_filled(thumb.center(), Vec2::new(11.0, 17.0), th.solid2));
                    }
                    let thumb_clicked = resp.clicked();
                    resp.on_hover_text(format!("{} · {}", self.device_name(), self.snapshot.as_ref().and_then(|s| s.battery.percent()).map(|p| format!("{p}%")).unwrap_or_else(|| "Not connected".into())));
                    if thumb_clicked { self.send(Command::Refresh, "Reading device…"); }
                    let rem = ui.available_height();
                    ui.add_space(rem.max(0.0));
                    let col = if self.reconnecting { th.warn } else if self.connected { th.accent } else { th.bad };
                    let (r, _) = ui.allocate_exact_size(Vec2::new(48.0, 14.0), Sense::focusable_noninteractive());
                    ui.painter_at(r).circle_filled(r.center(), 4.0, col);
                    if self.busy && !self.reconnecting { ui.spinner(); }
                    ui.add_space(8.0);
                    if Self::icon_row(th, ui, "↗", "Docs", false) {
                        ctx.open_url(egui::OpenUrl::new_tab("https://github.com/OpenMouse-Project/openmouse/blob/main/DESIGN.md"));
                    }
                    if Self::icon_row(th, ui, "?", "Help & feedback", self.help_open) {
                        self.help_open = !self.help_open;
                    }
                    if Self::icon_row(th, ui, "↻", "Refresh", false) { self.send(Command::Refresh, "Reading device…"); }
                    if Self::icon_row(th, ui, "↺", "Factory restore", false) { self.confirm_restore = true; }
                });
            });
    }

    /// OpenMouse-style sidebar (248px, ink-0): brand, nav, device switcher, footer.
    fn sidebar(&mut self, ctx: &egui::Context) {
        let th = self.theme;
        if self.sidebar_collapsed {
            self.sidebar_collapsed_panel(ctx);
            return;
        }
        egui::SidePanel::left("sidebar")
            .exact_width(248.0)
            .frame(Frame::default().fill(th.ink0).stroke(Stroke::new(1.0_f32, th.line1)).inner_margin(Margin::symmetric(10.0, 14.0)))
            .show(ctx, |ui| {
                ui.set_width(228.0);
                // Brand + build.
                ui.horizontal(|ui| {
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(28.0, 28.0), Sense::focusable_noninteractive());
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, Rounding::same(6.0), th.accent);
                    painter.text(rect.center(), Align2::CENTER_CENTER, "S", egui::FontId::proportional(16.0), th.on_accent);
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new("Scyrox").size(15.0).strong().color(th.text1));
                        ui.label(egui::RichText::new(format!("BETA · v{}", env!("CARGO_PKG_VERSION"))).size(11.0).color(th.text3));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(Button::new("‹").fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).on_hover_text("Collapse sidebar").clicked() {
                            self.sidebar_collapsed = true;
                            self.save_prefs_current();
                        }
                    });
                });
                ui.add_space(16.0);
                let navs: [(Tab, &str, &str); 6] = [
                    (Tab::Overview, "▦", "Overview"),
                    (Tab::Performance, "∿", "Performance"),
                    (Tab::Buttons, "◎", "Buttons"),
                    (Tab::Advanced, "⚒", "Advanced"),
                    (Tab::Profiles, "▣", "Profiles"),
                    (Tab::Settings, "⚙", "Settings"),
                ];
                for (tab, icon, label) in navs {
                    if Self::nav_row(th, ui, icon, label, self.tab == tab) {
                        self.tab = tab;
                    }
                }
                ui.add_space(18.0);

                // Your device switcher.
                ui.label(egui::RichText::new("Your device").size(12.0).strong().color(th.text3));
                ui.add_space(6.0);
                Frame::default()
                    .fill(th.solid1)
                    .stroke(Stroke::new(1.0_f32, th.line2))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(12.0))
                    .show(ui, |ui| {
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(204.0, 44.0), Sense::click());
                        let painter = ui.painter_at(rect);
                        // Thumbnail well with mini mouse render.
                        let thumb = Rect::from_min_size(rect.min, Vec2::new(44.0, 44.0));
                        painter.rect_filled(thumb, Rounding::same(6.0), th.well);
                        if let Some(tex) = self.device_texture() {
                            painter.image(tex.id(), thumb.shrink(3.0), Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                        } else {
                            painter.add(egui::Shape::ellipse_filled(thumb.center(), Vec2::new(11.0, 17.0), th.solid2));
                            painter.line_segment(
                                [Pos2::new(thumb.center().x, thumb.top() + 5.0), Pos2::new(thumb.center().x, thumb.bottom() - 5.0)],
                                Stroke::new(1.0_f32, th.text3),
                            );
                        }
                        let name = self.device_name();
                        painter.text(
                            Pos2::new(rect.left() + 54.0, rect.top() + 12.0),
                            Align2::LEFT_CENTER,
                            name.clone(),
                            egui::FontId::proportional(13.0),
                            th.text1,
                        );
                        let pct = self.snapshot.as_ref().and_then(|s| s.battery.percent());
                        let charging = self.snapshot.as_ref().is_some_and(|s| s.charging);
                        let sub = match pct {
                            Some(p) => format!("{p}%"),
                            None => "Not connected".to_string(),
                        };
                        // Small battery glyph before the percent text.
                        let bat = Rect::from_min_size(Pos2::new(rect.left() + 54.0, rect.top() + 27.0), Vec2::new(18.0, 10.0));
                        painter.rect_stroke(bat, Rounding::same(3.0), Stroke::new(1.0_f32, th.text3));
                        painter.rect_filled(Rect::from_min_size(Pos2::new(bat.right() + 1.0, bat.center().y - 2.0), Vec2::new(2.0, 4.0)), Rounding::same(1.0), th.text3);
                        if let Some(pc) = pct {
                            let w = (bat.width() - 4.0) * (pc as f32 / 100.0);
                            if w > 1.0 {
                                painter.rect_filled(Rect::from_min_size(Pos2::new(bat.left() + 2.0, bat.top() + 2.0), Vec2::new(w, bat.height() - 4.0)), Rounding::same(2.0), th.accent);
                            }
                        }
                        painter.text(
                            Pos2::new(rect.left() + 78.0, rect.top() + 32.0),
                            Align2::LEFT_CENTER,
                            sub,
                            egui::FontId::proportional(12.0),
                            if pct.is_some() { th.text3 } else { th.bad },
                        );
                        if resp.clicked() {
                            self.send(Command::Refresh, "Reading device…");
                        }
                        let _ = charging;
                    });

                ui.add_space(14.0);
                ui.label(egui::RichText::new("Profile").size(12.0).strong().color(th.text3));
                ui.add_space(4.0);
                let opts: Vec<(String, usize)> = (0..4usize).map(|i| (format!("{}", i + 1), i)).collect();
                if let Some(i) = Self::segmented(th, ui, "profile", &opts, self.profile) {
                    self.profile = i;
                    self.send(Command::SetProfile(i as u8), &format!("Switching to Profile {}…", i + 1));
                }

                // Footer: status line + rows, pinned to sidebar bottom.
                let rem = ui.available_height();
                ui.add_space(rem.max(0.0));
                ui.horizontal(|ui| {
                    let col = if self.reconnecting { th.warn } else if self.connected { th.accent } else { th.bad };
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 14.0), Sense::focusable_noninteractive());
                    ui.painter_at(r).circle_filled(r.center(), 4.0, col);
                    if self.busy && !self.reconnecting {
                        ui.spinner();
                    }
                    ui.scope(|ui| {
                        ui.set_width(190.0);
                        ui.label(egui::RichText::new(
                            if self.reconnecting { "Reconnecting…".to_string() } else { self.status.clone() },
                        ).size(11.0).color(th.text3));
                    });
                });
                ui.add_space(8.0);
                if Self::nav_row(th, ui, "↗", "Docs", false) {
                    ctx.open_url(egui::OpenUrl::new_tab("https://github.com/OpenMouse-Project/openmouse/blob/main/DESIGN.md"));
                }
                if Self::nav_row(th, ui, "✦", "What's new", false) {
                    self.status = format!("Scyrox driver v{} — Rust egui port, OpenMouse-style interface", env!("CARGO_PKG_VERSION"));
                }
                if Self::nav_row(th, ui, "?", "Help & feedback", self.help_open) {
                    self.help_open = !self.help_open;
                }
                if Self::nav_row(th, ui, "↻", "Refresh", false) {
                    self.send(Command::Refresh, "Reading device…");
                }
                if Self::nav_row(th, ui, "↺", "Factory restore", false) {
                    self.confirm_restore = true;
                }
            });
    }

    /// ASCII glow field (OpenMouse AsciiField): top-right, accent, alpha fade.
    fn draw_ascii(&mut self, painter: &egui::Painter, rect: Rect) {
        let th = self.theme;
        let cols = ascii_columns(rect.width());
        let rows = match &self.ascii_cache {
            Some((c, r)) if *c == cols => r.clone(),
            _ => {
                let r = ascii_glow_rows(cols, self.ascii_seed);
                self.ascii_cache = Some((cols, r.clone()));
                r
            }
        };
        let elapsed_ms = self.app_start.elapsed().as_millis() as f32;
        let delta = elapsed_ms / 520.0;
        let cell_w = 11.0 * 0.6;
        let x0 = rect.right() - cols as f32 * cell_w;
        for (i, line) in rows.iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let position = (i as f32 + 0.5) / 40.0;
            let local = ((delta - position * 0.55) / 0.45).clamp(0.0, 1.0);
            let sweep = ascii_smooth(local);
            let a = ascii_row_alpha(position) * sweep;
            if a < 0.004 {
                continue;
            }
            let col = Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), (a * 255.0) as u8);
            painter.text(
                Pos2::new(x0, rect.top() + i as f32 * 15.4),
                Align2::LEFT_TOP,
                line.clone(),
                egui::FontId::monospace(11.0),
                col,
            );
        }
    }

    /// Device render alone on canvas (device rail), with accent stage light.
    fn draw_mouse_render(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let height = 300.0;
        let width = ui.available_width().max(220.0);
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::focusable_noninteractive());
        let painter = ui.painter_at(rect);
        let c = rect.center();
        if let Some(tex) = self.device_texture() {
            let side = (rect.height() * 0.82).min(rect.width() * 0.92);
            let ir = Rect::from_center_size(c, Vec2::splat(side));
            painter.image(tex.id(), ir, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
            return;
        }
        let body_w = (width * 0.52).clamp(130.0, 210.0);
        let body_h = height * 0.86;
        let body = Rect::from_center_size(c, Vec2::new(body_w, body_h));
        let mut pts = Vec::with_capacity(48);
        for i in 0..48 {
            let t = i as f32 / 48.0 * std::f32::consts::TAU;
            let (sn, cs) = t.sin_cos();
            let wf = 0.90 + 0.10 * sn;
            pts.push(Pos2::new(
                body.center().x + cs * body_w / 2.0 * wf,
                body.center().y + sn * body_h / 2.0,
            ));
        }
        painter.add(egui::Shape::convex_polygon(
            pts,
            Color32::from_rgb(0x16, 0x18, 0x1B),
            Stroke::new(1.5_f32, th.line2),
        ));
        let seam_y = body.top() + body_h * 0.30;
        painter.line_segment(
            [Pos2::new(body.left() + 16.0, seam_y), Pos2::new(body.right() - 16.0, seam_y)],
            Stroke::new(1.0_f32, th.line1),
        );
        painter.line_segment(
            [Pos2::new(body.center().x, body.top() + 16.0), Pos2::new(body.center().x, seam_y)],
            Stroke::new(1.0_f32, th.line1),
        );
        let wheel = Rect::from_center_size(
            Pos2::new(body.center().x, body.top() + body_h * 0.17),
            Vec2::new(20.0, body_h * 0.20),
        );
        painter.rect_filled(wheel, Rounding::same(10.0), th.well);
        painter.rect_stroke(wheel, Rounding::same(10.0), Stroke::new(1.0_f32, th.text4));
        for k in 0..2 {
            let sb = Rect::from_min_size(
                Pos2::new(body.left() - 5.0, body.top() + body_h * (0.42 + k as f32 * 0.12)),
                Vec2::new(10.0, 20.0),
            );
            painter.rect_filled(sb, Rounding::same(4.0), th.solid2);
            painter.rect_stroke(sb, Rounding::same(4.0), Stroke::new(1.0_f32, th.line2));
        }
    }

    // ---- macro editor -------------------------------------------------------------
    fn macro_editor(&mut self, ui: &mut Ui) {
        let th = self.theme;
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(8.0))
            .inner_margin(Margin::same(14.0))
            .show(ui, |ui| {
                // Header: "Macro" left, [ New Macro ] right.
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Macros").size(15.0).strong().color(th.text1));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(Button::new(egui::RichText::new("+ New Macro").color(th.text1)).fill(th.solid2).stroke(Stroke::new(1.0_f32, th.line2)).rounding(Rounding::same(6.0)))
                            .clicked()
                        {
                            if let Some(i) = self.macros.iter().position(|m| !m.valid) {
                                self.load_macro_editor(i);
                            } else {
                                self.status = "All 16 macro slots in use".to_string();
                            }
                        }
                    });
                });
                ui.add_space(8.0);

                // Macro List bordered container (height ~110px).
                ui.label(egui::RichText::new("Macro List").size(12.0).color(th.text2));
                Frame::default()
                    .fill(th.well)
                    .stroke(Stroke::new(1.0_f32, th.line2))
                    .rounding(Rounding::same(4.0))
                    .inner_margin(Margin::same(8.0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::ScrollArea::vertical()
                            .max_height(94.0)
                            .id_salt("macro_list")
                            .show(ui, |ui| {
                                for i in 0..16usize {
                                    let m = &self.macros[i];
                                    let label = if m.valid && !m.name.is_empty() {
                                        m.name.clone()
                                    } else if m.valid {
                                        format!("Macro-{i}")
                                    } else {
                                        format!("Macro-{i} (empty)")
                                    };
                                    let sel = self.selected_macro == i;
                                    if ui.selectable_label(sel, egui::RichText::new(label).color(if sel { th.on_accent } else { th.text2 })).clicked() {
                                        self.load_macro_editor(i);
                                    }
                                }
                            });
                    });
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Delete").fill(th.solid1).stroke(Stroke::new(1.0_f32, th.line2)).rounding(Rounding::same(4.0))).clicked() {
                        let slot = self.selected_macro;
                        self.macros[slot].valid = false;
                        self.macros[slot].events.clear();
                        self.macro_dirty = false;
                        self.editor_events.clear();
                        self.send(
                            Command::WriteMacro { slot, name: String::new(), events: Vec::new(), assign_button: None },
                            "Deleting macro…",
                        );
                    }
                });

                ui.add_space(6.0);
                ui.horizontal_top(|ui| {
                    // Key List (left, ~55%).
                    let left_w = ui.available_width() * 0.54;
                    ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(left_w);
                        ui.label(egui::RichText::new("Key List").size(12.0).color(th.text2));
                        Frame::default()
                            .fill(th.well)
                            .stroke(Stroke::new(1.0_f32, th.line2))
                            .rounding(Rounding::same(4.0))
                            .inner_margin(Margin::same(8.0))
                            .show(ui, |ui| {
                                ui.set_width(left_w - 16.0);
                                egui::ScrollArea::vertical()
                                    .max_height(178.0)
                                    .id_salt("key_list")
                                    .show(ui, |ui| {
                                        for (i, ev) in self.editor_events.iter().enumerate() {
                                            let sel = self.selected_event == Some(i);
                                            if ui.selectable_label(sel, egui::RichText::new(ev.describe()).color(if sel { th.on_accent } else { th.text2 })).clicked() {
                                                self.selected_event = Some(i);
                                            }
                                        }
                                        if self.editor_events.is_empty() {
                                            ui.label(egui::RichText::new("(no events)").color(th.text4).size(12.0));
                                        }
                                    });
                            });
                        ui.horizontal(|ui| {
                            if ui.add(Button::new("Delete event").fill(th.solid1).stroke(Stroke::new(1.0_f32, th.line2)).rounding(Rounding::same(4.0))).clicked() {
                                if let Some(i) = self.selected_event {
                                    self.macro_dirty = true;
                                    if i < self.editor_events.len() {
                                        self.editor_events.remove(i);
                                    }
                                    self.selected_event = None;
                                }
                            }
                        });
                        ui.label(egui::RichText::new("Name").size(12.0).color(th.text2));
                        if ui.add(egui::TextEdit::singleline(&mut self.macro_name).desired_width(left_w - 8.0)).changed() {
                            self.macro_dirty = true;
                        }
                    });

                    ui.separator();

                    // Controls (right, ~43%).
                    let right_w = ui.available_width().max(180.0);
                    ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.set_width(right_w);
                        // Start recording: red dot + white text, full width.
                        {
                            let mut job = egui::text::LayoutJob::default();
                            job.append("● ", 0.0, egui::TextFormat { color: th.bad, font_id: egui::FontId::proportional(14.0), ..Default::default() });
                            job.append(if self.recording { "Stop recording" } else { "Start recording" }, 0.0, egui::TextFormat { color: th.text1, font_id: egui::FontId::proportional(14.0), ..Default::default() });
                            if ui.add_sized([right_w, 28.0], Button::new(job).fill(th.solid1).stroke(Stroke::new(1.0_f32, th.text4)).rounding(Rounding::same(4.0))).clicked() {
                                self.recording = !self.recording;
                                if self.recording {
                                    self.macro_dirty = true;
                                    self.editor_events.clear();
                                    self.selected_event = None;
                                    self.last_record = Some(Instant::now());
                                    self.status = "Recording — click the pad, then press keys / click".to_string();
                                } else {
                                    save_loop_settings(&self.loop_settings);
                                    self.status = "Recording stopped".to_string();
                                }
                            }
                        }
                        ui.add_space(4.0);
                        // Recorder pad (focusable capture area).
                        let (rect, resp) = ui.allocate_exact_size(Vec2::new(right_w, 46.0), Sense::focusable_noninteractive());
                        if resp.clicked() {
                            resp.request_focus();
                        }
                        self.recorder_focused = resp.has_focus();
                        self.recorder_rect = rect;
                        let p = ui.painter_at(rect);
                        let stroke_col = if resp.has_focus() { th.accent } else { th.line2 };
                        p.rect_filled(rect, Rounding::same(4.0), th.well);
                        p.rect_stroke(rect, Rounding::same(4.0), Stroke::new(1.0_f32, stroke_col));
                        p.text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            if self.recording { "Recording… press keys / click mouse" } else { "Click here, then record" },
                            egui::FontId::proportional(12.0),
                            th.text2,
                        );
                        ui.add_space(4.0);

                        ui.radio_value(&mut self.delay_mode, DelayMode::Auto, "Auto insert delay");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.delay_mode, DelayMode::Default, "Default delay");
                            ui.add_sized([45.0, 24.0], DragValue::new(&mut self.default_delay).range(10..=65535));
                        });
                        ui.radio_value(&mut self.loop_settings.mode, LoopMode::UntilReleased, "Cycle until this key is released.");
                        ui.radio_value(&mut self.loop_settings.mode, LoopMode::UntilAnyKeyPressed, "Cycle until any key is pressed");
                        ui.radio_value(&mut self.loop_settings.mode, LoopMode::UntilPressedAgain, "Cycle until this key is pressed again.");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.loop_settings.mode, LoopMode::CycleTimes, "Cycle Times");
                            ui.add_sized([45.0, 24.0], DragValue::new(&mut self.loop_settings.times).range(0..=3));
                        });
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new("Interval 10-255:").size(11.0).color(th.text2));
                            ui.add_sized([45.0, 24.0], DragValue::new(&mut self.loop_settings.interval).range(10..=255));
                        });
                        ui.label(egui::RichText::new("(loop mode stored locally — no flash field)").size(11.0).color(th.text4));

                        ui.horizontal(|ui| {
                            ui.label("Insert command");
                            ComboBox::from_id_salt("insert_kind")
                                .selected_text(self.insert_kind.clone())
                                .show_ui(ui, |ui| {
                                    for k in ["Key down", "Key up", "Delay"] {
                                        ui.selectable_value(&mut self.insert_kind, k.to_string(), k);
                                    }
                                });
                            ui.add(egui::TextEdit::singleline(&mut self.insert_text).desired_width(44.0));
                            if ui.add(Button::new("Insert").fill(th.solid1).stroke(Stroke::new(1.0_f32, th.line2)).rounding(Rounding::same(4.0))).clicked() {
                                self.do_insert_event();
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Assign to:");
                            ComboBox::from_id_salt("assign_button")
                                .selected_text(PHYSICAL_BUTTONS[self.assign_button].to_string())
                                .show_ui(ui, |ui| {
                                    for (i, name) in PHYSICAL_BUTTONS.iter().enumerate() {
                                        ui.selectable_value(&mut self.assign_button, i, *name);
                                    }
                                });
                        });
                        if ui
                            .add_sized([right_w, 30.0], Button::new(egui::RichText::new("Save").strong().color(th.on_accent)).fill(th.accent).stroke(Stroke::new(1.0_f32, th.accent)).rounding(Rounding::same(6.0)))
                            .clicked()
                            && !self.busy
                        {
                            save_loop_settings(&self.loop_settings);
                            self.macro_dirty = false;
                            let slot = self.selected_macro;
                            let name = self.macro_name.clone();
                            let events = self.editor_events.clone();
                            let assign = self.assign_button;
                            self.send(
                                Command::WriteMacro { slot, name, events, assign_button: Some(assign) },
                                "Saving macro…",
                            );
                        }
                    });
                });
            });
    }

    fn do_insert_event(&mut self) {
        let ev = match self.insert_kind.as_str() {
            "Delay" => {
                let d: u16 = self
                    .insert_text
                    .trim()
                    .parse()
                    .unwrap_or(self.default_delay.min(u16::MAX as u32) as u16);
                MacroEvent::key(MacroAction::Press, 0, d)
            }
            "Key down" | "Key up" => {
                let Some(usage) = char_to_hid(&self.insert_text) else {
                    self.status = "Insert: enter one key (A-Z, 0-9, space)".to_string();
                    return;
                };
                let action = if self.insert_kind == "Key down" {
                    MacroAction::Down
                } else {
                    MacroAction::Up
                };
                MacroEvent::key(action, usage, 0)
            }
            _ => return,
        };
        self.macro_dirty = true;
        self.editor_events.push(ev);
        self.selected_event = Some(self.editor_events.len() - 1);
    }

    // ---- sensor card ---------------------------------------------------------------
    fn profiles_tab(&mut self, ui: &mut Ui) {
        let th = self.theme;
        Self::panel(th, ui, "▣", "Profile", |ui| {
            ui.label(egui::RichText::new("Active profile").size(12.0).color(th.text3));
            ui.add_space(6.0);
            let before = self.profile;
            ui.scope(|ui| {
                ui.set_width(320.0);
                ComboBox::from_id_salt("profile_dd")
                    .selected_text(format!("Profile {}", self.profile + 1))
                    .show_ui(ui, |ui| {
                        for i in 0..4usize {
                            ui.selectable_value(&mut self.profile, i, format!("Profile {}", i + 1));
                        }
                    });
            });
            if self.profile != before {
                let i = self.profile;
                self.send(Command::SetProfile(i as u8), &format!("Switching to Profile {}…", i + 1));
            }
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("Each profile stores its own DPI stages and polling rate, so those values change with the profile.")
                    .size(12.0)
                    .color(th.text3),
            );
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "↺", "Restore", |ui| {
            Self::setting_row(th, ui, "Factory restore", "Clears onboard settings and re-enumerates the device", |ui| {
                if Self::om_button(th, ui, "Restore", false) {
                    self.confirm_restore = true;
                }
            });
        });
    }

    fn buttons_tab(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut act_key: Option<(usize, [u8; 3])> = None;
        let mut act_debounce: Option<u8> = None;
        Self::panel(th, ui, "◎", "Remap", |ui| {
            let names = ["Left", "Right", "Middle", "Back", "Forward", "DPI"];
            for i in 0..6usize {
                ui.horizontal(|ui| {
                    Frame::default()
                        .fill(th.well)
                        .rounding(Rounding::same(4.0))
                        .inner_margin(Margin::symmetric(7.0, 3.0))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new(format!("{:02}", i + 1)).monospace().size(11.0).color(th.text3));
                        });
                    ui.scope(|ui| {
                        ui.set_width(110.0);
                        ui.label(egui::RichText::new(names[i]).size(13.0).color(th.text1));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.keys[i][0] == 6 {
                            let sresp = ui.add(DragValue::new(&mut self.macro_slots[i]).range(0..=15));
                            self.keys[i][2] = self.macro_slots[i];
                            ui.label(egui::RichText::new("slot").size(11.0).color(th.text3));
                            if sresp.drag_stopped() {
                                act_key = Some((i, self.keys[i]));
                            }
                        }
                        let mut picked: Option<[u8; 3]> = None;
                        ui.scope(|ui| {
                            ui.set_width(280.0);
                            let sel_name = function_name(self.keys[i]).map(|n| n.to_string()).unwrap_or_else(|| "Custom".to_string());
                            ComboBox::from_id_salt(format!("btnfn{i}"))
                                .selected_text(sel_name)
                                .show_ui(ui, |ui| {
                                    for (name, triple) in FUNCTIONS {
                                        let selected = (name == "Macro" && self.keys[i][0] == 6) || self.keys[i] == triple;
                                        if ui.selectable_label(selected, name).clicked() {
                                            picked = Some(if name == "Macro" {
                                                [6, i as u8, self.macro_slots[i]]
                                            } else {
                                                triple
                                            });
                                        }
                                    }
                                });
                        });
                        if let Some(t) = picked {
                            self.keys[i] = t;
                            act_key = Some((i, t));
                        }
                    });
                });
                if i < 5 {
                    ui.add_space(4.0);
                    Self::hairline(th, ui);
                    ui.add_space(6.0);
                }
            }
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "◎", "Debounce", |ui| {
            let before_deb = self.debounce;
            ui.scope(|ui| {
                ui.set_width(240.0);
                ComboBox::from_id_salt("debounce_dd")
                    .selected_text(format!("{} ms", self.debounce))
                    .show_ui(ui, |ui| {
                        for ms in 0..=20i32 {
                            ui.selectable_value(&mut self.debounce, ms, format!("{ms} ms"));
                        }
                    });
            });
            if self.debounce != before_deb {
                act_debounce = Some(self.debounce as u8);
            }
            ui.label(egui::RichText::new("Key response time. Applies immediately.").size(12.0).color(th.text3));
        });
        ui.add_space(16.0);
        self.macro_editor(ui);
        if let Some((i, t)) = act_key {
            self.send(Command::WriteKey { index: i as u8, triple: t }, &format!("Remapping {}…", PHYSICAL_BUTTONS[i]));
        }
        if let Some(ms) = act_debounce {
            self.send(Command::SetDebounce(ms), "Setting key response time…");
        }
    }

    fn sensitivity_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut act_count: Option<u8> = None;
        let mut act_grade: Option<u8> = None;
        let mut act_value: Option<(u8, u16)> = None;
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    Self::panel_tile(th, ui, "◎");
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Sensitivity").size(15.0).strong().color(th.text1));
                    ui.add_space(10.0);
                    let opts: Vec<(String, bool)> = vec![("Stages".into(), false), ("Single".into(), true)];
                    if let Some(sg) = Self::segmented(th, ui, "sens_mode", &opts, self.sens_single) {
                        self.sens_single = sg;
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Self::om_button(th, ui, "Custom", false) {
                            self.sens_single = true;
                        }
                        ui.label(egui::RichText::new(format!("{} DPI", Self::fmt_int(self.dpi_values[self.grade] as u32))).size(20.0).strong().color(th.text1));
                    });
                });
                ui.add_space(10.0);
                if self.sens_single {
                    let mut v = self.dpi_values[self.grade] as i32;
                    let sresp = ui.add(Slider::new(&mut v, 50..=12800).show_value(true));
                    self.dpi_values[self.grade] = ((v - 50).max(0) / 50 * 50 + 50).clamp(50, 12800) as u16;
                    if sresp.drag_stopped() {
                        act_value = Some((self.grade as u8, self.dpi_values[self.grade]));
                    }
                    ui.label(egui::RichText::new("Single stage value. Applies to the current stage.").size(12.0).color(th.text3));
                    return;
                }
                let snap_count = self.snapshot.as_ref().map(|s| s.dpi_count as usize).unwrap_or(self.dpi_count);
                let total = self.dpi_count.max(snap_count).min(8);
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Stages in use").size(12.0).color(th.text3));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new(format!("{} / {}", self.dpi_count, total)).size(12.0).color(th.text3));
                    });
                });
                ui.add_space(6.0);
                for i in 0..total {
                    let active = i == self.grade;
                    let fill = if active {
                        Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), 20)
                    } else {
                        Color32::TRANSPARENT
                    };
                    Frame::default().fill(fill).rounding(Rounding::same(6.0)).inner_margin(Margin::symmetric(6.0, 4.0)).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut checked = i < self.dpi_count;
                            if ui.add(egui::Checkbox::new(&mut checked, "")).changed() {
                                self.dpi_count = if checked { i + 1 } else { i.max(1) };
                                act_count = Some(self.dpi_count as u8);
                            }
                            let col = self
                                .snapshot
                                .as_ref()
                                .and_then(|s| s.dpi_values.get(i))
                                .and_then(|e| e.color)
                                .map(|c| Color32::from_rgb(c[0], c[1], c[2]))
                                .unwrap_or(th.text4);
                            let (dot, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::focusable_noninteractive());
                            ui.painter_at(dot).circle_filled(dot.center(), 5.0, col);
                            let num_fill = if active { Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), 54) } else { th.well };
                            let num_col = if active { th.accent } else { th.text3 };
                            if ui.add(Button::new(egui::RichText::new(format!("{}", i + 1)).size(12.0).color(num_col)).fill(num_fill).rounding(Rounding::same(4.0))).clicked() {
                                if i >= self.dpi_count { self.dpi_count = i + 1; act_count = Some(self.dpi_count as u8); }
                                self.grade = i;
                                act_grade = Some(i as u8);
                            }
                            Frame::default().fill(th.well).rounding(Rounding::same(4.0)).inner_margin(Margin::symmetric(8.0, 3.0)).show(ui, |ui| {
                                let mut v = self.dpi_values[i] as i32;
                                let resp = ui.add(DragValue::new(&mut v).speed(50.0).range(50..=12800));
                                if resp.changed() {
                                    self.dpi_values[i] = ((v - 50).max(0) / 50 * 50 + 50).clamp(50, 12800) as u16;
                                }
                                if resp.drag_stopped() || (resp.lost_focus() && resp.changed()) {
                                    act_value = Some((i as u8, self.dpi_values[i]));
                                }
                            });
                            let mut sv = self.dpi_values[i] as i32;
                            let sresp = ui.add(Slider::new(&mut sv, 50..=12800).show_value(false));
                            if sresp.changed() {
                                self.dpi_values[i] = ((sv - 50).max(0) / 50 * 50 + 50).clamp(50, 12800) as u16;
                            }
                            if sresp.drag_stopped() {
                                act_value = Some((i as u8, self.dpi_values[i]));
                            }
                        });
                    });
                    ui.add_space(2.0);
                }
                ui.label(
                    egui::RichText::new("One row per DPI stage. Tick a row to include it in the DPI cycle; untick to disable it and keep the value for later. Click a number to make it the starting stage.")
                        .size(12.0)
                        .color(th.text3),
                );
                ui.add_space(4.0);
                ui.label(egui::RichText::new(format!("Current {} DPI", Self::fmt_int(self.dpi_values[self.grade] as u32))).size(12.0).color(th.text3));
            });
        if let Some(c) = act_count {
            self.send(Command::SetDpiCount(c), "Setting active DPI stages…");
        }
        if let Some(g) = act_grade {
            self.send(Command::SetDpiGrade(g), &format!("Setting DPI stage {}…", g + 1));
        }
        if let Some((g, v)) = act_value {
            self.send(Command::SetDpiValue { grade: g, value: v }, "Setting DPI…");
        }
    }


    fn report_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut act_rate: Option<u16> = None;
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    Self::panel_tile(th, ui, "∿");
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("Report frequency").size(15.0).strong().color(th.text1));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(egui::RichText::new("Hz").size(12.0).color(th.accent));
                        ui.label(egui::RichText::new(Self::fmt_int(self.rate_hz as u32)).size(20.0).strong().color(th.text1));
                    });
                });
                ui.add_space(6.0);
                ui.label(egui::RichText::new("Higher rates update cursor movement more often, but use more battery.").size(12.0).color(th.text3));
                ui.add_space(12.0);
                let cell_w = ui.available_width() / 7.0;
                let heights = [9.0f32, 15.0, 12.0, 13.0, 15.0, 17.0, 19.0];
                let labels = ["125", "250", "500", "1K", "2K", "4K", "8K"];
                ui.horizontal(|ui| {
                    for (i, r) in REPORT_RATES.iter().enumerate() {
                        let active = self.rate_hz == r.hz();
                        ui.allocate_ui_with_layout(Vec2::new(cell_w, 48.0), egui::Layout::top_down(egui::Align::Center), |ui| {
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(cell_w, 26.0), Sense::click());
                            let painter = ui.painter_at(rect);
                            if active {
                                painter.rect_filled(rect, Rounding::same(6.0), th.well);
                            }
                            let bw = 22.0;
                            let bh = heights[i];
                            let bar = Rect::from_min_size(
                                Pos2::new(rect.center().x - bw / 2.0, rect.bottom() - bh - 2.0),
                                Vec2::new(bw, bh),
                            );
                            painter.rect_filled(bar, Rounding::same(3.0), if active { th.accent } else { th.surface3 });
                            ui.label(egui::RichText::new(labels[i]).size(11.0).color(if active { th.text1 } else { th.text3 }));
                            if resp.clicked() && !active {
                                self.rate_hz = r.hz();
                                act_rate = Some(r.hz());
                            }
                        });
                    }
                });
            });
        if let Some(hz) = act_rate {
            self.reconnecting = true;
            self.send(Command::SetReportRate(hz), "Changing polling rate (device may re-enumerate)…");
        }
    }

    fn liftoff_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut act_lod: Option<Lod> = None;
        Self::panel(th, ui, "", "Lift-off distance", |ui| {
            ui.label(egui::RichText::new("Controls how far you can lift the mouse before tracking stops. Higher values keep tracking a little longer.").size(12.0).color(th.text3));
            ui.add_space(8.0);
            let opts: Vec<(String, Lod)> = vec![
                ("Low".into(), Lod::Mm07),
                ("Medium".into(), Lod::Mm1),
                ("High".into(), Lod::Mm2),
            ];
            if let Some(l) = Self::segmented(th, ui, "lod", &opts, self.lod) {
                self.lod = l;
                act_lod = Some(l);
            }
        });
        if let Some(l) = act_lod {
            self.send(Command::SetLod(l), "Setting LOD…");
        }
    }

    fn switch_tile(th: Theme, ui: &mut Ui, _icon: &str, label: &str, on: bool) -> bool {
        let mut clicked = false;
        Frame::default()
            .fill(th.well)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(10.0))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(_icon).size(14.0).color(th.text3));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        clicked = Self::om_switch(th, ui, on);
                    });
                });
                ui.add_space(10.0);
                ui.label(egui::RichText::new(label).size(13.0).color(th.text1));
            });
        clicked
    }

    fn processing_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut t_motion = false;
        let mut t_snap = false;
        let mut t_ripple = false;
        let mut t_perf = false;
        let mut t_turbo = false;
        let mut act_angle = false;
        Self::panel(th, ui, "⚙", "Processing", |ui| {
            let half = (ui.available_width() - 8.0) / 2.0;
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(half);
                    t_motion = Self::switch_tile(th, ui, "∿", "Motion Sync", self.motion_sync);
                });
                ui.add_space(8.0);
                ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(half);
                    t_snap = Self::switch_tile(th, ui, "∠", "Angle snapping", self.snap);
                });
            });
            ui.add_space(8.0);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(half);
                    t_ripple = Self::switch_tile(th, ui, "≋", "Ripple control", self.ripple);
                });
                ui.add_space(8.0);
                ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                    ui.set_width(half);
                    t_perf = Self::switch_tile(th, ui, "⚔", "Performance mode", self.competition);
                });
            });
            ui.add_space(8.0);
            t_turbo = Self::switch_tile(th, ui, "⚡", "Turbo mode", self.twenty_k);
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Angle tune").size(13.0).color(th.text1));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(format!("{}°", self.angle)).size(12.0).color(th.text3));
                });
            });
            ui.horizontal(|ui| {
                if ui.add(Button::new("−").fill(th.well).rounding(Rounding::same(6.0))).clicked() {
                    self.angle = (self.angle - 1).clamp(-30, 30);
                    act_angle = true;
                }
                let aresp = ui.add(Slider::new(&mut self.angle, -30..=30).show_value(false));
                if aresp.drag_stopped() {
                    act_angle = true;
                }
                if ui.add(Button::new("+").fill(th.well).rounding(Rounding::same(6.0))).clicked() {
                    self.angle = (self.angle + 1).clamp(-30, 30);
                    act_angle = true;
                }
            });
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("-30°").size(11.0).color(th.text4));
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add_space((ui.available_width() - 70.0) / 2.0);
                });
                ui.label(egui::RichText::new("0°").size(11.0).color(th.text4));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new("+30°").size(11.0).color(th.text4));
                });
            });
        });
        if t_motion { self.motion_sync = !self.motion_sync; }
        if t_snap { self.snap = !self.snap; }
        if t_ripple { self.ripple = !self.ripple; }
        if t_perf { self.competition = !self.competition; }
        if t_turbo { self.twenty_k = !self.twenty_k; }
        if t_motion { let on = self.motion_sync; self.send(Command::SetBool { setting: BoolSetting::MotionSync, on }, "Toggling motion sync…"); }
        if t_snap { let on = self.snap; self.send(Command::SetBool { setting: BoolSetting::AngleSnapping, on }, "Toggling angle snapping…"); }
        if t_ripple { let on = self.ripple; self.send(Command::SetBool { setting: BoolSetting::Ripple, on }, "Toggling ripple control…"); }
        if t_perf { let on = self.competition; self.send(Command::SetBool { setting: BoolSetting::Competition, on }, "Toggling performance mode…"); }
        if t_turbo { let on = self.twenty_k; self.send(Command::SetBool { setting: BoolSetting::TwentyK, on }, "Toggling turbo mode…"); }
        if act_angle { let a = self.angle as i8; self.send(Command::SetAngle(a), "Setting angle tune…"); }
    }

    fn performance_tab(&mut self, ui: &mut Ui) {
        let total_w = ui.available_width();
        let left_w = total_w * 0.58;
        let right_w = total_w - left_w - 16.0;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(left_w);
                self.sensitivity_panel(ui);
                ui.add_space(16.0);
                self.report_panel(ui);
            });
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(right_w);
                self.liftoff_panel(ui);
                ui.add_space(16.0);
                self.processing_panel(ui);
            });
        });
    }

    fn advanced_tab(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let before_sleep = self.sleep;
        let mut act_sensor: Option<SensorMode> = None;
        Self::panel(th, ui, "☾", "Auto sleep", |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Sleep after inactivity").size(13.0).color(th.text1));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.scope(|ui| {
                        ui.set_width(180.0);
                        ComboBox::from_id_salt("sleep_dd")
                            .selected_text(self.sleep.label().to_string())
                            .show_ui(ui, |ui| {
                                for sl in SLEEPS {
                                    ui.selectable_value(&mut self.sleep, sl, sl.label());
                                }
                            });
                    });
                });
            });
        });
        ui.label(
            egui::RichText::new("Factory restore is in the sidebar footer. Polling rate changes re-enumerate the receiver; the app reconnects and verifies automatically.")
                .size(12.0)
                .color(th.text3),
        );
        ui.add_space(16.0);
        // Diagnostics collapsible panel.
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Diagnostics").size(15.0).strong().color(th.text1));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let chev = if self.diag_open { "⌃" } else { "⌄" };
                        if ui.add(Button::new(chev).fill(Color32::TRANSPARENT).stroke(Stroke::NONE)).clicked() {
                            self.diag_open = !self.diag_open;
                        }
                    });
                });
                if self.diag_open {
                    ui.add_space(8.0);
                    let vidpid = match &self.snapshot {
                        Some(s) => {
                            if let Some(pos) = s.device_label.find("pid=") {
                                let rest = &s.device_label[pos + 4..];
                                let hex: String = rest.chars().take(6).collect();
                                format!("0x3554 / {}", hex.to_uppercase())
                            } else {
                                "0x3554".to_string()
                            }
                        }
                        None => "–".to_string(),
                    };
                    let rows: [((&str, String), (&str, String)); 2] = [
                        (("Driver", "Scyrox · native HID".to_string()), ("VID / PID", vidpid)),
                        (("Build", format!("BETA · v{}", env!("CARGO_PKG_VERSION"))), ("Last command", self.status.clone())),
                    ];
                    let diag_cell_w = ui.available_width() / 2.0;
                    for ((l1, v1), (l2, v2)) in &rows {
                        ui.horizontal(|ui| {
                            for (lab, val) in [(l1, v1), (l2, v2)] {
                                ui.allocate_ui_with_layout(Vec2::new(diag_cell_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                                    ui.label(egui::RichText::new(*lab).size(12.0).color(th.text3));
                                    ui.label(egui::RichText::new(val.clone()).size(13.0).color(th.text1));
                                });
                            }
                        });
                        ui.add_space(4.0);
                        Self::hairline(th, ui);
                        ui.add_space(8.0);
                    }
                    if Self::om_button(th, ui, "Download diagnostics", false) {
                        let mut txt = format!("Scyrox driver diagnostics\nbuild v{}\nlast command: {}\n", env!("CARGO_PKG_VERSION"), self.status);
                        if let Some(s) = &self.snapshot {
                            txt.push_str(&format!(
                                "device {}\nrate code {} hz {:?}\ngrade {} count {}\ndebounce {}\nlod code {} sleep {}s ({}) sensor_mode {} angle {}\nbattery percent {:?} mv {:?} charging {}\nversion {}\nkeys {:?}\n",
                                s.device_label, s.rate_code, s.rate_hz, s.grade, s.dpi_count, s.debounce, s.lod_code, s.sleep_seconds, s.sleep_code, s.sensor_mode, s.angle,
                                s.battery.percent(), s.battery.mv, s.charging, s.version_raw,
                                s.keys.iter().take(6).map(|k| k.triple()).collect::<Vec<_>>()
                            ));
                        }
                        let path = config_dir().join("diagnostics.txt");
                        let _ = std::fs::create_dir_all(config_dir());
                        match std::fs::write(&path, txt) {
                            Ok(()) => self.status = format!("Diagnostics saved to {}", path.display()),
                            Err(e) => self.status = format!("Diagnostics failed: {e}"),
                        }
                    }
                    ui.add_space(8.0);
                    egui::CollapsingHeader::new("Reads").show(ui, |ui| {
                        match &self.snapshot {
                            Some(s) => {
                                ui.monospace(format!("rate_code={} grade={} dpi_count={}\ndebounce={} lod={:?} sleep={}s sensor_mode={} angle={}\nsnap={} ripple={} motion_sync={} 20k={} competition={}", s.rate_code, s.grade, s.dpi_count, s.debounce, s.lod, s.sleep_seconds, s.sensor_mode, s.angle, s.snap, s.ripple, s.motion_sync, s.twenty_k, s.competition));
                            }
                            None => { ui.label(egui::RichText::new("–").color(th.text3)); }
                        }
                    });
                    egui::CollapsingHeader::new("Raw snapshot").show(ui, |ui| {
                        match &self.snapshot {
                            Some(s) => {
                                ui.monospace(format!("{}\nversion_raw={}\nbattery_raw={}\nkeys={:?}", s.device_label, s.version_raw, crate::device::hex(&s.battery.raw), s.keys.iter().take(6).map(|k| k.triple()).collect::<Vec<_>>()));
                            }
                            None => { ui.label(egui::RichText::new("–").color(th.text3)); }
                        }
                    });
                }
            });
        ui.add_space(16.0);
        Self::panel(th, ui, "⚙", "Sensor mode", |ui| {
            Self::setting_row(th, ui, "Mode", "Inferred field — verify in the official app", |ui| {
                let opts: Vec<(String, SensorMode)> = SENSOR_MODES.iter().rev().map(|m| (m.label().to_string(), *m)).collect();
                if let Some(m) = Self::segmented(th, ui, "sensor_mode", &opts, self.sensor_mode) {
                    self.sensor_mode = m;
                    act_sensor = Some(m);
                }
            });
            Self::setting_row(th, ui, "Mouse pair", "Start dongle pairing", |ui| {
                if Self::om_button(th, ui, "Pair", false) {
                    self.send(Command::Pair, "Starting dongle pairing…");
                }
            });
        });
        if self.sleep != before_sleep {
            let sl = self.sleep;
            self.send(Command::SetSleep(sl), "Setting sleep time…");
        }
        if let Some(mode) = act_sensor {
            self.send(Command::SetSensorMode(mode), "Setting sensor mode…");
        }
    }

    fn figure(th: Theme, ui: &mut Ui, label: &str, value: &str, unit: &str, meta: &str) {
        ui.vertical(|ui| {
            ui.label(egui::RichText::new(label).size(12.0).color(th.text3));
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(value).size(30.0).strong().color(th.text1));
                if !unit.is_empty() {
                    ui.label(egui::RichText::new(unit).size(13.0).color(th.text3));
                }
            });
            if !meta.is_empty() {
                ui.label(egui::RichText::new(meta).size(12.0).color(th.text4));
            }
        });
    }

    fn fmt_int(v: u32) -> String {
        let digits = v.to_string();
        let mut out = String::new();
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }
        out
    }

    fn fmt_time(epoch: i64) -> String {
        let days = epoch.div_euclid(86400);
        let secs = epoch.rem_euclid(86400);
        let dow = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"][((days + 4) % 7) as usize];
        let h24 = secs / 3600;
        let min = (secs % 3600) / 60;
        let (h12, ap) = if h24 == 0 { (12, "AM") } else if h24 < 12 { (h24, "AM") } else if h24 == 12 { (12, "PM") } else { (h24 - 12, "PM") };
        format!("{dow} {h12}:{min:02} {ap}")
    }

    fn overview_tab(&mut self, ui: &mut Ui) {
        let th = self.theme;
        let mut act_grade: Option<u8> = None;
        // Current setup: header + meta, 4 figures with hairline dividers, DPI chips.
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Current setup").size(15.0).strong().color(th.text1));
                    ui.label(egui::RichText::new("Read from the device").size(12.0).color(th.text3));
                });
                ui.add_space(12.0);
                let (rate_v, rate_m) = match &self.snapshot {
                    Some(s) => (
                        s.rate_hz.map(|h| Self::fmt_int(h as u32)).unwrap_or_else(|| "–".into()),
                        "Up to 8,000 Hz".to_string(),
                    ),
                    None => ("–".into(), "no device".into()),
                };
                let batt_v = self
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.battery.percent())
                    .map(|p| p.to_string())
                    .unwrap_or_else(|| "–".into());
                let batt_m = match &self.snapshot {
                    Some(s) if s.charging => "Charging".to_string(),
                    Some(_) => "Discharging".to_string(),
                    None => "no device".to_string(),
                };
                let figs: [(String, String, &'static str, String); 4] = [
                    (
                        "Sensitivity".into(),
                        Self::fmt_int(self.dpi_values[self.grade] as u32),
                        "DPI",
                        format!("Stage {} of {}", self.grade + 1, self.dpi_count),
                    ),
                    ("Polling rate".into(), rate_v, "Hz", rate_m),
                    ("Battery".into(), batt_v, "%", batt_m),
                    ("Onboard profile".into(), format!("{}", self.profile + 1), "", String::new()),
                ];
                let total_w = ui.available_width();
                ui.horizontal(|ui| {
                    for (i, (label, value, unit, meta)) in figs.iter().enumerate() {
                        if i > 0 {
                            let (r, _) = ui.allocate_exact_size(Vec2::new(1.0, 58.0), Sense::focusable_noninteractive());
                            ui.painter_at(r).rect_filled(r, Rounding::ZERO, th.line1);
                            ui.add_space(14.0);
                        }
                        let col_w = (total_w - 60.0) / 4.0;
                        ui.allocate_ui_with_layout(Vec2::new(col_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                            ui.set_width(col_w);
                            Self::figure(th, ui, label, value, unit, meta);
                        });
                    }
                });
                ui.add_space(10.0);
                Self::hairline(th, ui);
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("DPI stages").size(12.0).color(th.text3));
                    ui.add_space(8.0);
                    for i in 0..self.dpi_count.min(8) {
                        let selected = self.grade == i;
                        let mut job = egui::text::LayoutJob::default();
                        if selected {
                            job.append("● ", 0.0, egui::TextFormat { color: th.accent, font_id: egui::FontId::proportional(12.0), ..Default::default() });
                        }
                        { let chip_txt = Self::fmt_int(self.dpi_values[i] as u32); job.append(&chip_txt, 0.0, egui::TextFormat { color: if selected { th.text1 } else { th.text3 }, font_id: egui::FontId::proportional(12.5), ..Default::default() }); }
                        let clicked = ui
                            .add(Button::new(job).fill(if selected { th.solid2 } else { th.well }).stroke(Stroke::new(1.0_f32, if selected { th.line2 } else { th.line1 })).rounding(Rounding::same(6.0)))
                            .clicked();
                        if clicked && !selected {
                            self.grade = i;
                            act_grade = Some(i as u8);
                        }
                    }
                });
            });
        if let Some(g) = act_grade {
            self.send(Command::SetDpiGrade(g), &format!("Setting DPI stage {}…", g + 1));
        }
        ui.add_space(16.0);

        // Battery over time + Firmware, side by side.
        let half = (ui.available_width() - 16.0) / 2.0;
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(half);
                self.battery_panel(ui);
            });
            ui.add_space(16.0);
            ui.allocate_ui_with_layout(Vec2::new(half, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(half);
                self.firmware_panel(ui);
            });
        });
    }

    fn battery_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        Self::panel(th, ui, "", "Battery over time", |ui| {
            ui.label(egui::RichText::new("Recorded while connected, this session.").size(12.0).color(th.text3));
            ui.add_space(8.0);
            let hist = self.battery_history.clone();
            let (chart_rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 120.0), Sense::focusable_noninteractive());
            let cp = ui.painter_at(chart_rect);
            cp.rect_filled(chart_rect, Rounding::same(6.0), th.well);
            for i in 1..4 {
                let y = chart_rect.bottom() - chart_rect.height() * i as f32 / 4.0;
                cp.line_segment([Pos2::new(chart_rect.left(), y), Pos2::new(chart_rect.right(), y)], Stroke::new(1.0_f32, th.line1));
            }
            if hist.is_empty() {
                cp.text(chart_rect.center(), Align2::CENTER_CENTER, "No samples yet.", egui::FontId::proportional(12.0), th.text4);
            } else {
                let n = hist.len();
                let pt = |i: usize, pct: u8| {
                    let x = if n == 1 {
                        chart_rect.center().x
                    } else {
                        chart_rect.left() + chart_rect.width() * i as f32 / (n - 1) as f32
                    };
                    let y = chart_rect.bottom() - chart_rect.height() * (pct as f32 / 100.0);
                    Pos2::new(x, y)
                };
                let fill_col = Color32::from_rgba_unmultiplied(th.accent.r(), th.accent.g(), th.accent.b(), 78);
                if n == 1 {
                    let p = pt(0, hist[0].1);
                    cp.line_segment([Pos2::new(chart_rect.left(), p.y), Pos2::new(chart_rect.right(), p.y)], Stroke::new(1.5_f32, th.accent));
                } else {
                    for i in 0..n - 1 {
                        let a = pt(i, hist[i].1);
                        let b = pt(i + 1, hist[i + 1].1);
                        let quad = vec![
                            a,
                            b,
                            Pos2::new(b.x, chart_rect.bottom()),
                            Pos2::new(a.x, chart_rect.bottom()),
                        ];
                        cp.add(egui::Shape::convex_polygon(quad, fill_col, Stroke::NONE));
                        cp.line_segment([a, b], Stroke::new(1.5_f32, th.accent));
                    }
                }
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let first = hist.first().map(|(t, _)| Self::fmt_time(*t)).unwrap_or_default();
                let last = hist.last().map(|(t, _)| Self::fmt_time(*t)).unwrap_or_default();
                ui.label(egui::RichText::new(first).size(11.0).color(th.text4));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(egui::RichText::new(last).size(11.0).color(th.text4));
                });
            });
        });
    }

    fn firmware_panel(&mut self, ui: &mut Ui) {
        let th = self.theme;
        Frame::default()
            .fill(th.solid1)
            .stroke(Stroke::new(1.0_f32, th.line2))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(16.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new("Firmware update").size(15.0).strong().color(th.text1));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if Self::om_button(th, ui, "Check", false) {
                            self.status = "Firmware update check is not available for this protocol".to_string();
                        }
                        Frame::default().fill(th.well).rounding(Rounding::same(4.0)).inner_margin(Margin::symmetric(8.0, 3.0)).show(ui, |ui| {
                            ui.label(egui::RichText::new("Unknown").size(11.0).color(th.text3));
                        });
                    });
                });
                ui.add_space(10.0);
                Self::hairline(th, ui);
                ui.add_space(10.0);
                ui.label(egui::RichText::new(self.device_name()).size(13.0).color(th.text1));
                if let Some(s) = &self.snapshot {
                    ui.label(egui::RichText::new(format!("Mouse firmware {}", s.version_raw)).size(12.0).color(th.text3));
                    ui.label(egui::RichText::new(format!("ascii {}", s.version_ascii)).monospace().size(11.0).color(th.text4));
                } else {
                    ui.label(egui::RichText::new("–").color(th.text3));
                }
            });
    }

    // ---- settings tab ---------------------------------------------------------------
    fn settings_tab(&mut self, ui: &mut Ui) {
        let th = self.theme;
        Self::panel(th, ui, "", "Device", |ui| {
            if let Some(s) = &self.snapshot {
                for (k, v) in [
                    ("Interface", s.device_label.clone()),
                    ("Report rate", format!("code {} = {:?} Hz", s.rate_code, s.rate_hz)),
                    ("Version", s.version_raw.clone()),
                    ("Battery", format!("percent={:?} mv={:?} from_mv={:?} charging={}", s.battery.percent_first_byte, s.battery.mv, s.battery.percent_from_mv, s.charging)),
                    ("Sleep / LOD / sensor mode", format!("{}s · code {} · {}", s.sleep_seconds, s.lod_code, s.sensor_mode)),
                ] {
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(k).size(13.0).color(th.text2));
                        ui.label(egui::RichText::new(v).monospace().size(12.0).color(th.text1));
                    });
                }
            } else {
                ui.label(egui::RichText::new("No device data yet. Wake or move the mouse, then refresh.").color(th.text3));
            }
            ui.add_space(8.0);
            if Self::om_button(th, ui, "Refresh", false) {
                self.send(Command::Refresh, "Reading device…");
            }
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "", "Field confidence", |ui| {
            ui.label("Verified against hardware and DLL handlers: polling rate, DPI stages and values, LOD, sleep, debounce, angle mode, angle snapping, button mouse codes, macros.");
            ui.add_space(6.0);
            ui.label("Inferred from the DLL parser and setter layout. Verify each toggle in the official app after applying: ripple control, motion sync, 20K, highest performance, sensor mode.");
            ui.add_space(6.0);
            ui.label(egui::RichText::new(format!("Local loop settings: {}", loop_settings_path().display())).size(12.0).color(th.text3));
            ui.label(egui::RichText::new("Macro cycle modes have no field in the flash macro record, so they stay in this local JSON file.").size(12.0).color(th.text3));
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "", "Appearance", |ui| {
            ui.label(egui::RichText::new("Interface theme. Every control repaints from the same token set.").size(12.0).color(th.text3));
            ui.add_space(8.0);
            ui.horizontal_wrapped(|ui| {
                for key in THEME_KEYS {
                    let t = Theme::by_name(key);
                    let selected = self.theme_name == key;
                    let label = theme_display(key).to_string();
                    let resp = ui.add_sized(
                        [118.0, 48.0],
                        Button::new(
                            egui::RichText::new(label).size(12.0).strong().color(t.text1),
                        )
                        .fill(t.ink1)
                        .stroke(Stroke::new(1.0_f32, if selected { t.accent } else { t.line2 }))
                        .rounding(Rounding::same(10.0)),
                    );
                    if resp.clicked() {
                        self.theme = t;
                        self.theme_name = key.to_string();
                        self.save_prefs_current();
                        theme(ui.ctx(), &self.theme);
                    }
                    let _ = selected;
                }
            });
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "", "Artwork", |ui| {
            Self::setting_row(th, ui, "Device picture", "Vendor render from OpenMouse public/devices. Redistribution terms unconfirmed upstream.", |ui| {
                let opts: Vec<(String, usize)> = vec![
                    ("V6".into(), 0usize),
                    ("V8".into(), 1usize),
                    ("V8S".into(), 2usize),
                ];
                if let Some(i) = Self::segmented(th, ui, "artwork", &opts, self.artwork_idx) {
                    self.artwork_idx = i;
                    self.save_prefs_current();
                }
            });
        });
        ui.add_space(16.0);
        Self::panel(th, ui, "", "Permissions", |ui| {
            ui.label("Install the udev rule once so hidraw is accessible without root:");
            ui.monospace("sudo cp 99-scyrox.rules /etc/udev/rules.d/");
            ui.monospace("sudo udevadm control --reload-rules && sudo udevadm trigger");
            ui.label(egui::RichText::new("Replug the dongle, then check: ls -l /dev/hidraw*").size(12.0).color(th.text3));
            ui.label(egui::RichText::new("Flatpak launches with --device=all so the sandbox can open hidraw.").size(12.0).color(th.text3));
        });
        let _ = &self.snapshot;
    }

    // ---- help panel (OpenMouse HelpPanel: floating launcher + topics) -------------
    fn help_panel(&mut self, ctx: &egui::Context) {
        let th = self.theme;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.help_open = false;
        }
        let mut toggled = false;
        egui::Area::new(egui::Id::new("help_launcher"))
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -16.0))
            .show(ctx, |ui| {
                if ui
                    .add(Button::new(egui::RichText::new("?").size(16.0).strong().color(th.text1)).fill(th.solid2).stroke(Stroke::new(1.0_f32, th.line2)).rounding(Rounding::same(999.0)))
                    .on_hover_text("Help")
                    .clicked()
                {
                    toggled = true;
                }
            });
        if toggled {
            self.help_open = !self.help_open;
        }
        if !self.help_open {
            return;
        }
        egui::Window::new("Help")
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -64.0))
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_width(320.0);
                ui.label(egui::RichText::new("Common questions, answered here.").size(12.0).color(th.text3));
                egui::CollapsingHeader::new("Mouse not responding").show(ui, |ui| {
                    ui.label("Wake or move the mouse. A sleeping wireless mouse does not answer flash reads, so the app shows Not connected until it reports again.");
                });
                egui::CollapsingHeader::new("Polling rate changes reconnect").show(ui, |ui| {
                    ui.label("Changing polling rate resets the receiver. The app drops the stale handle, waits for re-enumeration, reopens and verifies by reading the rate back.");
                });
                egui::CollapsingHeader::new("Permissions on Linux").show(ui, |ui| {
                    ui.label("Install 99-scyrox.rules, reload udev rules, replug the dongle, then check ls -l /dev/hidraw*.");
                });
                egui::CollapsingHeader::new("Profiles and changes").show(ui, |ui| {
                    ui.label("Profile switching applies immediately from the sidebar, and every setting change applies as soon as you make it.");
                });
                if Self::om_button(th, ui, "Close", false) {
                    self.help_open = false;
                }
            });
    }

    // ---- restore confirm -------------------------------------------------------------
    fn restore_popup(&mut self, ctx: &egui::Context) {
        let th = self.theme;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.confirm_restore = false;
        }
        if !self.confirm_restore {
            return;
        }
        let mut confirm = false;
        let mut cancel = false;
        egui::Window::new("Restore factory settings?")
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.label("This clears onboard settings on the mouse. Continue?");
                ui.horizontal(|ui| {
                    if ui.add(Button::new("Cancel")).clicked() {
                        cancel = true;
                    }
                    if ui
                        .add(Button::new(egui::RichText::new("Restore").color(Color32::WHITE)).fill(th.bad))
                        .clicked()
                    {
                        confirm = true;
                    }
                });
            });
        if cancel {
            self.confirm_restore = false;
        }
        if confirm {
            self.confirm_restore = false;
            self.reconnecting = true;
            self.send(Command::FactoryReset, "Factory reset — device will re-enumerate…");
        }
    }
}

impl eframe::App for ScyroxApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let th = self.theme;
        self.poll_events();
        self.process_recorder_input(ctx);
        if self.tab == Tab::Buttons && !self.macros_loaded && !self.macros_loading && !self.busy {
            self.macros_loading = true;
            self.send(Command::LoadMacros, "Loading macros…");
        }
        if self.busy || self.reconnecting {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }

        self.sidebar(ctx);
        self.restore_popup(ctx);
        self.help_panel(ctx);

        egui::CentralPanel::default()
            .frame(Frame::default().fill(th.ink1).inner_margin(Margin::ZERO))
            .show(ctx, |ui| {
                let rect = ui.max_rect();
                let painter = ui.painter_at(rect);
                self.draw_ascii(&painter, rect);
                if self.app_start.elapsed().as_millis() < 600 {
                    ctx.request_repaint_after(std::time::Duration::from_millis(16));
                }
                // Center content via frame margins (finite outer rect), ScrollArea inside width-constrained allocate.
                let outer_w = rect.width();
                let content_w = (outer_w - 64.0).min(1160.0).max(300.0);
                let pad = ((outer_w - content_w) / 2.0).max(16.0);
                Frame::default()
                    .inner_margin(Margin { left: pad, right: pad, top: 0.0, bottom: 0.0 })
                    .show(ui, |ui| {
                        ui.allocate_ui_with_layout(
                            Vec2::new(content_w, ui.available_height()),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(content_w);
                                egui::ScrollArea::vertical()
                                    .id_salt("page")
                                    .show(ui, |ui| {
                                        ui.set_width(content_w);
                                        ui.add_space(28.0);
                                        self.device_page(ui);
                                        ui.add_space(28.0);
                                    });
                            },
                        );
                    });
            });
    }
}

impl ScyroxApp {
    /// Device page: rail (280px) + workspace with tab well, per OpenMouse DESIGN.md.
    fn device_page(&mut self, ui: &mut Ui) {
        let th = self.theme;
        ui.horizontal_top(|ui| {
            // Device rail.
            ui.allocate_ui_with_layout(Vec2::new(280.0, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(280.0);
                ui.label(
                    egui::RichText::new(format!("Devices › {}", self.device_name()))
                        .size(11.0)
                        .color(th.text3),
                );
                ui.add_space(4.0);
                ui.label(egui::RichText::new(self.device_name()).size(22.0).strong().color(th.text1));
                ui.horizontal(|ui| {
                    let col = if self.connected { th.accent } else { th.bad };
                    let (r, _) = ui.allocate_exact_size(Vec2::new(10.0, 16.0), Sense::focusable_noninteractive());
                    ui.painter_at(r).circle_filled(r.center(), 4.0, col);
                    ui.label(egui::RichText::new(if self.connected { "Connected" } else { "Not connected" }).size(12.0).color(th.text2));
                    ui.label(egui::RichText::new("Wireless").size(12.0).color(th.text3));
                });
                ui.add_space(6.0);
                self.draw_mouse_render(ui);
                if !self.connected {
                    ui.label(
                        egui::RichText::new("Wake or move the mouse, then refresh from the sidebar.")
                            .size(12.0)
                            .color(th.text3),
                    );
                }
            });

            ui.add_space(16.0);

            // Workspace: tab well + panels.
            let work_w = (ui.available_width() - 16.0).max(320.0);
            ui.allocate_ui_with_layout(Vec2::new(work_w, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.set_width(work_w);
                let tab_opts: [(String, Tab); 5] = [
                    ("Overview".into(), Tab::Overview),
                    ("Performance".into(), Tab::Performance),
                    ("Buttons".into(), Tab::Buttons),
                    ("Advanced".into(), Tab::Advanced),
                    ("Profiles".into(), Tab::Profiles),
                ];
                Frame::default()
                    .fill(th.well)
                    .stroke(Stroke::new(1.0_f32, th.line1))
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::same(4.0))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = Vec2::new(4.0, 0.0);
                            for (label, tab) in &tab_opts {
                                let sel = self.tab == *tab;
                                let clicked = ui
                                    .add(
                                        Button::new(egui::RichText::new(label.clone()).size(12.5).color(if sel { th.text1 } else { th.text3 }))
                                            .fill(if sel { th.solid2 } else { Color32::TRANSPARENT })
                                            .stroke(Stroke::new(1.0_f32, if sel { th.accent } else { Color32::TRANSPARENT }))
                                            .rounding(Rounding::same(6.0)),
                                    )
                                    .clicked();
                                if clicked {
                                    self.tab = *tab;
                                }
                            }
                        });
                    });
                ui.add_space(16.0);
                match self.tab {
                    Tab::Overview => self.overview_tab(ui),
                    Tab::Performance => self.performance_tab(ui),
                    Tab::Buttons => self.buttons_tab(ui),
                    Tab::Advanced => self.advanced_tab(ui),
                    Tab::Profiles => self.profiles_tab(ui),
                    Tab::Settings => self.settings_tab(ui),
                }
            });
        });
    }
}

fn theme(ctx: &egui::Context, th: &Theme) {
    // DM Sans (SIL OFL 1.1, assets/fonts/DM-Sans-OFL.txt), OpenMouse typeface.
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "dm_sans".to_owned(),
        egui::FontData::from_static(include_bytes!(
            "../assets/fonts/DMSans-Variable.ttf"
        )),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "dm_sans".to_owned());
    fonts
        .families
        .entry(egui::FontFamily::Name("dm_sans".into()))
        .or_default()
        .push("dm_sans".to_owned());
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = th.ink1;
    visuals.window_fill = th.solid2;
    visuals.extreme_bg_color = th.well;
    visuals.selection.bg_fill = th.accent;
    visuals.selection.stroke = Stroke::new(1.0_f32, th.on_accent);
    visuals.hyperlink_color = th.accent;
    visuals.widgets.noninteractive.bg_fill = th.solid1;
    visuals.widgets.noninteractive.weak_bg_fill = th.solid1;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, th.line2);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, th.text1);
    visuals.widgets.inactive.bg_fill = th.solid2;
    visuals.widgets.inactive.weak_bg_fill = th.solid2;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, th.line2);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, th.text2);
    visuals.widgets.hovered.bg_fill = th.surface3;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, th.line2);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, th.text1);
    visuals.widgets.active.bg_fill = th.accent;
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, th.on_accent);
    visuals.widgets.open.bg_fill = th.solid2;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, th.line2);
    visuals.override_text_color = Some(th.text1);
    ctx.set_visuals(visuals);
}

pub fn run() {
    // Window/taskbar icon: same green S tile as the sidebar logo.
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Scyrox Mouse Settings")
        .with_app_id("com.scyrox.driver")
        .with_inner_size([1408.0, 860.0])
        .with_min_inner_size([1150.0, 700.0]);
    if let Ok(img) = image::load_from_memory(include_bytes!("../assets/icon-512.png")) {
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        viewport = viewport.with_icon(std::sync::Arc::new(egui::IconData {
            rgba: rgba.into_raw(),
            width: w,
            height: h,
        }));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "Scyrox Mouse Settings",
        options,
        Box::new(|cc| {
            // theme applied after app creation below
            let mut app = ScyroxApp::new();
            theme(&cc.egui_ctx, &app.theme);
            // Device renders copied from OpenMouse public/devices (Scyrox
            // official galleries). Vendor art: redistribution unconfirmed
            // upstream, see README. Painter silhouette is the fallback.
            let artwork_files: [(&str, &[u8]); 3] = [
                ("scyrox-v6", include_bytes!("../assets/devices/scyrox-v6.png")),
                ("scyrox-v8", include_bytes!("../assets/devices/scyrox-v8.png")),
                ("scyrox-v8s", include_bytes!("../assets/devices/scyrox-v8s.png")),
            ];
            for (i, (name, bytes)) in artwork_files.iter().enumerate() {
                if let Ok(img) = image::load_from_memory(bytes) {
                    let rgba = img.to_rgba8();
                    let (w, h) = rgba.dimensions();
                    let ci = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    app.artwork_tex[i] = Some(cc.egui_ctx.load_texture(*name, ci, egui::TextureOptions::LINEAR));
                }
            }
            Ok(Box::new(app) as Box<dyn eframe::App>)
        }),
    );
    if let Err(e) = result {
        eprintln!("scyrox GUI failed: {e}");
        std::process::exit(1);
    }
}
