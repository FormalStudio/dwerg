"""A window of Qt 6 that has in its title the colours and the font that Qt read."""

import sys

from PyQt6.QtCore import QEvent
from PyQt6.QtGui import QPalette
from PyQt6.QtWidgets import QApplication, QWidget

app = QApplication(sys.argv)


class Window(QWidget):
    def report(self):
        roles = QPalette.ColorRole
        colours = []
        for role in (roles.Window, roles.WindowText, roles.Base, roles.Highlight):
            rgb = self.palette().color(role).getRgb()[:3]
            colours.append(",".join(map(str, rgb)))
        self.setWindowTitle(" ".join(["look:", *colours, app.font().family().replace(" ", "-")]))

    def changeEvent(self, event):
        super().changeEvent(event)
        if event.type() == QEvent.Type.PaletteChange:
            self.report()


window = Window()
window.report()
window.resize(600, 300)
window.show()
sys.exit(app.exec())
