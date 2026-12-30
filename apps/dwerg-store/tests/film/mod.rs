//! Run with STORE_SHOTS set to the destination for a light and dark print of every page.
#![allow(clippy::unwrap_used, reason = "a missing view, renderer or picture fails the test")]

#[path = "../support/pictures.rs"]
mod pictures;
mod presses;
#[path = "../support/mod.rs"]
mod support;

use super::*;
use dwerg_store::{Block, BuildScript, Icon as Artwork, Listing, OnMachine, Phase, Progress, Question};
use gpui::HeadlessAppContext;
use gpui_platform::{current_headless_renderer, current_platform};
use nd_backend_gpui::{GpuiBackend, GpuiChrome, GpuiHost};
use nd_theme::{OsTheme, Scheme};
use pictures::Pictures;
use std::path::Path;

// The fake's pictures live on example.org. Exercise the real decoder without a network.
fn local_pictures(catalog: &Catalog, pictures: &Pictures, preview: &Path) -> Arc<Catalog> {
    let mut machine = support::packages(5);
    for package in &mut machine {
        package.installed.update = false;
    }

    let mut entries = Vec::new();
    for entry in catalog.apps() {
        let mut app = (**entry).clone();
        for offer in &app.offers {
            if let Some(installed) = &offer.installed {
                machine.push(OnMachine {
                    id: offer.id.clone(),
                    installed: dwerg_store::Installed {
                        update: installed.update || app.name == "Boxes",
                        ..installed.clone()
                    },
                    newer: (app.name == "Boxes").then(|| "50.0".to_owned()),
                    name: app.name.clone(),
                    summary: app.summary.clone(),
                    kind: app.kind,
                });
            }
        }
        let icon = match app.name.as_str() {
            "Boxes" => "package-x-generic",
            "Firefox" => "firefox",
            "Inkscape" => "image-x-generic",
            "Spotify" => "spotify",
            "SuperTuxKart" => "video-x-generic",
            _ => "text-x-script",
        };
        app.icon = Some(Artwork::Named(icon.into()));
        app.description = match app.name.as_str() {
            "Firefox" => {
                vec![Block::Paragraph("Group related tabs, save bookmarks and sync them across your devices.".into())]
            }
            "Spotify" => vec![Block::Paragraph(
                "Browse albums and podcasts, build playlists and share them with friends.".into(),
            )],
            _ => app.description,
        };
        app.screenshots.clear();
        entries.push(Listing { app, aliases: vec![] });
    }
    let mut app = (**catalog.get(&AppId("org.inkscape.Inkscape".into())).unwrap()).clone();
    app.name = "Backgrounds".into();
    app.offers[0].id.reference = "dwerg-backgrounds".into();
    app.summary = "Choose a landscape for your desktop".into();
    app.id = AppId("org.example.Backgrounds".into());
    app.developer = Some("Dwerg".into());
    app.icon = Some(Artwork::Named("org.gnome.Loupe".into()));
    app.description = vec![Block::Paragraph("Choose a picture for each display. Follow the daylight with matching light and dark versions of the same landscape.".into())];
    app.categories = vec!["Graphics".into(), "Utility".into()];
    for (shot, scene) in app.screenshots.iter_mut().zip(["caldera-light", "strait-dark", "dunes-light"]) {
        shot.caption = Some(scene.into());
        for picture in &mut shot.images {
            let (path, size) = if scene == "caldera-light" {
                (preview.to_owned(), (1024, 640))
            } else {
                (Path::new("../../packaging/backgrounds/thumbnails").join(format!("{scene}.webp")), (384, 240))
            };
            picture.url = pictures.show(&path);
            (picture.width, picture.height) = size;
        }
    }
    entries.push(Listing { app, aliases: vec![] });
    Arc::new(Catalog::new(catalog.sources.clone(), entries, &machine))
}

