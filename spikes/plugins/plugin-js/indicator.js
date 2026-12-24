import {button, column, dbus, every, icon, label, list, row, toggle} from "dwerg";

let seconds = 0;
let running = true;
let open = false;
let players = [];
let problem = "";

every(1000, () => {
  if (running) seconds += 1;
});

dbus("org.freedesktop.DBus", "/org/freedesktop/DBus", "ListNames")
  .then(names => (players = names))
  .catch(error => (problem = error.message));

export const panel = () =>
  button(() => (open = !open), row(icon("timer-symbolic"), label(`${seconds} s`)));

export const popup = () =>
  open &&
  column(
    toggle("Count", running, () => (running = !running)),
    problem ? label(problem) : list(players, player => label(player, player)),
  );
