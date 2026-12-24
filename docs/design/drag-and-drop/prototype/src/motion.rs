//! The design as code: what the object, the originals, the folder and the gap do at every moment.
//! Positions are logical pixels, times are seconds. Nothing here draws.

/// A critically damped spring, stepped with its closed form so the step size does not matter.
#[derive(Clone, Copy, Default)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
}

impl Spring {
    pub fn at(x: f32) -> Self {
        Self { x, v: 0. }
    }

    pub fn step(&mut self, target: f32, omega: f32, dt: f32) {
        let d = self.x - target;
        let c = self.v + omega * d;
        let e = (-omega * dt).exp();
        self.x = target + (d + c * dt) * e;
        self.v = (self.v - omega * c * dt) * e;
    }
}

pub const MOVE: f32 = 30.;
pub const OPEN: f32 = 44.;
pub const QUICK: f32 = 60.;
/// The way to an accepted place, and the longer way home.
pub const SET_DOWN: [f32; 3] = [25., 22.5, 20.5];
pub const HOME: [f32; 3] = [16.5, 15.2, 14.1];
pub const GATHER: [f32; 3] = [MOVE, 24., 20.];

const LIFTED: f32 = 1.06;
/// Small enough to see the folder or icon under it.
const TAKEN: f32 = 0.6;
const REFUSED: f32 = 0.86;
const SHEET_OFFSET: f32 = 7.;
const LAG: [(f32, f32); 3] = [(1., 0.), (13., 0.013), (20., 0.022)];
const SPRING_LOAD: f32 = 0.5;
const SLACK: f32 = 8.;

pub const WINDOW: [f32; 4] = [56., 92., 760., 560.];
pub const SIDEBAR: f32 = 192.;
pub const HEADER: f32 = 47.;
pub const CLOCKS: [f32; 4] = [858., 148., 290., 392.];
pub const TILE: [f32; 2] = [134., 156.];
/// Where the middle of the picture sits in a tile.
pub const PICTURE_Y: f32 = 62.;

pub fn slot(i: usize) -> (f32, f32) {
    (
        WINDOW[0] + SIDEBAR + 16. + (i % 4) as f32 * TILE[0],
        WINDOW[1] + HEADER + 16. + (i / 4) as f32 * TILE[1],
    )
}

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Folder,
    Photo { portrait: bool },
}

#[derive(Clone)]
pub struct Tile {
    pub name: &'static str,
    pub kind: Kind,
    pub x: Spring,
    pub y: Spring,
    pub picture: Spring,
    pub label: Spring,
    pub selected: Spring,
}

impl Tile {
    fn new(i: usize, name: &'static str) -> Self {
        let (x, y) = slot(i);
        let kind = match name {
            "Harbour" | "Lisbon" | "Studio" | "Winter" => Kind::Folder,
            _ => Kind::Photo {
                portrait: matches!(name, "Quay 1" | "Lighthouse" | "Lamp" | "Crane"),
            },
        };
        Self {
            name,
            kind,
            x: Spring::at(x),
            y: Spring::at(y),
            picture: Spring::at(1.),
            label: Spring::at(1.),
            selected: Spring::at(0.),
        }
    }

