use dwerg_store::{App as Entry, Block, Icon as Artwork, Screenshot};
use nd::{native::Role, prelude::*};

#[derive(Clone, Copy)]
pub(crate) struct Layout {
    pub narrow: bool,
    pub width: f32,
    margin: f32,
}

impl Layout {
    pub fn new(viewport: f32) -> Self {
        let narrow = viewport < 660.;
        let margin = if narrow { 16. } else { 32. };
        Self { narrow, width: (viewport - margin * 2.).clamp(0., 896.), margin }
    }
}

pub(crate) fn page(scroll: Div, layout: Layout, content: impl IntoElement, restore: Option<f32>, cx: &App) -> Div {
    let surface = cx.theme().surface.base;
    let edge = |top: bool| {
        let shade = gpui::linear_gradient(
            if top { 180. } else { 0. },
            gpui::linear_color_stop(surface, 0.),
            gpui::linear_color_stop(surface.opacity(0.), 1.),
        );
        let band = div().absolute().left_0().right_0().h(px(16.)).bg(shade);
        if top { band.top_0() } else { band.bottom_0() }
    };
    // Revealing the last visible pixel from the top restores the old scroll position.
    let inside = v_flex()
        .id("page-origin")
        .relative()
        .children(
            restore.map(|position| div().id("scroll-position").absolute().top(px(position)).left_0().size(px(1.))),
        )
        .w_full()
        .flex_none()
        .px(px(layout.margin))
        .py(px(28.))
        .child(v_flex().w(px(layout.width)).mx_auto().child(content));
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .child(scroll.size_full().overflow_y_scroll().child(inside))
        .child(edge(true))
        .child(edge(false))
}

pub(crate) fn surface_box(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .w_full()
        .flex_none()
        .rounded(px(14.))
        .bg(theme.surface.raised)
        .shadow(nd_adwaita::shadow::boxed(theme.widget.shadow))
}

pub(crate) fn section(name: impl Into<SharedString>) -> Div {
    let name = name.into();
    v_flex()
        .w_full()
        .flex_none()
        .gap(px(12.))
        .role(Role::Group, name.clone())
        .child(text(name).font_weight(FontWeight::BOLD).text_size(px(18.)))
}

fn icon_file(path: &std::path::Path, side: u32) -> ImageSource {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jxl")) {
        return ImageSource::path(path);
    }
    let file = path.to_owned();
    ImageSource::drawn(format!("icon:{}:{side}", file.display()), (side, side), move |w, h| {
        let input = std::fs::File::open(&file).map_err(|e| e.to_string())?;
        let icon = dwerg_theme::wallpaper::decode(input, 16 << 20).map_err(|e| e.to_string())?;
        Ok(icon.resize_exact(w, h, image::imageops::FilterType::Triangle).into_rgba8().into_raw())
    })
}

#[test]
#[allow(clippy::unwrap_used, clippy::panic, reason = "a missing fixture fails this test")]
fn jpeg_xl_is_decoded_at_display_scale() {
    let path = std::path::Path::new("../../crates/dwerg-theme/src/red-blue.jxl");
    let ImageSource::Drawn(icon) = icon_file(path, 44) else { panic!("no JPEG XL decoder") };
    let rgba = (icon.draw)(88, 88).unwrap();
    assert_eq!(rgba.len(), 88 * 88 * 4);
    assert_ne!(rgba[..4], rgba[rgba.len() - 4..]);
}

pub(crate) fn note(line: impl Into<SharedString>, cx: &App) -> AnyElement {
    text(line).text_size(px(13.)).text_color(cx.theme().text.secondary).into_any_element()
}

pub(crate) fn identity(app: &Entry, large: bool, cx: &App) -> Div {
    let side = if large { 72 } else { 44 };
    let art = match &app.icon {
        Some(Artwork::File(path)) => Some(icon_file(path, side)),
        Some(Artwork::Web(url)) => Some(ImageSource::url(url.clone())),
        Some(Artwork::Named(name)) => nd_icons::app_icon(name, side, 1).map(|p| icon_file(&p, side)),
        None => None,
    };
    let side = side as f32;
    let fallback = match app.categories.first().map(String::as_str) {
        Some("Network") => Icon::Globe,
        Some("AudioVideo" | "Audio" | "Music") => Icon::from_name("music").unwrap_or(Icon::Image),
        Some("Graphics") => Icon::Image,
        _ => Icon::symbolic("package-x-generic-symbolic", Icon::Image),
    };
    let art = match art {
        Some(source) => image(source).still().contain().size(px(side)).flex_none().into_any_element(),
        None => h_flex()
            .size(px(side))
            .flex_none()
            .items_center()
            .justify_center()
            .child(icon(fallback, side * 0.8).text_color(cx.theme().accent))
            .into_any_element(),
    };
    let title = text(app.name.clone()).font_weight(FontWeight::BOLD).text_size(px(if large { 26. } else { 15. }));
    let words = v_flex()
        .min_w_0()
        .flex_1()
        .gap(px(4.))
        .child(title)
        .when(!app.summary.is_empty(), |d| d.child(note(app.summary.clone(), cx)));
    h_flex().items_center().gap(px(14.)).child(art).child(words)
}

/// The picture to show at a width, and how large it is itself. It is only ever fetched: the kit takes a plain string for a file
/// of the user where it is no address.
fn source_of(shot: &Screenshot, width: f32) -> Option<(ImageSource, u32, u32)> {
    let picture = shot.at_least((width * 2.) as u32)?;
    Some((ImageSource::url(picture.url.clone()), picture.width, picture.height))
}

#[test]
fn a_picture_of_a_catalog_is_never_read_as_a_file() {
    for url in ["/dev/zero", "file:///etc/hostname", "data:image/png;base64,iVBORw0KGgo=", "https://example.org/1.png"]
    {
        let images = vec![dwerg_store::Image { url: url.into(), width: 0, height: 0 }];
        let source = source_of(&Screenshot { caption: None, images }, 100.).map(|it| it.0);
        assert_eq!(source, Some(ImageSource::Url(url.into())));
    }
}

pub(crate) fn picture(shot: &Screenshot, name: &str, width: f32, height: f32) -> Option<AnyElement> {
    let (source, own_width, own_height) = source_of(shot, width)?;
    let alt = shot.caption.clone().unwrap_or_else(|| format!("{name} screenshot"));
    // Both sides must be definite or GPUI uses the picture's natural aspect for the placeholder.
    let (w, h) = if own_width > 0 && own_height > 0 {
        let aspect = own_width as f32 / own_height as f32;
        (width.min(height * aspect), height.min(width / aspect))
    } else {
        (width, height)
    };
    Some(image(source).alt(alt).still().contain().w(px(w)).h(px(h)).flex_none().rounded(px(10.)).into_any_element())
}

pub(crate) fn paragraphs(blocks: &[Block]) -> Div {
    let mut list = v_flex().gap(px(8.)).w_full().max_w(px(620.));
    for block in blocks {
        match block {
            Block::Paragraph(line) => list = list.child(label(line.clone()).wraps().selectable()),
            Block::List { ordered, items } => {
                for (i, line) in items.iter().enumerate() {
                    let mark = if *ordered { format!("{}.", i + 1) } else { "•".into() };
                    list = list.child(label(format!("{mark}  {line}")).wraps().selectable());
                }
            }
        }
    }
    list
}
