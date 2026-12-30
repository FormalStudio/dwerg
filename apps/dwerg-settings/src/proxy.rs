//! One draft per visit. A change of mode leaves the other fields intact.

use dwerg_services::proxy::{self, Proxy, ProxyMistake, ProxyMode, ProxyServer, ProxyStore};
use nd::prelude::*;

use crate::prefs;

const MODES: [ProxyMode; 3] = [ProxyMode::Off, ProxyMode::Automatic, ProxyMode::Manual];
const LABELS: [&str; 3] = ["Off", "Automatic", "Manual"];

#[allow(dead_code, reason = "the standalone pictures have no parent row")]
pub(crate) fn label(mode: ProxyMode) -> &'static str {
    LABELS[mode as usize]
}

pub(super) struct Draft {
    original: Proxy,
    mode: ProxyMode,
    script: Entity<TextFieldState>,
    servers: [(Entity<TextFieldState>, Entity<TextFieldState>); 3],
    ignored: Entity<TextFieldState>,
    store: ProxyStore,
    pending: bool,
    failed: bool,
    pub done: bool,
}

impl Draft {
    pub fn new(now: Proxy, store: ProxyStore, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut field = |value: String| {
                let field = cx.new(|_| TextFieldState::default().with_text(value));
                cx.observe(&field, |_, _, cx| cx.notify()).detach();
                field
            };
            let original = now.clone();
            let servers = [now.http, now.https, now.socks].map(|server| {
                let port = if server.port == 0 { String::new() } else { server.port.to_string() };
                (field(server.host), field(port))
            });
            Self {
                original,
                mode: now.mode,
                script: field(now.script),
                servers,
                ignored: field(now.ignored.join(", ")),
                store,
                pending: false,
                failed: false,
                done: false,
            }
        })
    }

    fn value(&self, cx: &App) -> Proxy {
        let read = |state: &Entity<TextFieldState>| state.read(cx).text().trim().to_owned();
        let [http, https, socks] = self
            .servers
            .each_ref()
            .map(|(host, port)| ProxyServer { host: read(host), port: read(port).parse().unwrap_or_default() });
        let ignored =
            read(&self.ignored).split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
        Proxy { mode: self.mode, script: read(&self.script), http, https, socks, ignored }
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let value = self.value(cx);
        if self.pending || value == self.original || value.check().is_err() {
            return;
        }
        self.pending = true;
        self.failed = false;
        let (weak, store) = (cx.weak_entity(), self.store.clone());
        nd::system::spawn(async move { proxy::write(&store, value).await }, move |result, cx| {
            let _ = weak.update(cx, |draft, cx| {
                draft.pending = false;
                draft.failed = result.is_err();
                draft.done = result.is_ok();
                cx.notify();
            });
        });
        cx.notify();
    }

    pub fn page(&self, narrow: bool, cx: &Context<Self>) -> AnyElement {
        let mode = segmented("proxy-mode", LABELS)
            .label("Proxy Mode")
            .selected(self.mode as usize)
            .tab_stop(!self.pending)
            .disabled(self.pending)
            .on_change(cx.listener(|draft, event: &SelectChanged, _, cx| {
                if let Some(&mode) = MODES.get(event.index) {
                    draft.mode = mode;
                    draft.failed = false;
                    cx.notify();
                }
            }));
        let mode = h_flex().w_full().justify_center().child(mode);
        let mut parts = vec![mode.into_any_element()];
        let field = |id: String, title: String, hint: &'static str, state: &Entity<TextFieldState>| {
            text_field(id)
                .label(title)
                .placeholder(hint)
                .bind(state)
                .tab_stop(!self.pending)
                .disabled(self.pending)
                .w_full()
        };
        let row = |id: &str, title: &str, hint: &'static str, state: &Entity<TextFieldState>| {
            let control = field(id.into(), title.into(), hint, state);
            prefs::row(format!("{id}-row"), title.to_owned())
                .below(div().mt(px(6.)).mb(px(8.)).child(control).into_any_element())
                .build(cx)
        };
        match self.mode {
            ProxyMode::Off => {
                let row = prefs::row("proxy-direct".into(), "Connect directly to the internet").build(cx);
                parts.push(prefs::group(None).rows([row]).build(cx));
            }
            ProxyMode::Automatic => {
                let row = row("proxy-url", "Configuration URL", "https://example.org/proxy.pac", &self.script);
                parts.push(prefs::group(None).rows([row]).build(cx));
            }
            ProxyMode::Manual => {
                let rows = ["HTTP", "HTTPS", "SOCKS"].into_iter().zip(&self.servers).map(|(name, (host, port))| {
                    let id = format!("proxy-{}", name.to_lowercase());
                    let host = field(format!("{id}-host"), format!("{name} Host"), "Host", host);
                    let port = field(format!("{id}-port"), format!("{name} Port"), "Port", port);
                    let pair = h_flex()
                        .w_full()
                        .gap(px(12.))
                        .mt(px(6.))
                        .mb(px(8.))
                        .child(div().min_w_0().flex_1().child(host))
                        .child(div().flex_none().w(px(120.)).child(port));
                    prefs::row(format!("{id}-row"), name).below(pair.into_any_element()).build(cx)
                });
                parts.push(prefs::group(Some("Proxy Servers".into())).rows(rows).build(cx));
                let ignore = row("proxy-ignore", "Ignore Hosts", "localhost, 127.0.0.1, ::1", &self.ignored);
                parts.push(
                    prefs::group(None).rows([ignore]).below(Some("Separate hosts and networks with commas.")).build(cx),
                );
            }
        }
        let value = self.value(cx);
        let mistake = value.check().err().map(|why| match why {
            ProxyMistake::Script => "Enter a URL starting with http://, https:// or file:///.",
            ProxyMistake::NoServer => "Enter at least one proxy server.",
            ProxyMistake::Host => "Enter a host name or address without a scheme.",
            ProxyMistake::Port => "Enter a port from 1 to 65535 for each server.",
            ProxyMistake::Ignored => "Check the names and addresses in Ignore Hosts.",
        });
        let message = mistake.or(self.failed.then_some("Couldn’t save the proxy settings."));
        let label = if self.pending {
            "Applying…"
        } else if self.failed {
            "Try Again"
        } else {
            "Apply"
        };
        let disabled = self.pending || value == self.original || mistake.is_some();
        let apply = button("proxy-apply", label)
            .variant(ButtonVariant::Accent)
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(|draft, _, _, cx| draft.apply(cx)));
        let actions = h_flex()
            .w_full()
            .justify_end()
            .items_center()
            .gap(px(12.))
            .children(message.map(|why| text(why).flex_1().text_size(px(13.)).text_color(cx.theme().text.secondary)))
            .child(apply);
        parts.push(actions.into_any_element());
        prefs::page("network-proxy".into(), narrow, parts)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "the test needs each field and the temporary store")]
    use super::*;
    use nd::test::{TestApp, click};
    use std::{fs, os::unix::fs::PermissionsExt};

    struct Screen(Entity<Draft>);
    impl Render for Screen {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |draft, cx| draft.page(false, cx))
        }
    }

    fn fake(folder: &std::path::Path) -> ProxyStore {
        let program = folder.join("dconf");
        let kept = folder.join("kept");
        fs::write(
            &program,
            format!(
                "#!/bin/sh\ncase $1 in\ndump) cat '{}' ;;\nload) cat > '{}' ;;\nesac\n",
                kept.display(),
                kept.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        ProxyStore::with(program)
    }

    #[nd::test]
    fn writes_the_manual_servers_and_keeps_the_automatic_url(cx: &mut TestApp) {
        let folder = tempfile::tempdir().unwrap();
        let store = fake(folder.path());
        let draft = Draft::new(Proxy::default(), store.clone(), cx);
        let view = draft.clone();
        let window = cx.open_window_with(WindowOptions::main("proxy"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Screen(view)
            })
        });
        cx.run_until_idle();
        let id = window.id();
        let mode = |cx: &mut TestApp, index| {
            let node = cx.node_with_id(id, "proxy-mode").unwrap().0;
            cx.emit(node, SelectChanged { index });
            cx.run_until_idle();
        };
        let write = |cx: &mut TestApp, field: &str, value: &str| {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: value.to_owned().into() });
            cx.run_until_idle();
        };
        let enabled = |cx: &mut TestApp| nd::test::by_test_id(cx, id, "proxy-apply").unwrap().enabled;
        assert!(!enabled(cx));
        mode(cx, 1);
        write(cx, "proxy-url", "https://example.org/proxy.pac");
        assert!(enabled(cx));
        mode(cx, 2);
        write(cx, "proxy-http-host", "proxy.example.org");
        write(cx, "proxy-http-port", "65536");
        assert_eq!(draft.read(cx).value(cx).check(), Err(ProxyMistake::Port));
        write(cx, "proxy-http-port", "3128");
        write(cx, "proxy-ignore", "localhost, ::1");
        click(cx, id, "proxy-apply");
        cx.run_until_idle();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            if store.read().is_ok_and(|p| p.mode == ProxyMode::Manual) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let actual = store.read().unwrap();
        assert_eq!(actual.script, "https://example.org/proxy.pac");
        assert_eq!(actual.http.port, 3128);
        assert_eq!(actual.ignored, ["localhost", "::1"]);
        assert_eq!(actual, draft.read(cx).value(cx));
    }
}
