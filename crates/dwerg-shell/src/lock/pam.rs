//! One PAM conversation in a process of its own, which `dwerg-shell --authenticate` runs. A module can hang, crash or leave
//! memory broken, and then only this process ends. The lock hears of it and starts another one.
//!
//! The conversation with libpam is from FormalShell's `fs-auth`, copyright (c) 2026 Kyan de Sutter, under the MIT licence.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_uint, c_void},
    io,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use clap::ValueEnum;
use pam_sys2 as sys;
use rustix::process::{DumpableBehavior, Signal};
use zeroize::{Zeroize, Zeroizing};

use super::wire::{Order, Said};

/// What the user proves it with. Each has a PAM service of its own, so that a finger that is waited for holds up no password.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Proof {
    /// `/etc/pam.d/dwerg`
    Password,
    /// `/etc/pam.d/dwerg-fingerprint`
    Fingerprint,
}

/// Where services are, and which of them take the place of `dwerg` where it was not installed: PAM's own for that denies
/// everybody, and nobody would come back in. GDM's has no fingerprint in it, and neither has Fedora's `password-auth`.
const PLACES: [&str; 2] = ["/etc/pam.d", "/usr/lib/pam.d"];
const OTHERS: [&str; 4] = ["dwerg", "gdm-password", "password-auth", "login"];

/// From `_pam_types.h`, where Linux has one more kind of message.
const PAM_RADIO_TYPE: c_int = 5;

impl Proof {
    /// The PAM service, or none where a fingerprint is not set up.
    fn service(self) -> Option<&'static str> {
        let is_there = |name: &&str| PLACES.iter().any(|place| Path::new(place).join(name).exists());
        match self {
            Self::Password => Some(OTHERS.into_iter().find(is_there).unwrap_or(OTHERS[0])),
            Self::Fingerprint => Some("dwerg-fingerprint").filter(is_there),
        }
    }
}

/// Keeps a process that knows a password from being read by the user's other programs, and from leaving it in a core dump.
pub fn keep_private() {
    set_private(true);
}

/// The same for as long as one of these is there. The shell is not always private, since it would then leave no core dump
/// when it crashes. Yama keeps the user's other programs from attaching to it before (`ptrace_scope` is 1 in Arch).
#[derive(Debug)]
pub struct Private(());

/// How many of them there are.
static PRIVATE: AtomicUsize = AtomicUsize::new(0);

impl Private {
    /// The process learns a password.
    pub fn begin() -> Self {
        if PRIVATE.fetch_add(1, Ordering::SeqCst) == 0 {
            set_private(true);
        }
        Self(())
    }
}

impl Drop for Private {
    fn drop(&mut self) {
        if PRIVATE.fetch_sub(1, Ordering::SeqCst) == 1 {
            set_private(false);
        }
    }
}

fn set_private(on: bool) {
    let behavior = if on { DumpableBehavior::NotDumpable } else { DumpableBehavior::Dumpable };
    if let Err(error) = rustix::process::set_dumpable_behavior(behavior) {
        tracing::warn!("other programs can read this one's memory: {error}");
    }
}

