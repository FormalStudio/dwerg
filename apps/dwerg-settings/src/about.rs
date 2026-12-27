//! The page reads the machine only when opened. No hardware identifiers go to disk.
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use nd::{components::media::ImageSource, native::Role, prelude::*};

use crate::{about_data::SystemInfo, prefs};

pub(crate) struct System {
    info: SystemInfo,
    logo: Option<PathBuf>,
}

impl System {
    pub fn read() -> Self {
        let info = SystemInfo::read();
        let logo = info.logo.as_deref().and_then(crate::installed::distribution_icon);
        Self { info, logo }
    }
}

pub(crate) fn groups(system: Option<&System>, narrow: bool, cx: &App) -> Vec<prefs::Group> {
    static MARK: LazyLock<Arc<[u8]>> =
        LazyLock::new(|| Arc::from(include_bytes!("../../../docs/images/dwerg.png").as_slice()));
    let version = option_env!("DWERG_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"));
    let wordmark = v_flex()
        .w_full()
        .items_center()
        .gap(px(4.))
        .pb(px(6.))
        .child(image(ImageSource::bytes("dwerg-mark", MARK.clone())).still().contain().size(px(86.)))
        .child(text("Dwerg").font_weight(FontWeight::BOLD).text_size(px(26.)))
        .child(text(format!("Version {version}")).text_size(px(14.)).text_color(cx.theme().text.secondary));
    let mut groups = vec![prefs::group(None).above(wordmark.into_any_element())];
    let Some(System { info, logo }) = system else { return groups };
    let row = |label: &'static str, value: &str| {
        let item = if narrow { v_flex().gap(px(4.)) } else { h_flex().items_center().gap(px(16.)) };
        let name = text(label).text_size(px(15.)).text_color(cx.theme().text.primary);
        let value_text = text(value.to_owned()).text_size(px(15.)).text_color(cx.theme().text.secondary);
        let mut detail = h_flex().min_w_0().gap(px(8.)).items_center();
        if label == "Operating System"
            && let Some(path) = logo
        {
            detail = detail.child(image(ImageSource::path(path)).still().contain().size(px(24.)).flex_none());
        }
        let content = detail.child(value_text);
        let item = if narrow {
            item.child(name).child(content)
        } else {
            item.child(div().w(px(150.)).flex_none().child(name)).child(content.flex_1().justify_end())
        };
        item.id(label)
            .role(Role::Group, format!("{label}, {value}"))
            .w_full()
            .px(px(16.))
            .py(px(14.))
            .into_any_element()
    };
    let graphics = info.graphics.join("\n");
    for (heading, values) in [
        (
            "Hardware",
            &[
                ("Model", info.model.as_str()),
                ("Processor", &info.cpu),
                ("Graphics", &graphics),
                ("Memory", &info.memory),
                ("System Disk", &info.disk),
            ][..],
        ),
        (
            "Software",
            &[
                ("Operating System", info.distro.as_str()),
                ("Architecture", &info.architecture),
                ("Kernel", &info.kernel),
                ("Windowing System", "Wayland"),
            ][..],
        ),
    ] {
        let rows = values.iter().filter(|(_, value)| !value.is_empty()).map(|(name, value)| row(name, value));
        let group = prefs::group(Some(heading.into())).rows(rows);
        if !group.is_empty() {
            groups.push(group);
        }
    }
    groups
}
