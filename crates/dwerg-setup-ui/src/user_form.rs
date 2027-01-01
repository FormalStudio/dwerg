//! Account entry for setup and Settings. The host owns the visit, authorization and save.

use std::{
    hash::{DefaultHasher, Hasher},
    path::PathBuf,
    rc::Rc,
};

use dwerg_setup::{
    Account, AccountKind, Avatar as Picture, NewAccount, NewPassword, Secret, Strength, is_login, login_of, strength,
};
use nd::prelude::*;

pub const FULL_NAME: &str = "user-full-name";
pub const OLD: &str = "user-current-password";
pub const PASSWORD: &str = "user-password";
const LOGIN: &str = "user-login";
const CONFIRM: &str = "user-confirm";

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Add,
    Profile,
    ChangePassword,
    ResetPassword,
}

pub enum Input {
    Add(NewAccount, Option<Picture>),
    Profile { name: String, picture: PictureChange },
    ChangePassword { old: Secret, new: Secret },
    ResetPassword(Secret),
}

#[derive(Clone, Default)]
pub enum PictureChange {
    #[default]
    Keep,
    Initials,
    Set(Picture),
}

/// Shared strings and the field's undo history cannot be wiped through TextFieldState.
pub struct PasswordEntered;

pub struct UserForm {
    dialog: Option<Rc<crate::chooser::Dialog>>,
    dialog_failed: bool,
    mode: Mode,
    taken: Vec<Account>,
    name: Entity<TextFieldState>,
    login: Entity<TextFieldState>,
    manual: bool,
    old: Entity<TextFieldState>,
    password: Entity<TextFieldState>,
    confirm: Entity<TextFieldState>,
    visible: Option<&'static str>,
    admin: bool,
    picture: PictureChange,
    image: Option<ImageSource>,
    selected: Option<PathBuf>,
    choosing: bool,
    faces: Vec<PathBuf>,
    loading: bool,
    failed: bool,
}

fn name_error(name: &str) -> Option<&'static str> {
    if name.trim().is_empty() {
        Some("Enter a full name.")
    } else if name.contains([':', ',']) || name.contains(char::is_control) {
        Some("Leave out commas, colons and line breaks.")
    } else {
        None
    }
}

fn login_error(login: &str, taken: &[Account]) -> Option<&'static str> {
    if login.is_empty() {
        Some("Enter a user name.")
    } else if login.len() > 32 {
        Some("Use at most 32 characters.")
    } else if !is_login(login) {
        Some("Start with a lowercase letter or _. Use only a–z, numbers, - and _.")
    } else if taken.iter().any(|a| a.login == login) {
        Some("That user name is taken.")
    } else {
        None
    }
}

fn password_error(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        Some("Enter a password.")
    } else if value.len() > 511 || value.chars().any(char::is_control) {
        Some("Use a shorter password without control characters.")
    } else {
        None
    }
}

/// A labelled password entry with a keyboard-reachable reveal button. The host resets visibility on exit.
pub fn password_entry(
    id: &'static str,
    title: &'static str,
    field: &Entity<TextFieldState>,
    visible: bool,
    disabled: bool,
    error: Option<&'static str>,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let entry = if visible { text_field(id) } else { secure_field(id) };
    let entry = entry.bind(field).label(title).disabled(disabled).tab_stop(!disabled).w_full();
    password_row(id, title, entry, visible, disabled, error, toggle)
}

pub(crate) fn password_row(
    id: &'static str,
    title: &'static str,
    entry: TextField,
    visible: bool,
    disabled: bool,
    error: Option<&'static str>,
    toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (symbol, fallback, action) = if visible {
        ("view-conceal-symbolic", Icon::EyeOff, "Hide Password")
    } else {
        ("view-reveal-symbolic", Icon::Eye, "Show Password")
    };
    let reveal = icon_button(format!("{id}-reveal"), Icon::symbolic(symbol, fallback))
        .tooltip(action)
        .tab_stop(!disabled)
        .disabled(disabled)
        .on_click(toggle);
    let controls =
        h_flex().w_full().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(entry)).child(reveal);
    form_field(title).w_full().control(controls).error(error).into_any_element()
}