/// Answers each [`Order::Begin`] from the socket at standard input with one attempt, until its other end is closed.
pub fn serve(proof: Proof) -> io::Result<()> {
    let wire = wire()?;
    let user = user(own_id()).ok_or(io::ErrorKind::NotFound)?;
    loop {
        match Order::read(&wire) {
            Ok(Order::Begin) => attempt(proof, &user.0, &wire).write(&wire)?,
            // To a question that is not asked any more, or for the login screen's.
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

/// The socket at standard input, for a process that hears a password through it and ends with the one that started it.
pub(super) fn wire() -> io::Result<UnixStream> {
    keep_private();
    rustix::process::set_parent_process_death_signal(Some(Signal::KILL))?;
    let wire = UnixStream::from(rustix::io::fcntl_dupfd_cloexec(rustix::stdio::stdin(), 3)?);
    // What a module starts gets no end of it.
    let nothing: OwnedFd = std::fs::File::open("/dev/null")?.into();
    rustix::stdio::dup2_stdin(&nothing)?;
    Ok(wire)
}

/// The number of this process' user.
pub fn own_id() -> u32 {
    rustix::process::getuid().as_raw()
}

/// The name of a user for PAM, and the one to show.
pub fn user(id: u32) -> Option<(CString, String)> {
    let mut entry = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = vec![0; 16 * 1024];
    let mut found = ptr::null_mut();
    // SAFETY: every pointer is to something that lives until the end of this function, and the length is the buffer's.
    unsafe {
        libc::getpwuid_r(id, entry.as_mut_ptr(), buffer.as_mut_ptr(), buffer.len(), &mut found);
        // It points to `entry`, which is filled then, or to nothing.
        let entry = found.as_ref()?;
        let name = CStr::from_ptr(entry.pw_name).to_owned();
        let full = if entry.pw_gecos.is_null() { c"" } else { CStr::from_ptr(entry.pw_gecos) };
        let full = full.to_string_lossy();
        let full = full.split(',').next().filter(|full| !full.is_empty());
        let shown = full.map_or_else(|| name.to_string_lossy().into_owned(), str::to_owned);
        Some((name, shown))
    }
}

/// Finds out once whether it is the user.
fn attempt(proof: Proof, user: &CStr, wire: &UnixStream) -> Said {
    let Some(service) = proof.service() else { return Said::Unavailable("no PAM service for it".into()) };
    let Ok(name) = CString::new(service) else { return Said::Wrong };
    let mut wire = wire;
    let conversation = sys::pam_conv { conv: Some(converse), appdata_ptr: (&raw mut wire).cast() };
    let mut handle = ptr::null_mut();
    // SAFETY: `conversation` and `wire` live until after `pam_end`, and PAM copies the names.
    let started = unsafe { sys::pam_start(name.as_ptr(), user.as_ptr(), &conversation, &mut handle) };
    if started != sys::PAM_SUCCESS || handle.is_null() {
        tracing::error!("PAM does not start for {service}: {}", meaning(handle, started));
        return Said::Unavailable(meaning(handle, started));
    }
    // SAFETY: the handle is from `pam_start`, and is ended once, after its last use.
    unsafe {
        let waits: unsafe extern "C" fn(c_int, c_uint, *mut c_void) = wait;
        // Without it PAM waits by itself, and the lock takes that for a module that hangs when it is long.
        if sys::pam_set_item(handle, sys::PAM_FAIL_DELAY, waits as *const c_void) != sys::PAM_SUCCESS {
            tracing::warn!("PAM does not say how long it waits after a wrong answer");
        }
        let mut last = sys::pam_authenticate(handle, 0);
        let said = said(last, meaning(handle, last));
        tracing::info!("{service}: {}", meaning(handle, last));
        if said == Said::Right {
            // Modules that count wrong passwords begin anew here. What it says of the account decides who may log in. This
            // user has, and would lose what is open if a password that is too old kept them out.
            last = sys::pam_acct_mgmt(handle, 0);
            if last != sys::PAM_SUCCESS {
                tracing::warn!("{service}, of the account: {}", meaning(handle, last));
            }
            last = sys::pam_setcred(handle, sys::PAM_REFRESH_CRED);
        }
        sys::pam_end(handle, last);
        said
    }
}

/// What an end of `pam_authenticate` means. Only one of them lets anybody in.
fn said(status: c_int, meaning: String) -> Said {
    let is = |wanted: c_int| status == wanted;
    if is(sys::PAM_SUCCESS) {
        Said::Right
    } else if is(sys::PAM_AUTH_ERR) || is(sys::PAM_MAXTRIES) || is(sys::PAM_CONV_ERR) || is(sys::PAM_PERM_DENIED) {
        Said::Wrong
    } else {
        Said::Unavailable(meaning)
    }
}

fn meaning(handle: *mut sys::pam_handle_t, status: c_int) -> String {
    // SAFETY: it takes any handle and returns a text that is never freed, or nothing.
    let text = unsafe { sys::pam_strerror(handle, status) };
    if text.is_null() {
        return format!("error {status}");
    }
    // SAFETY: as above.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// Asks the lock, and waits for as long as the user takes. Nothing when the lock has gone.
fn ask(wire: &UnixStream, text: String, echo: bool) -> Option<Zeroizing<String>> {
    Said::Asks { text, echo }.write(wire).ok()?;
    match Order::read(wire) {
        Ok(Order::Answer(answer)) => Some(answer),
        _ => None,
    }
}

/// A copy that PAM wipes and frees itself. None for an answer with a zero in it, of which a module would read a part.
fn to_pam(answer: &[u8]) -> Option<*mut c_char> {
    if answer.contains(&0) {
        return None;
    }
    // SAFETY: the allocation has a byte more than the answer, and all of them are written.
    unsafe {
        let copy = libc::malloc(answer.len() + 1).cast::<u8>();
        if copy.is_null() {
            return None;
        }
        ptr::copy_nonoverlapping(answer.as_ptr(), copy, answer.len());
        *copy.add(answer.len()) = 0;
        Some(copy.cast())
    }
}

/// Wipes and frees the answers of a conversation that fails half way.
///
/// # Safety
/// `replies` is from `calloc` and has at least `count` of them, each with an answer of [`to_pam`] or none.
unsafe fn drop_replies(replies: *mut sys::pam_response, count: usize) {
    // SAFETY: as the caller promises.
    unsafe {
        for i in 0..count {
            let reply = &mut *replies.add(i);
            if !reply.resp.is_null() {
                let length = libc::strlen(reply.resp);
                std::slice::from_raw_parts_mut(reply.resp.cast::<u8>(), length).zeroize();
                libc::free(reply.resp.cast());
            }
        }
        libc::free(replies.cast());
    }
}

/// PAM has found out what it can, and its modules have counted the try. A wrong one has to wait for `micros` now.
unsafe extern "C" fn wait(status: c_int, micros: c_uint, data: *mut c_void) {
    if status == sys::PAM_SUCCESS || micros == 0 || data.is_null() {
        return;
    }
    let time = Duration::from_micros(micros.into());
    // SAFETY: `data` is what `attempt` gave PAM.
    let wire: &UnixStream = unsafe { *data.cast::<&UnixStream>() };
    if let Err(error) = Said::Waits(time).write(wire) {
        tracing::warn!("the lock does not hear of a wait: {error}");
    }
    std::thread::sleep(time);
}

unsafe extern "C" fn converse(
    count: c_int,
    messages: *mut *const sys::pam_message,
    out: *mut *mut sys::pam_response,
    data: *mut c_void,
) -> c_int {
    let failed = sys::PAM_CONV_ERR;
    if count <= 0 || messages.is_null() || out.is_null() || data.is_null() {
        return failed;
    }
    let count = count as usize;
    // SAFETY: `data` is what `attempt` gave PAM. Linux-PAM passes `count` pointers to messages, which it keeps until this
    // returns, and takes as many replies from `calloc`.
    unsafe {
        let wire: &UnixStream = *data.cast::<&UnixStream>();
        let replies = libc::calloc(count, size_of::<sys::pam_response>()).cast::<sys::pam_response>();
        if replies.is_null() {
            return sys::PAM_BUF_ERR;
        }
        for i in 0..count {
            let message = &**messages.add(i);
            let text = if message.msg.is_null() { c"" } else { CStr::from_ptr(message.msg) };
            let text = text.to_string_lossy().into_owned();
            let is = |style: c_int| message.msg_style == style;
            let answer = if is(sys::PAM_PROMPT_ECHO_OFF) {
                ask(wire, text, false)
            } else if is(sys::PAM_PROMPT_ECHO_ON) || message.msg_style == PAM_RADIO_TYPE {
                ask(wire, text, true)
            } else if is(sys::PAM_ERROR_MSG) || is(sys::PAM_TEXT_INFO) {
                let said = if is(sys::PAM_ERROR_MSG) { Said::Warns(text) } else { Said::Tells(text) };
                if said.write(wire).is_ok() {
                    continue;
                }
                None
            } else {
                None
            };
            let Some(copy) = answer.and_then(|answer| to_pam(answer.as_bytes())) else {
                drop_replies(replies, i);
                return failed;
            };
            (*replies.add(i)).resp = copy;
        }
        *out = replies;
    }
    sys::PAM_SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_success_lets_anybody_in() {
        for status in 0..40 {
            assert_eq!(said(status, String::new()) == Said::Right, status == 0, "{status}");
        }
    }

    #[test]
    fn an_answer_is_copied_whole_or_not_at_all() {
        assert!(to_pam(b"a\0b").is_none());
        let copy = to_pam("pässword".as_bytes()).unwrap();
        // SAFETY: it was just made.
        let copied = unsafe {
            let copied = CStr::from_ptr(copy).to_owned();
            libc::free(copy.cast());
            copied
        };
        assert_eq!(copied.to_str(), Ok("pässword"));
    }

    /// What `packaging/pam/dwerg` returns with other modules in the place of its own, and whether Touch ID got the password.
    fn stack(homed: &str, unix: &str, has_touch_id: bool) -> (c_int, bool) {
        unsafe extern "C" {
            fn pam_start_confdir(
                service: *const c_char,
                user: *const c_char,
                conversation: *const sys::pam_conv,
                folder: *const c_char,
                handle: *mut *mut sys::pam_handle_t,
            ) -> c_int;
        }
        let folder = tempfile::tempdir().unwrap();
        let armed = folder.path().join("armed");
        let says = |status: &str| format!("pam_debug.so auth={status} #");
        let touch_id = match has_touch_id {
            true => format!("pam_exec.so quiet /usr/bin/touch {}", armed.display()),
            false => "/nowhere/pam_aurora_touchid.so".into(),
        };
        let modules =
            [("pam_systemd_home.so", says(homed)), ("pam_unix.so", says(unix)), ("pam_aurora_touchid.so", touch_id)];
        let mut text = include_str!("../../../../packaging/pam/dwerg").to_owned();
        for (name, instead) in modules {
            let line = text.lines().find(|line| line.contains(name) && !line.starts_with('#')).unwrap().to_owned();
            text = text.replace(&line, &line.replace(name, &instead));
        }
        std::fs::write(folder.path().join("lock"), text).unwrap();
        let place = CString::new(folder.path().to_str().unwrap()).unwrap();
        let conversation = sys::pam_conv { conv: Some(converse), appdata_ptr: ptr::null_mut() };
        let mut handle = ptr::null_mut();
        // SAFETY: all of it lives until after `pam_end`, and no module here has anything to say.
        let status = unsafe {
            let started =
                pam_start_confdir(c"lock".as_ptr(), c"root".as_ptr(), &conversation, place.as_ptr(), &mut handle);
            assert_eq!(started, sys::PAM_SUCCESS);
            let status = sys::pam_authenticate(handle, 0);
            sys::pam_end(handle, status);
            status
        };
        (status, armed.exists())
    }

    #[test]
    fn a_right_password_arms_touch_id_where_there_is_one_and_opens_the_lock_without() {
        for has in [true, false] {
            assert_eq!(stack("user_unknown", "success", has), (sys::PAM_SUCCESS, has));
            assert_eq!(stack("success", "auth_err", has), (sys::PAM_SUCCESS, has), "a home of systemd's");
            assert_eq!(stack("user_unknown", "auth_err", has), (sys::PAM_AUTH_ERR, false));
        }
    }

    #[test]
    fn the_user_of_this_process_has_a_name() {
        let (name, shown) = user(own_id()).unwrap();
        assert!(!name.is_empty() && !shown.is_empty());
    }
}
