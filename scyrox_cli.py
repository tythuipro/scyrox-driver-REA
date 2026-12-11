#!/usr/bin/env python3
"""Minimal cross-platform ScyRox mouse CLI (Windows + Linux/hidraw).

Examples:
  python scyrox_cli.py list
  python scyrox_cli.py info
  python scyrox_cli.py get report-rate
  python scyrox_cli.py set report-rate 1000
  python scyrox_cli.py get dpi
  python scyrox_cli.py get dpi-values
  python scyrox_cli.py set dpi-grade 2
  python scyrox_cli.py set dpi-value 1 1600
  python scyrox_cli.py read-flash 0x1b00 48
"""
from __future__ import annotations

import argparse
import sys

from scyrox import (
    FLASH_DPI_VALUES, REPORT_RATE_HZ, Device, ScyroxError, find_candidates,
    open_device,
)


def _open(args):
    return open_device(
        pid=args.pid, path_substr=args.path, log=(print if args.verbose else None),
        probe_timeout_ms=args.probe_timeout,
    )


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(prog="scyrox")
    ap.add_argument("--pid", type=lambda x: int(x, 0), default=None,
                    help="product id, e.g. 0xf5f7 (default: all known)")
    ap.add_argument("--path", default=None, help="substring of HID path to force")
    ap.add_argument("--probe-timeout", type=int, default=400)
    ap.add_argument("-v", "--verbose", action="store_true")
    sub = ap.add_subparsers(dest="cmd", required=True)

    sub.add_parser("list", help="enumerate known PIDs (no device traffic)")
    sub.add_parser("info", help="probe + report rate, DPI grade/values, battery, version")

    g = sub.add_parser("get", help="query a setting")
    g.add_argument("what", choices=["report-rate", "dpi", "dpi-values", "debounce", "battery", "version"])

    s = sub.add_parser("set", help="change a setting")
    s.add_argument("what", choices=["report-rate", "dpi-grade", "dpi-value", "debounce"])
    s.add_argument("values", nargs="+", type=lambda x: int(x, 0))

    r = sub.add_parser("read-flash", help="dump raw flash bytes (checksums included)")
    r.add_argument("addr", type=lambda x: int(x, 0))
    r.add_argument("length", type=lambda x: int(x, 0))

    args = ap.parse_args(argv)

    try:
        if args.cmd == "list":
            cands = find_candidates()
            if args.pid is not None:
                cands = [c for c in cands if c["product_id"] == args.pid]
            for c in cands:
                print(f"pid=0x{c['product_id']:04x} iface={c.get('interface_number')} "
                      f"usage_page=0x{c.get('usage_page') or 0:04x} usage={c.get('usage')} "
                      f"product={c.get('product_string')!r} path={c['path']!r}")
            if not cands:
                print("no devices with VID 0x3554 / known PIDs")
            return 0

        info, dev = _open(args)
        print(f"device: {info.get('product_string')!r} pid=0x{info['product_id']:04x} "
              f"path={info['path']!r}")

        if args.cmd == "info":
            code = dev.get_report_rate_code()
            print(f"report-rate: code={code} hz={REPORT_RATE_HZ.get(code)}")
            print(f"current-dpi-grade: {dev.get_current_dpi_grade()}")
            for e in dev.get_dpi_values():
                print(f"dpi grade {e['grade']}: dpi={e['dpi']} dpi_y={e['dpi_y']} "
                      f"regs=({e['reg_x']},{e['reg_y']}) color={e['color']} "
                      f"u16=({e['a']},{e['b']},{e['flag']})")
            print(f"key-response-time/debounce (@0xa9): {dev.get_debounce()}")
            print(f"battery: {dev.get_battery()}")
            print(f"version(raw): {dev.get_version()}")
            return 0

        if args.cmd == "get":
            if args.what == "report-rate":
                code = dev.get_report_rate_code()
                print(f"code={code} hz={REPORT_RATE_HZ.get(code)}")
            elif args.what == "dpi":
                print(dev.get_current_dpi_grade())
            elif args.what == "dpi-values":
                for e in dev.get_dpi_values():
                    print(f"grade {e['grade']}: dpi={e['dpi']} dpi_y={e['dpi_y']} "
                          f"regs=({e['reg_x']},{e['reg_y']}) color={e['color']} "
                          f"u16=({e['a']},{e['b']},{e['flag']})")
            elif args.what == "debounce":
                print(dev.get_debounce())
            elif args.what == "battery":
                print(dev.get_battery())
            elif args.what == "version":
                print(dev.get_version())
            return 0

        if args.cmd == "set":
            if args.what == "report-rate":
                dev.set_report_rate_hz(args.values[0])
                print(f"report-rate set to {args.values[0]} Hz (readback code="
                      f"{dev.get_report_rate_code()})")
            elif args.what == "dpi-grade":
                dev.set_current_dpi_grade(args.values[0])
                print(f"current dpi grade set to {args.values[0]} (readback "
                      f"{dev.get_current_dpi_grade()})")
            elif args.what == "dpi-value":
                grade, value = args.values[0], args.values[1]
                value_b = args.values[2] if len(args.values) > 2 else None
                dev.set_dpi_value(grade, value, value_b)
                print(f"dpi grade {grade} set to a={value}" +
                      (f" b={value_b}" if value_b is not None else " (b preserved)"))
            elif args.what == "debounce":
                dev.set_debounce(args.values[0])
                print(f"debounce set to {args.values[0]} (readback {dev.get_debounce()})")
            return 0

        if args.cmd == "read-flash":
            data = dev.read_flash(args.addr, args.length)
            for i in range(0, len(data), 16):
                chunk = data[i:i + 16]
                print(f"{args.addr + i:04x}: {' '.join(f'{b:02x}' for b in chunk)}")
            return 0

    except (ScyroxError, ValueError, OSError) as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
