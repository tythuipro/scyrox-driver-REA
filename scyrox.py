"""ScyRox mouse/dongle HID protocol, reverse engineered from HIDUsb.dll.

Wire format (17-byte numbered HID reports, Report ID 0x08):
    [0]    0x08            Report ID (also first wire byte)
    [1]    command
    [2]    0x00            (internal header byte stripped by the DLL; always 0 on wire)
    [3]    addr high       flash commands (7/8); else 0
    [4]    addr low        flash commands (7/8); else 0
    [5]    payload length  (bit 7 = "encrypted link" flag, normally 0)
    [6..15] payload        (max 10 bytes per packet)
    [16]   checksum        (0x55 - sum(bytes[0..15])) & 0xff

Commands: 7 = write flash record, 8 = read flash record,
3 = online status, 4 = battery, 0x12 = version, 10 = unsolicited status push.
Flash records are value byte(s) followed by a checksum byte
((0x55 - sum(value bytes)) & 0xff), matching the device NVRAM layout.
"""
from __future__ import annotations

VID = 0x3554
PIDS = {0xF5F6, 0xF515, 0xF5F4, 0xF517, 0xF5F7}
REPORT_ID = 0x08
PACKET_LEN = 17
MAX_PAYLOAD = 10

CMD_WRITE_FLASH = 7
CMD_READ_FLASH = 8
CMD_ONLINE = 3
CMD_BATTERY = 4
CMD_VERSION = 0x12
CMD_STATUS_PUSH = 10

# Flash addresses (verified in HIDUsb.dll).
FLASH_REPORT_RATE = 0x0000   # u8 record: code, checksum
FLASH_DPI_COUNT = 0x0002     # u8 record
FLASH_CURRENT_DPI = 0x0004   # u8 record: grade index 0..7, checksum
FLASH_DPI_VALUES = 0x1B00    # 8 records, stride 6: u16,u16,u8,checksum
# Struct[6] <-> flash 0xa9. DebounceTime UI spinbox handlers write this field
# (range 0..20, parser default 8); semantics inferred, record format verified.
FLASH_DEBOUNCE = 0x00A9

# Verified from SensorRate UI handlers (code -> highlighted Hz label:
# member[8..14] = 125,250,500,1000,2000,4000,8000 at offsets 0x40..0x70)
# and confirmed live twice: code 4 = 250 Hz, code 1 = 1000 Hz (official app).
REPORT_RATE_HZ = {8: 125, 4: 250, 2: 500, 1: 1000, 16: 2000, 32: 4000, 64: 8000}
HZ_TO_CODE = {v: k for k, v in REPORT_RATE_HZ.items()}

# mV thresholds from the shipped usersetting/Config.ini (BatteryParam).
BATTERY_MV_THRESHOLDS = [
    3050, 3170, 3230, 3300, 3600, 3660, 3720, 3760, 3800, 3840, 3880,
    3920, 3940, 3960, 3980, 4000, 4020, 4040, 4060, 4080, 4110,
]


def checksum(data: bytes) -> int:
    return (0x55 - sum(data)) & 0xFF


def _seal(pkt: bytearray) -> bytes:
    pkt[16] = checksum(bytes(pkt[:16]))
    return bytes(pkt)


def build_generic(cmd: int, payload: bytes = b"", encrypted: bool = False) -> bytes:
    if len(payload) > MAX_PAYLOAD:
        raise ValueError("payload max 10 bytes")
    pkt = bytearray(PACKET_LEN)
    pkt[0] = REPORT_ID
    pkt[1] = cmd
    pkt[5] = len(payload) | (0x80 if encrypted else 0)
    pkt[6:6 + len(payload)] = payload
    return _seal(pkt)


def build_read_flash(addr: int, length: int, encrypted: bool = False) -> bytes:
    if not 1 <= length <= MAX_PAYLOAD:
        raise ValueError("read length 1..10")
    pkt = bytearray(PACKET_LEN)
    pkt[0] = REPORT_ID
    pkt[1] = CMD_READ_FLASH
    pkt[3] = (addr >> 8) & 0xFF
    pkt[4] = addr & 0xFF
    pkt[5] = length | (0x80 if encrypted else 0)
    return _seal(pkt)


