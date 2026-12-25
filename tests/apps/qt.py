"""A window with a text field, in Qt 6. It says what is in it and what is being composed."""

import sys

from PyQt6.QtWidgets import QApplication, QPlainTextEdit


class Field(QPlainTextEdit):
    def inputMethodEvent(self, event):
        super().inputMethodEvent(event)
        print("composes", event.preeditString(), flush=True)


app = QApplication(sys.argv)
app.setDesktopFileName("qt6")
text = Field()
text.textChanged.connect(lambda: print("text", text.toPlainText(), flush=True))
text.setWindowTitle("ready")
text.resize(600, 300)
text.show()
sys.exit(app.exec())
