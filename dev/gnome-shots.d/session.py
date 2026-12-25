"""Runs inside the container: mock system services, a set of made-up apps, then gnome-shell
headless with scenes.js as its automation script."""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time

import dbus
import dbusmock

SCHEME = os.environ["SCHEME"]
SCALE = int(os.environ["SCALE"])
HOME = "/tmp/home"
DATA = f"{HOME}/.local/share"
NOW_PLAYING = os.environ.get("SCENES") == "now-playing"
SCRIPT = "now-playing" if NOW_PLAYING else os.environ.get("PART") or "scenes"
# The logical size of the MacBook's panel, which its notch belongs to.
WIDTH, HEIGHT = (1512, 982) if NOW_PLAYING else (1920, 1080)

APPS = [
    ("Files", "#3584e4"), ("Web", "#1c71d8"), ("Mail", "#e66100"), ("Calendar", "#c01c28"),
    ("Music", "#9141ac"), ("Photos", "#26a269"), ("Terminal", "#241f31"), ("Notes", "#e5a50a"),
    ("Clocks", "#5e5c64"), ("Maps", "#2ec27e"), ("Weather", "#62a0ea"), ("Contacts", "#986a44"),
    ("Videos", "#613583"), ("Text Editor", "#3d3846"), ("Calculator", "#ff7800"),
    ("Camera", "#1a5fb4"), ("Characters", "#813d9c"), ("Software", "#33d17a"),
    ("Tour", "#e01b24"), ("Books", "#865e3c"), ("Podcasts", "#c061cb"),
    ("Recorder", "#a51d2d"), ("Boxes", "#63452c"), ("Chess", "#5e5c64"), ("Mines", "#c64600"),
]
FOLDER = ["Disks", "Logs", "Fonts", "Scanner", "Archives"]


EXTENSIONS = {"now-playing@formalsnake.dev": "/now-playing", "aurora-topbar@aurorasilicon.org": "/aurora-topbar"}


def app_id(name):
    return "org.example." + name.replace(" ", "")


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def make_apps():
    for name, colour in APPS + [(n, "#77767b") for n in FOLDER] + [("Cider", "#e01b5a")] * NOW_PLAYING:
        write(f"{DATA}/icons/hicolor/scalable/apps/{app_id(name)}.svg",
              f'<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128">'
              f'<rect x="12" y="12" width="104" height="104" rx="24" fill="{colour}"/>'
              f'<circle cx="64" cy="64" r="26" fill="#ffffff"/></svg>')
        write(f"{DATA}/applications/{app_id(name)}.desktop",
              f"[Desktop Entry]\nType=Application\nName={name}\nIcon={app_id(name)}\n"
              f"Exec=python3 /shots/window.py {app_id(name)} '{name}'\nStartupNotify=false\n")
    # What the image itself installs would change the grid from one image to the next. The files
    # stay readable because quick settings looks up org.gnome.Settings.desktop.
    system = "/usr/share/applications"
    for d in os.listdir(system):
        if d.endswith(".desktop"):
            with open(f"{system}/{d}") as f:
                write(f"{DATA}/applications/{d}",
                      f.read().replace("[Desktop Entry]\n", "[Desktop Entry]\nNoDisplay=true\n", 1))


def make_wallpaper():
    # Flat colours: the PNGs stay small and a translucent surface can be unmixed.
    base, shape = ("#1d3a5f", "#2b5a8c") if SCHEME == "dark" else ("#a8c7e8", "#d3e4f5")
    w, h = WIDTH * SCALE, HEIGHT * SCALE
    subprocess.run(["magick", "-size", f"{w}x{h}", f"xc:{base}", "-fill", shape, "-draw",
                    f"circle {w * 0.72},{h * 0.62} {w * 0.72},{h * 0.12}", "/tmp/wall.png"], check=True)


def make_music():
    """A cover, a moving one where the extension keeps what it has downloaded, a song, and the two extensions."""
    subprocess.run(["magick", "-size", "1000x1000", "xc:#16324f", "-fill", "#f2683c", "-draw", "circle 640,400 640,150",
                    "-fill", "#0d2036", "-draw", "rectangle 0,650 1000,1000", "-fill", "#f7c08a", "-draw",
                    "rectangle 560,700 720,720 rectangle 520,770 760,790 rectangle 590,840 690,860",
                    "/tmp/cover.png"], check=True)
    key = hashlib.sha1("Marisol Vega\nMoving Tide".lower().encode()).hexdigest()
    motion = f"{HOME}/.cache/now-playing/motion"
    os.makedirs(motion)
    beat = "0.5*sin(2*PI*62*t)*exp(-7*mod(t,0.5))+0.25*sin(2*PI*330*t)*exp(-3*mod(t,1))" \
           "+0.12*sin(2*PI*1400*t)*exp(-9*mod(t+0.25,0.5))+0.08*sin(2*PI*5200*t)*exp(-20*mod(t,0.125))"
    for args in (["-f", "lavfi", "-i", f"aevalsrc='{beat}':s=48000:d=240", "/tmp/sound.wav"],
                 ["-f", "lavfi", "-i", "testsrc2=s=768x768:r=30:d=4", "-pix_fmt", "yuv420p", f"{motion}/{key}.mp4"]):
        subprocess.run(["ffmpeg", "-nostdin", "-loglevel", "error", *args], check=True)
    for uuid, source in EXTENSIONS.items():
        target = f"{DATA}/gnome-shell/extensions/{uuid}"
        shutil.copytree(source, target)
        subprocess.run(["glib-compile-schemas", f"{target}/schemas"], check=True)


