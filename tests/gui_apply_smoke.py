import os
os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from PySide6.QtWidgets import QApplication
from PySide6.QtCore import QTimer

import scyrox_gui

app = QApplication([])
w = scyrox_gui.MainWindow()
w.show()

phase = {"n": 0}


def step():
    phase["n"] += 1
    print(f"STEP {phase['n']} status={w.status.text()!r}", flush=True)
    if phase["n"] == 1:
        w.start_work("read", {})
    elif phase["n"] == 2:
        print("loaded rate:", w.rate_combo.currentText(), flush=True)
        w.start_work("sensor", w._collect_sensor())
    elif phase["n"] == 3:
        print("after apply status:", w.status.text(), flush=True)
        print("rate after:", w.rate_combo.currentText(), flush=True)
        w.start_work("read", {})
    elif phase["n"] >= 4:
        print("final status:", w.status.text(), flush=True)
        print("final rate:", w.rate_combo.currentText(), flush=True)
        print("SURVIVED", flush=True)
        app.quit()


for t in (500, 20000, 45000, 80000):
    QTimer.singleShot(t, step)
app.exec()
print("exit clean", flush=True)
