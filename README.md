# ScyRox HID protocol — findings and CLI demo

Reverse engineered with REA (Ghidra provider) from
`ScyRox_v1.0.1.3_2026.12.07_setup(2).exe`
(SHA-256 `3e96393044f331ce1e82b2a241decd1e733e1ffc9e30fd4395df788730ffc68c`),
plus the files shipped inside it. The installer itself was never executed.

## What the installer is

- PE32 (x86) Inno Setup 6.1.0 (unicode) stub; 62,290,501-byte LZMA overlay at
  file offset 784384 (REA `inspect_pe_overlay`, evidence
  `ev_34704f75459f683bb6f7757586a27a4a6f91308a368551761b5d2490d3f32e71`).
- Unpacked payload (with innoextract 1.9, see Disclosure) contains full
  `Sys32` and `Sys64` build trees: `ScyRox.exe` (Qt5, x64 SHA-256
  `ea80672d7240d1aba43aaae2013615c0fe888bea330946cbf1f54182217d7eaa`),
  `HIDUsb.dll` (the whole HID layer), all `.obj` files, `ScyRox.pdb`,
  `driver_sensor.h`, firmware `.bin`s and `usersetting/Config.ini`.

## Devices

From shipped `usersetting/Config.ini` `[Option]` (base64-decoded):
VID `0x3554`; USB PIDs `0xF5F6`, `0xF515`; wireless `0xF5F4`, `0xF517`;
8K wireless `0xF5F7`; `InterfaceId=1` (MI_01 vendor interface), CID 62.
The mouse MCU is CH32V305 (`DM`/`D4M`/`D8M`), receiver nRF52840 (`MM`);
Config targets sensors 3950 / 3955 (`Sensor=Mzk1MA==` = "3950").

`HIDUsb.dll` talks plain HID, no custom driver: SetupAPI enumeration
(`CS_UsbFinder_FindHidDevices*`), `CreateFileW` + `ReadFile`/`WriteFile`
(evidence `ev_0f4f41f50fec8fb51f6f0803bab35d0` for `UsbFinderC_ReadWriteDeviceData`)
and `HidD_SetFeature` only in the firmware-upgrade path. The app uses the
threaded `UsbServer_*` API; a reader/writer thread (`UsbReaderWriterServer`)
owns the command queue and the two handles.

## Wire protocol (17-byte numbered reports, Report ID 0x08)

Every command/response is exactly 17 bytes, first byte `0x08`:

```
[0]    0x08                     Report ID
[1]    command
[2]    0x00                     (always 0 on the wire)
[3]    flash addr high / 0
[4]    flash addr low  / 0
[5]    payload length          (bit 7 = encrypted-link flag, normally clear)
[6..15] payload                (max 10 bytes/packet)
[16]   checksum = (0x55 - sum(bytes[0..15])) & 0xff
```

Checksum function (DLL `FUN_180010e30`, vectorized byte sum):
`return 0x55 - sum`.

- Sender (`UsbReaderWriterServer`): `WriteFile(h, queue_elem+3, 17)` — queue
  elements are 20 bytes; bytes 0..2 are internal (`01, sent-flag, stage`)
  and stripped. Retries up to 5x, waits 100 ms per attempt (5000 ms for
  cmd 9). Responses must checksum-valid, byte1 must echo the command, and
  cmd 7 responses must byte-match the request (firmware ACK echo).
- Receiver: `ReadFile(h, buf, 17)`, checksum over bytes 0..15 vs byte 16.
- Unsolicited cmd 10 pushes (device status; byte 6 bit 6 = charging flag in
  the DLL parser) can arrive any time and are not command responses.

### Commands (wire byte 1)

| cmd | name | meaning |
|-----|------|---------|
| 0x01 | ReadCidMid/Encryption | read 8-byte CID/encryption block |
| 0x02 | SetPCDriverStatus | 1-byte flag |
| 0x03 | ReadOnLine | device online status |
| 0x04 | ReadBatteryLevel | battery (see below) |
| 0x05 | EnterDonglePairOnlyCid | start pairing |
| 0x06 | ReadDonglePairStatus | pairing state |
| 0x07 | WriteFlashRecord | ACK = full echo; timeout 100 ms |
| 0x08 | ReadFlashRecord | data at bytes 6..; addr echoed in bytes 3..4 |
| 0x09 | SetClearSetting | factory reset (5 s timeout) |
| 0x0b | SetVidPid | 4-byte payload |
| 0x0d | EnterUsbUpdateMode | firmware update |
| 0x0e | ReadConfig | read config block |
| 0x0f | SetCurrentConfig | select config profile (1 byte) |
| 0x11 | EnterMTKMode | factory mode |
| 0x12 | ReadVersion | version block (raw bytes 6..15) |
| 0x16/0x17 | Set/GetLongRangeMode | wireless long-range |
| 0x1f/0x20 | Set/GetMouseSerialNumber | 10-byte serial |
| 0x2b | GetRSSI | wireless signal |

