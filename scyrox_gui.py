#!/usr/bin/env python3
"""ScyRox GUI (PySide6) — Windows + Linux (Arch/CachyOS), modeled on the
official Scyrox driver UI.

Install:
  Windows: pip install -r requirements-gui.txt
  CachyOS: sudo pacman -S python-pyside6 python-hidapi  (+ 99-scyrox.rules)

Run:  python scyrox_gui.py
Wake/move the mouse first — a sleeping wireless mouse does not answer
flash reads. All HID I/O runs in a worker thread. Changing the polling
rate resets the receiver: the worker closes the stale handle, waits for
USB re-enumeration, reopens, and verifies by reading the rate back —
the UI never freezes and no restart is needed.

Field-confidence notes are in README.md (some toggles are inferred from
the DLL parser/setter layout and labelled as such in tooltips).
"""
from __future__ import annotations

import json
import os
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from PySide6.QtCore import (
    QObject, QRunnable, QStandardPaths, QThreadPool, Qt, QTimer, Signal, Slot,
)
from PySide6.QtGui import QKeyEvent, QMouseEvent
from PySide6.QtWidgets import (
    QApplication, QCheckBox, QComboBox, QFormLayout, QGridLayout, QHBoxLayout,
    QLabel, QListWidget, QMainWindow, QMessageBox, QProgressBar, QPushButton,
    QRadioButton, QSlider, QSpinBox, QTabWidget, QVBoxLayout, QWidget,
)

from scyrox import HZ_TO_CODE, REPORT_RATE_HZ, open_device

HZ_LIST = [125, 250, 500, 1000, 2000, 4000, 8000]
LOD_LIST = [(0.7, "0.7mm"), (1.0, "1mm"), (2.0, "2mm")]
SLEEP_LIST = [(10, "10Sec"), (30, "30Sec"), (60, "1Min"), (300, "5Min"),
              (600, "10Min"), (1800, "30Min")]
SENSOR_MODES = ["LP", "HP", "Corded"]

PHYSICAL_BUTTONS = ["Left Click", "Right Click", "Wheel Click",
                    "Rear Side (Forward)", "Front Side (Firepower)",
                    "Bottom (DPI)"]
# name -> (type, code, sub) ; Macro is special-cased as [6, slot, macro_idx]
FUNCTIONS = [
    ("Left Click", (1, 1, 0)), ("Right Click", (1, 2, 0)),
    ("Wheel Click", (1, 4, 0)), ("Back", (1, 8, 0)),
    ("Forward", (1, 16, 0)), ("Disable", (0, 0, 0)),
    ("Scroll Left", (3, 1, 0)), ("Scroll Right", (3, 2, 0)),
    ("DPI Loop", (2, 1, 0)), ("DPI Switch", (2, 2, 0)), ("DPI Lock", (2, 3, 0)),
    ("Firepower", (4, 10, 0)), ("Polling Rate Switch", (7, 0, 0)),
    ("Macro", (6, 0, 0)),
]
FUNC_BY_TRIPLE = {v: k for k, v in FUNCTIONS}

# Qt key -> USB HID usage (common keys; recorder covers letters/digits/nav)
def qt_to_hid(key: int) -> int | None:
    from PySide6.QtCore import Qt as _Qt
    if _Qt.Key_A <= key <= _Qt.Key_Z:
        return 4 + (key - _Qt.Key_A)
    if _Qt.Key_1 <= key <= _Qt.Key_9:
        return 30 + (key - _Qt.Key_1)
    if key == _Qt.Key_0:
        return 39
    table = {
        _Qt.Key_Space: 44, _Qt.Key_Return: 40, _Qt.Key_Enter: 40,
        _Qt.Key_Escape: 41, _Qt.Key_Backspace: 42, _Qt.Key_Tab: 43,
        _Qt.Key_Up: 82, _Qt.Key_Down: 81, _Qt.Key_Left: 80, _Qt.Key_Right: 79,
        _Qt.Key_Shift: 225, _Qt.Key_Control: 224, _Qt.Key_Alt: 226,
    }
    if key in table:
        return table[key]
    if _Qt.Key_F1 <= key <= _Qt.Key_F12:
        return 57 + (key - _Qt.Key_F1)
    return None