fn faces() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")));
    let dirs = std::env::var_os("XDG_DATA_DIRS")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let mut files: Vec<_> = home
        .into_iter()
        .chain(std::env::split_paths(&dirs).filter(|p| p.is_absolute()))
        .flat_map(|base| [base.join("pixmaps/faces"), base.join("pixmaps/faces/legacy")])
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| matches!(file.extension().and_then(|e| e.to_str()), Some("jpg" | "png" | "jpeg" | "webp")))
        .collect();
    files.sort();
    files.dedup();
    files
}

fn preview(picture: &Picture) -> ImageSource {
    let mut hash = DefaultHasher::new();
    hash.write(picture.png());
    ImageSource::bytes(format!("user-face-{}", hash.finish()), picture.png())
}

impl UserForm {
    pub fn add(taken: &[Account], cx: &mut App) -> Entity<Self> {
        Self::new(Mode::Add, None, taken, cx)
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        self.visible = None;
        for field in [&self.old, &self.password, &self.confirm] {
            field.update(cx, |state, cx| {
                if !state.text().is_empty() {
                    cx.set_global(PasswordEntered);
                    *state = TextFieldState::default();
                    cx.notify();
                }
            });
        }
    }

    fn picture_chosen(&mut self, result: std::io::Result<Option<PathBuf>>, cx: &mut Context<Self>) {
        self.loading = false;
        self.dialog = None;
        self.dialog_failed = result.is_err();
        if let Ok(Some(path)) = result {
            self.load(path, cx);
        }
        cx.notify();
    }

    pub fn edit(mode: Mode, account: &Account, cx: &mut App) -> Entity<Self> {
        Self::new(mode, Some(account), &[], cx)
    }

    fn new(mode: Mode, account: Option<&Account>, taken: &[Account], cx: &mut App) -> Entity<Self> {
        let form = cx.new(|cx| {
            let mut field = |value: &str, secret: bool| {
                let field = cx.new(|_| TextFieldState::default().with_text(value.to_owned()));
                cx.observe(&field, move |_, field, cx| {
                    if secret && !field.read(cx).text().is_empty() {
                        cx.set_global(PasswordEntered);
                    }
                    cx.notify();
                })
                .detach();
                field
            };
            Self {
                dialog: None,
                dialog_failed: false,
                mode,
                taken: taken.to_vec(),
                name: field(account.map_or("", Account::shown_name), false),
                login: field(account.map_or("", |a| &a.login), false),
                manual: false,
                old: field("", true),
                password: field("", true),
                confirm: field("", true),
                visible: None,
                admin: false,
                picture: PictureChange::Keep,
                image: account.and_then(|a| a.avatar.as_ref()).map(ImageSource::file),
                selected: None,
                choosing: false,
                faces: Vec::new(),
                loading: false,
                failed: false,
            }
        });
        if matches!(mode, Mode::Add | Mode::Profile) {
            let weak = form.downgrade();
            let avatar = account.and_then(|a| a.avatar.clone());
            nd::system::spawn(
                async move {
                    let files = faces();
                    // AccountsService copies the chosen PNG to its own directory.
                    let selected = avatar.and_then(|file| {
                        if files.contains(&file) {
                            return Some(file);
                        }
                        let saved = std::fs::read(file).ok()?;
                        files.iter().find(|f| Picture::from_file(f).is_ok_and(|p| p.png() == saved)).cloned()
                    });
                    (files, selected)
                },
                move |(files, selected), cx| {
                    let _ = weak.update(cx, |form, cx| {
                        form.faces = files;
                        if matches!(form.picture, PictureChange::Keep) {
                            form.selected = selected;
                        }
                        cx.notify();
                    });
                },
            );
        }
        form
    }

