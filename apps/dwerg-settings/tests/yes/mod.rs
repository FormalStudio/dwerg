//! Somebody who says yes to whatever is asked.

use nd::{
    components::{
        Alert, AlertResponse, ContextMenu, Menu, OpenDialog, SaveDialog,
        services::{AlertCallback, ChromeServices, OpenCallback, SaveCallback},
    },
    core::{NodeId, WindowId},
    prelude::*,
};

pub struct Yes;

impl ChromeServices for Yes {
    fn set_menus(&self, _: &mut App, _: Vec<Menu>) {}
    fn show_context_menu(&self, _: &mut App, _: WindowId, _: NodeId, _: f32, _: f32, _: ContextMenu) {}
    fn alert(&self, cx: &mut App, _: WindowId, _: Alert, done: AlertCallback) {
        done(AlertResponse::Button(0), cx);
    }
    fn open_dialog(&self, cx: &mut App, _: WindowId, dialog: OpenDialog, done: OpenCallback) {
        if dialog.directories {
            done(Some(vec!["/pictures".into()]), cx);
        }
    }
    fn save_dialog(&self, _: &mut App, _: WindowId, _: SaveDialog, _: SaveCallback) {}
}
