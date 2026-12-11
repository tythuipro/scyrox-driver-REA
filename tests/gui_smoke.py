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


def done():
    print("STATUS:", w.status.text())
    print("DEVICE:", w.device_label.text())
    print("RATE:", w.rate_combo.currentText())
    print("GRADE:", w.grade_combo.currentText())
    print("DPI2:", w.dpi_spins[2].value())
    print("DEBOUNCE:", w.debounce_spin.value())
    print("BATTERY:", w.battery_label.text())
    print("MACROS:", w.macro_list.count())
    app.quit()


QTimer.singleShot(500, lambda: w.start_work("read", {}))
QTimer.singleShot(30000, done)
app.exec()
print("gui smoke done")
