"""Saves settings in the file that it is given, each by itself, as qt6ct saves its own. It goes on until there is a second
file, and says how many it has saved."""

import os
import sys

from PyQt6.QtCore import QSettings

number = 0
while not os.path.exists(sys.argv[2]):
    settings = QSettings(sys.argv[1], QSettings.Format.IniFormat)
    settings.setValue(f"Saved/key{number}", number)
    settings.sync()
    assert settings.status() == QSettings.Status.NoError
    del settings
    number += 1
print(number)
