//! What a real GNOME Shell looks like, from `docs/research/gnome`: the rectangles of its elements, which ours are held
//! against, and its shots, which a person looks at beside ours. Pixels are not compared, since the two draw text
//! differently.

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::{Image, golden};

/// Left, top, width and height, in logical pixels.
pub type Rect = [f64; 4];

/// An element of GNOME Shell.
#[derive(Clone, Debug, Deserialize)]
pub struct Element {
    /// Its name in the stylesheet, like `#dash` or `.workspace-dot`. Several can have the same.
    pub id: String,
    /// How deep it is in the tree.
    pub level: u32,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    /// What is written in it.
    #[serde(default)]
    pub text: String,
}

/// The elements of one scene of `geometry.json`, like `overview-3`, from the root down.
#[derive(Clone, Debug)]
pub struct Scene(Vec<Element>);

/// Reads a scene.
pub fn scene(name: &str) -> Scene {
    let text = std::fs::read_to_string(crate::root().join("docs/research/gnome/geometry.json")).unwrap();
    let mut scenes: BTreeMap<String, Vec<Element>> = serde_json::from_str(&text).unwrap();
    Scene(scenes.remove(name).unwrap_or_else(|| panic!("geometry.json has no scene {name:?}")))
}

impl Scene {
    /// Where the elements of this name are, in their order.
    pub fn all(&self, id: &str) -> Vec<Rect> {
        self.0.iter().filter(|element| element.id == id).map(|e| [e.x, e.y, e.w, e.h]).collect()
    }

    /// Holds our rectangles against those of the elements of this name, one by one, and says which are off by more than
    /// this many logical pixels at any edge.
    pub fn check(&self, id: &str, ours: &[Rect], within: f64) -> Result<(), String> {
        let theirs = self.all(id);
        if theirs.is_empty() || theirs.len() != ours.len() {
            return Err(format!("GNOME has {} of {id}, we have {}", theirs.len(), ours.len()));
        }
        let edges = |[x, y, w, h]: Rect| [x, y, x + w, y + h];
        let off = |a: Rect, b: Rect| edges(a).iter().zip(edges(b)).map(|(a, b)| (a - b).abs()).fold(0., f64::max);
        let wrong: Vec<_> = theirs
            .iter()
            .zip(ours)
            .enumerate()
            .filter(|(_, (theirs, ours))| off(**theirs, **ours) > within)
            .map(|(n, (theirs, ours))| format!("{id} {n}: ours {ours:?}, GNOME's {theirs:?}"))
            .collect();
        if wrong.is_empty() { Ok(()) } else { Err(wrong.join("\n")) }
    }
}

/// Writes GNOME's shot and our picture beside each other to `artifacts/gnome/<shot>.png`, for a person to judge. The shot
/// is a name in `docs/research/gnome/shots`, like `overview-dark-1`.
pub fn beside(shot: &str, ours: &Image) {
    let theirs = golden::read(&crate::root().join(format!("docs/research/gnome/shots/{shot}.png"))).unwrap();
    let path = crate::root().join(format!("artifacts/gnome/{shot}.png"));
    golden::write(&path, &Image::row(&[theirs, ours.clone()])).unwrap();
}
