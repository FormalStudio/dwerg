#![allow(clippy::unwrap_used, reason = "a missing fixture fails the test")]

use super::*;

#[test]
fn product_and_vendor_decide_the_switch() {
    use Noise::*;
    let pro = model("bluetooth:v004Cp2027d0100").unwrap();
    assert_eq!(pro.name, "AirPods Pro 3");
    assert_eq!(pro.art, "airpods_pro_3");
    assert_eq!(pro.modes, [Transparency, Adaptive, Cancelling]);
    assert_eq!(model("v004cp2028"), Some(pro));
    assert_eq!(model("v004Cp2014"), model("v004cp2024"));
    assert_eq!(model("v004Cp201b").unwrap().modes, [Transparency, Off, Adaptive, Cancelling]);
    assert_eq!(model("v004Cp200A").unwrap().modes, [Transparency, Off, Cancelling]);
    for product in ["2002", "200F", "2013", "2019"] {
        assert!(model(&format!("v004Cp{product}")).unwrap().modes.is_empty());
    }
    for product in ["200a", "201F", "202d"] {
        assert!(model(&format!("bluetooth:v004Cp{product}d0001")).unwrap().single);
    }
    for bad in ["AirPods Pro 3", "v1234p2027", "v004Cp202700", "v004Cp2027dxxxx", "v004CpAAAA", "v004Cp123é"] {
        assert_eq!(model(bad), None);
    }
}

#[test]
fn l2cap_uses_the_bluetooth_byte_order_and_classic_channel() {
    let peer = destination("12:34:56:ab:cd:EF").unwrap();
    assert_eq!(peer.address_family(), AddressFamily::BLUETOOTH);
    assert_eq!(peer.addr_len(), 14);
    // SAFETY: destination initialized all 14 bytes of the address.
    let bytes = unsafe { std::slice::from_raw_parts(peer.as_ptr().cast::<u8>(), 14) };
    assert_eq!(&bytes[2..], &[1, 16, 0xef, 0xcd, 0xab, 0x56, 0x34, 0x12, 0, 0, 0, 0]);
    for bad in ["", "12:34:56:78:9a", "+2:34:56:78:9a:bc", "12:34:56:78:9a:bc:", "00:00:00:00:00:00"] {
        assert!(destination(bad).is_err());
    }
}

#[test]
fn partial_or_invalid_packets_never_mix_the_previous_readings_with_new_ones() {
    let mut state = State::default();
    let model = model("v004cp2014").unwrap();
    let max = [4, 0, 4, 0, 4, 0, 1, 1, 1, 0, 2, 1];
    assert!(state.report(model, &max));
    assert_eq!(state.single, Some(Level { percent: 0, charging: false }));
    let before = state;
    let valid = [4, 0, 4, 0, 4, 0, 2, 2, 1, 54, 2, 1, 4, 1, 42, 1, 1];
    for n in 0..valid.len() {
        assert!(!state.report(model, &valid[..n]));
    }
    for (index, bad) in [(0, 0), (5, 1), (6, 8), (12, 2), (12, 9), (13, 0), (14, 101), (15, 123), (16, 0)] {
        let mut invalid = valid;
        invalid[index] = bad;
        assert!(!state.report(model, &invalid));
        assert_eq!(state, before);
    }
    assert!(state.report(model, &valid));
    assert_eq!(state.left, Some(Level { percent: 42, charging: true }));
}

