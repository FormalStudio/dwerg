//! Exercise the real sandbox in a fresh process for every script.

#![allow(clippy::unwrap_used, reason = "a test ends at the first thing that is wrong")]

use std::io::Write;
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

fn host(source: impl AsRef<[u8]>) -> Output {
    invoke(&[], source)
}

fn invoke(args: &[&str], source: impl AsRef<[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_dwerg-plugin-host"))
        .args(args)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    if let Err(error) = child.stdin.take().unwrap().write_all(source.as_ref()) {
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("the plugin host did not stop");
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    child.wait_with_output().unwrap()
}

fn accepts(source: impl AsRef<[u8]>, label: &str) {
    let output = host(source);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, label.as_bytes());
}

fn rejects(source: impl AsRef<[u8]>) {
    let output = host(source);
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
}

#[test]
fn calls_panel_once_and_writes_only_the_label() {
    accepts("let n = 0; function panel() { return '  ' + (++n) + ' °C '; } 'ignored'", "  1 °C ");
    accepts("const panel = () => '🌱'.repeat(32)", &"🌱".repeat(32));
    accepts("globalThis.panel = () => ''", "");
    rejects("function panel() { return '🌱'.repeat(33) }");
}

#[test]
fn refuses_control_characters_and_line_separators() {
    for escape in [r"\0", r"\t", r"\r", r"\n", r"\x1b", r"\x7f", r"\x85", r"\u2028", r"\u2029"] {
        rejects(format!("function panel() {{ return 'a{escape}b' }}"));
    }
}

#[test]
fn requires_a_synchronous_string_without_coercion() {
    for source in [
        "function panel(",
        "'no panel'",
        "const panel = 'text'",
        "function panel() { throw new Error('failed') }",
        "throw 1; function panel() { return 'unreachable' }",
        "function panel() { return 1 }",
        "function panel() { return { toString() { return 'text' } } }",
        "async function panel() { return 'later' }",
    ] {
        rejects(source);
    }
}

#[test]
fn bounds_source_before_evaluation() {
    rejects([0xff]);
    rejects("function panel() { return 'ok' }\0");
    let mut source = b"function panel() { return 'ok' }".to_vec();
    source.resize(64 * 1024, b' ');
    accepts(&source, "ok");
    source.push(b' ');
    rejects(source);
}

#[test]
fn no_host_bindings() {
    accepts(
        r#"function panel() {
            for (const name of ['std', 'os', 'require', 'process', 'Deno', 'Bun', 'fetch', 'WebSocket',
                                'XMLHttpRequest', 'readFile', 'load', 'print', '__call']) {
                if (name in globalThis) throw new Error(name);
            }
            return 'ok';
        }"#,
        "ok",
    );
}

#[test]
fn interrupts_startup_and_panel_and_limits_stack_and_heap() {
    rejects("while (true) {}");
    rejects("function panel() { for (;;) {} }");
    rejects("function panel() { return panel() }");
    rejects("function panel() { new ArrayBuffer(33 * 1024 * 1024); return 'too much' }");
}

#[test]
fn bounds_builtins_that_do_not_poll_for_interrupts() {
    let output = host("function panel() { Array.prototype.reverse.call({ length: 2 ** 53 - 1 }); return 'late' }");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn layout_receives_the_count_and_returns_only_the_tree() {
    let sample = include_str!("../../../plugins/balanced/main.js");
    for (count, tree) in [("1", "1"), ("4", "[0,0.5,[1,0.5,1,2],[1,0.5,3,4]]")] {
        let output = invoke(&["--layout", count], sample);
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, tree.as_bytes());
    }
    let full = invoke(&["--layout", "64"], sample);
    assert!(full.status.success());
    assert!(full.stdout.ends_with(b",63,64]]]]]]"));
}

#[test]
fn layout_requires_a_bounded_count_and_reply() {
    for args in [
        &["--layout"][..],
        &["--layout", "0"],
        &["--layout", "65"],
        &["--layout", "1;2"],
        &["--layout", "2", "3"],
        &["--other"],
    ] {
        let output = invoke(args, "function layout() { return 1 } function panel() { return 'ok' }");
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    for source in
        ["const layout = () => 'a'.repeat(3501)", "function layout() { throw 1 }", "function layout() { for (;;) {} }"]
    {
        let output = invoke(&["--layout", "1"], source);
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
}