def build_write_flash(addr: int, record: bytes, encrypted: bool = False) -> bytes:
    if not 1 <= len(record) <= MAX_PAYLOAD:
        raise ValueError("record length 1..10")
    pkt = bytearray(PACKET_LEN)
    pkt[0] = REPORT_ID
    pkt[1] = CMD_WRITE_FLASH
    pkt[3] = (addr >> 8) & 0xFF
    pkt[4] = addr & 0xFF
    pkt[5] = len(record) | (0x80 if encrypted else 0)
    pkt[6:6 + len(record)] = record
    return _seal(pkt)


def record_u8(value: int) -> bytes:
    b = bytes([value & 0xFF])
    return b + bytes([checksum(b)])


def record_bytes(values: bytes) -> bytes:
    return values + bytes([checksum(values)])


def check_packet(pkt: bytes) -> bool:
    return (
        len(pkt) == PACKET_LEN
        and pkt[0] == REPORT_ID
        and pkt[16] == checksum(pkt[:16])
    )


def parse_response(pkt: bytes):
    """Return (cmd, addr_or_0, payload10). Raise ValueError on bad checksum/id."""
    if len(pkt) != PACKET_LEN:
        raise ValueError(f"short packet {len(pkt)}")
    if pkt[0] != REPORT_ID:
        raise ValueError(f"bad report id {pkt[0]:#x}")
    if pkt[16] != checksum(pkt[:16]):
        raise ValueError("bad packet checksum")
    addr = (pkt[3] << 8) | pkt[4] if pkt[1] in (CMD_READ_FLASH, CMD_WRITE_FLASH) else 0
    return pkt[1], addr, bytes(pkt[6:16])


def battery_percent_from_mv(mv: int):
    """21 thresholds (3050..4110 mV) interpreted as 0%..100% in 5% steps."""
    idx = sum(1 for t in BATTERY_MV_THRESHOLDS if mv >= t) - 1
    return max(0, min(100, idx * 5))


class ScyroxError(Exception):
    pass


