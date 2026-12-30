use std::collections::BTreeSet;

use dwerg_store::{App as Entry, Kind};
use nd::prelude::*;

use crate::{Page, View, layout::*};

pub(crate) const BATCH: usize = 24;

// AppStream also includes toolkit, desktop and plugin tags in this field.
const MAIN_CATEGORIES: &[&str] = &[
    "AudioVideo",
    "Audio",
    "Video",
    "Development",
    "Education",
    "Game",
    "Graphics",
    "Network",
    "Office",
    "Science",
    "Settings",
    "System",
    "Utility",
];

fn category_name(category: &str) -> &str {
    match category {
        "AudioVideo" => "Sound & Video",
        "Game" => "Games",
        "Network" => "Internet",
        "Utility" => "Utilities",
        "AudioVideoEditing" => "Audio & Video Editing",
        "TextEditor" => "Text Editors",
        other => other,
    }
}

impl View {
    fn open_app(&self, app: &Entry, featured: bool, cx: &Context<Self>) -> Button {
        let id = app.id.clone();
        let open = if featured {
            button("feature", "View app")
        } else {
            icon_button(format!("app-{id}"), Icon::ChevronRight).tooltip(format!("View {}", app.name))
        };
        open.focusable().on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.show(Page::App(id.clone()), cx);
        }))
    }

    fn featured(&self, app: &Entry, layout: Layout, cx: &Context<Self>) -> Div {
        let narrow = layout.narrow;
        let padding = if narrow { 16. } else { 24. };
        let available = layout.width - 2. * padding;
        let width = if narrow { available } else { (available - 24.) / 2. };
        let info = v_flex()
            .gap(px(18.))
            .justify_center()
            .items_start()
            .child(identity(app, true, cx).w_full())
            .child(self.open_app(app, true, cx));
        let preview =
            app.screenshots.first().and_then(|s| picture(s, &app.name, width, if narrow { 168. } else { 216. }));
        let line =
            if narrow { v_flex().child(info.w_full()) } else { h_flex().items_center().child(info.flex_1().min_w_0()) };
        let line = line.gap(px(24.)).children(preview.map(|shot| {
            let frame = if narrow { div().w_full() } else { div().flex_1().min_w_0() };
            frame.flex().justify_center().child(shot)
        }));
        section("Featured").child(surface_box(cx).p(px(padding)).child(line))
    }

    pub(crate) fn explore(&self, apps: &[&Entry], layout: Layout, cx: &Context<Self>) -> AnyElement {
        let desktop = apps.iter().copied().filter(|a| a.kind == Kind::Desktop).collect::<Vec<_>>();
        let mut page = v_flex().gap(px(24.)).w_full();
        let lead = desktop.iter().find(|app| !app.screenshots.is_empty()).or_else(|| desktop.first()).copied();
        if let Some(app) = lead {
            page = page.child(self.featured(app, layout, cx));
        }
        let categories: BTreeSet<_> =
            desktop.iter().flat_map(|app| &app.categories).filter(|c| MAIN_CATEGORIES.contains(&c.as_str())).collect();
        if !categories.is_empty() {
            let mut buttons = h_flex().flex_wrap().gap(px(10.)).w_full();
            for category in categories {
                let key = category.clone();
                buttons = buttons.child(
                    button(format!("category-{category}"), category_name(category).to_owned()).focusable().on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| this.show(Page::Category(key.clone()), cx)),
                    ),
                );
            }
            page = page.child(section("Categories").child(buttons));
        }
        let rest = desktop.into_iter().filter(|app| lead.is_none_or(|first| first.id != app.id)).collect::<Vec<_>>();
        if !rest.is_empty() {
            page = page.child(section("More apps").child(self.rows(&rest, layout.narrow, cx)));
        } else if lead.is_none() {
            return self.empty("No apps to explore", "Check your sources or search for a package.", cx);
        }
        page.into_any_element()
    }

    pub(crate) fn rows(&self, entries: &[&Entry], narrow: bool, cx: &Context<Self>) -> Div {
        let mut rows = v_flex().w_full().gap(px(12.));
        let count = self.batches * BATCH;
        for pair in entries[..entries.len().min(count)].chunks(if narrow { 1 } else { 2 }) {
            let mut line = h_flex().w_full().gap(px(12.));
            for app in pair {
                let id = app.id.clone();
                let mut info = v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(5.))
                    .child(identity(app, false, cx))
                    .on_tap(cx.listener(move |this, _: &TapEvent, _, cx| this.show(Page::App(id.clone()), cx)));
                if let Some(offer) = app.installed() {
                    let version = offer.installed.as_ref().and_then(|i| i.version.as_deref()).unwrap_or("Installed");
                    info =
                        info.child(div().pl(px(58.)).child(note(format!("{}  ·  {version}", offer.source_name), cx)));
                }
                line = line.child(
                    surface_box(cx)
                        .flex_1()
                        .min_w_0()
                        .p(px(14.))
                        .justify_center()
                        .hover({
                            let hover = cx.theme().surface.raised.blend(cx.theme().text.primary.opacity(0.055));
                            move |style| style.bg(hover)
                        })
                        .child(h_flex().gap(px(8.)).items_center().child(info).child(self.open_app(app, false, cx))),
                );
            }
            if !narrow && pair.len() == 1 {
                line = line.child(div().flex_1().px(px(14.)));
            }
            rows = rows.child(line);
        }
        rows.when(entries.len() > count, |d| d.child(self.more(cx)))
    }

    pub(crate) fn more(&self, cx: &Context<Self>) -> Button {
        button("more", "Show more").focusable().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
            this.batches += 1;
            cx.notify();
        }))
    }

    pub(crate) fn filtered(&self, entries: &[&Entry], narrow: bool, cx: &Context<Self>) -> AnyElement {
        let (heading, matches) = match &self.page {
            Page::Category(category) => (
                category_name(category).to_owned(),
                entries
                    .iter()
                    .copied()
                    .filter(|a| a.kind == Kind::Desktop && a.categories.contains(category))
                    .collect::<Vec<_>>(),
            ),
            Page::Installed => {
                let filter = segmented("installed-filter", ["Apps", "Other packages"])
                    .focusable()
                    .label("Installed software")
                    .selected(usize::from(self.packages))
                    .on_change(cx.listener(|this, e: &SelectChanged, _, cx| {
                        this.packages = e.index == 1;
                        this.batches = 1;
                        cx.notify();
                    }));
                let matches = entries
                    .iter()
                    .copied()
                    .filter(|a| a.installed().is_some() && (a.kind != Kind::Desktop) == self.packages)
                    .collect::<Vec<_>>();
                let group = section("Installed").child(h_flex().child(filter));
                return if matches.is_empty() {
                    group
                        .child(
                            status_page(if self.packages { "No other packages" } else { "No apps installed" })
                                .icon(Icon::Search),
                        )
                        .into_any_element()
                } else {
                    group.child(self.rows(&matches, narrow, cx)).into_any_element()
                };
            }
            _ => ("Search results".into(), entries.to_vec()),
        };
        if !matches.is_empty() {
            return section(heading).child(self.rows(&matches, narrow, cx)).into_any_element();
        }
        let (message, action) = if self.page == Page::Search {
            (format!("No results for “{}”", self.query), "Clear search")
        } else {
            ("No apps here yet".into(), "Explore")
        };
        status_page(message)
            .icon(Icon::Search)
            .child(button("clear", action).focusable().on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.query.clear();
                this.show(Page::Explore, cx);
            })))
            .into_any_element()
    }
}