#[test]
fn a_control_session_reports_buds_case_and_mode_without_confirming_its_own_writes() {
    async_io::block_on(async {
        let (host, pods) =
            net::socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
        for ack in [&[1, 0, 4, 0][..], &[4, 0, 4, 0, 43, 0]] {
            net::send(&pods, ack, SendFlags::NOSIGNAL).unwrap();
        }
        let channel = Channel::start(Async::new(host).unwrap()).await.unwrap();
        let packet = |expected: &[u8]| {
            let mut buffer = [0; 32];
            let (n, _) = net::recv(&pods, &mut buffer[..], RecvFlags::DONTWAIT).unwrap();
            assert_eq!(&buffer[..n], expected);
        };
        packet(&[0, 0, 4, 0, 1, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        packet(&[4, 0, 4, 0, 77, 0, 215, 0, 0, 0, 0, 0, 0, 0]);
        packet(&[4, 0, 4, 0, 15, 0, 255, 255, 255, 255, 255]);

        let pro2 = model("v004cp2014").unwrap();
        let mut state = State::default();
        let push = |data: &[u8]| assert_eq!(net::send(&pods, data, SendFlags::NOSIGNAL).unwrap(), data.len());
        // Pro 2 AAP battery capture. Right reports first.
        push(&[4, 0, 4, 0, 4, 0, 3, 2, 1, 100, 2, 1, 4, 1, 99, 1, 1, 8, 1, 17, 2, 1]);
        push(&[4, 0, 4, 0, 6, 0, 0, 2]);
        push(&[4, 0, 4, 0, 9, 0, 13, 3, 0, 0, 0]);
        for _ in 0..3 {
            channel.receive(pro2, &mut state).await.unwrap();
        }
        assert_eq!(state.right, Some(Level { percent: 100, charging: false }));
        assert_eq!(state.left, Some(Level { percent: 99, charging: true }));
        assert_eq!(state.case, Some(Level { percent: 17, charging: false }));
        assert_eq!(state.worn, Some(true));
        assert_eq!(state.noise, Some(Noise::Transparency));
        let pro3 = model("v004Cp2027").unwrap();
        assert_eq!(channel.set_noise(pro3, Noise::Off).await.unwrap_err().kind(), io::ErrorKind::Unsupported);
        channel.set_noise(pro3, Noise::Adaptive).await.unwrap();
        packet(&[4, 0, 4, 0, 9, 0, 13, 4, 0, 0, 0]);
        assert_eq!(state.noise, Some(Noise::Transparency));
        push(&[4, 0, 4, 0, 9, 0, 13, 99, 0, 0, 0]);
        push(&[4, 0, 4, 0, 9, 0, 13, 4, 0, 0, 0]);
        channel.receive(pro2, &mut state).await.unwrap();
        assert_eq!(state.noise, Some(Noise::Adaptive));
        push(&[4, 0, 4, 0, 6, 0, 2, 1]);
        push(&[4, 0, 4, 0, 4, 0, 2, 2, 1, 0, 4, 1, 8, 1, 0, 4, 1]);
        channel.receive(pro2, &mut state).await.unwrap();
        channel.receive(pro2, &mut state).await.unwrap();
        assert_eq!(state.worn, Some(false));
        assert_eq!(state.right, None);
        assert_eq!(state.case.unwrap().percent, 17);
        push(&[4, 0, 4, 0, 4, 0, 1, 4, 1, 3]);
        drop(pods);
        assert_eq!(channel.receive(pro2, &mut state).await.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(state.left.unwrap().percent, 99);
    });
}

fn pair() -> (Channel, Channel) {
    let (a, b) = net::socketpair(AddressFamily::UNIX, SocketType::SEQPACKET, SocketFlags::CLOEXEC, None).unwrap();
    (
        Channel(Async::new(a).unwrap(), RefCell::default(), None),
        Channel(Async::new(b).unwrap(), RefCell::default(), None),
    )
}

#[test]
fn an_older_mode_and_a_battery_report_cannot_confirm_a_later_request() {
    use Noise::*;
    let (channel, peer) = pair();
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2028").unwrap();
    let mut state = State { noise: Some(Transparency), ..State::default() };
    let report = |confirmed: State, pending, held: bool| {
        assert!(!held);
        updates.try_send((confirmed, pending)).unwrap();
    };
    let simulate = async {
        let mut observed = State::default();
        for mode in [Adaptive, Cancelling] {
            send.send(Command::Noise(mode)).await.unwrap();
            let (confirmed, pending) = replies.recv().await.unwrap();
            assert_eq!(confirmed.noise, Some(Transparency));
            assert_eq!(pending, Some(mode));
            assert!(peer.receive(model, &mut observed).await.unwrap());
            assert_eq!(observed.noise, Some(mode));
        }
        peer.set_noise(model, Adaptive).await.unwrap();
        peer.send(&[4, 0, 4, 0, 4, 0, 1, 4, 1, 42, 2, 1]).await.unwrap();
        for _ in 0..2 {
            let (confirmed, pending) = replies.recv().await.unwrap();
            assert_eq!(confirmed.noise, Some(Adaptive));
            assert_eq!(pending, Some(Cancelling));
        }
        peer.set_noise(model, Cancelling).await.unwrap();
        let (confirmed, pending) = replies.recv().await.unwrap();
        assert_eq!(confirmed.noise, Some(Cancelling));
        assert_eq!(pending, None);
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let listen = channel.follow(model, &commands, &mut state, &report, CONFIRM);
        futures_lite::future::zip(listen, simulate).await.0
    }))
    .unwrap();
}

#[test]
fn an_unanswered_request_expires_and_taking_buds_out_blocks_controls() {
    use Noise::*;
    assert_eq!(CONFIRM, Duration::from_secs(2));
    let (channel, peer) = pair();
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2027").unwrap();
    let mut state = State { noise: Some(Adaptive), ..State::default() };
    let report = |confirmed: State, pending, _| updates.try_send((confirmed, pending)).unwrap();
    let simulate = async {
        send.send(Command::Noise(Transparency)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().1, Some(Transparency));
        let (confirmed, pending) = replies.recv().await.unwrap();
        assert_eq!(confirmed.noise, Some(Adaptive));
        assert!(confirmed.unanswered);
        assert_eq!(pending, None);
        let mut seen = State::default();
        peer.receive(model, &mut seen).await.unwrap();
        assert_eq!(seen.noise, Some(Transparency));
        peer.send(&[4, 0, 4, 0, 6, 0, 1, 2]).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().0.worn, Some(false));
        send.send(Command::Noise(Cancelling)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().1, None);
        assert_eq!(net::recv(peer.0.get_ref(), &mut [0u8; 16][..], RecvFlags::DONTWAIT), Err(rustix::io::Errno::AGAIN));
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let listen = channel.follow(model, &commands, &mut state, &report, Duration::from_millis(10));
        futures_lite::future::zip(listen, simulate).await.0
    }))
    .unwrap();
}

