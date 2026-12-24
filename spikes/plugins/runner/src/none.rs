use std::path::Path;

use crate::{Instance, Output};

pub struct Engine;

impl Engine {
    pub fn new() -> Self {
        Engine
    }

    pub fn load(&mut self, _: &Path, _: &str) -> Result<(Box<dyn Instance>, Output), String> {
        Err("this runner has no engine".into())
    }
}