class _Signals(QObject):
    done = Signal(object)
    failed = Signal(str)
    progress = Signal(str)


class _Job(QRunnable):
    """One HID operation on the thread pool.

    A fresh open per job plus a busy-guard in MainWindow means jobs
    never overlap — the previous per-operation QThread/Worker objects
    were overwritten while still finishing, which crashed the app
    right after applying changes.
    """

    def __init__(self, mode: str, params: dict, signals: _Signals):
        super().__init__()
        self.mode = mode
        self.params = params
        self.signals = signals

    def run(self):
        dev = None
        try:
            info, dev = open_device(log=lambda m: self.signals.progress.emit(str(m)))
            result = {"device": f"{info.get('product_string')!r} "
                                f"pid=0x{info['product_id']:04x}"}
            if self.mode == "read":
                result["rate_code"] = dev.get_report_rate_code()
                result["rate_hz"] = REPORT_RATE_HZ.get(result["rate_code"])
                result["grade"] = dev.get_current_dpi_grade()
                result["dpi_count"] = dev.get_dpi_count()
                result["dpi_values"] = dev.get_dpi_values()
                result["debounce"] = dev.get_debounce()
                result["lod"] = dev.get_lod_mm()
                result["sleep"] = dev.get_sleep_seconds()
                result["snap"] = dev.get_angle_snapping()
                result["ripple"] = dev.get_ripple()
                result["motion"] = dev.get_motion_sync()
                result["k20"] = dev.get_20k()
                result["competition"] = dev.get_competition()
                result["sensor_mode"] = dev.get_sensor_mode()
                result["angle"] = dev.get_angle_mode()
                result["keys"] = dev.read_keys()
                result["macros"] = [dev.read_macro(i) for i in range(16)]
                bat = dev.get_battery()
                bat["charging"] = any(p and (p[0] & 0x40) for p in dev.unsolicited)
                result["battery"] = bat
                result["version_raw"] = dev.get_version()["raw"]
            elif self.mode == "sensor":
                p = self.params
                self.signals.progress.emit("Applying sensor settings…")
                if p.get("lod") is not None:
                    dev.set_lod_mm(p["lod"])
                if p.get("sleep") is not None:
                    dev.set_sleep_seconds(p["sleep"])
                if p.get("snap") is not None:
                    dev.set_angle_snapping(p["snap"])
                if p.get("ripple") is not None:
                    dev.set_ripple(p["ripple"])
                if p.get("motion") is not None:
                    dev.set_motion_sync(p["motion"])
                if p.get("k20") is not None:
                    dev.set_20k(p["k20"])
                if p.get("competition") is not None:
                    dev.set_competition(p["competition"])
                if p.get("sensor_mode") is not None:
                    dev.set_sensor_mode(p["sensor_mode"])
                if p.get("angle") is not None:
                    dev.set_angle_mode(p["angle"])
                if p.get("debounce") is not None:
                    dev.set_debounce(p["debounce"])
                if p.get("dpi_count") is not None:
                    dev.set_dpi_count(p["dpi_count"])
                for grade, value in (p.get("dpi_values") or {}).items():
                    dev.set_dpi_value(int(grade), int(value))
                if p.get("grade") is not None:
                    dev.set_current_dpi_grade(p["grade"])
                if p.get("hz") is not None:
                    # LAST: may reset/re-enumerate the receiver.
                    # Device handles reconnect + readback verification.
                    self.signals.progress.emit("Changing polling rate (device may re-enumerate)…")
                    dev.set_report_rate_hz(p["hz"])
                result["applied"] = True
            elif self.mode == "keys":
                for idx, triple in self.params["keys"].items():
                    dev.write_key(int(idx), triple)
                result["applied"] = True
            elif self.mode == "macro":
                p = self.params
                dev.write_macro(p["slot"], p["name"], p["events"])
                if p.get("assign_button") is not None:
                    b = p["assign_button"]
                    dev.write_key(b, (6, b, p["slot"]))
                result["applied"] = True
            elif self.mode == "profile":
                dev.set_profile(self.params["index"])
                result["applied"] = True
            elif self.mode == "restore":
                self.signals.progress.emit("Factory reset — device will re-enumerate…")
                dev.factory_reset()
                result["applied"] = True
            self.signals.done.emit(result)
        except Exception as e:  # noqa: BLE001
            self.signals.failed.emit(str(e))
        finally:
            try:
                if dev is not None:
                    dev.close()
            except Exception:
                pass