#[test]
fn control_is_held_after_three_unsuccessful_attempts_including_a_silent_peer() {
    use std::cell::Cell;
    assert_eq!(RETRIES, [Duration::from_secs(1), Duration::from_secs(4)]);
    let attempts = Cell::new(0);
    let held = Cell::new(false);
    let (channel, _silent) = pair();
    let mut first = Some(channel);
    let connect = || {
        attempts.set(attempts.get() + 1);
        std::future::ready(first.take().ok_or_else(|| io::ErrorKind::ConnectionRefused.into()))
    };
    let (_send, commands) = async_channel::unbounded();
    let report = |_, pending: Option<Noise>, occupied| {
        assert_eq!(pending, None);
        held.set(occupied);
    };
    async_io::block_on(run(
        connect,
        model("v004cp2027").unwrap(),
        commands,
        report,
        [Duration::ZERO; 2],
        Duration::from_millis(10),
    ));
    assert_eq!(attempts.get(), 3);
    assert!(held.get());
}

#[test]
fn a_link_lost_with_a_pending_write_reconnects_without_replaying_it() {
    let (first, old) = pair();
    let (second, new) = pair();
    let mut sockets = [first, second].into_iter();
    let connect = || std::future::ready(Ok(sockets.next().unwrap()));
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2027").unwrap();
    let report = |confirmed: State, pending, held: bool| {
        assert!(!held);
        updates.try_send((confirmed.noise, pending)).unwrap();
    };
    let simulate = async move {
        old.set_noise(model, Noise::Adaptive).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), (Some(Noise::Adaptive), None));
        send.send(Command::Noise(Noise::Cancelling)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), (Some(Noise::Adaptive), Some(Noise::Cancelling)));
        old.receive(model, &mut State::default()).await.unwrap();
        drop(old);
        assert_eq!(replies.recv().await.unwrap(), (None, None));
        send.send(Command::Noise(Noise::Transparency)).await.unwrap();
        new.set_noise(model, Noise::Cancelling).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), (Some(Noise::Cancelling), None));
        assert_eq!(net::recv(new.0.get_ref(), &mut [0u8; 16][..], RecvFlags::DONTWAIT), Err(rustix::io::Errno::AGAIN));
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let session = run(connect, model, commands, report, RETRIES, CONNECT);
        futures_lite::future::zip(session, simulate).await;
        Ok(())
    }))
    .unwrap();
}

