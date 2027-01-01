//! Setup views for an installer or Settings. The host chooses when to apply a selection.

pub mod chooser;
pub mod language;
pub mod layout_picker;
pub mod user_form;
pub mod wifi_join;
pub mod zone_map;

use nd::prelude::*;

pub mod navigation;
use navigation::results;

pub fn bind_keys(cx: &mut App) {
    zone_map::bind_keys(cx);
    navigation::bind_keys(cx);
}
