//! The proxy that apps go through, in the keys of GNOME that GTK's apps, libproxy and Chromium read. It is no setting of
//! Dwerg's own file: those keys are the only place that all of them look at, and GNOME's session has the same proxy.

use std::{io, net::Ipv6Addr, path::PathBuf, process::Command};

use toml::Value;

use crate::{gnome, gtk};

/// All of the keys are under it.
const FOLDER: &str = "/system/proxy/";
/// The schema that they are in.
const SCHEMA: &str = "org.gnome.system.proxy";

/// How apps find their proxy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProxyMode {
    /// There is none.
    #[default]
    Off,
    /// A script at [`Proxy::script`] says which one each address has.
    Automatic,
    /// The servers that are written down.
    Manual,
}

/// A server, or nothing where the host is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProxyServer {
    /// Its name or address, without a scheme.
    pub host: String,
    /// Its port.
    pub port: u16,
}

/// The proxy, with what the other modes had: to turn it off loses nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Proxy {
    /// Which of the rest counts.
    pub mode: ProxyMode,
    /// The address of the script.
    pub script: String,
    /// For HTTP.
    pub http: ProxyServer,
    /// For HTTPS.
    pub https: ProxyServer,
    /// For everything else, by SOCKS.
    pub socks: ProxyServer,
    /// The hosts and networks that are reached without one.
    pub ignored: Vec<String>,
}

impl Default for Proxy {
    /// What GNOME's schema has.
    fn default() -> Self {
        Self {
            mode: ProxyMode::Off,
            script: String::new(),
            http: ProxyServer { port: 8080, ..ProxyServer::default() },
            https: ProxyServer::default(),
            socks: ProxyServer::default(),
            ignored: ["localhost", "127.0.0.0/8", "::1"].map(str::to_owned).into(),
        }
    }
}

/// What is wrong with a proxy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ProxyMistake {
    /// It is automatic, and its script is at no address that apps can read.
    #[error("the script needs an address that begins with http, https or file")]
    Script,
    /// It is manual, and has no server at all.
    #[error("no server is given")]
    NoServer,
    /// A host has something in it that no host has, as a scheme.
    #[error("a server has no valid name")]
    Host,
    /// A server has no port.
    #[error("a server has no port")]
    Port,
    /// A line of the hosts without a proxy is no host.
    #[error("an ignored host is not valid")]
    Ignored,
}

/// Whether it is one word that no list, scheme or path can be in.
fn is_host(text: &str) -> bool {
    let inside = text.strip_prefix('[').and_then(|text| text.strip_suffix(']')).unwrap_or(text);
    let is_plain = |c: char| !c.is_whitespace() && !c.is_control() && !"/:@,;'\"\\[]?#".contains(c);
    !inside.is_empty()
        && (inside.parse::<Ipv6Addr>().is_ok() || inside.len() == text.len() && text.chars().all(is_plain))
}

/// A host, all below a name, or a network with the length of its prefix.
fn is_ignorable(text: &str) -> bool {
    let (host, prefix) = text.split_once('/').map_or((text, None), |(host, prefix)| (host, Some(prefix)));
    is_host(host) && prefix.is_none_or(|prefix| prefix.parse::<u8>().is_ok_and(|bits| bits <= 128))
}

impl Proxy {
    /// Whether apps can use it as it is. What the mode does not use may be anything.
    pub fn check(&self) -> Result<(), ProxyMistake> {
        match self.mode {
            ProxyMode::Off => Ok(()),
            ProxyMode::Automatic => {
                let rest =
                    ["http://", "https://", "file:///"].iter().find_map(|scheme| self.script.strip_prefix(scheme));
                let is_one = rest.is_some_and(|rest| !rest.is_empty() && !rest.contains(char::is_whitespace));
                if is_one { Ok(()) } else { Err(ProxyMistake::Script) }
            }
            ProxyMode::Manual => {
                let servers = [&self.http, &self.https, &self.socks];
                let mut given = servers.into_iter().filter(|server| !server.host.is_empty()).peekable();
                if given.peek().is_none() {
                    return Err(ProxyMistake::NoServer);
                }
                for server in given {
                    if !is_host(&server.host) {
                        return Err(ProxyMistake::Host);
                    }
                    if server.port == 0 {
                        return Err(ProxyMistake::Port);
                    }
                }
                if self.ignored.iter().all(|host| is_ignorable(host)) { Ok(()) } else { Err(ProxyMistake::Ignored) }
            }
        }
    }

