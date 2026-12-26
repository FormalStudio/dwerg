"""A window of Qt 5 with a menu and a field, as an X11 app. It says what is chosen and what is in the field."""

import os
import sys

from PyQt5.QtCore import Qt
from PyQt5.QtWidgets import QApplication, QLineEdit, QMainWindow

# It follows the size of text that the desktop tells X11 apps, as Qt 5 does where a user has turned that on.
QApplication.setAttribute(Qt.AA_EnableHighDpiScaling)
# Qt would take both names from the arguments, which PyQt 5 has freed by then on Python 3.14.
os.environ["RESOURCE_NAME"] = "qt5"
app = QApplication(sys.argv)
app.setApplicationName("qt5")
window = QMainWindow()
menu = window.menuBar().addMenu("File")
for name in ["first", "second"]:
    menu.addAction(name).triggered.connect(lambda _, name=name: print("chosen", name, flush=True))
menu.addMenu("more").addAction("deep")
field = QLineEdit()
field.returnPressed.connect(lambda: print("entered", field.text(), flush=True))
window.setCentralWidget(field)
window.setWindowTitle("ready")
window.resize(420, 260)
field.setFocus()
window.show()
sys.exit(app.exec())
