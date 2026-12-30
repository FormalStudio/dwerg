//! A print server, local plugins and desktop files for the Settings scenes.
#![allow(clippy::unwrap_used, reason = "a missing picture fixture ends the example")]
#[path = "../tests/settings/office.rs"]
mod office;

use dwerg_services::printers::Error;
use dwerg_settings::Page;
use dwerg_settings_app::{Model, open};
use nd::prelude::*;
use std::path::PathBuf;

fn main() -> nd::Result<()> {
    Application::new(nd::manifest!()).run(|cx| {
        let scene = std::env::args().nth(1).unwrap();
        let root = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
        let file = root.join("dwerg/settings.toml");
        let page = match scene.as_str() {
            "defaults" | "startup" | "types" | "choose" | "app" => {
                office::applications(&root);
                if scene == "app" {
                    let types: String = (0..42).map(|i| format!("image/x-format-{i};")).collect();
                    let file =
                        format!("[Desktop Entry]\nType=Application\nName=Browser\nExec=true\nMimeType={types}\n");
                    std::fs::write(root.join("share/applications/Browser.desktop"), file).unwrap();
                }
                Page::Apps
            }
            "plugins" => {
                let folder = dwerg_plugin_api::root().unwrap();
                for name in ["balanced", "greeting"] {
                    let source = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../plugins").join(name);
                    dwerg_plugin_api::install(&folder, &source.canonicalize().unwrap()).unwrap();
                }
                dwerg_plugin_api::set_enabled(&folder, "balanced", true).unwrap();
                Page::Plugins
            }
            _ => Page::Printers,
        };
        let (model, _news) = Model::open(&file, None);
        let model = cx.new(|_| model);
        let window = open(cx, model, page);
        window.root().update(cx, |view, cx| {
            if page == Page::Printers {
                let state = match scene.as_str() {
                    "missing" => Err(Error::Missing),
                    "refused" => Err(Error::Refused),
                    "empty" => Ok(Default::default()),
                    _ => Ok(office::printers()),
                };
                view.offer_printing(move |_| state.clone(), office::nearby(), cx);
            } else if page == Page::Apps {
                view.use_app_files(
                    |key| match key {
                        "XDG_CONFIG_DIRS" => Some(root.join("system").display().to_string()),
                        _ => std::env::var(key).ok(),
                    },
                    cx,
                );
                if scene == "types" {
                    view.open("other-file-types", cx);
                }
                if scene == "choose" {
                    view.open("add-startup", cx);
                }
            }
        });
    })
}
