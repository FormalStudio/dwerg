//! The backend on the kernel's virtual displays, `vkms`. It needs a machine whose seat and modules are its own, so this
//! runs in the lab's virtual machine: `dev/vm/run`.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at the first thing that is wrong")]
#![allow(clippy::disallowed_methods, reason = "this process is not the compositor")]

mod away;
mod busy;
mod comes;
mod driver;
mod hands;
mod hotplug;
mod idle;
mod lock;
mod power;
mod said;
mod scanout;
mod seat;
mod session;
mod sleep;
mod two;
#[path = "../../../../tests/desk/input/uinput.rs"]
#[allow(dead_code, reason = "tests/desk uses the rest")]
mod uinput;
mod vkms;