    pub fn accounts(&mut self, taken: &[Account], cx: &mut Context<Self>) {
        self.taken = taken.to_vec();
        cx.notify();
    }

    pub fn valid(&self, cx: &App) -> bool {
        if self.loading || self.failed {
            return false;
        }
        if matches!(self.mode, Mode::Add | Mode::Profile) && name_error(self.name.read(cx).text()).is_some() {
            return false;
        }
        if self.mode == Mode::Profile {
            return true;
        }
        if self.mode == Mode::Add && login_error(self.login.read(cx).text(), &self.taken).is_some() {
            return false;
        }
        if self.mode == Mode::ChangePassword && password_error(self.old.read(cx).text()).is_some() {
            return false;
        }
        let password = self.password.read(cx).text();
        password_error(password).is_none() && password == self.confirm.read(cx).text()
    }

    pub fn input(&self, cx: &App) -> Option<Input> {
        if !self.valid(cx) {
            return None;
        }
        let name = self.name.read(cx).text().trim().to_owned();
        let secret = |field: &Entity<TextFieldState>| Secret::from(field.read(cx).text().to_string());
        Some(match self.mode {
            Mode::Add => Input::Add(
                NewAccount {
                    name,
                    login: self.login.read(cx).text().to_string(),
                    password: NewPassword::Set(secret(&self.password)),
                    kind: if self.admin { AccountKind::Administrator } else { AccountKind::Standard },
                    logs_in_by_itself: false,
                },
                match &self.picture {
                    PictureChange::Set(p) => Some(p.clone()),
                    _ => None,
                },
            ),
            Mode::Profile => Input::Profile { name, picture: self.picture.clone() },
            Mode::ResetPassword => Input::ResetPassword(secret(&self.password)),
            Mode::ChangePassword => Input::ChangePassword { old: secret(&self.old), new: secret(&self.password) },
        })
    }

    fn load(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.loading = true;
        self.failed = false;
        self.dialog_failed = false;
        cx.notify();
        let weak = cx.weak_entity();
        nd::system::spawn(async move { (Picture::from_file(&path), path) }, move |(result, path), cx| {
            let _ = weak.update(cx, |form, cx| {
                form.loading = false;
                match result {
                    Ok(picture) => {
                        form.image = Some(preview(&picture));
                        form.selected = Some(path);
                        form.picture = PictureChange::Set(picture);
                    }
                    Err(_) => form.failed = true,
                }
                cx.notify();
            });
        });
    }