#[test]
fn advanced_controls_require_both_a_capable_model_and_a_valid_report() {
    use crate::headphones::Setting;
    let mut state = State::default();
    let pro = model("v004cp2014").unwrap();
    let plain = model("v004cp2019").unwrap();
    let max = model("v004cp201f").unwrap();
    let setting = |id, value| [4, 0, 4, 0, 9, 0, id, value, 0, 0, 0];
    assert!(!state.advanced.accepts(Setting::Adaptive(75)));
    assert!(!state.report(plain, &setting(0x2e, 75)));
    assert!(!state.report(plain, &setting(0x1b, 1)));
    assert!(!state.report(max, &setting(0x1b, 1)));
    assert!(!state.report(max, &setting(0x26, 2)));
    for (id, value) in [(0x2e, 101), (0x1b, 0), (0x26, 3), (0x1b, 255), (0x26, 0)] {
        assert!(!state.report(pro, &setting(id, value)));
    }
    assert!(!state.report(pro, &setting(0x2e, 75)[..10]));
    assert_eq!(state.advanced, Advanced::default());
    assert!(state.report(plain, &setting(0x26, 1)));
    assert_eq!(state.advanced.personalised, Some(true));
    assert!(state.report(pro, &setting(0x2e, 0)));
    assert!(state.advanced.accepts(Setting::Adaptive(100)));
    assert!(!state.advanced.accepts(Setting::Adaptive(101)));
    assert!(!state.advanced.accepts(Setting::OneBud(false)));
}

#[test]
fn each_advanced_write_waits_for_its_own_setting_and_value() {
    use crate::headphones::Setting;
    let (channel, peer) = pair();
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2028").unwrap();
    let mut state = State::default();
    let report = |confirmed: State, _, _| updates.try_send(confirmed.advanced).unwrap();
    let simulate = async {
        let packet = |id, value| [4, 0, 4, 0, 9, 0, id, value, 0, 0, 0];
        for (setting, id, old, new) in [
            (Setting::Adaptive(100), 0x2e, 22, 100),
            (Setting::OneBud(false), 0x1b, 1, 2),
            (Setting::Personalised(true), 0x26, 2, 1),
        ] {
            peer.send(&packet(id, old)).await.unwrap();
            let previous = replies.recv().await.unwrap();
            assert!(previous.accepts(setting));
            send.send(Command::Setting(setting)).await.unwrap();
            let pending = Advanced { pending: Some(setting), ..previous };
            assert_eq!(replies.recv().await.unwrap(), pending);
            let mut raw = [0; 24];
            let (n, _) = peer.0.read_with(|fd| Ok(net::recv(fd, &mut raw[..], RecvFlags::empty())?)).await.unwrap();
            assert_eq!(&raw[..n], packet(id, new));
            for other in [packet(0x0d, 2), packet(id, old)] {
                peer.send(&other).await.unwrap();
                assert_eq!(replies.recv().await.unwrap(), pending);
            }
            peer.send(&packet(id, new)).await.unwrap();
            let confirmed = replies.recv().await.unwrap();
            assert_eq!(confirmed.pending, None);
            assert_eq!(confirmed.unanswered, None);
            match setting {
                Setting::Adaptive(value) => assert_eq!(confirmed.adaptive, Some(value)),
                Setting::OneBud(on) => assert_eq!(confirmed.one_bud, Some(on)),
                Setting::Personalised(on) => assert_eq!(confirmed.personalised, Some(on)),
            }
        }
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let listen = channel.follow(model, &commands, &mut state, &report, CONFIRM);
        futures_lite::future::zip(listen, simulate).await.0
    }))
    .unwrap();
}

#[test]
fn an_unanswered_advanced_write_accepts_a_late_confirmation() {
    use crate::headphones::Setting;
    let (channel, peer) = pair();
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2014").unwrap();
    let mut state = State::default();
    let report = |confirmed: State, _, _| updates.try_send(confirmed.advanced).unwrap();
    let simulate = async {
        let change = Setting::OneBud(true);
        peer.send(&[4, 0, 4, 0, 9, 0, 0x1b, 2, 0, 0, 0]).await.unwrap();
        let initial = replies.recv().await.unwrap();
        send.send(Command::Setting(change)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().pending, Some(change));
        let expired = Advanced { unanswered: Some(change), ..initial };
        assert_eq!(replies.recv().await.unwrap(), expired);
        peer.send(&[4, 0, 4, 0, 6, 0, 1, 2]).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), expired);
        peer.send(&[4, 0, 4, 0, 9, 0, 0x1b, 1, 0, 0, 0]).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), Advanced { one_bud: Some(true), ..initial });
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let listen = channel.follow(model, &commands, &mut state, &report, Duration::from_millis(10));
        futures_lite::future::zip(listen, simulate).await.0
    }))
    .unwrap();
}