    /// The keys, each with its schema, as apps read them.
    pub fn keys(&self) -> Vec<(String, &'static str, Value)> {
        let mode = match self.mode {
            ProxyMode::Off => "none",
            ProxyMode::Automatic => "auto",
            ProxyMode::Manual => "manual",
        };
        let ignored = self.ignored.iter().map(|host| Value::from(&**host)).collect::<Vec<_>>();
        let mut all = vec![
            (SCHEMA.to_owned(), "mode", mode.into()),
            (SCHEMA.to_owned(), "autoconfig-url", (&*self.script).into()),
            (SCHEMA.to_owned(), "ignore-hosts", ignored.into()),
            // With it libproxy takes the one of HTTP for all of them.
            (SCHEMA.to_owned(), "use-same-proxy", false.into()),
        ];
        for (name, server) in [("http", &self.http), ("https", &self.https), ("socks", &self.socks)] {
            all.push((format!("{SCHEMA}.{name}"), "host", (&*server.host).into()));
            all.push((format!("{SCHEMA}.{name}"), "port", i64::from(server.port).into()));
        }
        let is_on = self.mode == ProxyMode::Manual && !self.http.host.is_empty();
        all.push((format!("{SCHEMA}.http"), "enabled", is_on.into()));
        all
    }

    /// From what `dconf dump` says of the folder. What is not there is as in the schema.
    fn of(dump: &str) -> Self {
        let mut proxy = Self::default();
        for (folder, key, value) in gnome::lines(dump) {
            let Some(value) = gnome::variant(value) else { continue };
            let text = || value.as_str().unwrap_or_default().to_owned();
            let server = match folder.trim_matches('/') {
                "" => {
                    match key {
                        "mode" => {
                            proxy.mode = match value.as_str() {
                                Some("auto") => ProxyMode::Automatic,
                                Some("manual") => ProxyMode::Manual,
                                _ => ProxyMode::Off,
                            }
                        }
                        "autoconfig-url" => proxy.script = text(),
                        "ignore-hosts" => {
                            let hosts = value.as_array().into_iter().flatten();
                            proxy.ignored = hosts.filter_map(|host| host.as_str().map(str::to_owned)).collect();
                        }
                        _ => {}
                    }
                    continue;
                }
                "http" => &mut proxy.http,
                "https" => &mut proxy.https,
                "socks" => &mut proxy.socks,
                _ => continue,
            };
            match key {
                "host" => server.host = text(),
                "port" => server.port = value.as_integer().and_then(|port| port.try_into().ok()).unwrap_or_default(),
                _ => {}
            }
        }
        proxy
    }

    /// As `dconf load` takes it.
    fn lines(&self) -> String {
        let mut text = String::new();
        let mut last = None;
        let mut all = self.keys();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        for (schema, key, value) in &all {
            if last != Some(schema) {
                let folder = schema.strip_prefix(SCHEMA).unwrap_or_default().trim_start_matches('.');
                text += &format!("[{}]\n", if folder.is_empty() { "/" } else { folder });
                last = Some(schema);
            }
            let value = match value {
                Value::Array(all) if all.is_empty() => "@as []".to_owned(),
                Value::Array(all) => format!("[{}]", all.iter().map(gtk::variant).collect::<Vec<_>>().join(", ")),
                value => gtk::variant(value),
            };
            text += &format!("{key}={value}\n");
        }
        text
    }
}

/// Where the proxy is kept, which is reached through the `dconf` program. Each call waits for that.
#[derive(Clone, Debug)]
pub struct ProxyStore(PathBuf);

impl Default for ProxyStore {
    /// The user's own.
    fn default() -> Self {
        Self::with("dconf")
    }
}

impl ProxyStore {
    /// The one that another program than the `dconf` of the `PATH` reaches.
    pub fn with(program: impl Into<PathBuf>) -> Self {
        Self(program.into())
    }

    /// The proxy as apps have it now.
    pub fn read(&self) -> io::Result<Proxy> {
        Ok(Proxy::of(&gtk::ask(Command::new(&self.0).args(["dump", FOLDER]))?))
    }

