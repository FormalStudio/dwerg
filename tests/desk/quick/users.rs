//! The power menu on a computer that can open a second session.
use super::*;
use crate::settings_app::users::accounts;
use zbus::zvariant::Value;

#[test]
fn users_pictures_power() {
    for (count, name) in [(1, "power"), (3, "power-switch")] {
        let machine = laptop();
        let (_accounts, calls) = async_io::block_on(accounts::start(&machine.address, count));
        let values = [("Class", "user"), ("Type", "wayland"), ("Service", "gdm-password")];
        let props = values.into_iter().map(|(key, value)| (key.to_owned(), Value::from(value).try_to_owned().unwrap()));
        machine.put("/org/freedesktop/login1/session/own", "org.freedesktop.login1.Session", props.collect());
        let desk = Desk::open(Scene { settings: UNTURNED, ..Scene::default() }, machine);
        desk.show();
        desk.click(364., 38.);
        desk.stage.desk.until("the menu looked up users", |_| calls.try_recv().is_ok());
        desk.stage.settle();
        golden!("settings/users", name, desk.part(1, 770));
        if count == 3 {
            // The fake lists a second user but cannot start a login screen.
            desk.click(111., 284.);
            desk.stage.desk.until("Switch User failure is shown", |r| {
                r.surfaces.iter().any(|s| s.role == u32::from(dwerg_test::Role::Banner) && s.open)
            });
        }
    }
}