    pub fn centre(&self) -> (f32, f32) {
        (self.x.x + TILE[0] / 2., self.y.x + PICTURE_Y)
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Rest,
    Pressed,
    Carried,
    SetDown,
    Home,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Over {
    /// The folder the files already lie in: neither a yes nor a no.
    Own,
    Folder,
    View,
    Refuses,
}

#[derive(Clone, Copy, Default)]
pub struct Sheet {
    pub x: Spring,
    pub y: Spring,
    pub scale: f32,
    pub height: f32,
    /// How far this sheet is from its place in the stack, for the shadow it needs of its own.
    pub apart: f32,
    pub landed: bool,
    away: f32,
}

/// The three files, in the order the stack is drawn from the top.
pub const FILES: [&str; 3] = ["Quay 2", "Quay 1", "Quay 3"];

#[derive(Clone)]
pub struct Scene {
    pub t: f32,
    pub pointer: (f32, f32),
    velocity: (Spring, Spring),
    pub phase: Phase,
    pub over: Over,
    pub pictures: Vec<Tile>,
    pub harbour: Vec<Tile>,
    /// 0 shows Pictures, 1 shows Harbour.
    pub opened: Spring,
    pub inside: bool,
    pub folder_ring: Spring,
    pub folder_flap: Spring,
    pub view_ring: Spring,
    pub sheets: [Sheet; 3],
    scale: Spring,
    height: Spring,
    tuck: Spring,
    pub opacity: Spring,
    pub badge: Spring,
    grab: (f32, f32),
    pressed_at: (f32, f32),
    rested: (f32, (f32, f32)),
    at_release: (f32, f32),
    to: [(f32, f32); 3],
}

/// The hand: where the pointer goes, and when the button is down.
struct Leg(f32, f32, (f32, f32), f32);
const START: (f32, f32) = (470., 700.);
const LEGS: &[Leg] = &[
    Leg(0.10, 0.62, (478., 532.), 14.),
    Leg(0.78, 1.55, (1006., 372.), -46.),
    Leg(1.98, 2.72, (330., 214.), 60.),
    Leg(3.42, 4.05, (556., 398.), 26.),
    Leg(4.62, 5.05, (590., 372.), 6.),
    Leg(5.36, 6.02, (1000., 330.), -40.),
    Leg(6.86, 7.60, (1060., 610.), 20.),
];
const BUTTON: &[(f32, f32)] = &[(0.70, 3.97), (5.24, 6.40)];
pub const LENGTH: f32 = 7.8;

fn hand(t: f32) -> ((f32, f32), bool) {
    let mut p = START;
    for Leg(t0, t1, to, bulge) in LEGS {
        if t <= *t0 {
            break;
        }
        let s = ((t - t0) / (t1 - t0)).min(1.);
        let s = s * s * s * (10. - 15. * s + 6. * s * s);
        let (dx, dy) = (to.0 - p.0, to.1 - p.1);
        let len = dx.hypot(dy).max(1.);
        let side = (s * std::f32::consts::PI).sin() * bulge;
        p = (p.0 + dx * s - dy / len * side, p.1 + dy * s + dx / len * side);
    }
    (p, BUTTON.iter().any(|(down, up)| t >= *down && t < *up))
}

fn within(r: [f32; 4], p: (f32, f32)) -> bool {
    p.0 >= r[0] && p.0 < r[0] + r[2] && p.1 >= r[1] && p.1 < r[1] + r[3]
}

impl Scene {
    pub fn new() -> Self {
        let tiles = |names: &[&'static str]| -> Vec<Tile> {
            names.iter().enumerate().map(|(i, n)| Tile::new(i, n)).collect()
        };
        let mut pictures = tiles(&[
            "Harbour", "Lisbon", "Studio", "Winter", "Boats", "Dunes", "Lamp", "Meadow", "Quay 1",
            "Quay 2", "Quay 3", "Rooftops",
        ]);
        for tile in &mut pictures {
            tile.selected.x = FILES.contains(&tile.name) as u8 as f32;
        }
        Self {
            t: 0.,
            pointer: START,
            velocity: Default::default(),
            phase: Phase::Rest,
            over: Over::Own,
            pictures,
            harbour: tiles(&[
                "Crane", "Ferry", "Gulls", "Lighthouse", "Mooring", "Rope", "Sails", "Tide",
            ]),
            opened: Spring::at(0.),
            inside: false,
            folder_ring: Spring::at(0.),
            folder_flap: Spring::at(0.),
            view_ring: Spring::at(0.),
            sheets: Default::default(),
            scale: Spring::at(1.),
            height: Spring::at(0.),
            tuck: Spring::at(1.),
            opacity: Spring::at(1.),
            badge: Spring::at(0.),
            grab: (0., 0.),
            pressed_at: START,
            rested: (0., START),
            at_release: (1., 0.),
            to: [(0., 0.); 3],
        }
    }

    fn tiles(&mut self) -> &mut Vec<Tile> {
        if self.inside { &mut self.harbour } else { &mut self.pictures }
    }

    fn find(&mut self, name: &str) -> &mut Tile {
        self.tiles().iter_mut().find(|t| t.name == name).unwrap()
    }

    pub fn carried(&self) -> bool {
        !matches!(self.phase, Phase::Rest | Phase::Pressed)
    }

    fn in_stack(&self, i: usize) -> (f32, f32) {
        let s = self.scale.x;
        let k = i as f32 * SHEET_OFFSET * self.tuck.x;
        let (vx, vy) = (self.velocity.0.x, self.velocity.1.x);
        let speed = vx.hypot(vy).max(1.);
        let (most, behind) = LAG[i];
        let lag = most * (speed * behind / most).tanh() / speed;
        (
            self.pointer.0 - self.grab.0 * s + k - vx * lag,
            self.pointer.1 - self.grab.1 * s + k - vy * lag,
        )
    }

    /// The middle of a carried sheet on the screen.
    pub fn sheet_centre(&self, i: usize) -> (f32, f32) {
        let s = &self.sheets[i];
        if self.phase == Phase::Carried {
            let at = self.in_stack(i);
            (at.0 + s.x.x, at.1 + s.y.x)
        } else {
            (s.x.x, s.y.x)
        }
    }

    pub fn step(&mut self, dt: f32) {
        self.t += dt;
        let (p, down) = hand(self.t);
        let v = ((p.0 - self.pointer.0) / dt, (p.1 - self.pointer.1) / dt);
        self.pointer = p;
        self.velocity.0.step(v.0, QUICK, dt);
        self.velocity.1.step(v.1, QUICK, dt);

        match self.phase {
            Phase::Rest if down => {
                self.phase = Phase::Pressed;
                self.pressed_at = p;
                let c = self.find(FILES[0]).centre();
                self.grab = (p.0 - c.0, p.1 - c.1);
            }
            Phase::Pressed if (p.0 - self.pressed_at.0).hypot(p.1 - self.pressed_at.1) > 6. => {
                self.phase = Phase::Carried;
                self.scale = Spring::at(1.);
                self.height = Spring::at(0.);
                self.tuck = Spring::at(1.);
                for i in 0..3 {
                    let c = self.find(FILES[i]).centre();
                    self.to[i] = c;
                    let s = self.in_stack(i);
                    // The sheets keep the way they still have to go, so the pointer can move on.
                    self.sheets[i] = Sheet {
                        x: Spring::at(c.0 - s.0),
                        y: Spring::at(c.1 - s.1),
                        ..Default::default()
                    };
                }
            }
            Phase::Carried if !down => self.release(),
            _ => {}
        }

        if self.phase == Phase::Carried {
            self.carry(dt);
        } else if self.carried() {
            self.fly(dt);
        }
        self.surroundings(dt);
    }

    fn carry(&mut self, dt: f32) {
        let p = self.pointer;
        let (x, y) = slot(0);
        self.over = if within(CLOCKS, p) {
            Over::Refuses
        } else if self.inside {
            Over::View
        } else if within([x, y, TILE[0], TILE[1]], p) {
            Over::Folder
        } else {
            Over::Own
        };
        if (p.0 - self.rested.1.0).hypot(p.1 - self.rested.1.1) > SLACK || self.over != Over::Folder {
            self.rested = (self.t, p);
        }
        if self.t - self.rested.0 > SPRING_LOAD {
            self.inside = true;
        }
        let (scale, height, tuck, opacity) = match self.over {
            Over::Own => (LIFTED, 1., 1., 1.),
            Over::Folder => (TAKEN, 0.55, 0.8, 1.),
            Over::View => (LIFTED, 0.9, 1., 1.),
            Over::Refuses => (REFUSED, 0.3, 0.45, 0.72),
        };
        self.scale.step(scale, MOVE, dt);
        self.height.step(height, MOVE, dt);
        self.tuck.step(tuck, MOVE, dt);
        self.opacity.step(opacity, MOVE, dt);
        for i in 0..3 {
            let s = &mut self.sheets[i];
            s.x.step(0., GATHER[i], dt);
            s.y.step(0., GATHER[i], dt);
            s.scale = self.scale.x;
            s.height = self.height.x;
            s.apart = s.x.x.hypot(s.y.x);
        }
        let gathered = self.sheets[1].apart < 26.;
        self.badge.step(gathered as u8 as f32, OPEN, dt);
    }

    fn release(&mut self) {
        let taken = matches!(self.over, Over::View | Over::Folder);
        self.phase = if taken { Phase::SetDown } else { Phase::Home };
        self.at_release = (self.scale.x, self.height.x);
        if taken {
            for (i, name) in ["Quay 1", "Quay 2", "Quay 3"].into_iter().enumerate() {
                let mut tile = Tile::new(5 + i, name);
                tile.picture.x = 0.;
                tile.label.x = 0.;
                self.harbour.insert(5 + i, tile);
            }
            self.pictures.retain(|t| !FILES.contains(&t.name));
        }
        for i in 0..3 {
            let at = self.in_stack(i);
            if taken {
                self.to[i] = self.find(FILES[i]).centre();
            }
            let v = (self.velocity.0.x, self.velocity.1.x);
            let to = self.to[i];
            let s = &mut self.sheets[i];
            s.x = Spring { x: at.0 + s.x.x, v: s.x.v + v.0 };
            s.y = Spring { x: at.1 + s.y.x, v: s.y.v + v.1 };
            s.away = (s.x.x - to.0).hypot(s.y.x - to.1).clamp(1., 110.);
            s.landed = false;
        }
    }

    fn fly(&mut self, dt: f32) {
        let omega = if self.phase == Phase::Home { HOME } else { SET_DOWN };
        self.badge.step(0., QUICK, dt);
        self.opacity.step(1., MOVE, dt);
        for i in 0..3 {
            let (tx, ty) = self.to[i];
            let s = &mut self.sheets[i];
            if s.landed {
                continue;
            }
            s.x.step(tx, omega[i], dt);
            s.y.step(ty, omega[i], dt);
            let left = (s.x.x - tx).hypot(s.y.x - ty);
            // Height and size follow the way that is left, so it touches down where it arrives.
            let k = (left / s.away).min(1.);
            let k = k * (2. - k);
            s.scale = 1. + (self.at_release.0 - 1.) * k;
            s.height = self.at_release.1 * k;
            s.apart = 200.;
            if left < 0.25 && s.x.v.hypot(s.y.v) < 6. {
                s.landed = true;
                self.find(FILES[i]).picture = Spring::at(1.);
            }
        }
        if self.sheets.iter().all(|s| s.landed) {
            self.phase = Phase::Rest;
        }
    }

    fn surroundings(&mut self, dt: f32) {
        let held = self.phase == Phase::Carried;
        let on = |yes: bool| yes as u8 as f32;
        let folder = held && self.over == Over::Folder && !self.inside;
        self.folder_ring.step(on(folder), QUICK, dt);
        let flap = if self.inside { 1. } else { 0.5 * on(folder) };
        self.folder_flap.step(flap, MOVE, dt);
        self.view_ring.step(on(held && self.over == Over::View && self.opened.x > 0.6), OPEN, dt);
        self.opened.step(on(self.inside), 22., dt);

        let phase = self.phase;
        for tile in self.tiles() {
            let mine = FILES.contains(&tile.name);
            if !mine {
                continue;
            }
            match phase {
                Phase::Carried => {
                    tile.picture.step(0.34, MOVE, dt);
                    tile.label.step(0.5, MOVE, dt);
                    tile.selected.step(0., MOVE, dt);
                }
                Phase::SetDown | Phase::Home => {
                    tile.label.step(1., MOVE, dt);
                    tile.selected.step(1., MOVE, dt);
                }
                _ => {
                    tile.label.step(1., MOVE, dt);
                    tile.selected.step(1., MOVE, dt);
                }
            }
        }
        for (i, tile) in self.harbour.iter_mut().enumerate() {
            let (x, y) = slot(i);
            tile.x.step(x, 26., dt);
            tile.y.step(y, 26., dt);
        }
    }
}

/// The scene at a time, always from the start, so any frame can be drawn on its own.
pub fn at(t: f32) -> Scene {
    let mut scene = Scene::new();
    let step = 1. / 480.;
    for _ in 0..(t / step).round() as usize {
        scene.step(step);
    }
    scene
}