fn next_review(view: &mut View, events: &Receiver<News>, cx: &mut Context<View>) {
    let start = std::time::Instant::now();
    while !view.reviewing() {
        assert!(view.running.is_some() && start.elapsed() < Duration::from_secs(8), "missing review");
        if let Ok(event) = events.try_recv() {
            view.hear(event, cx);
        } else {
            thread::sleep(Duration::from_millis(4));
        }
    }
}

fn desktop(narrow: bool) -> (HeadlessAppContext, GpuiHost, WindowHandle<View>, Receiver<News>) {
    let mut cx = HeadlessAppContext::with_platform(
        current_platform(true).text_system(),
        Arc::new(()),
        current_headless_renderer,
    );
    let mut opened = None;
    let host = cx.update(|cx| {
        cx.set_reduce_motion(true);
        GpuiHost::builder().quit_when_empty(false).start(cx, |app| {
            let chrome = GpuiChrome::new(app.backend_as::<GpuiBackend>().unwrap().clone());
            app.set_global(nd::chrome::Chrome(chrome));
            let store = dwerg_store::fake::store(Default::default());
            opened = Some(open_at(app, store, if narrow { 360. } else { 1040. }, 760.));
        })
    });
    let (window, news) = opened.unwrap();
    let handle = host.window_handle(window.id()).unwrap();
    cx.update_window(handle, |_, window, _| window.activate_window()).unwrap();
    cx.run_until_parked();
    (cx, host, window, news)
}