def settings():
    ids = [app_id(n) + ".desktop" for n in ("Files", "Web", "Mail", "Music", "Terminal", "Notes")]
    folder = [app_id(n) + ".desktop" for n in FOLDER]
    uri = "'file:///tmp/wall.png'"
    return {
        "org/gnome/desktop/interface": {
            "color-scheme": f"'{'prefer-dark' if SCHEME == 'dark' else 'prefer-light'}'",
            "show-battery-percentage": "false", "clock-format": "'24h'",
        },
        "org/gnome/desktop/background": {"picture-uri": uri, "picture-uri-dark": uri},
        "org/gnome/desktop/screensaver": {"picture-uri": uri, "lock-enabled": "true"},
        "org/gnome/desktop/session": {"idle-delay": "uint32 0"},
        "org/gnome/desktop/app-folders": {"folder-children": "['Tools']"},
        "org/gnome/desktop/app-folders/folders/Tools": {"name": "'Tools'", "apps": str(folder)},
        "org/gnome/desktop/input-sources": {"sources": "[('xkb', 'us'), ('xkb', 'es')]"},
        "org/gnome/shell": {
            "favorite-apps": str(ids), "welcome-dialog-last-shown-version": "'99'",
            "enabled-extensions": str(list(EXTENSIONS)[:1]) if NOW_PLAYING else "@as []",
        },
        "org/gnome/mutter": {"experimental-features": "['scale-monitor-framebuffer']"},
    }


class Mocks(dbusmock.DBusTestCase):
    @classmethod
    def template(cls, name, parameters=None):
        return cls.spawn_server_template(name, parameters or {}, stdout=subprocess.DEVNULL)[1]

    @classmethod
    def start(cls):
        cls.setUpClass()
        cls.start_session_bus()
        cls.start_system_bus()
        login = cls.template("logind")
        login.AddSession("c1", "seat0", os.getuid(), "ana", True, dbus_interface=dbusmock.MOCK_IFACE)
        up = cls.template("upower", {"OnBattery": True})
        up.SetupDisplayDevice(2, 2, 76.0, 38.0, 50.0, 9.5, 14400, 0, True, "battery-good-symbolic", 1,
                              dbus_interface=dbusmock.MOCK_IFACE)
        nm = cls.template("networkmanager")
        mock = dbus.Interface(nm, dbusmock.MOCK_IFACE)
        wifi = mock.AddWiFiDevice("wlan0", "wlan0", 100)
        for i, (ssid, strength) in enumerate([("Harbour", 82), ("Workshop", 61), ("Library", 40)]):
            path = mock.AddAccessPoint(wifi, f"ap{i}", ssid, f"00:23:F8:7E:12:B{i}", 2, 2412, 54000,
                                       dbus.Byte(strength), 0x100)
            if i == 0:
                con = mock.AddWiFiConnection(wifi, "home", ssid, "wpa-psk")
                active = mock.AddActiveConnection([wifi], con, path, "home", 2)
                station = dbus.Interface(cls.get_dbus(True).get_object(nm.bus_name, wifi),
                                         dbusmock.MOCK_IFACE)
                station.AddProperty("org.freedesktop.NetworkManager.Device.Wireless",
                                    "ActiveAccessPoint", dbus.ObjectPath(path, variant_level=1))
        # The template only sets PSK. The shell leaves a network without a CCMP cipher blank.
        for i in range(3):
            ap = cls.get_dbus(True).get_object(nm.bus_name, f"/org/freedesktop/NetworkManager/AccessPoint/ap{i}")
            ap.UpdateProperties("org.freedesktop.NetworkManager.AccessPoint",
                                {"WpaFlags": dbus.UInt32(0x188), "RsnFlags": dbus.UInt32(0x188)},
                                dbus_interface=dbusmock.MOCK_IFACE)
        # The template's own object is the ObjectManager root, not the manager.
        manager = dbus.Interface(cls.get_dbus(True).get_object(nm.bus_name, "/org/freedesktop/NetworkManager"),
                                 dbusmock.MOCK_IFACE)
        manager.AddProperty("org.freedesktop.NetworkManager", "PrimaryConnection", dbus.ObjectPath(active))
        cls.template("upower_power_profiles_daemon")
        cls.template("polkitd")
        cls.spawn_mock("org.gnome.DisplayManager", "/org/gnome/DisplayManager/Manager",
                       "org.gnome.DisplayManager.Manager", True,
                       [("RegisterSession", "a{sv}", "", "")], {"Version": "51.2"})
        cls.spawn_mock("org.gnome.SessionManager", "/org/gnome/SessionManager",
                       "org.gnome.SessionManager", False,
                       [("Setenv", "ss", "", ""), ("IsInhibited", "u", "b", "ret = False"),
                        ("CanShutdown", "", "b", "ret = True"), ("GetInhibitors", "", "ao", "ret = []")],
                       {"SessionIsActive": True, "SessionName": "gnome", "InhibitedActions": dbus.UInt32(0)})
        cls.template("gsd_rfkill")
        bluez = cls.template("bluez5")
        bluez.AddAdapter("hci0", "skiff", dbus_interface="org.bluez.Mock")
        cls.spawn_mock("org.gnome.SettingsDaemon.Color", "/org/gnome/SettingsDaemon/Color",
                       "org.gnome.SettingsDaemon.Color", False, [],
                       {"NightLightActive": False, "NightLightSupported": True,
                        "DisabledUntilTomorrow": False, "Temperature": dbus.UInt32(4000)})
        cls.spawn_mock("org.gnome.Shell.CalendarServer", "/org/gnome/Shell/CalendarServer",
                       "org.gnome.Shell.CalendarServer", False,
                       [("SetTimeRange", "xxb", "", "")], {"HasCalendars": True, "Since": dbus.Int64(0),
                                                          "Until": dbus.Int64(0)})

    @classmethod
    def spawn_mock(cls, name, path, iface, system, methods, props):
        cls.spawn_server(name, path, iface, system_bus=system, stdout=subprocess.DEVNULL)
        cls.wait_for_bus_object(name, path, system_bus=system)
        obj = cls.get_dbus(system).get_object(name, path)
        m = dbus.Interface(obj, dbusmock.MOCK_IFACE)
        m.AddMethods(iface, methods or dbus.Array([], signature="(ssss)"))
        m.AddProperties(iface, dbus.Dictionary(props, signature="sv"))


