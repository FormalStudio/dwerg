//! `org.freedesktop.impl.portal.AppChooser` and `DynamicLauncher`: which app opens something, and whether an app may put
//! another one among the installed ones.

use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Write},
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
    path::PathBuf,
};

use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    zvariant::{ObjectPath, OwnedValue, Structure, Value},
};

use crate::{
    request::{End, Results, done, only_frontend, option},
    shell::{Question, Row, ask_for, text, update},
};

type Options = HashMap<String, OwnedValue>;

/// More apps than anybody has for one type.
const MOST: usize = 512;

/// The first interface.
pub(crate) struct AppChooser;

/// The one that was taken the last time comes first.
fn rows(choices: Vec<String>, last: &str) -> Vec<Row> {
    let (mut first, others): (Vec<_>, Vec<_>) = choices.into_iter().take(MOST).partition(|id| id == last);
    first.extend(others);
    first.into_iter().map(|id| (id, String::new(), String::new())).collect()
}

/// What is to be opened, as the user would say it.
fn what(options: &Options) -> String {
    let name = text(options, "filename");
    let uri = text(options, "uri");
    match (name.is_empty(), uri.is_empty(), text(options, "content_type")) {
        (false, ..) => format!("“{name}” opens with the app you choose."),
        (_, false, _) => format!("{uri}\nIt opens with the app you choose."),
        (.., kind) if !kind.is_empty() => format!("Files of the type {kind} open with the app you choose."),
        _ => "It opens with the app you choose.".into(),
    }
}

#[interface(name = "org.freedesktop.impl.portal.AppChooser")]
impl AppChooser {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn choose_application(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        choices: Vec<String>,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let last = text(&options, "last_choice");
        let rows = rows(choices, &last);
        let taken = if rows.first().is_some_and(|(id, ..)| *id == last) { 0 } else { -1 };
        let question = Question {
            app_id,
            title: "Open With".into(),
            message: what(&options),
            yes: "Open".into(),
            no: "Cancel".into(),
            lists: vec![(String::new(), rows, taken)],
            ..Question::default()
        };
        let answer = match ask_for(server, bus, caller, &handle, &question).await? {
            Ok(answer) => answer,
            Err(end) => return Ok(end.alone()),
        };
        let Some(choice) = answer.lists.into_iter().next() else { return Ok(End::Failed.alone()) };
        let token = text(&options, "activation_token");
        Ok(done([("choice", choice.into()), ("activation_token", token.into())])?)
    }

    async fn update_choices(
        &self,
        handle: ObjectPath<'_>,
        choices: Vec<String>,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<()> {
        only_frontend(bus, &header).await?;
        Ok(update(bus, &handle, &rows(choices, "")).await?)
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        2
    }
}

/// The kinds of launchers: an app and a page.
const APP: u32 = 1;
const PAGE: u32 = 2;

/// The most that an icon can be, which the frontend has looked at before.
const ICON: u64 = 4 << 20;

/// The second interface.
pub(crate) struct DynamicLauncher;

/// The icon in a file, for as long as this is there. It comes as what `GBytesIcon` makes of itself.
struct Icon(PathBuf);

impl Icon {
    fn new(icon: &Value<'_>, handle: &ObjectPath<'_>) -> Option<Self> {
        let icon = match icon {
            Value::Value(own) => own,
            own => own,
        };
        let (kind, data) = <(String, OwnedValue)>::try_from(Structure::try_from(icon.try_clone().ok()?).ok()?).ok()?;
        let bytes = match kind.as_str() {
            "bytes" => Vec::<u8>::try_from(data).ok()?,
            "file-descriptor" => {
                let Value::Fd(file) = &*data else { return None };
                let mut bytes = Vec::new();
                File::from(file.as_fd().try_clone_to_owned().ok()?).take(ICON).read_to_end(&mut bytes).ok()?;
                bytes
            }
            _ => return None,
        };
        let ending = if bytes.starts_with(b"\x89PNG") {
            "png"
        } else if bytes.starts_with(b"\xff\xd8") {
            "jpg"
        } else {
            "svg"
        };
        let folder = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join("dwerg-portal");
        std::fs::create_dir_all(&folder).ok()?;
        let path = folder.join(format!("{}.{ending}", handle.rsplit('/').take(2).collect::<Vec<_>>().join("-")));
        let icon = Self(path);
        let mut file = File::options().write(true).create(true).truncate(true).mode(0o600).open(&icon.0).ok()?;
        file.write_all(&bytes).ok()?;
        Some(icon)
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        std::fs::remove_file(&self.0).ok();
    }
}

#[interface(name = "org.freedesktop.impl.portal.DynamicLauncher")]
impl DynamicLauncher {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn prepare_install(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        name: String,
        icon_v: OwnedValue,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        let caller = only_frontend(bus, &header).await?;
        let is_page = option(&options, "launcher_type").unwrap_or(APP) == PAGE;
        let can_be_named = option(&options, "editable_name").unwrap_or(true);
        let icon = Icon::new(&icon_v, &handle);
        let message = match (is_page, can_be_named) {
            (true, _) => format!("{}\nIt is added to your apps.", text(&options, "target")),
            (false, true) => "It is added to your apps.".into(),
            (false, false) => format!("“{name}” is added to your apps."),
        };
        let question = Question {
            app_id,
            title: if is_page { "Add a Web App?" } else { "Add an App?" }.into(),
            message,
            icon: icon.as_ref().map(|icon| icon.0.display().to_string()).unwrap_or_default(),
            yes: "Add".into(),
            no: "Cancel".into(),
            fields: if can_be_named { vec![("Name".into(), name.clone())] } else { Vec::new() },
            ..Question::default()
        };
        let answer = match ask_for(server, bus, caller, &handle, &question).await? {
            Ok(answer) => answer,
            Err(end) => return Ok(end.alone()),
        };
        let written = answer.fields.into_iter().next().map(|name| name.trim().to_owned());
        let name = written.filter(|name| !name.is_empty()).unwrap_or(name);
        Ok(done([("name", name.into()), ("icon", Value::Value(Box::new(icon_v.into())))])?)
    }

    /// No app adds others without the user.
    async fn request_install_token(
        &self,
        _app_id: String,
        _options: Options,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<u32> {
        only_frontend(bus, &header).await?;
        Ok(End::Failed as u32)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    fn supported_launcher_types(&self) -> u32 {
        APP | PAGE
    }

    #[zbus(property(emits_changed_signal = "const"), name = "version")]
    fn version(&self) -> u32 {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_that_was_taken_the_last_time_is_the_first() {
        let choices = || ["a", "b", "c"].map(str::to_owned).to_vec();
        let order = |last| rows(choices(), last).into_iter().map(|(id, ..)| id).collect::<String>();
        assert_eq!(["b", "", "d"].map(order), ["bac", "abc", "abc"]);
    }
}
