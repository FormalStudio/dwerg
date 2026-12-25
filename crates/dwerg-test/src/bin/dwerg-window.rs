//! An app in a process of its own, for a test that stops or kills one: a window that answers as long as it runs.
#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::path::Path;

use dwerg_test::ScriptedClient;

fn main() {
    // The socket's path.
    let mut app = ScriptedClient::connect(Path::new(&std::env::args().nth(1).unwrap()));
    let window = app.window("org.example.Notes", (600, 400), 0xff80_8080);
    window.toplevel.set_title("Shopping".into());
    loop {
        app.wait();
    }
}
