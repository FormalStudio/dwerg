//! `org.freedesktop.impl.portal.Access` and `Account`: a question that the frontend words for an app, such as for the
//! camera, and the user's own name and picture.

use std::collections::HashMap;

use zbus::{
    Connection, ObjectServer, fdo, interface,
    message::Header,
    proxy,
    zvariant::{ObjectPath, OwnedObjectPath, OwnedValue},
};

use crate::{
    request::{End, Results, done, only_frontend},
    screenshot::uri_of,
    shell::{Question, ask_for, text},
};

type Options = HashMap<String, OwnedValue>;
/// Its id, what it is, its options by id, and which one is on at first. Without options it is on or off.
type Choice = (String, String, Vec<(String, String)>, String);

/// The first interface.
pub(crate) struct Access;

#[interface(name = "org.freedesktop.impl.portal.Access")]
impl Access {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn access_dialog(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _parent_window: String,
        title: String,
        subtitle: String,
        body: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let choices = options.get("choices").and_then(|choices| choices.try_clone().ok());
        let choices = choices.and_then(|choices| Vec::<Choice>::try_from(choices).ok()).unwrap_or_default();
        let label =
            |key, other: &str| Some(text(&options, key)).filter(|text| !text.is_empty()).unwrap_or(other.into());
        let mut question = Question {
            app_id,
            title,
            message: [subtitle, body].into_iter().filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n"),
            icon: text(&options, "icon"),
            yes: label("grant_label", "Allow"),
            no: label("deny_label", "Don’t Allow"),
            ..Question::default()
        };
        for (_, label, options, first) in &choices {
            if options.is_empty() {
                question.checks.push((label.clone(), first == "true"));
            } else {
                let at = options.iter().position(|(id, _)| id == first).and_then(|at| i32::try_from(at).ok());
                let rows = options.iter().map(|(id, label)| (id.clone(), label.clone(), String::new())).collect();
                question.lists.push((label.clone(), rows, at.unwrap_or_default()));
            }
        }
        let answer = match ask_for(server, bus, &handle, &question).await? {
            Ok(answer) => answer,
            Err(end) => return Ok(end.alone()),
        };
        let (mut lists, mut checks) = (answer.lists.into_iter(), answer.checks.into_iter());
        let chosen = choices.into_iter().filter_map(|(id, _, options, _)| {
            Some((id, if options.is_empty() { checks.next()?.to_string() } else { lists.next()? }))
        });
        Ok(done([("choices", chosen.collect::<Vec<_>>().into())])?)
    }
}

#[proxy(
    interface = "org.freedesktop.Accounts",
    default_service = "org.freedesktop.Accounts",
    default_path = "/org/freedesktop/Accounts",
    gen_blocking = false
)]
trait Accounts {
    fn find_user_by_id(&self, id: i64) -> zbus::Result<OwnedObjectPath>;
}

#[proxy(
    interface = "org.freedesktop.Accounts.User",
    default_service = "org.freedesktop.Accounts",
    gen_blocking = false
)]
trait User {
    #[zbus(property)]
    fn user_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn real_name(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn icon_file(&self) -> zbus::Result<String>;
}

/// Who the user is: the name to log in with, the one to be called by, and the file of the picture, or nothing.
async fn user() -> zbus::Result<[String; 3]> {
    let bus = Connection::system().await?;
    let id = rustix::process::getuid().as_raw().into();
    let user = AccountsProxy::new(&bus).await?.find_user_by_id(id).await?;
    let user = UserProxy::builder(&bus).path(user)?.build().await?;
    let (id, name, picture) = (user.user_name().await?, user.real_name().await?, user.icon_file().await?);
    // It is the path that a picture would have, whether there is one or not.
    let picture = Some(picture).filter(|path| std::fs::File::open(path).is_ok()).unwrap_or_default();
    let name = if name.is_empty() { id.clone() } else { name };
    Ok([id, name, picture])
}

/// The second interface.
pub(crate) struct Account;

#[interface(name = "org.freedesktop.impl.portal.Account")]
impl Account {
    #[allow(clippy::too_many_arguments, reason = "they are the interface's")]
    async fn get_user_information(
        &self,
        handle: ObjectPath<'_>,
        app_id: String,
        _window: String,
        options: Options,
        #[zbus(object_server)] server: &ObjectServer,
        #[zbus(connection)] bus: &Connection,
        #[zbus(header)] header: Header<'_>,
    ) -> fdo::Result<(u32, Results)> {
        only_frontend(bus, &header).await?;
        let [id, name, picture] = match user().await {
            Ok(user) => user,
            Err(error) => {
                tracing::error!("it is not known who the user is: {error}");
                return Ok(End::Failed.alone());
            }
        };
        let reason = text(&options, "reason");
        let who = if name == id { id.clone() } else { format!("{name} ({id})") };
        let what = if picture.is_empty() { "Share Your Name?" } else { "Share Your Name and Picture?" };
        let question = Question {
            app_id,
            title: what.into(),
            message: if reason.is_empty() { who } else { format!("{who}\n{reason}") },
            icon: picture.clone(),
            yes: "Share".into(),
            no: "Don’t Share".into(),
            ..Question::default()
        };
        if let Err(end) = ask_for(server, bus, &handle, &question).await? {
            return Ok(end.alone());
        }
        let picture = if picture.is_empty() { picture } else { uri_of(picture.as_ref()) };
        Ok(done([("id", id.into()), ("name", name.into()), ("image", picture.into())])?)
    }
}
