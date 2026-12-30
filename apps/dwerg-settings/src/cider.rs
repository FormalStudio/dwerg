//! The key for a Cider that is too old to ask the user whether the desktop may talk to it.

use dwerg_services::{bus, media};
use nd::prelude::*;
use zeroize::Zeroizing;

use crate::{Model, prefs};

/// What a start of the app asks for to get here.
pub const TOKEN: &str = "cider";

const FIELD: &str = "cider-token";

/// What has become of a key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kept {
    /// It is on its way to the keyring.
    Saving,
    Saved,
    Refused,
}

/// Whether Cider is installed.
pub fn is_installed(model: &Model) -> bool {
    let names = |app: &crate::Program| media::is_cider([&*app.id, &*app.name]);
    model.programs().unwrap_or_default().iter().any(names)
}

/// Puts a key in the keyring, which asks for its password if it is locked.
pub async fn keep(key: Zeroizing<String>) -> bool {
    let kept = async { media::keep_cider_key(&bus::session().await?, &key).await };
    kept.await.inspect_err(|error| tracing::warn!("the keyring does not take Cider's key: {error}")).is_ok()
}

/// Where the key is typed.
pub fn group(
    typed: &Entity<TextFieldState>,
    kept: Option<Kept>,
    is_marked: bool,
    save: impl Fn(&mut Window, &mut App) + Clone + 'static,
    cx: &App,
) -> prefs::Group {
    let is_ready = kept != Some(Kept::Saving) && !typed.read(cx).text().trim().is_empty();
    let submit = save.clone();
    let field = secure_field(FIELD).bind(typed).placeholder("App Token").label("App Token for Cider").on_submit(
        move |_: &TextSubmitted, window, cx| {
            if is_ready {
                submit(window, cx);
            }
        },
    );
    let button = button("save-cider-token", "Save")
        .variant(ButtonVariant::Accent)
        .tab_stop(is_ready)
        .disabled(!is_ready)
        .on_click(move |_: &ClickEvent, window, cx| save(window, cx));
    let line = h_flex().w_full().gap(px(8.)).items_center().mt(px(4.));
    let line = line.child(div().flex_1().min_w_0().child(field)).child(button);
    let said = match kept {
        Some(Kept::Saved) => Some("The token is saved.".to_owned()),
        Some(Kept::Refused) => Some("The token couldn’t be saved. Try again.".to_owned()),
        Some(Kept::Saving) => Some("Saving…".to_owned()),
        None => None,
    };
    let how = "For versions before Cider 4. Make a token in Cider under Settings, Connectivity, Manage External \
               Application Access.";
    let row = prefs::row(format!("{TOKEN}-row"), "App Token").help([how.to_owned()].into_iter().chain(said));
    prefs::group(Some("Cider".into())).rows([row.marked(is_marked).below(line.into_any_element()).build(cx)])
}