class Device:
    """Speaks the protocol over a transport with write(bytes)/read(timeout_ms)."""

    def __init__(self, transport, encrypted: bool = False, retries: int = 3,
                 timeout_ms: int = 500, log=None, reconnect_factory=None):
        self.t = transport
        self.encrypted = encrypted
        self.retries = retries
        self.timeout_ms = timeout_ms
        self.log = log or (lambda *a: None)
        self.unsolicited = []
        # Callable returning a fresh transport after USB re-enumeration
        # (e.g. after a polling-rate change resets the receiver).
        self.reconnect_factory = reconnect_factory

    def close(self):
        close = getattr(self.t, "close", None)
        if close:
            try:
                close()
            except Exception:
                pass

    def reconnect(self):
        """Close stale handle, wait for re-enumeration, open fresh transport."""
        if not self.reconnect_factory:
            raise ScyroxError("device disconnected and no reconnect factory")
        self.close()
        self.t = self.reconnect_factory()
        self.log("reconnected after re-enumeration")

    def _read_packet(self, timeout_ms):
        raw = self.t.read(timeout_ms)
        if not raw:
            return None
        raw = bytes(raw)
        if len(raw) == PACKET_LEN - 1:  # hidapi stripped the report id
            raw = bytes([REPORT_ID]) + raw
        if len(raw) != PACKET_LEN:
            self.log(f"ignore {len(raw)}-byte report")
            return None
        return raw

    def transact(self, pkt: bytes, expect_cmd: int, expect_addr=None):
        """Send packet, wait matching response.

        On write errors or exhausted retries, if a reconnect factory is
        configured, close the stale handle, wait for re-enumeration and
        resend once on a fresh handle. This is what makes polling-rate
        changes (which reset the receiver) recover instead of freezing.
        """
        attempts = self.retries + (1 if self.reconnect_factory else 0)
        reconnected = False
        for attempt in range(attempts):
            try:
                self.t.write(pkt)
            except Exception as e:
                self.log(f"write failed ({e}); will reconnect")
                if self.reconnect_factory and not reconnected:
                    reconnected = True
                    self.reconnect()
                    continue
                raise ScyroxError(f"hid write failed: {e}") from e
            ignores = 0
            while ignores < 50:
                try:
                    resp = self._read_packet(self.timeout_ms)
                except Exception as e:
                    self.log(f"read failed ({e}); treating as timeout")
                    resp = None
                if resp is None:
                    break
                ignores += 1
                try:
                    cmd, addr, payload = parse_response(resp)
                except ValueError as e:
                    self.log(f"ignore bad packet: {e}")
                    continue
                if cmd == CMD_STATUS_PUSH:
                    self.unsolicited.append(payload)
                    self.log(f"status push: {payload.hex()}")
                    continue
                if cmd != expect_cmd:
                    self.log(f"ignore cmd {cmd}")
                    continue
                if expect_addr is not None and addr != expect_addr:
                    self.log(f"ignore addr {addr:#x} != {expect_addr:#x}")
                    continue
                return payload, resp
            # timed out this attempt; on the last pre-reconnect attempt,
            # reconnect (device may have reset mid-request) and resend
            if (self.reconnect_factory and not reconnected
                    and attempt == self.retries - 1):
                reconnected = True
                self.log("no response; reconnecting after possible re-enumeration")
                self.reconnect()
        raise ScyroxError(f"no valid response for cmd {expect_cmd} (retries={self.retries})")

    # ---- flash ----
    def read_flash(self, addr: int, length: int) -> bytes:
        """Read raw flash bytes (record checksums included), chunked to 10/packet."""
        out = bytearray()
        while length > 0:
            n = min(length, MAX_PAYLOAD)
            pkt = build_read_flash(addr, n, self.encrypted)
            payload, _ = self.transact(pkt, CMD_READ_FLASH, expect_addr=addr)
            out += payload[:n]
            addr += n
            length -= n
        return bytes(out)

    def write_flash_record(self, addr: int, record: bytes):
        pkt = build_write_flash(addr, record, self.encrypted)
        payload, resp = self.transact(pkt, CMD_WRITE_FLASH, expect_addr=addr)
        if resp != pkt:
            self.log("warning: write echo differs from request")

    def read_u8_record(self, addr: int):
        raw = self.read_flash(addr, 2)
        if len(raw) < 2 or raw[1] != checksum(raw[:1]):
            raise ScyroxError(f"record checksum mismatch at {addr:#x}: {raw.hex()}")
        return raw[0]

    def write_u8_record(self, addr: int, value: int):
        self.write_flash_record(addr, record_u8(value))

    # ---- settings ----
    def get_report_rate_code(self) -> int:
        return self.read_u8_record(FLASH_REPORT_RATE)

    def get_report_rate_hz(self):
        return REPORT_RATE_HZ.get(self.get_report_rate_code())

    def set_report_rate_hz(self, hz: int):
        """Write polling rate. The receiver resets/re-enumerates on this
        change, so the ACK may never arrive: on failure, reconnect and
        verify by reading the rate back."""
        if hz not in HZ_TO_CODE:
            raise ValueError(f"hz must be one of {sorted(HZ_TO_CODE)}")
        code = HZ_TO_CODE[hz]
        try:
            self.write_u8_record(FLASH_REPORT_RATE, code)
            return
        except ScyroxError:
            if not self.reconnect_factory:
                raise
            self.log("rate write unacknowledged; reconnecting to verify")
            self.reconnect()
            readback = self.get_report_rate_code()
            if readback != code:
                raise ScyroxError(
                    f"rate write failed: readback code {readback} != target {code}")
            self.log("rate change verified after reconnect")

    def get_current_dpi_grade(self) -> int:
        return self.read_u8_record(FLASH_CURRENT_DPI)

    def set_current_dpi_grade(self, grade: int):
        if not 0 <= grade <= 7:
            raise ValueError("grade 0..7")
        self.write_u8_record(FLASH_CURRENT_DPI, grade)

    # ---- generic u8-record settings (flash addr per DLL parser) ----
    # struct offset -> flash record addr: +3=6,+4=8,+5=0xa,+7=0xab,+9=0xaf,
    # +10=0xb1,+11=0xb3,+12=0xb5,+13=0xb7,+14=0xb9,+15=0xbd(signed),+16=0xbf,
    # +0x90=0x4c,+0x91=0x4e,+0x92=0x50,+0x93=0x52
    def _get_u8(self, addr):
        return self.read_u8_record(addr)

    def _set_u8(self, addr, value):
        self.write_u8_record(addr, value & 0xFF)

    # LOD: struct+5. Encoding verified in SensorLOD handler: combo
    # [0.7mm,1mm,2mm] -> values [3,1,2].
    LOD_OPTIONS = [(0.7, 3), (1.0, 1), (2.0, 2)]

    def get_lod_mm(self):
        v = self._get_u8(0x000A)
        return dict((code, mm) for mm, code in self.LOD_OPTIONS).get(v, v)

    def set_lod_mm(self, mm: float):
        m = dict(self.LOD_OPTIONS)
        if mm not in m:
            raise ValueError(f"lod must be one of {sorted(m)}")
        self._set_u8(0x000A, m[mm])

    # Sleep: codes = seconds/10, written to struct+8 (0xad) and +13 (0xb7).
    SLEEP_OPTIONS = [(10, 1), (30, 3), (60, 6), (300, 30), (600, 60), (1800, 180)]

    def get_sleep_seconds(self):
        v = self._get_u8(0x00AD)
        return dict((code, s) for s, code in self.SLEEP_OPTIONS).get(v, v * 10)

    def set_sleep_seconds(self, seconds: int):
        m = dict(self.SLEEP_OPTIONS)
        if seconds not in m:
            raise ValueError(f"sleep must be one of {sorted(m)}")
        self._set_u8(0x00AD, m[seconds])
        self._set_u8(0x00B7, m[seconds])

    def get_angle_snapping(self) -> bool:
        return bool(self._get_u8(0x00AF))

    def set_angle_snapping(self, on: bool):
        self._set_u8(0x00AF, 1 if on else 0)

    def get_ripple(self) -> bool:  # inferred: +7 (StraightLine-class toggle)
        return bool(self._get_u8(0x00AB))

    def set_ripple(self, on: bool):
        self._set_u8(0x00AB, 1 if on else 0)

    def get_motion_sync(self) -> bool:  # inferred: +10
        return bool(self._get_u8(0x00B1))

    def set_motion_sync(self, on: bool):
        self._set_u8(0x00B1, 1 if on else 0)

    def get_20k(self) -> bool:  # inferred: +12
        return bool(self._get_u8(0x00B5))

    def set_20k(self, on: bool):
        self._set_u8(0x00B5, 1 if on else 0)

    def get_competition(self) -> bool:  # inferred: +14 (highest performance)
        return bool(self._get_u8(0x00B9))

    def set_competition(self, on: bool):
        self._set_u8(0x00B9, 1 if on else 0)

    # Sensor mode group +0x90/+0x93: setter writes enable=(mode!=0), +0x90=mode.
    # Labels inferred from ModeSelectDes (LP / HP / corded).
    SENSOR_MODES = ["LP", "HP", "Corded"]

    def get_sensor_mode(self):
        return self._get_u8(0x004C)

    def set_sensor_mode(self, mode: int):
        if not 0 <= mode <= 2:
            raise ValueError("mode 0..2")
        self._set_u8(0x0052, 1 if mode else 0)
        self._set_u8(0x004C, mode)

    # Mouse Angle Mode: struct+15 signed byte @0xbd, companion +16=1 @0xbf.
    def get_angle_mode(self) -> int:
        v = self._get_u8(0x00BD)
        return v - 256 if v > 127 else v

    def set_angle_mode(self, value: int):
        if not -30 <= value <= 30:
            raise ValueError("angle -30..30")
        self._set_u8(0x00BD, value & 0xFF)
        self._set_u8(0x00BF, 1)

    def get_dpi_count(self) -> int:
        return self._get_u8(FLASH_DPI_COUNT)

    def set_dpi_count(self, count: int):
        if not 1 <= count <= 8:
            raise ValueError("count 1..8")
        self._set_u8(FLASH_DPI_COUNT, count)

    # ---- profile / reset (generic commands) ----
    def set_profile(self, index: int):
        """Onboard profile 0..3 via cmd 0x0f (UsbServer_SetCurrentConfig)."""
        if not 0 <= index <= 3:
            raise ValueError("profile 0..3")
        self.query(0x0F, bytes([index]))

    def factory_reset(self):
        """cmd 0x09 SetClearSetting. Device resets; reconnect afterwards."""
        pkt = build_generic(9, b"", self.encrypted)
        try:
            self.transact(pkt, 9)
        except ScyroxError:
            pass  # reset drops the link; reconnect below
        if self.reconnect_factory:
            self.reconnect()

    # ---- button keys (flash 0x60+i*4: [type, code, sub, checksum]) ----
    def read_keys(self):
        raw = self.read_flash(0x60, 64)
        out = []
        for i in range(16):
            rec = raw[i * 4:(i + 1) * 4]
            ok = len(rec) == 4 and rec[3] == checksum(rec[:3])
            out.append({"index": i, "type": rec[0] if len(rec) > 0 else 0,
                        "code": rec[1] if len(rec) > 1 else 0,
                        "sub": rec[2] if len(rec) > 2 else 0, "checksum_ok": ok})
        return out

    def write_key(self, index: int, triple):
        if not 0 <= index <= 15:
            raise ValueError("key index 0..15")
        rec = bytes(triple[:3])
        if len(rec) < 3:
            raise ValueError("key record needs 3 bytes")
        self.write_flash_record(0x60 + index * 4, record_bytes(rec))

    # ---- macros (flash 0x300+i*0x180) ----
    # Raw: [name_len, name..., pad to 0x1f, count@0x1f, events@0x20 (5B each),
    #       checksum@0x20+5*count]. Event: [action|code_lo, b1, b2, delay_hi, delay_lo]
    # action bits: 0x80=down, 0x40=up, 0x00=press.
    def read_macro(self, index: int):
        if not 0 <= index <= 15:
            raise ValueError("macro 0..15")
        raw = self.read_flash(0x300 + index * 0x180, 0x180)
        nlen = raw[0] if raw else 0
        name = raw[1:1 + nlen].decode("latin1", "replace") if 0 < nlen <= 30 else ""
        count = raw[0x1F] if len(raw) > 0x1F else 0
        events = []
        valid = 2 <= count <= 70 and len(raw) >= 0x20 + count * 5 + 1 and \
            raw[0x20 + count * 5] == checksum(raw[0x1F:0x20 + count * 5])
        if valid:
            for i in range(count):
                e = raw[0x20 + i * 5:0x20 + (i + 1) * 5]
                events.append({
                    "action": {0x80: "down", 0x40: "up", 0x00: "press"}.get(e[0] & 0xC0, "press"),
                    "code_lo": e[0] & 0x0F, "b1": e[1], "b2": e[2],
                    "delay": (e[3] << 8) | e[4],
                })
        return {"index": index, "name": name, "count": count if valid else 0,
                "events": events, "valid": valid}

    def write_macro(self, index: int, name: str, events):
        """events: list of dicts {action: down/up/press, kind: key/mouse,
        code: int (HID usage for key, button bit for mouse), delay: ms}"""
        if not 0 <= index <= 15:
            raise ValueError("macro 0..15")
        if len(events) > 70:
            raise ValueError("macro max 70 events")
        raw = bytearray(0x180)
        nb = name.encode("latin1", "replace")[:30]
        raw[0] = len(nb)
        raw[1:1 + len(nb)] = nb
        raw[0x1F] = len(events)
        for i, ev in enumerate(events):
            base = 0x20 + i * 5
            act = {"down": 0x80, "up": 0x40, "press": 0x00}[ev.get("action", "press")]
            if ev.get("kind") == "mouse":
                raw[base] = act | (int(ev.get("code", 0)) & 0x0F)
                raw[base + 1] = 0
                raw[base + 2] = 0
            else:
                raw[base] = act
                raw[base + 1] = int(ev.get("code", 0)) & 0xFF
                raw[base + 2] = int(ev.get("b2", 0)) & 0xFF
            d = int(ev.get("delay", 0)) & 0xFFFF
            raw[base + 3] = (d >> 8) & 0xFF
            raw[base + 4] = d & 0xFF
        raw[0x20 + len(events) * 5] = checksum(bytes(raw[0x1F:0x20 + len(events) * 5]))
        addr = 0x300 + index * 0x180
        for off in range(0, 0x180, MAX_PAYLOAD):
            self.write_flash_record(addr + off, bytes(raw[off:off + MAX_PAYLOAD]))

        # DPI grade records (verified live on 0x3554:0xf5f7, sensor 3955):
    #  flash 0x0c+i*4: [reg_x, reg_y, byte2, checksum], DPI = (reg+1)*50
    #            e.g. regs (7,7)(15,15)(31,31)(63,63)(127,127) = 400..6400
    #  flash 0x2c+i*4: [r, g, b, checksum] LED colour per grade
    #  flash 0x1b00+i*6: [u16 a, u16 b, flag, checksum] (often unwritten/-1)
    def get_dpi_values(self):
        regs = self.read_flash(0x0C, 32)
        cols = self.read_flash(0x2C, 32)
        raw = self.read_flash(FLASH_DPI_VALUES, 48)
        out = []
        for i in range(8):
            rrec = regs[i * 4:(i + 1) * 4]
            crec = cols[i * 4:(i + 1) * 4]
            rec = raw[i * 6:(i + 1) * 6]
            ok = len(rec) == 6 and rec[5] == checksum(rec[:5])
            reg_ok = len(rrec) == 4 and rrec[3] == checksum(rrec[:3])
            a = int.from_bytes(rec[0:2], "little") if len(rec) >= 2 else 0
            b = int.from_bytes(rec[2:4], "little") if len(rec) >= 4 else 0
            flag = rec[4] if len(rec) > 4 else 0
            out.append({
                "grade": i,
                "reg_x": rrec[0] if len(rrec) > 0 else 0,
                "reg_y": rrec[1] if len(rrec) > 1 else 0,
                "dpi": (rrec[0] + 1) * 50 if reg_ok and len(rrec) > 0 else None,
                "dpi_y": (rrec[1] + 1) * 50 if reg_ok and len(rrec) > 1 else None,
                "color": tuple(crec[:3]) if len(crec) >= 3 else None,
                "a": a, "b": b, "flag": flag,
                "checksum_ok": ok, "reg_checksum_ok": reg_ok,
            })
        return out

    def set_dpi_value(self, grade: int, value: int, value_b=None):
        if not 0 <= grade <= 7:
            raise ValueError("grade 0..7")
        if (value - 50) % 50 != 0 or not 50 <= value <= 12800:
            raise ValueError("value must be 50..12800 in steps of 50 on this sensor family")
        # 1) register record at 0x0c+i*4 (preserve byte2)
        rrec = bytearray(self.read_flash(0x0C + grade * 4, 4))
        if len(rrec) < 4:
            raise ScyroxError("short dpi reg record")
        reg = value // 50 - 1
        rrec[0] = reg
        rrec[1] = (value_b // 50 - 1) if value_b is not None else reg
        self.write_flash_record(0x0C + grade * 4, record_bytes(bytes(rrec[:3])))
        # 2) display u16 record at 0x1b00+i*6 (preserve if valid, else init)
        rec = bytearray(self.read_flash(FLASH_DPI_VALUES + grade * 6, 6))
        if len(rec) < 6:
            raise ScyroxError("short dpi record")
        if rec[5] != checksum(bytes(rec[:5])):
            self.log("warning: dpi u16 record checksum invalid; initializing b=value flag=0")
            rec[2:4] = value.to_bytes(2, "little")
            rec[4] = 0
        rec[0:2] = value.to_bytes(2, "little")
        if value_b is not None:
            rec[2:4] = value_b.to_bytes(2, "little")
        self.write_flash_record(FLASH_DPI_VALUES + grade * 6, record_bytes(bytes(rec[:5])))

    def get_debounce(self) -> int:
        return self.read_u8_record(FLASH_DEBOUNCE)

    def set_debounce(self, ms: int):
        if not 0 <= ms <= 255:
            raise ValueError("debounce 0..255")
        self.write_u8_record(FLASH_DEBOUNCE, ms)

    # ---- generic queries ----
    def query(self, cmd: int, payload: bytes = b"") -> bytes:
        pkt = build_generic(cmd, payload, self.encrypted)
        data, _ = self.transact(pkt, cmd)
        return data

    def get_battery(self):
        data = self.query(CMD_BATTERY)
        info = {"raw": data.hex()}
        # Heuristic interpretations, raw always reported:
        if data and data[0] <= 100:
            info["percent_first_byte"] = data[0]
        for off in (0, 2, 4, 6, 8):
            mv = int.from_bytes(data[off:off + 2], "little")
            if 2800 <= mv <= 4300:
                info["mv_le"] = mv
                info["percent_from_mv"] = battery_percent_from_mv(mv)
                break
        return info

    def get_version(self):
        data = self.query(CMD_VERSION)
        return {"raw": data.hex(), "ascii": "".join(chr(c) if 32 <= c < 127 else "." for c in data)}


class HidTransport:
    """hidapi transport. Normalizes report-id stripping across platforms."""

    def __init__(self, dev):
        self.dev = dev

    def write(self, data: bytes):
        n = self.dev.write(bytes(data))
        if n < 0:
            raise ScyroxError("hid write failed")

    def close(self):
        try:
            self.dev.close()
        except Exception:
            pass

    def read(self, timeout_ms: int):
        # python-hidapi: timeout_ms=0 means *blocking forever* (hid_read).
        # Never pass 0: poll with 1 ms instead.
        if timeout_ms <= 0:
            timeout_ms = 1
        try:
            return self.dev.read(PACKET_LEN, timeout_ms=timeout_ms)
        except TypeError:  # very old python-hidapi without timeout kwarg
            self.dev.set_nonblocking(True)
            return self.dev.read(PACKET_LEN)


def find_candidates(vid: int = VID, pids=None):
    import hid
    pids = set(PIDS if pids is None else pids)
    out = []
    for d in hid.enumerate(vid, 0):
        if d["product_id"] in pids or vid == 0:
            out.append(d)
    if vid == 0:
        out = [d for d in out if d["vendor_id"] == VID and d["product_id"] in PIDS]
    return out


def probe_device(path, timeout_ms: int = 400, log=None) -> bool:
    """Open path, try a read-only flash read; True if protocol answers."""
    import hid
    dev = hid.device()
    try:
        dev.open_path(path if isinstance(path, bytes) else path.encode())
        t = HidTransport(dev)
        # drain stale input reports briefly
        for _ in range(8):
            if not t.read(0):
                break
        d = Device(t, retries=1, timeout_ms=timeout_ms, log=log)
        code = d.get_report_rate_code()
        return code in REPORT_RATE_HZ or code != 0
    except Exception:
        return False
    finally:
        try:
            dev.close()
        except Exception:
            pass


def _open_first(pid=None, path_substr=None, log=None, probe_timeout_ms: int = 400):
    import hid
    cands = find_candidates()
    if pid is not None:
        cands = [c for c in cands if c["product_id"] == pid]
    if path_substr:
        p = path_substr.encode() if isinstance(path_substr, str) else path_substr
        cands = [c for c in cands if p in c["path"]]
    # Vendor collections first (usage_page >= 0xFF00), then the rest.
    cands.sort(key=lambda c: 0 if (c.get("usage_page") or 0) >= 0xFF00 else 1)
    for c in cands:
        if log:
            log(f"probing {c['product_string']!r} pid={c['product_id']:#06x} "
                f"usage_page={c.get('usage_page')} usage={c.get('usage')} path={c['path']!r}")
        if probe_device(c["path"], timeout_ms=probe_timeout_ms, log=log):
            dev = hid.device()
            dev.open_path(c["path"])
            return c, HidTransport(dev)
    raise ScyroxError("no responsive ScyRox HID interface found "
                     "(see `list`; the vendor interface MI_01 must answer cmd 8)")


def open_device(pid=None, path_substr=None, log=None, probe_timeout_ms: int = 400,
                reconnect_wait_s: float = 8.0):
    import time

    info, transport = _open_first(pid, path_substr, log, probe_timeout_ms)

    def factory():
        """Wait for USB re-enumeration, then reopen the vendor interface."""
        deadline = time.monotonic() + reconnect_wait_s
        last = None
        while time.monotonic() < deadline:
            try:
                _info, t = _open_first(pid, path_substr, log, probe_timeout_ms)
                return t
            except Exception as e:
                last = e
                time.sleep(0.5)
        raise ScyroxError(f"device did not re-enumerate within "
                          f"{reconnect_wait_s:.0f}s: {last}")

    def on_reconnect():
        t = factory()
        return t

    device = Device(transport, log=log, reconnect_factory=on_reconnect)
    return info, device