class RecordPad(QWidget):
    """Clickable/focusable pad that captures keys and mouse clicks."""

    def __init__(self, on_event):
        super().__init__()
        self.on_event = on_event
        self.setMinimumHeight(70)
        self.setFocusPolicy(Qt.FocusPolicy.StrongFocus)
        self.label = QLabel("Click here, then press keys / click mouse buttons\n"
                            "to record macro events")
        self.label.setAlignment(Qt.AlignmentFlag.AlignCenter)
        lay = QVBoxLayout(self)
        lay.addWidget(self.label)

    def keyPressEvent(self, e: QKeyEvent):
        usage = qt_to_hid(e.key())
        if usage is not None:
            self.on_event({"action": "down", "kind": "key", "code": usage,
                           "name": e.key()})
        super().keyPressEvent(e)

    def keyReleaseEvent(self, e: QKeyEvent):
        usage = qt_to_hid(e.key())
        if usage is not None:
            self.on_event({"action": "up", "kind": "key", "code": usage,
                           "name": e.key()})
        super().keyReleaseEvent(e)

    def mousePressEvent(self, e: QMouseEvent):
        btn = {Qt.MouseButton.LeftButton: 1, Qt.MouseButton.RightButton: 2,
               Qt.MouseButton.MiddleButton: 4}.get(e.button())
        if btn:
            self.on_event({"action": "down", "kind": "mouse", "code": btn, "name": btn})
            self.on_event({"action": "up", "kind": "mouse", "code": btn, "name": btn})
        super().mousePressEvent(e)