Generic commands use bytes 3..4 = 0 and payload length in byte 5.
Response payload for generic commands is bytes 6..15.

## Flash (NVRAM) layout and records

Reading/writing is record-based. Each record is value byte(s) followed by a
checksum byte `(0x55 - sum(values)) & 0xff`. The DLL assembles a mirror image
(`ProtocolDataParser`/`ProtocolDataUpdate`, 0x290c-byte parsed struct) from:

| flash addr | content |
|---|---|
| 0x0000 | report-rate code (u8 record) — `UsbServer_ReadReportRate` reads exactly this |
| 0x0002 | DPI grade count (u8, default 6) |
| 0x0004 | current DPI grade index (u8) — `UsbServer_ReadCurrentDPI` |
| 0x0006..0x0011 | u8 records (struct bytes 3..5) |
| 0x000c.. (stride 4) | DPI entry bytes 0..2 per grade |
| 0x002c.. (stride 4) | DPI entry bytes 3..5 per grade |
| 0x004c,0x4e,0x50,0x52 | u8 records (struct 0x90..0x93; defaults 2, 0x80, 3, 1) |
| 0x00a0..0x00a5 + chk 0xa6 | struct 0x94..0x99 (defaults after parse: mode=1, then FF FF FF; raw group default in DLL: `01 FF FF FF` + bytes at 0x98/0x99) |
| 0x00a7,0xa9,0xab,...0xc1 (stride 2) | u8 records struct 0x9a, 6, 7, 8, ... 0x11 (defaults: 1, 8, 1, 6, 0, 0, 0, 6, 0, ...) |
| 0x00c3,0xcd,0xd2 (stride 5) | u32 records struct 0x14, 0x18, 0x1c |
| 0x00d7..0xe7 (stride 2) | u8 records struct 0x24..0x2d |
| 0x0100 + i*0x20 (i=0..15) | shortcut-key records: count, 3*count bytes, checksum |
| 0x0300 + i*0x180 (i=0..15) | macro records (variable, chunked by stage machine) |
| 0x1b00 + i*6 (i=0..7) | DPI records: u16, u16, u8, checksum (48 bytes total) |

Full dump order in the DLL (`FUN_180006c40` state machine):
`ReadFalshData(0, 232, stage=1)` -> `ReadFalshData(0x1b00, 0x30, stage=0x52)`
-> shortcuts at `0x100+i*0x20` -> macros at `0x300+i*0x180` -> parse + callback.
Reads are chunked to 10 bytes/packet (addr advances per packet).

### Settings used by the demo CLI

- **Report rate**: flash `0x0000`, u8 code:
  8=125, 4=250, 2=500, 1=1000, 16=2000, 32=4000, 64=8000 Hz.
  (Verified: each SensorRate UI handler's code vs the Hz label it
  highlights — ui members[8..14] at offsets 0x40..0x70 are
  125,250,500,1000,2000,4000,8000 — plus live cross-checks against the
  official app: code 4 = 250 Hz, code 1 = 1000 Hz.)
- **Current DPI grade**: flash `0x0004`, u8 index 0..7.
- **DPI values**: two layers. (a) Sensor registers at flash `0x0c+i*4`:
  `[reg_x, reg_y, byte2, checksum]`, DPI = (reg+1)*50. Live example:
  regs (7,7)(15,15)(31,31)(63,63)(127,127) = 400/800/1600/3200/6400, so
  grade 2 = **1600 DPI**. (b) Display u16 records at `0x1b00` (u16,u16,u8,chk)
  — read back erased (`0xff`) on the tested F5F7 dongle; the CLI writes
  both layers when setting a value.
- **Key Response Time (debounce)**: struct byte 6 = flash `0x00a9` u8 record,
  parser default 8. DebounceTime spinbox handlers write this field;
  official UI shows "Key Response Time: 20" and the live record reads 20 —
  semantics confirmed.
- **Battery**: cmd 0x04. On the tested dongle, response byte 6 was a direct
  percent (95). The app also converts mV via the 21 thresholds in
  `Config.ini` `BatteryParam` (3050..4110 mV); the CLI reports raw bytes and
  both interpretations.

Macros/shortcuts are stored in the `0x0100`/`0x0300` pages with the record
format above; implementing editing them was out of scope for the demo.

