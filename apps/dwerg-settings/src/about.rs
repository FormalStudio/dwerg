//! The page reads the machine only when opened. No hardware identifiers go to disk.
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock},
};

use dwerg_setup::HostService;
use nd::{components::media::ImageSource, native::Role, prelude::*};

use crate::{View, about_data::SystemInfo, prefs};

pub(crate) struct System {
    info: SystemInfo,
    logo: Option<PathBuf>,
    name: String,
    host: Option<HostService>,
}

impl System {
    pub async fn read() -> Self {
        let info = SystemInfo::read();
        let logo = info.logo.as_deref().and_then(crate::installed::distribution_icon);
        let host = zbus::Connection::system().await.ok().map(|bus| HostService::new(&bus));
        let name = match &host {
            Some(service) => service.read().await.ok().map(|h| if h.pretty.is_empty() { h.name } else { h.pretty }),
            None => None,
        };
        let host = host.filter(|_| name.is_some());
        Self { info, logo, name: name.unwrap_or_default(), host }
    }
}

#[derive(Default)]
pub(crate) struct Device {
    draft: Option<String>,
    saving: bool,
    error: Option<String>,
}

impl View {
    /// The details and hostname service of the system that the window describes.
    pub fn offer_system(&mut self, info: SystemInfo, name: String, host: Option<HostService>, cx: &mut Context<Self>) {
        self.system = Some(System { info, logo: None, name, host });
        cx.notify();
    }

    fn rename(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        let Some(system) = &self.system else { return };
        if self.device.saving || name.is_empty() || name == system.name {
            return;
        }
        let Some(host) = system.host.clone() else { return };
        self.device.saving = true;
        self.device.error = None;
        cx.notify();
        let view = cx.weak_entity();
        nd::system::spawn(async move { host.set_pretty(&name).await.map(|()| name) }, move |answer, cx| {
            let _ = view.update(cx, |view, cx| {
                view.device.saving = false;
                match answer {
                    Ok(name) => {
                        if let Some(system) = &mut view.system {
                            system.name = name;
                        }
                        view.device.draft = None;
                    }
                    Err(error) => {
                        let reason = match error {
                            dwerg_setup::Error::Refused => "permission denied",
                            dwerg_setup::Error::Invalid(_) => "choose a different name",
                            _ => "try again later",
                        };
                        view.device.error = Some(format!("Couldn’t rename this device: {reason}."));
                    }
                }
                cx.notify();
            });
        });
    }
}

pub(crate) fn device(view: &View, narrow: bool, cx: &Context<View>) -> Option<prefs::Group> {
    let system = view.system.as_ref()?;
    if system.host.is_none() && system.name.is_empty() {
        return None;
    }
    let device = &view.device;
    let draft = device.draft.as_ref().unwrap_or(&system.name);
    let field = text_field("device-name")
        .label("Device Name")
        .text(draft.clone())
        .select_on_focus(0..draft.chars().count())
        .tab_stop(!device.saving)
        .disabled(device.saving)
        .on_change(cx.listener(|view, change: &TextChanged, _, cx| {
            view.device.draft = Some(change.text.to_string());
            view.device.error = None;
            cx.notify();
        }))
        .on_submit(cx.listener(|view, event: &TextSubmitted, _, cx| view.rename(&event.text, cx)));
    let save = (draft.trim() != system.name).then(|| {
        let label = if device.error.is_some() {
            "Try Again"
        } else if device.saving {
            "Saving…"
        } else {
            "Save"
        };
        let name = draft.clone();
        let disabled = device.saving || name.trim().is_empty();
        button("save-device-name", label)
            .accent()
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(move |view, _: &ClickEvent, _, cx| view.rename(&name, cx)))
    });
    let controls =
        h_flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(field.w_full())).children(save);
    let row = prefs::row("device-name-row".into(), "Device Name").help(device.error.clone());
    let row = if narrow {
        row.below(controls.w_full().py(px(6.)).into_any_element())
    } else {
        row.control(controls.w(px(310.)))
    };
    Some(prefs::group(None).rows([row.build(cx)]))
}

pub(crate) fn identity(cx: &App) -> prefs::Group {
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
    prefs::group(None).above(wordmark.into_any_element())
}

pub(crate) fn groups(system: Option<&System>, narrow: bool, cx: &App) -> Vec<prefs::Group> {
    let mut groups = Vec::new();
    let Some(System { info, logo, .. }) = system else { return groups };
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