    fn picker(&self, disabled: bool, cx: &Context<Self>) -> AnyElement {
        let cancel = self.dialog.as_ref().map(|_| {
            button("cancel-picture", "Cancel Selection").focusable().on_click(cx.listener(|form, _, _, cx| {
                form.picture_chosen(Ok(None), cx);
            }))
        });
        let disabled = disabled || self.loading;
        let mut person = Person::new(self.name.read(cx).text().clone());
        person.image.clone_from(&self.image);
        let pick = button("user-picture", if self.loading { "Loading…" } else { "Choose Picture…" })
            .tab_stop(!disabled)
            .disabled(disabled)
            .on_click(cx.listener(|form, _, window, cx| {
                form.loading = true;
                form.dialog_failed = false;
                let owner = form.dialog.insert(Rc::default());
                let weak = cx.weak_entity();
                let dialog = OpenDialog::file()
                    .title("Choose Picture")
                    .prompt("Choose")
                    .extensions(["png", "jpeg", "jpg", "webp"]);
                crate::chooser::choose(window, cx, dialog, owner, move |result, cx| {
                    let _ = weak.update(cx, |form, cx| form.picture_chosen(result, cx));
                });
                cx.notify();
            }));
        let reset = (self.image.is_some() || self.failed).then(|| {
            button("user-initials", "Use Initials").tab_stop(!disabled).disabled(disabled).on_click(cx.listener(
                |form, _, _, cx| {
                    form.image = None;
                    form.selected = None;
                    form.failed = false;
                    form.dialog_failed = false;
                    form.picture = PictureChange::Initials;
                    cx.notify();
                },
            ))
        });
        let more = (!self.faces.is_empty()).then(|| {
            button("user-faces", if self.choosing { "Hide Icons" } else { "Show Icons" })
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_click(cx.listener(|form, _, _, cx| {
                    form.choosing = !form.choosing;
                    cx.notify();
                }))
        });
        let choices = self.choosing.then(|| {
            let buttons = self.faces.iter().enumerate().map(|(i, file)| {
                let person = Person::new("").image(ImageSource::path(file));
                let name = file.file_stem().unwrap_or_default().to_string_lossy().replace(['-', '_'], " ");
                let path = file.clone();
                let selected = self.selected.as_ref() == Some(file);
                let choose = button(format!("face-{i}"), "")
                    .bezel(Bezel::Borderless)
                    .checked(selected)
                    .rounded_full()
                    .tooltip(name)
                    .tab_stop(!disabled)
                    .disabled(disabled)
                    .size_full()
                    .on_click(cx.listener(move |form, _, _, cx| form.load(path.clone(), cx)));
                let ring = selected.then(|| {
                    div().absolute().inset(px(2.)).rounded_full().border(px(2.)).border_color(cx.theme().accent)
                });
                div()
                    .relative()
                    .flex_none()
                    .size(px(52.))
                    .p(px(4.))
                    .child(div().absolute().inset_0().child(choose))
                    .child(avatar(person, 44.).id(format!("portrait-{i}")))
                    .children(ring)
            });
            h_flex().w_full().max_w(px(284.)).flex_wrap().justify_center().gap(px(6.)).children(buttons)
        });
        let error = self
            .failed
            .then(|| label("Couldn’t open that picture. Choose another or use initials.").tone(LabelTone::Danger));
        v_flex()
            .w_full()
            .items_center()
            .gap(px(10.))
            .child(avatar(person, 80.).id("user-avatar"))
            .child(
                h_flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(px(8.))
                    .child(pick)
                    .children(cancel)
                    .children(more)
                    .children(reset),
            )
            .children(self.dialog_failed.then(|| {
                label("Couldn’t open the picture chooser. Try again.").tone(LabelTone::Danger).id("user-chooser-error")
            }))
            .children(error)
            .children(choices)
            .into_any_element()
    }

    fn passwords(&self, disabled: bool, cx: &Context<Self>) -> AnyElement {
        let password = self.password.read(cx).text();
        let confirm = self.confirm.read(cx).text();
        let entry = |id, title, field, error| {
            password_entry(
                id,
                title,
                field,
                self.visible == Some(id),
                disabled,
                error,
                cx.listener(move |form, _, _, cx| {
                    form.visible = (form.visible != Some(id)).then_some(id);
                    cx.notify();
                }),
            )
        };
        let old = (self.mode == Mode::ChangePassword).then(|| entry(OLD, "Current Password", &self.old, None));
        let title = if self.mode == Mode::Add { "Password" } else { "New Password" };
        let error = (!password.is_empty()).then(|| password_error(password)).flatten();
        let new = entry(PASSWORD, title, &self.password, error);
        let mismatch = (!confirm.is_empty() && confirm != password).then_some("The passwords don’t match.");
        let again = entry(CONFIRM, "Confirm Password", &self.confirm, mismatch);
        let (fraction, word) = if password.is_empty() {
            (0., "Password strength")
        } else {
            match strength(password, &[self.name.read(cx).text(), self.login.read(cx).text()]).0 {
                Strength::Weak => (0.25, "Weak"),
                Strength::Fair => (0.5, "Fair"),
                Strength::Good => (0.75, "Good"),
                Strength::Strong => (1., "Strong"),
            }
        };
        let meter = progress(Some(fraction)).id("user-strength").label(word);
        let strength = h_flex()
            .w_full()
            .gap(px(12.))
            .items_center()
            .child(meter)
            .child(text(word).text_size(px(13.)).text_color(cx.theme().text.secondary));
        v_flex()
            .w_full()
            .gap(px(12.))
            .children(old)
            .child(v_flex().w_full().gap(px(4.)).child(new).child(strength))
            .child(again)
            .into_any_element()
    }