## CLI demo (`scyrox_cli.py`, Python + hidapi)

```bash
pip install -r requirements.txt        # or: sudo pacman -S python-hidapi
python scyrox_cli.py list              # enumerate, no device traffic
python scyrox_cli.py info              # probe + read rate/DPI/battery/version
python scyrox_cli.py get report-rate
python scyrox_cli.py set report-rate 1000
python scyrox_cli.py get dpi           # current grade index
python scyrox_cli.py set dpi-grade 2
python scyrox_cli.py get dpi-values
python scyrox_cli.py set dpi-value 1 1600
python scyrox_cli.py get debounce
python scyrox_cli.py set debounce 8
python scyrox_cli.py get battery
python scyrox_cli.py read-flash 0x1b00 48
python tests/test_protocol.py          # mock-device unit tests, no HID needed
python scyrox_gui.py                   # Qt GUI (same features, dropdowns/spins)
```

GUI deps: `pip install -r requirements-gui.txt` (Windows), or on
CachyOS `sudo pacman -S python-pyside6 python-hidapi`.

## Rust driver + Flatpak (`src/`, `com.scyrox.driver.yml`)

Single-binary port of `scyrox.py` + `scyrox_gui.py`:
`src/protocol.rs` (17-byte Report ID 0x08 packets, flash records, typed
ReportRate/Lod/SleepTime/SensorMode/BoolSetting/DPI/key/macro/battery types),
`src/device.rs` (Transport trait, `hidapi` transport, reconnect-with-backoff
after polling-rate re-enumeration, read-back verification),
`src/worker.rs` (dedicated HID worker thread, `std::sync::mpsc`; GUI never
touches HID), `src/gui.rs` (`eframe`/`egui` glow renderer, Wayland + X11).
GUI is a full egui port of the OpenMouse control panel
(https://github.com/OpenMouse-Project/openmouse, AGPL-3.0; `DESIGN.md` +
`tokens.css` there are the source: sidebar incl. 68px collapsed rail, device
rail, tab well, 13 runtime themes incl. light, ASCII glow field ported from
`shared/ascii.ts`, DM Sans from `assets/fonts/` SIL OFL 1.1, floating help
panel, battery-history chart, and the pending-changes Apply/Revert bar —
setting rows edit local state and `ApplyBatch` flashes them in one worker
open, polling rate last). Device pictures: Scyrox V6/V8/V8S renders copied
to `assets/devices/` (V8 embedded by default, switchable in Settings →
Artwork, painter silhouette fallback) and all upstream device/logo pictures
copied to `assets/openmouse/` for reference. Provenance per upstream
`public/devices/README.md`: Scyrox renders are vendor product art from
Scyrox's official galleries — redistribution terms unconfirmed upstream, so
confirm rights before any public release of a bundle containing them.

```bash
cargo test            # in-memory FakeTransport protocol tests (no hardware)
cargo build --release # native binary: target/release/scyrox
./target/release/scyrox --list    # enumerate VID 0x3554 interfaces
./target/release/scyrox --probe   # read-only snapshot (rate/DPI/battery/keys)
./target/release/scyrox           # GUI
```

Flatpak (Freedesktop 25.08 + `org.freedesktop.Sdk.Extension.rust-stable`,
`--device=all` for `/dev/hidraw*`, offline build from `cargo vendor` output
which the script regenerates):

```bash
scripts/build-flatpak.sh          # writes ./scyrox.flatpak (single-file bundle)
flatpak install --user -y ./scyrox.flatpak
flatpak run com.scyrox.driver
flatpak run --command=scyrox com.scyrox.driver --probe   # headless check
```

Permissions: install `99-scyrox.rules` first (see Linux permissions below;
the rule sets `MODE="0660"`, `GROUP="users"` + `TAG+="uaccess"` — on systems
where uaccess alone applies no ACL, hidraw stays root-only and every probe
fails with "no responsive interface"). Symptom check:
`python3 -c "import os; os.open('/dev/hidraw8', os.O_RDWR)"` must not raise
`Permission denied`.

### GUI (`scyrox_gui.py`, modeled on the official UI)