def main():
    os.environ.update(HOME=HOME, XDG_RUNTIME_DIR="/tmp/run", XDG_DATA_HOME=DATA,
                      XDG_CONFIG_HOME=f"{HOME}/.config", GSETTINGS_BACKEND="keyfile",
                      XDG_CURRENT_DESKTOP="GNOME", XDG_SESSION_TYPE="wayland",
                      LIBGL_ALWAYS_SOFTWARE="1", LANG="C.UTF-8", XDG_SESSION_ID="c1", TZ="UTC", NO_AT_BRIDGE="1")
    os.makedirs("/tmp/run", mode=0o700, exist_ok=True)
    make_apps()
    make_wallpaper()
    if NOW_PLAYING:
        make_music()
        # libsecret keeps its passwords in a file then, as there is no keyring to ask.
        os.environ.update(SECRET_BACKEND="file", SECRET_FILE_TEST_PATH="/tmp/keyring", SECRET_FILE_TEST_PASSWORD="ana")
    write(f"{HOME}/.config/glib-2.0/settings/keyfile", "\n".join(
        f"[{path}]\n" + "\n".join(f"{k}={v}" for k, v in keys.items()) + "\n"
        for path, keys in settings().items()))
    Mocks.start()
    # Each one connects to the socket of the one before it.
    for daemon in ("pipewire", "wireplumber", "pipewire-pulse"):
        subprocess.Popen([daemon], stderr=subprocess.DEVNULL)
        time.sleep(1)
    subprocess.run(["pactl", "load-module", "module-null-sink", "sink_name=speakers",
                    "sink_properties=device.description=Speakers"], check=False)
    subprocess.run(["pactl", "set-default-sink", "speakers"], check=False)
    env = dict(os.environ, SHOTS_SCALE=str(SCALE), SHOTS_SCHEME=SCHEME)
    wallpaper = SCRIPT == "wallpaper"
    sizes = ["1000x600", "1600x1000"] if wallpaper else [f"{WIDTH * SCALE}x{HEIGHT * SCALE}"]
    monitors = [word for size in sizes for word in ("--virtual-monitor", size)]
    shell = subprocess.Popen(
        ["gnome-shell", "--headless", "--no-x11", "--force-animations", "--wayland-display", "shots-0",
         *monitors,
         "--automation-script", f"/shots/{SCRIPT}.js"], env=env)
    try:
        code = shell.wait(timeout=240)
    except subprocess.TimeoutExpired:
        shell.kill()
        code = 1
    done = os.path.exists("/out/done")
    if done:
        os.remove("/out/done")
    print("shell exit", code, "done", done)
    # 256 colours keep a scale 2 frame under the 400 KB limit; a colour can move by a few levels.
    less = [] if wallpaper else ["+dither", "-colors", "255"]
    jobs = [subprocess.Popen(["magick", f"/out/{f}", "-strip", *less,
                              "-define", "png:compression-level=9", f"{'PNG24' if wallpaper else 'PNG8'}:/out/{f}"])
            for f in sorted(os.listdir("/out")) if f.endswith(".png")]
    done = not any([job.wait() for job in jobs]) and done
    sys.stdout.flush()
    os._exit(0 if done else 1)


main()