    pub fn view(&self, disabled: bool, cx: &Context<Self>) -> AnyElement {
        let mut parts = v_flex().w_full().gap(px(24.));
        if matches!(self.mode, Mode::Add | Mode::Profile) {
            let name = self.name.read(cx).text();
            let field = text_field(FULL_NAME)
                .label("Full Name")
                .bind(&self.name)
                .tab_stop(!disabled)
                .disabled(disabled)
                .w_full()
                .on_change(cx.listener(|form, event: &TextChanged, window, cx| {
                    if form.mode == Mode::Add && !form.manual {
                        let suggested = login_of(&event.text, &form.taken).unwrap_or_default();
                        form.login.update(cx, |field, cx| field.set_text(suggested, window, cx));
                    }
                }));
            let error = if name.is_empty() { None } else { name_error(name) };
            let full = form_field("Full Name").w_full().control(field).error(error);
            let login = (self.mode == Mode::Add).then(|| {
                let field = text_field(LOGIN)
                    .label("User Name")
                    .bind(&self.login)
                    .tab_stop(!disabled)
                    .disabled(disabled)
                    .w_full()
                    .on_change(cx.listener(|form, event: &TextChanged, _, _| form.manual = !event.text.is_empty()));
                let login = self.login.read(cx).text();
                let error = if name.is_empty() && login.is_empty() { None } else { login_error(login, &self.taken) };
                form_field("User Name").w_full().control(field).error(error)
            });
            parts = parts
                .child(self.picker(disabled, cx))
                .child(v_flex().w_full().gap(px(12.)).child(full).children(login));
        }
        if self.mode != Mode::Profile {
            parts = parts.child(self.passwords(disabled, cx));
        }
        if self.mode == Mode::Add {
            let admin = switch("user-admin")
                .label("Administrator")
                .checked(self.admin)
                .tab_stop(!disabled)
                .disabled(disabled)
                .on_toggle(cx.listener(|form, event: &Toggled, _, cx| {
                    form.admin = event.checked;
                    cx.notify();
                }));
            parts = parts.child(
                h_flex()
                    .w_full()
                    .min_h(px(54.))
                    .px(px(16.))
                    .gap(px(12.))
                    .items_center()
                    .rounded(px(12.))
                    .bg(cx.theme().surface.raised)
                    .child(text("Administrator").flex_1())
                    .child(admin),
            );
        }
        parts.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, reason = "a missing test control ends the test")]
    use super::*;
    use nd::test::{TestApp, click};

    struct Installer(Entity<UserForm>);

    impl Render for Installer {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            self.0.update(cx, |form, cx| form.view(false, cx))
        }
    }

    fn account() -> Account {
        Account {
            id: 501,
            name: "Jo Martin".into(),
            login: "jo".into(),
            kind: AccountKind::Standard,
            avatar: None,
            logs_in_by_itself: false,
            is_locked: false,
            chooses_password: false,
        }
    }

    #[nd::test]
    fn closing_the_form_clears_all_password_fields(cx: &mut TestApp) {
        let form = UserForm::edit(Mode::ChangePassword, &account(), cx);
        let state = form.read(cx);
        let fields = [state.old.clone(), state.password.clone(), state.confirm.clone()];
        for field in &fields {
            field.update(cx, |state, _| *state = TextFieldState::default().with_text("draft"));
        }
        assert!(form.read(cx).valid(cx));
        form.update(cx, UserForm::close);
        assert!(fields.iter().all(|field| field.read(cx).text().is_empty()));
    }

    #[nd::test]
    fn installer_names_every_picture_and_includes_it_in_the_tab_order(cx: &mut TestApp) {
        let form = UserForm::add(&[], cx);
        let view = form.clone();
        let window = cx.open_window_with(WindowOptions::main("installer"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Installer(view)
            })
        });
        form.update(cx, |form, cx| {
            form.faces = (1..=15).map(|i| PathBuf::from(format!("summer-sky_{i}.png"))).collect();
            form.selected = Some(form.faces[4].clone());
            cx.notify();
        });
        cx.run_until_idle();
        let id = window.id();
        click(cx, id, "user-faces");
        cx.run_until_idle();
        let order = cx.focus_order(id);
        for i in 0..15 {
            let node = nd::test::by_test_id(cx, id, &format!("face-{i}")).unwrap();
            assert_eq!(node.name, format!("summer sky {}", i + 1));
            assert_eq!(node.checked, Some(i == 4));
            assert!(order.contains(&node.id));
        }
        click(cx, id, "user-faces");
        cx.run_until_idle();
        assert!(cx.node_with_id(id, "face-0").is_none());
    }

    #[nd::test]
    fn installer_suggests_a_free_login_and_checks_each_edit(cx: &mut TestApp) {
        let form = UserForm::add(&[account()], cx);
        let view = form.clone();
        let window = cx.open_window_with(WindowOptions::main("installer"), move |_, cx| {
            cx.new(|cx| {
                cx.observe(&view, |_, _, cx| cx.notify()).detach();
                Installer(view)
            })
        });
        cx.run_until_idle();
        let id = window.id();
        let write = |cx: &mut TestApp, field: &str, value: &str| {
            let node = cx.node_with_id(id, field).unwrap().0;
            cx.emit(node, TextChanged { text: value.to_owned().into() });
            cx.run_until_idle();
        };
        let order = cx.focus_order(id);
        for node in nd::test::tree(cx, id).iter().filter(|n| {
            n.enabled
                && matches!(n.role, nd::native::Role::Button | nd::native::Role::TextField | nd::native::Role::Switch)
        }) {
            assert!(order.contains(&node.id), "Tab skips {node:?}");
        }
        for &expected in &order {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse("tab").unwrap());
            assert_eq!(cx.focused(id), Some(expected));
        }
        cx.blur(id);
        for &expected in order.iter().rev() {
            cx.dispatch_keystroke(id, &gpui::Keystroke::parse("shift-tab").unwrap());
            assert_eq!(cx.focused(id), Some(expected));
        }
        write(cx, FULL_NAME, "Jo Smith");
        assert_eq!(&**form.read(cx).login.read(cx).text(), "jo2");
        write(cx, PASSWORD, "two words and 34!");
        write(cx, CONFIRM, "two words and 34?");
        assert!(form.read(cx).input(cx).is_none());
        write(cx, CONFIRM, "two words and 34!");
        assert!(form.read(cx).valid(cx));
        for bad in ["jo", "Bad Login", "9name", "a,b", "élise"] {
            write(cx, LOGIN, bad);
            assert!(!form.read(cx).valid(cx));
        }
        write(cx, LOGIN, "jos");
        write(cx, FULL_NAME, "Jo, Smith");
        assert!(!form.read(cx).valid(cx));
        write(cx, FULL_NAME, "Joseph Smith");
        click(cx, id, "user-password-reveal");
        cx.run_until_idle();
        assert_eq!(form.read(cx).visible, Some(PASSWORD));
        let admin = cx.node_with_id(id, "user-admin").unwrap().0;
        cx.emit(admin, Toggled { checked: true });
        cx.run_until_idle();
        let Some(Input::Add(new, None)) = form.read(cx).input(cx) else { panic!("no account") };
        assert_eq!(
            (new.login.as_str(), new.name.as_str(), new.kind),
            ("jos", "Joseph Smith", AccountKind::Administrator)
        );
        assert!(matches!(new.password, NewPassword::Set(_)));
        assert!(!new.logs_in_by_itself);
    }
}