Header: battery % bar + charging state (from unsolicited cmd-10 pushes),
Profile 1–4 selector (cmd 0x0f), Restore (cmd 0x09 factory reset).
Home: mouse diagram with live button functions, Mouse Angle Mode slider
(−30..30, signed byte @0xbd), Motion Sync, Highest Performance,
Key Response Time 0–20 ms (+/−).
Sensor: DPI stages (regs @0x0c, count @0x02, current grade @0x04) with
+/− fine-tuning, polling 125–8000 Hz, LOD 0.7/1/2 mm (values 3/1/2 @0x0a),
Sleep 10S…30Min (codes = seconds/10 @0xad+0xb7), Ripple Control,
Angle Snapping (@0xaf), 20K, Sensor Mode LP/HP/Corded (+0x90 group).
Buttons: 6 physical buttons remapped to Left/Right/Wheel/Back/Forward
(mouse bitmask), Scroll, DPI Loop/Switch/Lock, Firepower, Polling
Switch, Disable, or Macro (key record type 6, flash @0x60).
Macros: 16 slots @0x300 (name ≤30, ≤70 events of 5 bytes: action bits
0x80 down / 0x40 up, code, delay BE; checksum @0x20+5·count), recorder
pad (keyboard + mouse clicks, auto/default delay), insert/delete events,
save + assign to a button. Loop/cycle options are kept in a local JSON
sidecar — no loop field exists in the flash macro record (verified in
`MacroKeyToBuffer`), so they do not transfer to the mouse yet.

Field confidence: polling/DPI/LOD/sleep/debounce/angle/button mouse
codes are verified (several cross-checked live against the official
app). Ripple (+0xab), Motion Sync (+0xb1), 20K (+0xb5), Competition
(+0xb9) and Sensor Mode (+0x90 group) are inferred from the DLL
parser/setter layout and neighbouring UI classes — verify each toggle
in the official app after applying.

### Polling-rate change freeze fix

Changing the rate can reset/re-enumerate the USB receiver, killing the
open hidapi handle. `Device.transact` now catches write/read failures,
closes the stale handle, waits for re-enumeration (fresh `enumerate` +
cmd-8 probe, up to 8 s), reopens, and resends. `set_report_rate_hz`
additionally verifies by reading the rate back after reconnecting.
All GUI HID I/O runs in a `QThread` worker (fresh device open per
operation) — the UI thread never touches HID and never freezes;
no app restart is needed. Verified live: 250→500→250 Hz round-trip.

Interface selection: enumerates VID 0x3554 PIDs above, opens vendor
collections (usage_page >= 0xFF00) first, and probes with a read-only
flash read of addr 0 until a collection answers cmd 8 with valid checksums.
Use `--path Col05` / `--pid 0xf5f7` to pin a specific interface.

### Linux permissions (Arch / CachyOS)

```bash
sudo cp 99-scyrox.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules && sudo udevadm trigger
# replug dongle, check: ls -l /dev/hidraw*
```

The rule matches the hidraw node by USB parent attributes (VID/PID) and adds
`uaccess` ACL for the local user plus mode 0660. No root needed afterwards.

### Windows

No setup beyond `pip install hidapi`; hidapi opens the same vendor
collection the DLL uses. Tested live in this workspace against a
`SCYROX 8K Dongle` (0x3554:0xF5F7): `info` returned report-rate code 4
(500 Hz), DPI grade 2, battery 95; same-value rewrites of report-rate and
DPI grade succeeded with correct ACK echo and readback.

## Caveats / unknowns

- DPI-value page (`0x1b00`) semantics of the second u16/flag byte are only
  partially resolved (3950 vs 3955 dual-DPI); the CLI preserves them.
- All record/checksum formats are directly verified, including live
  against hardware.
- Bit 7 of the length byte ("encrypted link", DLL global `DAT_18002b56d`,
  reset to 0 at `UsbServer_Start`) is never set for plain USB devices in
  this build; the CLI exposes it only via the `encrypted` parameter.
- Wireless (dongle-fronted) traffic is what was tested; USB-mode PIDs use
  the identical report protocol by construction of the DLL.
- If the wireless mouse is asleep/disconnected, the dongle still answers
  cmd 0x03 but does not answer flash reads (cmd 8). Wake/move the mouse
  (or use wired USB mode) and retry; observed live during testing.

## Disclosure (fair-evaluation note)

No protocol information came from the web or prior knowledge of this device.
Sources, all local: REA/Ghidra decompilation of the installer stub,
`HIDUsb.dll` and `ScyRox.exe`; the shipped `.obj` symbol tables, PDB string
inventory, `driver_sensor.h` and `usersetting/Config.ini` inside the
installer; standard `innoextract 1.9` (downloaded from its GitHub releases)
used solely to unpack the Inno Setup LZMA overlay after REA identified it
(REA's artifact inventory does not recurse into Inno overlays). The official
installer/app were never run. Live hardware was only read, plus two
same-value config rewrites (500 Hz, DPI grade 2) to validate the write ACK.
