"""Protocol unit tests with an in-memory fake device (no HID hardware)."""
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from scyrox import (
    CMD_BATTERY, CMD_READ_FLASH, CMD_WRITE_FLASH, FLASH_CURRENT_DPI,
    FLASH_DPI_VALUES, FLASH_REPORT_RATE, Device, build_read_flash,
    build_write_flash, check_packet, checksum, parse_response, record_bytes,
    record_u8,
)


class FakeDevice:
    """Flash-backed fake honouring records/checksums like the firmware."""

    def __init__(self):
        self.flash = bytearray(0x2000)
        self.flash[FLASH_REPORT_RATE:FLASH_REPORT_RATE + 2] = record_u8(1)   # 1000 Hz
        self.flash[FLASH_CURRENT_DPI:FLASH_CURRENT_DPI + 2] = record_u8(2)
        for i, v in enumerate([400, 800, 1600, 3200, 6400, 6400, 6000, 8000]):
            rec = record_bytes(v.to_bytes(2, "little") * 2 + b"\x01")
            self.flash[FLASH_DPI_VALUES + i * 6:FLASH_DPI_VALUES + i * 6 + 6] = rec
            reg = v // 50 - 1
            self.flash[0x0C + i * 4:0x0C + i * 4 + 4] = record_bytes(bytes([reg, reg, 0]))
        self._queue = []
        self.die_on_rate_write = False

    def close(self):
        pass

    def write(self, data):
        pkt = bytes(data)
        assert check_packet(pkt), "bad outgoing checksum"
        if self.die_on_rate_write and pkt[1] == CMD_WRITE_FLASH and pkt[3] == 0 and pkt[4] == 0:
            self.die_on_rate_write = False
            raise OSError("device gone (simulated re-enumeration)")
        cmd, addr, payload = parse_response(pkt)
        resp = bytearray(17)
        resp[0] = 8
        if cmd == CMD_READ_FLASH:
            n = pkt[5] & 0x7F
            resp[1] = CMD_READ_FLASH
            resp[3] = (addr >> 8) & 0xFF
            resp[4] = addr & 0xFF
            resp[6:6 + n] = self.flash[addr:addr + n]
        elif cmd == CMD_WRITE_FLASH:
            n = pkt[5] & 0x7F
            self.flash[addr:addr + n] = payload[:n]
            resp = bytearray(pkt)  # firmware echoes the whole packet
        elif cmd == CMD_BATTERY:
            resp[1] = CMD_BATTERY
            resp[6:8] = (3900).to_bytes(2, "little")
        else:
            raise AssertionError(f"unexpected cmd {cmd}")
        resp[16] = checksum(bytes(resp[:16]))
        self._queue.append(bytes(resp))

    def read(self, timeout_ms):
        return self._queue.pop(0) if self._queue else []


def make():
    fake = FakeDevice()
    return Device(fake, retries=2, timeout_ms=10)


def test_reconnect_after_rate_reset():
    fake = FakeDevice()
    fake.die_on_rate_write = True
    calls = []

    def factory():
        calls.append(1)
        return fake  # same flash, fresh handle (simulated)

    d = Device(fake, retries=2, timeout_ms=10, reconnect_factory=factory)
    d.set_report_rate_hz(250)  # must survive the simulated disconnect
    assert calls, "reconnect factory was not used"
    assert d.get_report_rate_code() == 4


def test_sensor_settings_and_macros():
    d = make()
    d.set_lod_mm(2.0)
    assert d.get_lod_mm() == 2.0
    d.set_lod_mm(0.7)
    assert d.get_lod_mm() == 0.7
    d.set_sleep_seconds(300)
    assert d.get_sleep_seconds() == 300
    d.set_angle_mode(-12)
    assert d.get_angle_mode() == -12
    d.set_angle_snapping(True)
    assert d.get_angle_snapping() is True
    d.set_ripple(True)
    assert d.get_ripple() is True
    d.set_sensor_mode(2)
    assert d.get_sensor_mode() == 2
    # keys
    d.write_key(3, (1, 16, 0))
    assert d.read_keys()[3]["type"] == 1 and d.read_keys()[3]["code"] == 16
    # macro roundtrip
    d.write_macro(0, "Test", [
        {"action": "down", "kind": "key", "code": 4, "delay": 10},
        {"action": "up", "kind": "key", "code": 4, "delay": 50},
    ])
    m = d.read_macro(0)
    assert m["valid"] and m["name"] == "Test" and m["count"] == 2
    assert m["events"][0]["action"] == "down" and m["events"][0]["b1"] == 4
    assert m["events"][0]["delay"] == 10 and m["events"][1]["delay"] == 50


def test_packet_layout():
    p = build_read_flash(0x1B00, 10)
    assert p[0] == 8 and p[1] == 8 and p[3] == 0x1B and p[4] == 0x00 and p[5] == 10
    assert check_packet(p)
    assert record_u8(8) == bytes([8, (0x55 - 8) & 0xFF])
    w = build_write_flash(0, record_u8(1))
    assert w[1] == 7 and w[5] == 2 and check_packet(w)


def test_report_rate_roundtrip():
    d = make()
    assert d.get_report_rate_code() == 1
    assert d.get_report_rate_hz() == 1000
    assert d.get_report_rate_code() == 1
    d.set_report_rate_hz(250)
    assert d.get_report_rate_code() == 4
    d.set_report_rate_hz(500)
    assert d.get_report_rate_code() == 2
    d.set_report_rate_hz(1000)
    assert d.get_report_rate_code() == 1
    d.set_report_rate_hz(8000)
    assert d.get_report_rate_code() == 64
    assert d.get_report_rate_hz() == 8000


def test_dpi_grade_and_values():
    d = make()
    assert d.get_current_dpi_grade() == 2
    d.set_current_dpi_grade(5)
    assert d.get_current_dpi_grade() == 5
    vals = d.get_dpi_values()
    assert [v["a"] for v in vals] == [400, 800, 1600, 3200, 6400, 6400, 6000, 8000]
    assert [v["dpi"] for v in vals] == [400, 800, 1600, 3200, 6400, 6400, 6000, 8000]
    assert all(v["checksum_ok"] and v["reg_checksum_ok"] for v in vals)
    d.set_dpi_value(1, 900)
    assert d.get_dpi_values()[1]["a"] == 900
    assert d.get_dpi_values()[1]["dpi"] == 900
    assert d.get_dpi_values()[1]["b"] == 800  # preserved


def test_battery_and_bad_checksum():
    d = make()
    b = d.get_battery()
    assert b["mv_le"] == 3900 and b["percent_from_mv"] == 50
    bad = bytearray(build_read_flash(0, 1))
    bad[6] ^= 0xFF
    assert not check_packet(bytes(bad))


if __name__ == "__main__":
    test_packet_layout()
    test_report_rate_roundtrip()
    test_dpi_grade_and_values()
    test_battery_and_bad_checksum()
    test_reconnect_after_rate_reset()
    test_sensor_settings_and_macros()
    print("all protocol tests passed")