#[test]
fn a_reconnection_clears_the_previous_advanced_request() {
    let (first, old) = pair();
    let (second, new) = pair();
    let mut sockets = [first, second].into_iter();
    let connect = || std::future::ready(Ok(sockets.next().unwrap()));
    let (send, commands) = async_channel::unbounded();
    let (updates, replies) = async_channel::unbounded();
    let model = model("v004cp2027").unwrap();
    let report = |confirmed: State, _, held: bool| {
        assert!(!held);
        updates.try_send(confirmed.advanced).unwrap();
    };
    let simulate = async move {
        old.send(&[4, 0, 4, 0, 9, 0, 0x1b, 2, 0, 0, 0]).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().one_bud, Some(false));
        let change = crate::headphones::Setting::OneBud(true);
        send.send(Command::Setting(change)).await.unwrap();
        assert_eq!(replies.recv().await.unwrap().pending, Some(change));
        old.receive(model, &mut State::default()).await.unwrap();
        drop(old);
        assert_eq!(replies.recv().await.unwrap(), Advanced::default());
        new.send(&[4, 0, 4, 0, 9, 0, 0x1b, 1, 0, 0, 0]).await.unwrap();
        assert_eq!(replies.recv().await.unwrap(), Advanced { one_bud: Some(true), ..Default::default() });
        assert_eq!(net::recv(new.0.get_ref(), &mut [0u8; 16][..], RecvFlags::DONTWAIT), Err(rustix::io::Errno::AGAIN));
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(3), async {
        let session = run(connect, model, commands, report, RETRIES, CONNECT);
        futures_lite::future::zip(session, simulate).await;
        Ok(())
    }))
    .unwrap();
}

#[test]
fn the_single_worn_pro_3_bud_survives_early_delivery_before_the_feature_ack() {
    async_io::block_on(async {
        let (host, pods) = pair();
        pods.send(&[1, 0, 4, 0]).await.unwrap();
        // Right bud in use, left and case offline, from a Pro 3.
        pods.send(&[4, 0, 4, 0, 4, 0, 3, 2, 1, 80, 2, 1, 4, 1, 0, 4, 1, 8, 1, 0, 4, 1]).await.unwrap();
        let reply = async {
            let mut raw = [0; 32];
            for opcode in [1, 77] {
                pods.0.read_with(|fd| Ok(net::recv(fd, &mut raw[..], RecvFlags::empty())?)).await.unwrap();
                assert_eq!(raw[4], opcode);
            }
            Timer::after(Duration::from_millis(10)).await;
            assert_eq!(net::recv(pods.0.get_ref(), &mut raw[..], RecvFlags::DONTWAIT), Err(rustix::io::Errno::AGAIN));
            pods.send(&[4, 0, 4, 0, 43, 0]).await.unwrap();
            let (n, _) = pods.0.read_with(|fd| Ok(net::recv(fd, &mut raw[..], RecvFlags::empty())?)).await.unwrap();
            assert_eq!(&raw[..n], NOTIFICATIONS);
            pods.send(&[4, 0, 4, 0, 9, 0, 13, 3, 0, 0, 0]).await.unwrap();
        };
        let host = futures_lite::future::zip(Channel::start(host.0), reply).await.0.unwrap();
        let mut state = State::default();
        until(Instant::now() + Duration::from_secs(1), host.receive(model("v004cp2027").unwrap(), &mut state))
            .await
            .unwrap();
        assert_eq!(state.right, Some(Level { percent: 80, charging: false }));
        assert_eq!((state.left, state.case), (None, None));
        host.receive(model("v004cp2027").unwrap(), &mut state).await.unwrap();
        assert_eq!(state.noise, Some(Noise::Transparency));
    });
}

#[test]
fn a_mode_without_battery_gets_another_subscription() {
    let (channel, peer) = pair();
    let (send, commands) = async_channel::unbounded();
    let model = model("v004cp2027").unwrap();
    let mut state = State { noise: Some(Noise::Transparency), ..State::default() };
    let simulate = async move {
        let mut bytes = [0; 32];
        let (n, _) = peer.0.read_with(|fd| Ok(net::recv(fd, &mut bytes[..], RecvFlags::empty())?)).await.unwrap();
        assert_eq!(&bytes[..n], NOTIFICATIONS);
        send.close();
    };
    async_io::block_on(until(Instant::now() + Duration::from_secs(5), async {
        let listen = channel.follow(model, &commands, &mut state, &|_, _, _| {}, CONFIRM);
        futures_lite::future::zip(listen, simulate).await.0
    }))
    .unwrap();
}
