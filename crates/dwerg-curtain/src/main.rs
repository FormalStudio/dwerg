//! The service, as a user of its own. systemd gives it both of its folders.

use std::{
    error::Error,
    fs, io,
    ops::RangeInclusive,
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
};

use dwerg_curtain::{Keeper, Kernel, Nowhere, SOCKET, serve};

/// The user of the login screen, which `packaging/system/sysusers.conf` makes.
const GREETER: &str = "dwerg-greeter";
/// Numbers of people, from `login.defs(5)`. An app in a namespace has as many others as it likes.
const PEOPLE: RangeInclusive<u32> = 1000..=60_000;

fn main() -> Result<(), Box<dyn Error>> {
    tracing_subscriber::fmt().with_ansi(false).without_time().init();
    let folder = std::env::var_os("STATE_DIRECTORY").map(PathBuf::from).ok_or("systemd has given it no folder")?;
    let greeter = number_of(&fs::read_to_string("/etc/passwd")?, GREETER).ok_or("the login screen has no user")?;
    let boot = fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
    let listener = listen(Path::new(SOCKET))?;
    let boot = boot.trim().to_owned();
    let keeper = match Kernel::new() {
        Ok(terminals) => Keeper::new(folder, greeter, PEOPLE, boot, terminals),
        Err(error) => {
            tracing::warn!(%error, "it has no terminal, so a login has a black moment");
            Keeper::new(folder, greeter, PEOPLE, boot, Nowhere)
        }
    };
    Ok(serve(&listener, keeper)?)
}

fn listen(socket: &Path) -> io::Result<UnixListener> {
    // One that was killed leaves it.
    match fs::remove_file(socket) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let listener = UnixListener::bind(socket)?;
    // Each session's user says when it is there. Who it is comes from the kernel.
    fs::set_permissions(socket, fs::Permissions::from_mode(0o666))?;
    Ok(listener)
}

/// From `passwd(5)`, where sysusers writes them.
fn number_of(passwd: &str, user: &str) -> Option<u32> {
    let mut lines = passwd.lines().map(|line| line.split(':'));
    lines.find_map(|mut line| (line.next() == Some(user)).then(|| line.nth(1)?.parse().ok()).flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_of_a_user_is_found() {
        let passwd = "root:x:0:0::/root:/bin/sh\ndwerg-greeter-2:x:7:7::/:\ndwerg-greeter:x:966:966:Dwerg:/:/nologin\n";
        assert_eq!(number_of(passwd, GREETER), Some(966));
        assert_eq!(number_of("dwerg-greeter:x\n", GREETER), None);
    }
}