    /// Has every app use another one, those that run as well. All of it is written in one step.
    pub fn write(&self, proxy: &Proxy) -> io::Result<()> {
        proxy.check().map_err(|mistake| io::Error::new(io::ErrorKind::InvalidInput, mistake))?;
        gtk::run(Command::new(&self.0).args(["load", FOLDER]), &proxy.lines())
    }

    /// Whether what dconf tells of can be about it: what the names of the changes begin with, and their ends.
    pub fn is_about(start: &str, ends: &[String]) -> bool {
        let is = |end: &str| {
            let key = format!("{start}{end}");
            key.starts_with(FOLDER) || key.ends_with('/') && FOLDER.starts_with(&key)
        };
        if ends.is_empty() { is("") } else { ends.iter().any(|end| is(end)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(host: &str, port: u16) -> ProxyServer {
        ProxyServer { host: host.into(), port }
    }

    #[test]
    fn a_proxy_is_read_as_it_was_written() {
        let proxy = Proxy {
            mode: ProxyMode::Manual,
            script: "https://example.org/it's.pac".into(),
            http: server("proxy.example.org", 3128),
            https: server("10.0.0.1", 3129),
            socks: server("::1", 1080),
            ignored: vec!["*.example.org".into(), "10.0.0.0/8".into()],
        };
        assert_eq!(Proxy::of(&proxy.lines()), proxy);
        let none = Proxy { ignored: Vec::new(), ..Proxy::default() };
        assert!(none.lines().contains("ignore-hosts=@as []\n"), "{}", none.lines());
        assert_eq!(Proxy::of(&none.lines()), none);
        assert_eq!(Proxy::of(""), Proxy::default());
        assert_eq!(Proxy::of("[/]\nmode='none'\nport=\n[ftp]\nhost='x'\n[http]\nport=70000\n").http.port, 0);
    }

    #[test]
    fn a_proxy_that_apps_cannot_use_is_not_taken() {
        let automatic = |script: &str| Proxy { mode: ProxyMode::Automatic, script: script.into(), ..Proxy::default() };
        assert_eq!(automatic("https://example.org/proxy.pac").check(), Ok(()));
        assert_eq!(automatic("file:///home/me/proxy.pac").check(), Ok(()));
        for script in ["", "example.org", "https://", "http://a b"] {
            assert_eq!(automatic(script).check(), Err(ProxyMistake::Script), "{script}");
        }
        let manual = |http| Proxy { mode: ProxyMode::Manual, http, ..Proxy::default() };
        assert_eq!(manual(server("", 8080)).check(), Err(ProxyMistake::NoServer));
        assert_eq!(manual(server("example.org", 0)).check(), Err(ProxyMistake::Port));
        for host in ["http://example.org", "example.org:80", "a b", "[]", "me@host"] {
            assert_eq!(manual(server(host, 80)).check(), Err(ProxyMistake::Host), "{host}");
        }
        for host in ["example.org", "10.0.0.1", "fe80::1", "[fe80::1]"] {
            assert_eq!(manual(server(host, 80)).check(), Ok(()), "{host}");
        }
        let ignores = |host: &str| Proxy { ignored: vec![host.into()], ..manual(server("example.org", 80)) }.check();
        assert_eq!(ignores("10.0.0.0/8"), Ok(()));
        assert_eq!(ignores("10.0.0.0/x"), Err(ProxyMistake::Ignored));
        assert_eq!(Proxy::default().check(), Ok(()));
    }

    #[test]
    fn a_change_elsewhere_is_not_about_the_proxy() {
        let ends = |all: &[&str]| all.iter().map(|end| (*end).to_owned()).collect::<Vec<_>>();
        assert!(ProxyStore::is_about("/system/proxy/", &ends(&["mode", "http/host"])));
        assert!(ProxyStore::is_about("/system/proxy/mode", &ends(&[""])));
        assert!(ProxyStore::is_about("/", &ends(&["org/gnome/x", "system/proxy/mode"])));
        assert!(ProxyStore::is_about("/system/", &ends(&[""])));
        assert!(!ProxyStore::is_about("/system/locale/", &ends(&["region"])));
        assert!(!ProxyStore::is_about("/org/gnome/desktop/interface/", &ends(&["font-name"])));
    }
}
