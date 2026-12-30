//! The keyboard of the whole system, which the console, the login screen and a new user have, by
//! `org.freedesktop.locale1`, and the layouts there are, by XKB's own list. The types are those of `dwerg-settings`.

use dwerg_settings::keys::{KeyboardLayout, SystemKeyboard};
use roxmltree::{Document, Node, ParsingOptions};
use xkbcommon::xkb;
use zbus::{Connection, fdo::PropertiesChangedStream};

use crate::{Error, Service};

/// A layout or one of its variants, as XKB lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Its names for XKB.
    pub layout: KeyboardLayout,
    /// What people call it, like `Spanish (Latin American)`.
    pub label: String,
}

/// The layouts and variants of this machine, by their labels. It reads a file of a megabyte, so ask once and off the
/// thread that draws. Empty where XKB has no list.
pub fn layouts() -> Vec<Layout> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let files = context.include_paths().map(|folder| folder.join("rules/evdev.xml"));
    let list = files.filter_map(|file| std::fs::read_to_string(file).ok()).find_map(|text| read(&text));
    list.unwrap_or_else(|| {
        tracing::warn!("XKB has no list of its layouts");
        Vec::new()
    })
}

fn children<'a, 'i>(node: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |child| child.has_tag_name(name))
}

/// The name and the label.
fn named(node: Node<'_, '_>) -> Option<(String, String)> {
    let item = children(node, "configItem").next()?;
    let text = |name| Some(children(item, name).next()?.text()?.trim().to_owned());
    Some((text("name")?, text("description")?))
}

fn read(text: &str) -> Option<Vec<Layout>> {
    let options = ParsingOptions { allow_dtd: true, ..ParsingOptions::default() };
    let file = Document::parse_with_options(text, options).ok()?;
    let mut all = Vec::new();
    for node in children(file.root_element(), "layoutList").flat_map(|list| children(list, "layout")) {
        // The one that somebody writes in a file of their own is `custom`, and is in the list also where there is none.
        let Some((layout, label)) = named(node).filter(|(name, _)| name != "custom") else { continue };
        let variants = children(node, "variantList").flat_map(|list| children(list, "variant")).filter_map(named);
        all.extend(variants.map(|(variant, label)| {
            let layout = KeyboardLayout { layout: layout.clone(), variant };
            Layout { layout, label }
        }));
        all.push(Layout { layout: KeyboardLayout { layout, variant: String::new() }, label });
    }
    all.sort_by(|one, other| one.label.cmp(&other.label));
    Some(all)
}

/// The service that sets the keyboard of the system.
#[derive(Clone, Debug)]
pub struct KeyboardService(Service);

impl KeyboardService {
    /// That of a bus, which is the system's.
    pub fn new(bus: &Connection) -> Self {
        Self(Service { bus: bus.clone(), name: "org.freedesktop.locale1", path: "/org/freedesktop/locale1" })
    }

    /// How it is now. No layouts where nobody has set any.
    pub async fn read(&self) -> Result<SystemKeyboard, Error> {
        let values = self.0.read().await?;
        let (layouts, variants, options) =
            (values.text("X11Layout"), values.text("X11Variant"), values.text("X11Options"));
        let layouts = layouts.split(',').filter(|layout| !layout.is_empty()).map(ToOwned::to_owned);
        let variants = variants.split(',').map(ToOwned::to_owned).chain(std::iter::repeat(String::new()));
        Ok(SystemKeyboard {
            layouts: layouts.zip(variants).collect(),
            options: Some(options).filter(|o| !o.is_empty()),
        })
    }

    /// Something for each time that the keyboard or the language of the system changes.
    pub async fn changes(&self) -> Result<PropertiesChangedStream, Error> {
        self.0.changes().await
    }

    /// Sets the layouts, the first one in use at the start. The console gets the keymap that is closest to them, and the
    /// options and the model stay as they are.
    pub async fn set(&self, layouts: &[KeyboardLayout]) -> Result<(), Error> {
        if layouts.is_empty() || layouts.len() > KeyboardLayout::MOST {
            return Err(Error::Invalid(format!("{} layouts", layouts.len())));
        }
        let now = self.0.read().await?;
        let joined = |part: fn(&KeyboardLayout) -> &str| layouts.iter().map(part).collect::<Vec<_>>().join(",");
        let has_variants = layouts.iter().any(|one| !one.variant.is_empty());
        let variants = if has_variants { joined(|one| &one.variant) } else { String::new() };
        let is_for_console = true;
        let (model, options) = (now.text("X11Model"), now.text("X11Options"));
        let body = (joined(|one| &one.layout), model, variants, options, is_for_console, true);
        self.0.call("SetX11Keyboard", &body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_of_xkb_has_the_names() {
        let text = r#"<?xml version="1.0"?><!DOCTYPE xkbConfigRegistry SYSTEM "xkb.dtd">
<xkbConfigRegistry version="1.1"><layoutList><layout><configItem><name>us</name><description>English (US)</description>
</configItem><variantList><variant><configItem><name>chr</name><description>Cherokee</description></configItem></variant>
</variantList></layout><layout><configItem><name>custom</name><description>A user-defined custom Layout</description>
</configItem></layout></layoutList></xkbConfigRegistry>"#;
        let layout = |layout: &str, variant: &str, label: &str| Layout {
            layout: KeyboardLayout { layout: layout.into(), variant: variant.into() },
            label: label.into(),
        };
        assert_eq!(read(text).unwrap(), [layout("us", "chr", "Cherokee"), layout("us", "", "English (US)")]);
        assert_eq!(read("<a"), None);
    }

    #[test]
    fn every_layout_of_this_machine_can_be_a_setting() {
        let all = layouts();
        assert!(all.len() > 100, "{}", all.len());
        for one in all {
            let text = String::from(one.layout.clone());
            assert_eq!(KeyboardLayout::try_from(text), Ok(one.layout));
        }
    }
}
