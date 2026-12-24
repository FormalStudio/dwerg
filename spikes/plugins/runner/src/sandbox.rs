use std::collections::BTreeMap;
use std::path::Path;

use landlock::{
    ABI, Access, AccessFs, AccessNet, PathBeneath, PathFd, Ruleset, RulesetAttr, RulesetCreatedAttr, Scope,
};
use seccompiler::{SeccompAction, SeccompCmpArgLen, SeccompCmpOp, SeccompCondition, SeccompFilter, SeccompRule};

/// Wasmtime maps machine code; the interpreters never need an executable page.
const NEEDS_EXEC: bool = cfg!(feature = "wasmtime");

/// Leaves the process read access to `folder` and no other file or address. Landlock binds the
/// calling thread and the threads it starts later, so this comes before any engine.
pub fn close_files(folder: &Path) {
    let abi = ABI::V6;
    Ruleset::default()
        .handle_access(AccessFs::from_all(abi))
        .and_then(|ruleset| ruleset.handle_access(AccessNet::from_all(abi)))
        .and_then(|ruleset| ruleset.scope(Scope::from_all(abi)))
        .and_then(|ruleset| ruleset.create())
        .and_then(|ruleset| {
            let folder = PathFd::new(folder).expect("plugin folder");
            ruleset.add_rule(PathBeneath::new(folder, AccessFs::from_read(abi) & !AccessFs::Execute))
        })
        .and_then(|ruleset| ruleset.restrict_self())
        .expect("landlock");
}

/// Leaves the process its socket and its memory. No thread can start after this.
pub fn close_calls() {
    let mut rules: BTreeMap<i64, Vec<SeccompRule>> = [
        libc::SYS_read,
        libc::SYS_write,
        libc::SYS_recvfrom,
        libc::SYS_sendto,
        libc::SYS_pread64,
        libc::SYS_close,
        libc::SYS_openat,
        libc::SYS_fstat,
        libc::SYS_statx,
        libc::SYS_newfstatat,
        libc::SYS_lseek,
        libc::SYS_fcntl,
        libc::SYS_munmap,
        libc::SYS_mremap,
        libc::SYS_madvise,
        libc::SYS_brk,
        libc::SYS_futex,
        libc::SYS_clock_gettime,
        libc::SYS_clock_nanosleep,
        libc::SYS_getrandom,
        libc::SYS_rt_sigaction,
        libc::SYS_rt_sigprocmask,
        libc::SYS_rt_sigreturn,
        libc::SYS_sigaltstack,
        libc::SYS_sched_getaffinity,
        libc::SYS_sched_yield,
        libc::SYS_gettid,
        libc::SYS_getpid,
        libc::SYS_tgkill,
        libc::SYS_prlimit64,
        libc::SYS_exit,
        libc::SYS_exit_group,
    ]
    .into_iter()
    .map(|call| (call, Vec::new()))
    .collect();
    if NEEDS_EXEC {
        for call in [libc::SYS_mmap, libc::SYS_mprotect, libc::SYS_memfd_create, libc::SYS_ftruncate] {
            rules.insert(call, Vec::new());
        }
    } else {
        for call in [libc::SYS_mmap, libc::SYS_mprotect] {
            let no_exec =
                SeccompCondition::new(2, SeccompCmpArgLen::Dword, SeccompCmpOp::MaskedEq(libc::PROT_EXEC as u64), 0);
            rules.insert(call, vec![SeccompRule::new(vec![no_exec.expect("condition")]).expect("rule")]);
        }
    }
    let arch = std::env::consts::ARCH.try_into().expect("a known architecture");
    let filter = SeccompFilter::new(rules, SeccompAction::Errno(libc::EPERM as u32), SeccompAction::Allow, arch);
    let program: seccompiler::BpfProgram = filter.expect("filter").try_into().expect("program");
    seccompiler::apply_filter_all_threads(&program).expect("seccomp");
}

/// Prints what an attacker who owns the process could still do.
pub fn probe() {
    let exec_page = || {
        // SAFETY: an anonymous mapping that nothing else refers to.
        let page = unsafe {
            let flags = libc::MAP_PRIVATE | libc::MAP_ANONYMOUS;
            libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_WRITE | libc::PROT_EXEC, flags, -1, 0)
        };
        page != libc::MAP_FAILED
    };
    println!("read a file outside: {}", std::fs::read("/etc/passwd").is_ok());
    println!("write a file: {}", std::fs::write("/tmp/dwerg-probe", "x").is_ok());
    println!("open a tcp socket: {}", std::net::TcpListener::bind("127.0.0.1:0").is_ok());
    println!("open a unix socket: {}", std::os::unix::net::UnixDatagram::unbound().is_ok());
    println!("start a program: {}", std::process::Command::new("/usr/bin/true").status().is_ok());
    println!("map writable code: {}", exec_page());
}
