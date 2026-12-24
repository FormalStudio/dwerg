"""A window with a text field, in Qt 6."""

import sys

from PyQt6.QtWidgets import QApplication, QPlainTextEdit

app = QApplication(sys.argv)
app.setDesktopFileName("qt6")
text = QPlainTextEdit()
text.setWindowTitle("ready")
text.resize(600, 300)
text.show()
sys.exit(app.exec())
