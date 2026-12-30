"""A window of Qt 6 that has in its title the colours and the font that Qt read."""

import sys

from PyQt6.QtCore import Qt
from PyQt6.QtGui import QPalette
from PyQt6.QtWidgets import QApplication, QWidget

app = QApplication(sys.argv)


def colour(role):
    return ",".join(str(part) for part in app.palette().color(role).getRgb()[:3])


roles = QPalette.ColorRole
colours = [colour(role) for role in (roles.Window, roles.WindowText, roles.Base, roles.Highlight)]
window = QWidget()
window.setWindowTitle(" ".join(["look:", *colours, app.font().family().replace(" ", "-")]))
window.resize(600, 300)
window.show()
sys.exit(app.exec())