fn render(out: &Path, narrow: bool, pictures: &Pictures, preview: &Path) {
    let (mut cx, host, window, news) = desktop(narrow);
    let News::Loaded(initial) = news.recv_blocking().unwrap() else { unreachable!() };
    let catalog = local_pictures(&initial, pictures, preview);
    let direct = dwerg_store::fake::store(Default::default());
    let (spec, engine) = support::recorded(catalog.clone());
    *engine.entry.lock().unwrap() = Some(dwerg_store::SpecEntry {
        file: "hosts/laptop/apps.star".into(),
        list: dwerg_store::StoreList::User,
        key: "laptop/ana".into(),
    });
    async_io::block_on(spec.load());
    spec.prefer(dwerg_store::Preferences {
        spec_file: Some("hosts/laptop/apps.star".into()),
        spec_list: dwerg_store::StoreList::User,
        ..Default::default()
    });
    let id = AppId("org.example.Backgrounds".into());
    let app = catalog.get(&id).unwrap();
    let selection = std::env::var("STORE_SHOTS_ONLY").ok();
    let selected = |name: &str| selection.as_deref().is_none_or(|names| names.split(',').any(|n| n == name));
    let mut print = |name: &str, setup: &dyn Fn(&mut View, &mut Context<View>)| {
        if !selected(name) {
            return;
        }
        let (send, events) = async_channel::unbounded();
        cx.update(|cx| {
            host.update(cx, |nd| {
                window.root().update(nd, |view, cx| {
                    if view.reviewing() {
                        view.decline();
                    }
                    view.running = None;
                    view.store = direct.clone();
                    view.catalog = catalog.clone();
                    view.loading = false;
                    view.dismiss();
                    view.settings = Settings::new(&view.store);
                    view.show(Page::Explore, cx);
                    view.send = send;
                    setup(view, cx);
                    if matches!(name, "missing-recipe" | "built" | "non-text" | "built-inactive" | "review-inactive") {
                        next_review(view, &events, cx);
                    }
                    while view.checking {
                        let event = events.recv_blocking().unwrap();
                        if matches!(event, News::Availability(..)) {
                            view.hear(event, cx);
                        }
                    }
                    if name == "refused" {
                        assert!(view.refused.contains_key(view.source.as_ref().unwrap()));
                    }
                    cx.notify();
                })
            })
        });
        for (scheme, suffix) in [(Scheme::Light, "light"), (Scheme::Dark, "dark")] {
            cx.update(|cx| {
                host.update(cx, |app| {
                    nd::theme::update_registry(app, |registry| {
                        let mut os = OsTheme { scheme: Some(scheme), ..Default::default() };
                        os.metrics.reduce_motion = Some(true);
                        registry.set_os(os);
                    });
                })
            });
            let handle = host.window_handle(window.id()).unwrap();
            let settle = |cx: &mut HeadlessAppContext| {
                for _ in 0..6 {
                    cx.run_until_parked();
                    cx.update_window(handle, |_, window, cx| window.simulate_next_frame(cx)).unwrap();
                    cx.update(|cx| {
                        host.pump(cx);
                        host.draw(cx);
                    });
                    thread::sleep(Duration::from_millis(20));
                }
            };
            settle(&mut cx);
            if matches!(
                name,
                "remove" | "undo" | "transaction-error" | "review" | "partial" | "stale" | "offline-install"
            ) && suffix == "light"
            {
                let (send, events) = async_channel::unbounded();
                cx.update(|cx| {
                    host.update(cx, |app| {
                        window.root().update(app, |view, _| view.send = send);
                        let control = match name {
                            "remove" => "remove",
                            "partial" => "update-all",
                            _ => "install",
                        };
                        let node = app.node_with_id(window.id(), control).unwrap().0;
                        app.perform(node, &nd::test::SemanticAction::Click).unwrap();
                    })
                });
                settle(&mut cx);
                cx.update(|cx| {
                    host.update(cx, |app| {
                        if name != "remove" {
                            window.root().update(app, |v, cx| {
                                assert!(v.running.is_some(), "{name} did not start");
                                while v.checking || (v.running.is_some() && !v.reviewing()) {
                                    v.hear(events.recv_blocking().unwrap(), cx);
                                }
                                assert_eq!(v.reviewing(), name == "review");
                                assert_eq!(v.undo.is_some(), name == "undo");
                                assert_eq!(
                                    v.failure.is_some(),
                                    matches!(name, "transaction-error" | "partial" | "stale" | "offline-install")
                                );
                                if name == "partial" {
                                    assert!(v.notice.as_ref().unwrap().details.contains("Updated Boxes."));
                                }
                                if name == "undo" {
                                    v.show(Page::Installed, cx);
                                }
                            });
                        }
                    })
                });
                settle(&mut cx);
            }
            if matches!(name, "review" | "non-text" | "built") && suffix == "light" {
                cx.advance_clock(Duration::from_millis(500));
                settle(&mut cx);
            }
            if name == "focused-retry" {
                cx.update(|cx| {
                    host.update(cx, |app| {
                        let node = app.node_with_id(window.id(), "failed").unwrap().0;
                        let order = app.focus_order(window.id());
                        let at = order.iter().position(|id| *id == node).unwrap();
                        assert!(app.focus(window.id(), order[(at + order.len() - 1) % order.len()]));
                    })
                });
                settle(&mut cx);
                cx.update(|cx| {
                    host.update(cx, |app| {
                        let node = app.node_with_id(window.id(), "failed").unwrap().0;
                        app.dispatch_keystroke(window.id(), &gpui::Keystroke::parse("tab").unwrap());
                        assert!(app.focus_visible(window.id()));
                        assert_eq!(app.focused(window.id()), Some(node));
                        window.root().update(app, |_, cx| cx.notify());
                    })
                });
                cx.advance_clock(Duration::from_millis(250));
                cx.update_window(handle, |_, window, _| window.refresh()).unwrap();
                settle(&mut cx);
            }
            if name == "back" && suffix == "light" {
                let last = catalog.apps().iter().find(|app| app.name == "SuperTuxKart").unwrap();
                let card = format!("app-{}", last.id);
                cx.update(|cx| host.update(cx, |app| app.scroll_into_view(window.id(), &card)));
                settle(&mut cx);
                let mut before = 0.;
                cx.update(|cx| {
                    host.update(cx, |app| {
                        before = app.bounds_of(window.id(), "page-origin").unwrap().origin.y;
                        let port = app.bounds_of(window.id(), "page-Explore").unwrap().origin.y;
                        assert!(before < port - 1., "expected a scroll, origin at {before}, viewport at {port}");
                        let node = app.node_with_id(window.id(), &card).unwrap().0;
                        app.perform(node, &nd::test::SemanticAction::Click).unwrap();
                    })
                });
                settle(&mut cx);
                cx.update(|cx| {
                    host.update(cx, |app| {
                        assert_eq!(window.root().read(app).page, Page::App(last.id.clone()));
                        assert!(app.dispatch_action(window.id(), &Back));
                    })
                });
                settle(&mut cx);
                cx.update(|cx| {
                    host.update(cx, |app| {
                        let after = app.bounds_of(window.id(), "page-origin").unwrap().origin.y;
                        assert!((before - after).abs() < 2., "scroll changed from {before} to {after}");
                    })
                });
            }
            let capture = cx.capture_screenshot(handle).unwrap();
            let size = if narrow { "-narrow" } else { "" };
            capture.save(out.join(format!("{name}{size}-{suffix}.png"))).unwrap();
            if name == "built" && suffix == "dark" {
                let previous = cx.update(|cx| {
                    host.update(cx, |app| {
                        window.root().update(app, |view, cx| {
                            let previous = view.question().unwrap().0;
                            view.answer_to(previous, true);
                            next_review(view, &events, cx);
                            previous
                        })
                    })
                });
                settle(&mut cx);
                cx.advance_clock(Duration::from_millis(500));
                settle(&mut cx);
                // Even once the new button works, an old reply is still stale.
                cx.update(|cx| {
                    host.update(cx, |app| {
                        window.root().update(app, |view, _| {
                            let current = view.question().unwrap().0;
                            assert_ne!(previous, current);
                            view.answer_to(previous, true);
                            assert_eq!(view.question().unwrap().0, current);
                        });
                    })
                });
                let id = window.id();
                let bounds = |cx: &mut HeadlessAppContext| {
                    cx.update(|cx| {
                        host.update(cx, |app| {
                            let port = app.bounds_of(id, "built-files").unwrap();
                            let page = app.bounds_of(id, "page-origin").unwrap();
                            let install = app.bounds_of(id, "approve").unwrap();
                            assert!(install.origin.y >= port.origin.y + port.size.height - 1.);
                            assert!(install.origin.y + install.size.height <= 760.);
                            (port.origin.y - page.origin.y, page.size.height - port.size.height)
                        })
                    })
                };
                let key = |cx: &mut HeadlessAppContext, key| {
                    cx.update(|cx| {
                        host.update(cx, |app| {
                            app.dispatch_keystroke(id, &gpui::Keystroke::parse(key).unwrap());
                        })
                    });
                    settle(cx);
                };
                let (top, extent) = bounds(&mut cx);
                assert!(top.abs() < 2. && extent > 760.);
                key(&mut cx, "shift-tab");
                key(&mut cx, "pagedown");
                let offset = bounds(&mut cx).0;
                assert!(offset > 100. && offset < extent);
                key(&mut cx, "end");
                assert!((bounds(&mut cx).0 - extent).abs() < 2.);
                key(&mut cx, "home");
                assert!(bounds(&mut cx).0.abs() < 2.);
                key(&mut cx, "shift-tab");
                cx.update(|cx| {
                    host.update(cx, |app| {
                        assert_eq!(app.focused(id), Some(app.node_with_id(id, "approve").unwrap().0));
                    })
                });
            }
        }
    };
    let details = |view: &mut View, cx: &mut Context<View>| view.show(Page::App(id.clone()), cx);
    print("explore", &|_, _| {});
    print("back", &|_, _| {});
    print("app", &details);
    print("formal-install", &|v, cx| {
        v.store = spec.clone();
        details(v, cx);
    });
    print("aur", &|v, cx| {
        v.show(Page::App(AppId("com.spotify.Client".into())), cx);
        v.source = v.current().map(|app| app.offers[1].id.clone());
    });
    print("search", &|v, cx| {
        v.show(Page::Search, cx);
        v.query = "graphics".into();
        v.results =
            v.catalog.apps().iter().filter(|e| e.categories.contains(&"Graphics".to_owned())).cloned().collect();
    });
    print("installed", &|v, cx| v.show(Page::Installed, cx));
    print("updates", &|v, cx| v.show(Page::Updates, cx));
    print("settings", &|v, cx| v.show(Page::Settings, cx));
    print("destination", &|v, cx| {
        v.show(Page::Settings, cx);
        v.settings.available = true;
        v.settings.draft.spec_file = Some("hosts/laptop/apps.star".into());
        v.settings.draft.spec_list = dwerg_store::StoreList::User;
        v.settings.exists = Some(true);
    });
    print("create-file", &|v, cx| {
        v.store = spec.clone();
        v.show(Page::Settings, cx);
        v.settings.draft.spec_file = Some("hosts/desktop/apps.star".into());
        v.hear(News::File(v.page_request, "hosts/desktop/apps.star".into(), Ok(false)), cx);
    });
    print("formal-updates", &|v, cx| {
        let (backend, engine) = support::recorded(catalog.clone());
        *engine.outside_spec.lock().unwrap() = Some("org.gnome.Boxes".into());
        v.catalog = async_io::block_on(backend.load());
        v.store = backend;
        v.show(Page::Updates, cx);
    });
    for (name, error) in [("stale", Error::Stale), ("offline-install", Error::Offline("No network".into()))] {
        print(name, &|v, cx| {
            let (backend, engine) = support::recorded(catalog.clone());
            *engine.install_error.lock().unwrap() = Some(error.clone());
            backend.prefer(spec.preferences());
            v.catalog = async_io::block_on(backend.load());
            v.store = backend;
            details(v, cx);
        });
    }
    print("offline-removal", &|v, cx| {
        let (backend, engine) = support::recorded(catalog.clone());
        *engine.install_error.lock().unwrap() = Some(Error::Offline("No network".into()));
        v.catalog = async_io::block_on(backend.load());
        v.store = backend;
        let boxes = v.catalog.get(&AppId("org.gnome.Boxes".into())).unwrap();
        let change = Change::Remove(boxes.name.clone(), boxes.installed().unwrap().clone());
        let (send, events) = async_channel::unbounded();
        v.send = send;
        v.show(Page::Installed, cx);
        v.begin(change, cx);
        while v.running.is_some() {
            v.hear(events.recv_blocking().unwrap(), cx);
        }
        assert!(v.notice.as_ref().unwrap().details.contains("couldn’t push"));
    });
    print("refused", &|v, cx| {
        v.store = spec.clone();
        v.catalog = spec.catalog();
        details(v, cx);
        v.source = v.current().map(|app| app.offers[1].id.clone());
    });
    print("partial", &|v, cx| {
        let (backend, engine) = support::recorded(catalog.clone());
        *engine.interrupt_update.lock().unwrap() = Some(Error::Offline("lost connection".into()));
        v.catalog = async_io::block_on(backend.load());
        v.store = backend;
        v.show(Page::Updates, cx);
    });
    print("declared", &|v, cx| {
        v.store = spec.clone();
        let id = AppId("org.mozilla.firefox".into());
        v.show(Page::App(id.clone()), cx);
        let app = catalog.get(&id).unwrap();
        let (send, events) = async_channel::unbounded();
        v.send = send;
        v.request_removal(app.name.clone(), app.installed().unwrap().clone(), cx);
        v.hear(events.recv_blocking().unwrap(), cx);
        assert!(v.notice.as_ref().unwrap().details.contains("desktop.star"));
    });
    print("packages", &|v, cx| {
        v.show(Page::Installed, cx);
        v.packages = true;
    });
    for name in ["partial-offline", "focused-retry"] {
        print(name, &|v, _| {
            v.failed.push(("Flathub".into(), Error::Offline("Offline".into())));
        });
    }
    if !narrow {
        print("direct", &|v, cx| {
            v.store = spec.clone();
            v.show(Page::Settings, cx);
            v.settings.draft.engine = dwerg_store::StoreEngine::Direct;
        });
        print("invalid-file", &|v, cx| {
            v.store = spec.clone();
            v.show(Page::Settings, cx);
            v.settings.draft.spec_file = Some("../apps.star".into());
        });
        print("checking", &|v, cx| {
            v.show(Page::Updates, cx);
            v.loading = true;
        });
        print("searching", &|v, cx| {
            v.show(Page::Search, cx);
            v.query = "paper plane".into();
            v.searching = true;
        });
        print("unavailable", &|v, cx| v.show(Page::App(AppId("removed".into())), cx));
        print("category", &|v, cx| v.show(Page::Category("Graphics".into()), cx));
        print("no-results", &|v, cx| {
            v.show(Page::Search, cx);
            v.query = "paper plane".into();
        });
        for name in ["empty", "offline", "loading", "error", "up-to-date", "none-installed"] {
            print(name, &|v, cx| {
                let mut empty = Catalog::default();
                match name {
                    "offline" => empty.failed.push(("Flathub".into(), Error::Offline("Offline".into()))),
                    "error" => empty.failed.push(("AUR".into(), Error::Busy)),
                    "loading" => v.loading = true,
                    "up-to-date" => v.show(Page::Updates, cx),
                    "none-installed" => v.show(Page::Installed, cx),
                    _ => {}
                }
                v.catalog = Arc::new(empty);
            });
        }
    }
    for (name, phase, done) in [("progress", Phase::Downloading, Some(0.58)), ("authorizing", Phase::Authorizing, None)]
    {
        print(name, &|v, cx| {
            details(v, cx);
            v.begin(Change::Install(app.name.clone(), app.offers[0].clone()), cx);
            v.transaction(Event::Progress(Progress {
                phase,
                offer: None,
                done,
                item: None,
                can_cancel: done.is_some(),
            }));
        });
    }
    let review = |v: &mut View, cx: &mut Context<View>, questions| {
        let (backend, engine) = support::recorded(catalog.clone());
        *engine.questions.lock().unwrap() = questions;
        v.catalog = async_io::block_on(backend.load());
        v.store = backend;
        let spotify = catalog.get(&AppId("com.spotify.Client".into())).unwrap();
        v.begin(Change::Install(spotify.name.clone(), spotify.offers[1].clone()), cx);
    };
    print("missing-recipe", &|v, cx| {
        review(
            v,
            cx,
            vec![Question::Build(vec![BuildScript {
                not_text: vec![],
                unreadable: vec!["PKGBUILD".into()],
                package: "spotify".into(),
                files: vec![],
            }])],
        );
    });
    print("review", &|v, cx| {
        v.show(Page::App(AppId("com.spotify.Client".into())), cx);
        v.source = v.current().map(|app| app.offers[1].id.clone());
    });
    print("review-inactive", &|v, cx| review(v, cx, vec![support::recipe("spotify")]));
    print("built-inactive", &|v, cx| review(v, cx, vec![Question::Built(vec![support::built()])]));
    print("non-text", &|v, cx| review(v, cx, vec![support::with_binary()]));
    print("built", &|v, cx| {
        let mut package = support::built();
        package.items = (0..40)
            .map(|i| {
                let mut item = package.items[1].clone();
                item.path = format!("/usr/bin/snapshot-{i}");
                item
            })
            .collect();
        review(v, cx, vec![Question::Built(vec![support::built()]), Question::Built(vec![package])]);
    });
    print("undo", &|v, cx| {
        v.store = spec.clone();
        details(v, cx);
    });
    print("transaction-error", &|v, cx| {
        v.store = dwerg_store::fake::store(dwerg_store::fake::Behaviour { step: Duration::ZERO, fails: true });
        async_io::block_on(v.store.load());
        details(v, cx);
    });
    print("remove", &|v, cx| v.show(Page::App(AppId("org.mozilla.firefox".into())), cx));
    if selected("remove") {
        assert!(host.backend().showing_dialog(window.id()).is_some());
    }
}

