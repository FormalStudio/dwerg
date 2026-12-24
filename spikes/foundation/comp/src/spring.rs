//! A critically damped spring in closed form: any moment can be read, and a new target keeps the
//! position and speed it has.
#[derive(Clone, Copy)]
pub struct Spring {
    x0: f64,
    v0: f64,
    target: f64,
    t0: f64,
    omega: f64,
}

impl Spring {
    pub fn at_rest(x: f64) -> Self {
        // Settles to within 0.1 % in about 0.3 s.
        Self { x0: x, v0: 0., target: x, t0: 0., omega: 30. }
    }

    fn state(&self, t: f64) -> (f64, f64) {
        let dt = (t - self.t0).max(0.);
        let d = self.x0 - self.target;
        let b = self.v0 + self.omega * d;
        let e = (-self.omega * dt).exp();
        (self.target + (d + b * dt) * e, (self.v0 - self.omega * b * dt) * e)
    }

    pub fn value(&self, t: f64) -> f64 {
        if self.done(t) { self.target } else { self.state(t).0 }
    }

    pub fn done(&self, t: f64) -> bool {
        let (x, v) = self.state(t);
        (x - self.target).abs() < 5e-4 && v.abs() < 5e-2
    }

    pub fn target(&self) -> f64 {
        self.target
    }

    pub fn retarget(&mut self, t: f64, target: f64) {
        let (x, v) = if self.done(t) { (self.target, 0.) } else { self.state(t) };
        *self = Self { x0: x, v0: v, target, t0: t, omega: self.omega };
    }

    pub fn jump(&mut self, x: f64) {
        *self = Self { omega: self.omega, ..Self::at_rest(x) };
    }
}
