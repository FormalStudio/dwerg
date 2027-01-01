//! The Settings app of Dwerg. `dwerg-settings keyboard` opens it on a page, and
//! `dwerg-settings windows.buttons` at a setting.

use std::{collections::HashMap, io, path::PathBuf, process::ExitCode, time::Duration};

use futures_lite::{StreamExt, future::or};
use zbus::{
    Connection, MatchRule, MessageStream,
    connection::Builder,
    fdo::DBusProxy,
    message::Type,
    zvariant::{OwnedObjectPath, OwnedValue, Value},
};

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const DESKTOP: &str = "/org/freedesktop/portal/desktop";
const REQUEST: &str = "org.freedesktop.portal.Request";

fn main() -> ExitCode {
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--choose-file")) {
        return choose_file();
    }
    tracing_subscriber::fmt().with_writer(std::io::stderr).init();
    match dwerg_settings_app::run(std::env::args().nth(1).as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn choose_file() -> ExitCode {
    use std::io::{Read, Write};
    use std::os::unix::ffi::OsStrExt;

    // Closing the form closes the pipe, even if Settings exits without running destructors.
    std::thread::spawn(|| {
        let _ = io::stdin().read(&mut [0]);
        std::process::exit(1);
    });
    let mut args = std::env::args().skip(2);
    let (Some(parent), Some(kind), Some(title), Some(prompt)) = (args.next(), args.next(), args.next(), args.next())
    else {
        eprintln!("file chooser: missing dialog arguments");
        return ExitCode::FAILURE;
    };
    let patterns = args.map(|ext| (0u32, format!("*.{ext}"))).collect::<Vec<_>>();
    let mut options = HashMap::from([
        ("handle_token", Value::from("chooser")),
        ("accept_label", Value::from(prompt)),
        ("directory", Value::from(kind == "directory")),
    ]);
    if !patterns.is_empty() {
        options.insert("filters", Value::from(vec![(title.as_str(), patterns)]));
    }
    let result = async_io::block_on(async {
        let bus = Builder::session()
            .map_err(|_| "invalid session bus address")?
            .method_timeout(Duration::from_secs(25))
            .build()
            .await
            .map_err(|_| "session bus unavailable")?;
        choose(&bus, &parent, &title, options).await
    });
    match result {
        Ok(Some(path)) if io::stdout().write_all(path.as_os_str().as_bytes()).is_err() => {
            eprintln!("file chooser: cannot return selection");
            ExitCode::FAILURE
        }
        Ok(_) => ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("file chooser: {reason}");
            ExitCode::FAILURE
        }
    }
}

async fn choose(
    bus: &Connection,
    parent: &str,
    title: &str,
    options: HashMap<&str, Value<'_>>,
) -> Result<Option<PathBuf>, &'static str> {
    let names = DBusProxy::new(bus).await.map_err(|_| "cannot contact the bus")?;
    let mut changes =
        names.receive_name_owner_changed_with_args(&[(0, PORTAL)]).await.map_err(|_| "cannot watch the portal")?;
    // The portal can reply before OpenFile returns, and can choose a different handle.
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .interface(REQUEST)
        .and_then(|rule| rule.member("Response"))
        .map_err(|_| "invalid portal match rule")?
        .build();
    let mut responses = MessageStream::for_match_rule(rule, bus, None).await.map_err(|_| "cannot watch responses")?;
    let body = (parent, title, options);
    let interface = "org.freedesktop.portal.FileChooser";
    let reply = bus
        .call_method(Some(PORTAL), DESKTOP, Some(interface), "OpenFile", &body)
        .await
        .map_err(|_| "portal OpenFile failed")?;
    let handle: OwnedObjectPath = reply.body().deserialize().map_err(|_| "invalid request handle")?;
    let owner = reply.header().sender().ok_or("no portal sender")?.to_owned();
    let response = async {
        while let Some(message) = responses.next().await {
            let message = message.map_err(|_| "response stream failed")?;
            let header = message.header();
            if header.sender() != Some(&owner) || header.path() != Some(&*handle) {
                continue;
            }
            let (code, mut results): (u32, HashMap<String, OwnedValue>) =
                message.body().deserialize().map_err(|_| "invalid response")?;
            match code {
                1 => return Ok(None),
                0 => {
                    let uris = Vec::<String>::try_from(results.remove("uris").ok_or("missing selection")?)
                        .map_err(|_| "invalid selection")?;
                    let [uri] = uris.as_slice() else { return Err("expected one file") };
                    let url = url::Url::parse(uri).map_err(|_| "invalid file URI")?;
                    if !uri.starts_with("file://")
                        || url.host().is_some()
                        || url.query().is_some()
                        || url.fragment().is_some()
                    {
                        return Err("expected a local file");
                    }
                    return Ok(Some(url.to_file_path().map_err(|_| "invalid file path")?));
                }
                _ => return Err("portal refused the request"),
            }
        }
        Err("portal disconnected")
    };
    let gone = async {
        while let Some(change) = changes.next().await {
            if change.args().map_err(|_| "invalid owner change")?.old_owner().as_ref() == Some(&owner) {
                break;
            }
        }
        Err("portal disconnected")
    };
    or(response, gone).await
}