#[test]
fn pictures() {
    // llvmpipe rounds differently at different vector widths. Cargo can run other
    // tests on sibling threads, so set the environment only on the rendering process.
    if std::env::var("LP_NATIVE_VECTOR_WIDTH").as_deref() != Ok("128") {
        let data = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "film::pictures", "--nocapture"])
            .env("LP_NATIVE_VECTOR_WIDTH", "128")
            .env("ND_APP_DATA_DIR", data.path())
            .status()
            .unwrap();
        assert!(status.success(), "store picture process exited with {status}");
        return;
    }
    let folder = std::env::var_os("STORE_SHOTS")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("../../artifacts/store-shots"));
    let photos = tempfile::tempdir().unwrap();
    // At 2x the largest screenshot is 1024 by 640. Enlarging the thumbnail
    // samples outside its GPU atlas tile, whose neighbours depend on load order.
    let fixtures = tempfile::tempdir().unwrap();
    let preview = fixtures.path().join("caldera-light.png");
    ::image::open("../../packaging/backgrounds/caldera-light.webp")
        .unwrap()
        .thumbnail_exact(1024, 640)
        .save(&preview)
        .unwrap();
    let pictures = Pictures::serve();
    render(photos.path(), false, &pictures, &preview);
    render(photos.path(), true, &pictures, &preview);

    let files = std::fs::read_dir(photos.path()).unwrap().map(|f| f.unwrap().path()).collect::<Vec<_>>();
    let selected = std::env::var("STORE_SHOTS_ONLY").ok();
    let required = if let Some(names) = selected.as_deref() {
        names.split(',').collect::<Vec<_>>()
    } else {
        assert!(files.len() >= 154, "only {} pictures", files.len());
        vec![
            "updates",
            "partial-offline",
            "focused-retry",
            "stale",
            "offline-install",
            "offline-removal",
            "refused",
            "partial",
            "review",
            "built",
            "built-inactive",
            "review-inactive",
            "non-text",
            "progress",
            "remove",
            "undo",
            "transaction-error",
            "back",
            "create-file",
            "declared",
            "formal-updates",
        ]
    };
    for name in required {
        for scheme in ["light", "dark"] {
            for width in ["", "-narrow"] {
                let file = photos.path().join(format!("{name}{width}-{scheme}.png"));
                assert!(file.is_file(), "missing {}", file.display());
            }
        }
    }
    let bless = std::env::var_os("DWERG_BLESS").is_some_and(|value| value == "1");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let base = if bless { "artifacts/blessed" } else { "tests/golden" };
    let expected = root.join(base).join("store").join(std::env::consts::ARCH);
    if bless {
        std::fs::create_dir_all(&expected).unwrap();
    }
    std::fs::create_dir_all(&folder).unwrap();
    let mut different = Vec::new();
    for file in files {
        let filename = file.file_name().unwrap().to_str().unwrap();
        assert!(photos.path().join(filename.replace("-light.png", "-dark.png")).exists());
        assert!(std::fs::copy(&file, folder.join(filename)).unwrap() > 0);
        let golden = expected.join(filename);
        if bless {
            std::fs::copy(&file, &golden).unwrap();
            continue;
        }
        let actual = ::image::open(&file).unwrap().into_rgba8();
        if !::image::open(&golden).is_ok_and(|image| image.into_rgba8() == actual) {
            different.push(filename.to_owned());
        }
    }
    for scheme in ["light", "dark"] {
        for width in ["", "-narrow"] {
            let plain = photos.path().join(format!("partial-offline{width}-{scheme}.png"));
            let focused = photos.path().join(format!("focused-retry{width}-{scheme}.png"));
            if plain.exists() && focused.exists() {
                let plain = ::image::open(plain).unwrap().into_rgba8();
                let focused = ::image::open(focused).unwrap().into_rgba8();
                let changed = plain
                    .pixels()
                    .zip(focused.pixels())
                    .take((plain.width() * plain.height() / 4) as usize)
                    .filter(|(a, b)| a != b)
                    .count();
                assert!(changed > 100, "no visible focus on Try again{width}-{scheme}");
            }
        }
    }
    assert!(different.is_empty(), "Store pictures differ in {}: {different:?}", folder.display());
}
