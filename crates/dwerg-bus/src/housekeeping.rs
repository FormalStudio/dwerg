//! What the apps need of the processor, for `dwerg-session housekeeping`. It hears all of it when it comes and with every
//! change after that, and nobody waits for it.

use dwerg_comp::bus::Needs;
use zbus::{
    Connection,
    export::ordered_stream::OrderedStreamExt,
    fdo::{self, DBusProxy},
};

use crate::{Facts, first, woken};

const NAME: &str = "org.dwerg.Housekeeping";
const PATH: &str = "/org/dwerg/Housekeeping";

/// Until the bus ends.
pub async fn serve(bus: &Connection, facts: &Facts) -> zbus::Result<()> {
    let names = DBusProxy::new(bus).await?;
    let mut owners = names.receive_name_owner_changed_with_args(&[(0, NAME)]).await?;
    let mut is_there = match names.get_name_owner(NAME.try_into()?).await {
        Ok(_) => true,
        Err(fdo::Error::NameHasNoOwner(_)) => false,
        Err(error) => return Err(error.into()),
    };
    loop {
        if is_there {
            let apps = facts.apps().clone();
            let apps: Vec<_> = apps.iter().map(|Needs { unit, every_core, game }| (unit, every_core, game)).collect();
            let flags = zbus::proxy::MethodFlags::NoReplyExpected | zbus::proxy::MethodFlags::NoAutoStart;
            let service = zbus::Proxy::new(bus, NAME, PATH, NAME).await?;
            service.call_with_flags::<_, _, ()>("Windows", flags, &(apps,)).await?;
        }
        let owner = async { Ok(Some(owners.next().await)) };
        let change = async { woken(&facts.apps_changed).await.map(|()| None) };
        match first(owner, change).await? {
            Some(Some(change)) => is_there = change.args()?.new_owner().is_some(),
            Some(None) => {
                return Err(zbus::Error::InputOutput(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into()));
            }
            None => {}
        }
    }
}