class MainWindow(QMainWindow):
    def __init__(self):
        super().__init__()
        self.setWindowTitle("Scyrox Mouse Settings")
        self.resize(760, 560)
        self.recording = False
        self.record_start = 0.0
        self.last_event_t = 0.0
        self.events = []
        self.macros = []
        self.snapshot = {}

        root = QWidget()
        self.setCentralWidget(root)
        main = QVBoxLayout(root)

        # ---- header ----
        hdr = QHBoxLayout()
        hdr.addWidget(QLabel("<b>Scyrox</b>"))
        self.battery_bar = QProgressBar()
        self.battery_bar.setRange(0, 100)
        self.battery_bar.setValue(0)
        self.battery_bar.setMaximumWidth(160)
        hdr.addWidget(self.battery_bar)
        self.battery_label = QLabel("Battery: —")
        hdr.addWidget(self.battery_label)
        self.profile_combo = QComboBox()
        self.profile_combo.addItems(["Profile 1", "Profile 2", "Profile 3", "Profile 4"])
        self.profile_combo.currentIndexChanged.connect(self._profile_changed)
        hdr.addWidget(self.profile_combo)
        hdr.addStretch(1)
        self.refresh_btn = QPushButton("Refresh")
        self.restore_btn = QPushButton("Restore")
        self.refresh_btn.clicked.connect(lambda: self.start_work("read", {}))
        self.restore_btn.clicked.connect(self._restore)
        hdr.addWidget(self.refresh_btn)
        hdr.addWidget(self.restore_btn)
        main.addLayout(hdr)
        self.device_label = QLabel("No device connected")
        main.addWidget(self.device_label)

        tabs = QTabWidget()
        main.addWidget(tabs)
        tabs.addTab(self._home_tab(), "Home")
        tabs.addTab(self._sensor_tab(), "Sensor")
        tabs.addTab(self._buttons_tab(), "Buttons")
        tabs.addTab(self._macros_tab(), "Macros")

        self.status = QLabel("Ready")
        main.addWidget(self.status)

    # ---------- Home ----------
    def _home_tab(self):
        w = QWidget()
        lay = QVBoxLayout(w)
        self.diagram = QLabel("Mouse diagram loads after Refresh.")
        lay.addWidget(self.diagram)
        form = QFormLayout()
        self.angle_slider = QSlider(Qt.Orientation.Horizontal)
        self.angle_slider.setRange(-30, 30)
        self.angle_value = QLabel("0")
        self.angle_slider.valueChanged.connect(self.angle_value.setText)
        ah = QHBoxLayout()
        ah.addWidget(self.angle_slider)
        ah.addWidget(self.angle_value)
        form.addRow("Mouse Angle Mode", ah)
        self.motion_check = QCheckBox("Motion Sync (inferred field)")
        self.perf_check = QCheckBox("Highest Performance / Competition (inferred)")
        form.addRow(self.motion_check)
        form.addRow(self.perf_check)
        lay.addLayout(form)
        dk = QHBoxLayout()
        dk.addWidget(QLabel("Key Response Time (debounce ms):"))
        self.debounce_spin = QSpinBox()
        self.debounce_spin.setRange(0, 20)
        self.debounce_minus = QPushButton("−")
        self.debounce_plus = QPushButton("+")
        self.debounce_minus.clicked.connect(lambda: self.debounce_spin.stepDown())
        self.debounce_plus.clicked.connect(lambda: self.debounce_spin.stepUp())
        dk.addWidget(self.debounce_minus)
        dk.addWidget(self.debounce_spin)
        dk.addWidget(self.debounce_plus)
        lay.addLayout(dk)
        self.apply_sensor_btn = QPushButton("Apply sensor / performance changes")
        self.apply_sensor_btn.clicked.connect(lambda: self.start_work("sensor", self._collect_sensor()))
        lay.addWidget(self.apply_sensor_btn)
        return w

    # ---------- Sensor ----------
    def _sensor_tab(self):
        w = QWidget()
        lay = QVBoxLayout(w)
        form = QFormLayout()
        self.rate_combo = QComboBox()
        self.rate_combo.addItems([f"{hz}Hz" for hz in HZ_LIST])
        form.addRow("Polling Rate", self.rate_combo)
        self.lod_combo = QComboBox()
        self.lod_combo.addItems([lbl for _, lbl in LOD_LIST])
        form.addRow("LOD", self.lod_combo)
        self.sleep_combo = QComboBox()
        self.sleep_combo.addItems([lbl for _, lbl in SLEEP_LIST])
        form.addRow("Sleep Time", self.sleep_combo)
        self.mode_combo = QComboBox()
        self.mode_combo.addItems(SENSOR_MODES)
        form.addRow("Sensor Mode (inferred)", self.mode_combo)
        lay.addLayout(form)

        checks = QHBoxLayout()
        self.ripple_check = QCheckBox("Ripple Control (inferred)")
        self.snap_check = QCheckBox("Angle Snapping")
        self.k20_check = QCheckBox("20K (inferred)")
        checks.addWidget(self.ripple_check)
        checks.addWidget(self.snap_check)
        checks.addWidget(self.k20_check)
        lay.addLayout(checks)

        lay.addWidget(QLabel("DPI stages:"))
        grid = QGridLayout()
        self.dpi_spins = []
        defaults = [400, 800, 1600, 3200, 6400, 6400, 6000, 8000]
        for i in range(8):
            spin = QSpinBox()
            spin.setRange(50, 12800)
            spin.setSingleStep(50)
            spin.setValue(defaults[i])
            self.dpi_spins.append(spin)
            minus = QPushButton("−")
            plus = QPushButton("+")
            minus.clicked.connect(lambda _=False, s=spin: s.stepDown())
            plus.clicked.connect(lambda _=False, s=spin: s.stepUp())
            cell = QHBoxLayout()
            cell.addWidget(QLabel(f"Grade {i}"))
            cell.addWidget(minus)
            cell.addWidget(spin)
            cell.addWidget(plus)
            grid.addLayout(cell, i // 2, i % 2)
        lay.addLayout(grid)

        row = QHBoxLayout()
        row.addWidget(QLabel("Active stages:"))
        self.count_spin = QSpinBox()
        self.count_spin.setRange(1, 8)
        row.addWidget(self.count_spin)
        row.addWidget(QLabel("Current grade:"))
        self.grade_combo = QComboBox()
        self.grade_combo.addItems([str(i) for i in range(8)])
        row.addWidget(self.grade_combo)
        lay.addLayout(row)
        return w

    # ---------- Buttons ----------
    def _buttons_tab(self):
        w = QWidget()
        lay = QVBoxLayout(w)
        self.button_combos = []
        self.button_macro_spins = []
        form = QFormLayout()
        for name in PHYSICAL_BUTTONS:
            combo = QComboBox()
            combo.addItems([n for n, _ in FUNCTIONS])
            form.addRow(name, combo)
            self.button_combos.append(combo)
            mspin = QSpinBox()
            mspin.setRange(0, 15)
            mspin.setPrefix("Macro slot ")
            form.addRow("  └ macro slot for " + name, mspin)
            self.button_macro_spins.append(mspin)
        lay.addLayout(form)
        apply_btn = QPushButton("Apply button mapping")
        apply_btn.clicked.connect(self._apply_keys)
        lay.addWidget(apply_btn)
        lay.addWidget(QLabel("Scroll/DPI/Fire/Polling function codes are inferred "
                             "from the DLL (see README)."))
        return w

    # ---------- Macros ----------
    def _macros_tab(self):
        w = QWidget()
        lay = QHBoxLayout(w)
        left = QVBoxLayout()
        left.addWidget(QLabel("Macro"))
        self.macro_list = QListWidget()
        self.macro_list.currentRowChanged.connect(self._macro_selected)
        left.addWidget(self.macro_list)
        new_btn = QPushButton("New Macro")
        new_btn.clicked.connect(self._new_macro)
        left.addWidget(new_btn)
        delete_btn = QPushButton("Delete")
        delete_btn.clicked.connect(self._delete_macro)
        left.addWidget(delete_btn)
        lay.addLayout(left)

        mid = QVBoxLayout()
        mid.addWidget(QLabel("Key list"))
        self.event_list = QListWidget()
        mid.addWidget(self.event_list)
        del_event = QPushButton("Delete event")
        del_event.clicked.connect(self._delete_event)
        mid.addWidget(del_event)
        lay.addLayout(mid)

        right = QVBoxLayout()
        self.record_btn = QPushButton("● Start recording")
        self.record_btn.clicked.connect(self._toggle_record)
        right.addWidget(self.record_btn)
        self.pad = RecordPad(self._recorded)
        right.addWidget(self.pad)
        self.auto_delay = QRadioButton("Auto insert delay")
        self.default_delay = QRadioButton("Default delay")
        self.auto_delay.setChecked(True)
        right.addWidget(self.auto_delay)
        right.addWidget(self.default_delay)
        drow = QHBoxLayout()
        drow.addWidget(QLabel("Default delay (ms, ≥10):"))
        self.delay_spin = QSpinBox()
        self.delay_spin.setRange(10, 65535)
        self.delay_spin.setValue(10)
        drow.addWidget(self.delay_spin)
        right.addLayout(drow)
        right.addWidget(QLabel("Loop / cycle mode (stored locally; see README):"))
        self.loop_loose = QRadioButton("Cycle until key released")
        self.loop_any = QRadioButton("Cycle until any key pressed")
        self.loop_again = QRadioButton("Cycle until pressed again")
        self.loop_times = QRadioButton("Cycle Times")
        self.loop_loose.setChecked(True)
        for r in (self.loop_loose, self.loop_any, self.loop_again, self.loop_times):
            right.addWidget(r)
        trow = QHBoxLayout()
        trow.addWidget(QLabel("Times (0-3):"))
        self.times_spin = QSpinBox()
        self.times_spin.setRange(0, 3)
        trow.addWidget(self.times_spin)
        trow.addWidget(QLabel("Interval (10-255):"))
        self.interval_spin = QSpinBox()
        self.interval_spin.setRange(10, 255)
        self.interval_spin.setValue(10)
        trow.addWidget(self.interval_spin)
        right.addLayout(trow)
        irow = QHBoxLayout()
        irow.addWidget(QLabel("Insert:"))
        self.insert_combo = QComboBox()
        self.insert_combo.addItems(["Key down", "Key up", "Delay"])
        irow.addWidget(self.insert_combo)
        self.insert_key = QComboBox()
        self.insert_key.setEditable(True)
        self.insert_key.addItems(list("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789 "))
        irow.addWidget(self.insert_key)
        ins_btn = QPushButton("Insert")
        ins_btn.clicked.connect(self._insert_event)
        irow.addWidget(ins_btn)
        right.addLayout(irow)
        arow = QHBoxLayout()
        arow.addWidget(QLabel("Assign to:"))
        self.assign_combo = QComboBox()
        self.assign_combo.addItems(PHYSICAL_BUTTONS)
        arow.addWidget(self.assign_combo)
        right.addLayout(arow)
        save_btn = QPushButton("Save")
        save_btn.clicked.connect(self._save_macro)
        right.addWidget(save_btn)
        lay.addLayout(right)
        return w

    # ---------- workers ----------
    def start_work(self, mode, params):
        if getattr(self, "_busy", False):
            # Never overlap jobs: queue latest request, run it on finish.
            self._pending = (mode, params)
            self.status.setText("Queued…")
            return
        self._busy = True
        self._set_busy(True)
        self.status.setText("Working…")
        signals = _Signals()
        job = _Job(mode, params, signals)
        self._jobs = [job]  # strong ref until done/failed slot runs
        signals.done.connect(self.on_done)
        signals.failed.connect(self.on_failed)
        signals.progress.connect(lambda m: self.status.setText(str(m)))
        QThreadPool.globalInstance().start(job)

    def _set_busy(self, busy):
        for b in (self.refresh_btn, self.restore_btn, self.apply_sensor_btn):
            b.setEnabled(not busy)

    def _finish(self):
        self._jobs = []
        self._busy = False
        pending = getattr(self, "_pending", None)
        self._pending = None
        if pending is not None:
            self.start_work(*pending)
        else:
            self._set_busy(False)

    @Slot(object)
    def on_done(self, result):
        self.device_label.setText(result.get("device", ""))
        if "rate_hz" in result:
            self._populate(result)
            self.status.setText("Read OK")
        elif result.get("applied"):
            self.status.setText("Applied. Refreshing…")
            self._pending = ("read", {})
        self._finish()

    @Slot(str)
    def on_failed(self, msg):
        self.status.setText("Error")
        self._finish()
        QMessageBox.warning(self, "Scyrox", f"{msg}\n\nWake/move the mouse and retry.")

    def _populate(self, r):
        if r.get("rate_hz") in HZ_LIST:
            self.rate_combo.setCurrentIndex(HZ_LIST.index(r["rate_hz"]))
        lod_map = {mm: i for i, (mm, _) in enumerate(LOD_LIST)}
        if r.get("lod") in lod_map:
            self.lod_combo.setCurrentIndex(lod_map[r["lod"]])
        sleep_map = {s: i for i, (s, _) in enumerate(SLEEP_LIST)}
        if r.get("sleep") in sleep_map:
            self.sleep_combo.setCurrentIndex(sleep_map[r["sleep"]])
        if isinstance(r.get("sensor_mode"), int) and 0 <= r["sensor_mode"] <= 2:
            self.mode_combo.setCurrentIndex(r["sensor_mode"])
        self.snap_check.setChecked(bool(r.get("snap")))
        self.ripple_check.setChecked(bool(r.get("ripple")))
        self.motion_check.setChecked(bool(r.get("motion")))
        self.perf_check.setChecked(bool(r.get("competition")))
        self.k20_check.setChecked(bool(r.get("k20")))
        self.angle_slider.setValue(r.get("angle", 0))
        self.debounce_spin.setValue(r.get("debounce", 8))
        self.count_spin.setValue(r.get("dpi_count", 5))
        self.grade_combo.setCurrentIndex(r.get("grade", 0))
        self.snapshot = {i: s.value() for i, s in enumerate(self.dpi_spins)}
        for i, e in enumerate(r.get("dpi_values", [])):
            v = e["dpi"] if e.get("dpi") is not None else e.get("a")
            if v and v != 0xFFFF:
                self.dpi_spins[i].setValue(v)
                self.snapshot[i] = v
        bat = r.get("battery", {})
        pct = bat.get("percent_first_byte", bat.get("percent_from_mv"))
        if pct is not None:
            self.battery_bar.setValue(int(pct))
            self.battery_label.setText(
                f"Battery: {pct}%{' (charging)' if bat.get('charging') else ''}")
        # diagram + buttons
        lines = ["Mouse diagram (top view — button functions):"]
        keys = r.get("keys", [])
        for idx, name in enumerate(PHYSICAL_BUTTONS):
            fname = "—"
            if idx < len(keys):
                k = keys[idx]
                triple = (k["type"], k["code"], k["sub"])
                fname = FUNC_BY_TRIPLE.get(triple, f"Custom {triple}")
                self.button_combos[idx].setCurrentText(fname)
                if k["type"] == 6:
                    self.button_macro_spins[idx].setValue(k["sub"])
            lines.append(f"• {name}: {fname}")
        self.diagram.setText("\n".join(lines))
        # macros
        self.macros = r.get("macros", [])
        self.macro_list.clear()
        for i, m in enumerate(self.macros):
            label = m["name"] if m.get("valid") and m.get("name") else f"Macro-{i}"
            if not m.get("valid"):
                label += " (empty)"
            self.macro_list.addItem(label)
        if self.macros:
            self.macro_list.setCurrentRow(0)

    def _collect_sensor(self):
        dpi_changed = {}
        for i, s in enumerate(self.dpi_spins):
            if self.snapshot.get(i) != s.value():
                dpi_changed[i] = s.value()
        return {
            "hz": HZ_LIST[self.rate_combo.currentIndex()],
            "lod": LOD_LIST[self.lod_combo.currentIndex()][0],
            "sleep": SLEEP_LIST[self.sleep_combo.currentIndex()][0],
            "sensor_mode": self.mode_combo.currentIndex(),
            "snap": self.snap_check.isChecked(),
            "ripple": self.ripple_check.isChecked(),
            "motion": self.motion_check.isChecked(),
            "k20": self.k20_check.isChecked(),
            "competition": self.perf_check.isChecked(),
            "angle": self.angle_slider.value(),
            "debounce": self.debounce_spin.value(),
            "dpi_count": self.count_spin.value(),
            "grade": self.grade_combo.currentIndex(),
            "dpi_values": dpi_changed,
        }

    def _apply_keys(self):
        out = {}
        for idx, combo in enumerate(self.button_combos):
            name = combo.currentText()
            if name == "Macro":
                out[idx] = (6, idx, self.button_macro_spins[idx].value())
            else:
                out[idx] = dict(FUNCTIONS)[name]
        self.start_work("keys", {"keys": out})

    def _profile_changed(self, idx):
        if idx >= 0:
            self.start_work("profile", {"index": idx})

    def _restore(self):
        if QMessageBox.question(self, "Restore",
                                "Factory reset the mouse? This clears onboard settings.") \
                == QMessageBox.StandardButton.Yes:
            self.start_work("restore", {})

    # ---------- macros ----------
    def _macro_selected(self, row):
        self.events = []
        self.event_list.clear()
        if 0 <= row < len(self.macros) and self.macros[row].get("valid"):
            for ev in self.macros[row]["events"]:
                e = dict(ev)
                e["kind"] = "mouse" if e.get("b1", 0) == 0 and e.get("code_lo", 0) else "key"
                e["code"] = e["b1"] if e["kind"] == "key" else e["code_lo"]
                self.events.append(e)
                self._event_item(e)

    def _event_item(self, e):
        kind = "Mouse" if e.get("kind") == "mouse" else f"Key {e.get('code')}"
        self.event_list.addItem(f"{e.get('action')} {kind} (+{e.get('delay', 0)}ms)")

    def _toggle_record(self):
        self.recording = not self.recording
        self.record_btn.setText("■ Stop record" if self.recording else "● Start recording")
        if self.recording:
            self.events = []
            self.event_list.clear()
            self.last_event_t = time.monotonic()
            self.pad.setFocus()
        else:
            self._save_local()

    def _recorded(self, ev):
        if not self.recording:
            return
        now = time.monotonic()
        if self.auto_delay.isChecked():
            delay = int((now - self.last_event_t) * 1000)
        else:
            delay = self.delay_spin.value()
        self.last_event_t = now
        ev = dict(ev)
        ev["delay"] = delay
        self.events.append(ev)
        self._event_item(ev)

    def _insert_event(self):
        kind = self.insert_combo.currentText()
        text = self.insert_key.currentText().strip()
        if kind == "Delay":
            try:
                d = int(self.insert_key.currentText())
            except ValueError:
                d = self.delay_spin.value()
            e = {"action": "press", "kind": "key", "code": 0, "delay": d, "name": "delay"}
        else:
            usage = None
            if text:
                fake = QKeyEvent(QKeyEvent.Type.KeyPress, getattr(Qt.Key, f"Key_{text.upper()}", 0)
                                 if len(text) == 1 else 0, Qt.KeyboardModifier.NoModifier)
                usage = qt_to_hid(fake.key())
            if usage is None:
                return
            act = "down" if kind == "Key down" else "up"
            e = {"action": act, "kind": "key", "code": usage, "delay": 0, "name": text}
        self.events.append(e)
        self._event_item(e)

    def _delete_event(self):
        row = self.event_list.currentRow()
        if 0 <= row < len(self.events):
            del self.events[row]
            self.event_list.takeItem(row)

    def _new_macro(self):
        idx = self.macro_list.count()
        name = f"Macro-{idx}"
        self.macros.append({"index": idx, "name": name, "count": 0,
                            "events": [], "valid": True})
        self.macro_list.addItem(name)
        self.macro_list.setCurrentRow(idx)
        self.events = []
        self.event_list.clear()

    def _delete_macro(self):
        row = self.macro_list.currentRow()
        if row < 0:
            return
        self.start_work("macro", {"slot": row, "name": "", "events": [],
                                  "assign_button": None})

    def _loop_settings(self):
        if self.loop_loose.isChecked():
            mode = "until_released"
        elif self.loop_any.isChecked():
            mode = "until_any"
        elif self.loop_again.isChecked():
            mode = "until_again"
        else:
            mode = "times"
        return {"mode": mode, "times": self.times_spin.value(),
                "interval": self.interval_spin.value()}

    def _save_local(self):
        try:
            d = QStandardPaths.writableLocation(
                QStandardPaths.StandardLocation.AppDataLocation)
            os.makedirs(d, exist_ok=True)
            with open(os.path.join(d, "macros.json"), "w", encoding="utf-8") as f:
                json.dump({"loop": self._loop_settings()}, f)
        except Exception:
            pass  # loop settings are a local editor convenience (see README)

    def _save_macro(self):
        row = self.macro_list.currentRow()
        if row < 0:
            QMessageBox.warning(self, "Macro", "Select a macro slot first.")
            return
        name = self.macros[row].get("name", f"Macro-{row}") if row < len(self.macros) else f"Macro-{row}"
        clean = []
        for e in self.events:
            clean.append({"action": e.get("action", "press"), "kind": e.get("kind", "key"),
                          "code": e.get("code", 0), "delay": e.get("delay", 0)})
        self._save_local()
        self.start_work("macro", {
            "slot": row, "name": name, "events": clean,
            "assign_button": self.assign_combo.currentIndex(),
        })


def main():
    app = QApplication(sys.argv)
    win = MainWindow()
    win.show()
    return app.exec()


if __name__ == "__main__":
    raise SystemExit(main())
