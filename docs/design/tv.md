# The desktop on a TV

Pick a TV in quick settings and the whole desktop is on it, with its sound. Over Google Cast, and over AirPlay where a TV has no Cast.
A package of its own, on top of 3B (the cast), 3F (recording) and 3N ([private windows](private-sharing.md)).

## In short

* **Cast comes first.** It needs no code on the TV, its protocol is open source, and the owner's TV has its mirroring receiver. AirPlay is second, in the same crate and behind the same calls.
* **Dwerg speaks both itself, in Rust.** A new crate, `crates/dwerg-tv`, finds TVs and sends them packets. Google's C++ library is read and not linked.
* **A Cast receiver proves that it is one** on its own TLS connection, before anything is launched or offered.
* **AirPlay is built without FairPlay.** The owner's Sony offers what that needs: a screen, HomeKit's pairing and CoreUtils encryption. It is a candidate until a session has run on it.
* **The picture is the one others may see.** The compositor's source for recordings already covers private windows, and nothing here shows them. The encoder is the recorder's.
* **It mirrors one display,** at 1920 by 1080 and up to 60 frames a second. A TV as a display of its own comes later.
* **The sound moves to the TV** and comes back when it ends, also when the shell dies. The user's chosen output is never overwritten.
* **Lock and pause cut at once:** nothing that waits is sent after it.

## What was read

The TV is a Sony BRAVIA XR-55A80L with Android TV. It was asked from the MacBook on 2 January 2027, with questions that only read: mDNS, AirPlay's `GET /info`, and Cast's `GET_STATUS` and `GET_APP_AVAILABILITY`. Nothing was started on it, paired with it or shown on it.

| Source | Version | Licence | Used for |
| --- | --- | --- | --- |
| [openscreen](https://chromium.googlesource.com/openscreen), Google's Cast | `7113726`, 2026-12-29 | BSD-3-Clause | the facts of Cast. Code may be taken with its notice |
| [sccast](https://github.com/obook/sccast), a Cast sender in Rust | `2d1b1ac`, 2026-11-24 | MIT | code to port with its notice, `src/mirror`. It has mirrored to a Sharp Android TV and a Nest Hub |
| [omacast](https://github.com/Aphrodine-wq/omacast), another one | `a2a7d77`, 2026-09-15 | MIT | the channel and its messages, `crates/core/src/cast`. The quotes from openscreen in `frame_crypto.rs:9` and `proto.rs:9` stay out |
| [cast-streaming-probe](https://github.com/aizaimosaou/cast-streaming-probe) | `e7da27e`, 2026-12-29 | MIT | measured delays |
| [pyatv](https://github.com/postlund/pyatv), AirPlay in Python | `b277a4c`, 2026-06-19 | MIT | pairing and its keys. Code may be taken with its notice |
| [airplay-spec](https://github.com/openairplay/airplay-spec) | `00063da`, 2020-07-21 | none given | facts only: names of bits, form of the packets |
| [doubletake](https://github.com/omarroth/doubletake), an AirPlay sender in Go | `456ae03`, 2026-12-25 | LGPL-3.0 | behaviour only, from its code and issues. No line is copied or translated |
| [WirePlumber](https://github.com/PipeWire/wireplumber/tree/0.5.21) | 0.5.21, as in Arch | MIT | how the default output is chosen |
| `apple-ave.rst` of [Aurora's kernel](https://github.com/aurora-silicon/linux) | `f861e2f`, 2027-01-01 | GPL-2.0 | facts about Apple's encoder |

### Google Cast

| Fact | Where |
| --- | --- |
| A TV is found as `_googlecast._tcp`. Its record has the port (8009), `fn` (the name), `md` (the model) and `id`. This TV answers a question to the multicast address and not one sent to itself | asked |
| The channel is TLS with a certificate that the TV signed itself, and protobuf messages with a length before each. Ping and pong go about every 5 s | openscreen `cast/common/channel`, omacast `docs/protocol-notes.md` |
| The mirroring app `0F5096E8` is available on this TV. The one for sound alone, `85CDB22F`, is not | asked |
| Once it is launched, the session is agreed on in the namespace `urn:x-cast:com.google.cast.webrtc`: OFFER with each stream's codec, rate, key and number, ANSWER with the UDP port, what was chosen, and optional limits (`maxDimensions`, `maxPixelsPerSecond`, `maxBitRate`, `maxDelay`) | openscreen `cast/streaming/public/{offer,answer}_messages.h` |
| A receiver must take Opus if it has sound and VP8 if it has a picture. H.264 is what senders use, and the ANSWER's `sendIndexes` says what was taken. A Sharp TV took the picture alone | openscreen `cast/protocol/streaming_session_protocol.md`, sccast `src/mirror/offer.rs:139` |
| The receiver proves itself in the namespace `urn:x-cast:com.google.cast.tp.deviceauth`: a signature over our nonce and the certificate of this TLS connection, and the chain of the certificate that signed | openscreen `cast/sender/channel/cast_auth_util.cc` |
| A frame is encrypted with AES-128-CTR. The nonce is the frame's number in bytes 8 to 11, XOR the mask from the OFFER | openscreen `cast/streaming/impl/frame_crypto.cc` |
| Frames go as RTP with a header of their own, in packets of at most 1472 bytes over IPv4 and 1452 over IPv6. The TV answers with RTCP: up to which frame it has all, which packets are missing, and when it needs a key frame | openscreen `cast/streaming/impl` (`rtp_defines.h`, `compound_rtcp_parser.cc`) |
| The TV plays each frame a fixed time after its capture: 400 ms unless the OFFER says otherwise. The limit is 1500 ms, and it can be changed while it runs | openscreen `cast/streaming/public/constants.h` |
| A speaker followed that value down to 20 ms, and was about 66 ms later than asked. A Sharp TV was 153 ms behind at 1080p30, by 20 ms more or less | cast-streaming-probe, sccast |
| Google's own sender mirrors at 1080p at most, with 300 kbit/s to 10 Mbit/s | openscreen `cast/streaming/public/{capture_recommendations,constants}.h` |
| A receiver ends a session after 15 s without a packet. A Sender Report each 500 ms keeps it, also while the picture is still. PONG only answers | openscreen `streaming_session_protocol.md`, "Keep Alive" |
| LAUNCH can be answered with LAUNCH_STATUS first, which has no session in it. The RECEIVER_STATUS after it has | openscreen `streaming_session_protocol.md`, "LAUNCH_STATUS" |
| A receiver skips frames that were given up once a later key frame is there | openscreen `cast/streaming/impl/receiver_impl.cc:165` |

**No app of our own has to be registered with Google.** sccast mirrors with the built-in one, and the receivers do not check the sender.

**Not openscreen as a library.** It is C++ with Chromium's build (gn, BoringSSL) and no stable C interface. Dwerg needs the sender of one kind of session. So sccast's streaming is ported without GStreamer and omacast's channel without tokio and ring, and their constants are checked against openscreen. Neither checks the receiver, which is added.

### AirPlay, from the TV's own bits

The TV answers `GET /info` on port 7000 before any pairing: `features` 111410515363728080, which is `0x18BCF46007F8AD0`, `statusFlags` `0x644`, AirTunes 377.40.00, AirPlay SDK 3.6.0.72. Its mDNS record has the same two values (`features=0x7F8AD0,0x18BCF46`, `flags=0x644`). The names of the bits are airplay-spec's, since Apple publishes none.

**The bits say what a receiver offers, and not what it demands.** That is known only after a session.

| Bit | Name | This TV | What it offers |
| --- | --- | --- | --- |
| 7 | Screen | **on** | a mirrored desktop |
| 9 | Audio | on | sound |
| 18 to 21 | AudioFormat1 to 4 | on | PCM, ALAC, AAC-LC and AAC-ELD at 44.1 kHz. They count because this TV sends no `supportedFormats` |
| 12 | FPSAPv2pt5_AES_GCM | **off** | FairPlay with AES-GCM |
| 14 | Authentication4, FairPlay | **off** | FairPlay's handshake |
| 23 | Authentication1, RSA | off | the old key of AirPort |
| 27 | SupportsLegacyPairing | off | the pairing before HomeKit's |
| 38, 43, 46, 48 | CoreUtils pairing and encryption, system, HomeKit and transient pairing | on | HomeKit's pairing, and streams whose keys come from it |
| 41 | SupportsPTP | on | see "Timing" below |
| 51 | SupportsUnifiedPairSetupAndMFi | on | a proof that Apple licensed it, for senders that check it |
| status 9 | OneTimePairingRequired | on | it shows a code for a new computer |
| status 10 | DeviceWasSetupForHKAccessControl | on | it was added to a Home once. What that refuses is not known |

To check it: `0x18BCF46007F8AD0 >> 14 & 1` and `>> 12 & 1` are 0, `>> 7 & 1` is 1.

**Which receivers are taken:** bit 7, and one of 38, 43, 46 and 48 for the pairing and CoreUtils encryption. Bits 12 and 14 decide nothing, since a receiver can offer both ways. [doubletake](https://github.com/omarroth/doubletake/blob/456ae03/internal/airplay/compatibility.go#L75-L93) chooses so too: an encrypted connection and a CoreUtils bit give streams without FairPlay. One without bit 7 is a speaker and is not listed. One that refuses the session gets "can't show this desktop", with its answer in the log.

**What is known of this model's family:** a Sony KD-65X77L with the same `features` and AirTunes version, but another SDK and `statusFlags` `0x244`, was paired with its code ([doubletake 102](https://github.com/omarroth/doubletake/issues/102), 2026-12-27) and mirrored to at 1080p and 60 frames a second ([103](https://github.com/omarroth/doubletake/issues/103)). That no FairPlay was used is our reading of the code. The issues do not say it.

**FairPlay stays out.** No sender's implementation of its handshake (`/fp-setup`) with a permissive licence was found:

| Implementation | Licence | |
| --- | --- | --- |
| `playfair`, in [RPiPlay](https://github.com/FD-/RPiPlay/blob/master/lib/playfair/LICENSE.md) and [UxPlay](https://github.com/FDH2/UxPlay/blob/master/lib/playfair/LICENSE.md) | GPL-3.0, in its own folder | the receiving side only |
| doubletake, `fairplay*.go` | LGPL-3.0. It may be combined with other programs under the conditions of its section 4, and that gives no port under MIT | its author says it was reverse engineered from Apple's own and keeps Apple's constants ([issue 59](https://github.com/omarroth/doubletake/issues/59)) |

The handshake authenticates a mirroring session. Films that Apple protects are another thing, and are out as well. Receivers that insist on the handshake can not be used. Whether Apple TVs and Macs do is not known, and Dwerg promises neither.

| Fact | Where |
| --- | --- |
| `POST /pair-pin-start` shows the code. `/pair-setup` is SRP-6a with 3072 bits, SHA-512, the name `Pair-Setup` and the code, then both sides exchange Ed25519 keys. `/pair-verify` uses those keys afterwards, without a code. Requests have `X-Apple-HKP: 3` | pyatv `protocols/airplay/auth/hap.py`, `auth/hap_srp.py` |
| After that all requests are encrypted with ChaCha20-Poly1305. The keys are HKDF-SHA512 of the shared secret, with `Control-Salt` and `Control-Write-Encryption-Key` or `Control-Read-Encryption-Key` | pyatv `protocols/airplay` |
| The session is RTSP with binary property lists, in the order [below](#the-order-of-an-airplay-session). `POST /feedback` goes every 2 s. The TV sends requests back on the event connection, `forceKeyFrame` among them, and they have to be answered | doubletake, behaviour |
| The picture is H.264 over TCP. Each frame has a header of 128 bytes with size, kind and time. The parameter sets go in a packet of their own, and a heartbeat goes each second | airplay-spec `screen_mirroring/stream_packets.md` |
| The picture's key is HKDF-SHA512 of the secret from `/pair-verify`, with `DataStream-Salt` followed by the stream's number, and `DataStream-Output-Encryption-Key`. ChaCha20-Poly1305 covers the frame, with the header as what is signed | pyatv for the keys, doubletake for the behaviour |
| The sound is RTP over UDP, in ALAC at 44.1 kHz, with a key of its own that the SETUP of stream 96 carries. A packet each second ties its time to the clock | doubletake, behaviour |
| **Timing:** AirTunes 377.40 has bit 41 on and then answers a SETUP with PTP without a clock. With NTP this Sony, LG, Samsung and Philips start | doubletake 96, 99, 102 |
| **The end:** a TEARDOWN of the whole session makes this Sony start its AirPlay again, and it is silent for up to 60 s. A TEARDOWN that names the streams, then closing the connection, does not (12 of 12 quick restarts) | doubletake 102 |
| Writes to that Sony stall for about 0.1 s every 10 s, for a reason that was not found. One such write is no reason to lower the bit rate | [doubletake 103](https://github.com/omarroth/doubletake/issues/103) |

### Encoders

| Fact | Where |
| --- | --- |
| **Apple's encoder has a Linux driver,** unlike what the plan of this run says: `apple_ave`, a V4L2 memory-to-memory encoder, in Aurora's kernel. The MacBook runs 7.4.0-aurora26 and has it loaded, as `apple-ave` | `apple-ave.rst`, and seen there |
| H.264 up to High and HEVC, from NV12, M1 to M6, up to 4K at 64 frames a second. The M3 Max with 14 cores can not encode | `apple-ave.rst` |
| The bit rate changes while it runs, and a key frame can be forced, except with some firmwares of the M5. The default is VBR. With the firmware of macOS 13.5 it is constant quality, and a bit rate counts only once `video_bitrate_mode` is set. ffmpeg does not set it | `apple-ave.rst` |
| The firmware holds up to five frames, which are 83 ms at 60 a second. An encoder runs two streams at a time, or one with the firmware of macOS 13.5. One more gets `EBUSY` | `apple-ave.rst` |
| On other machines ffmpeg reaches a hardware encoder by NVENC, VA-API or Vulkan. The MacBook's ffmpeg has all of these and `libx264` | `ffmpeg -encoders` there. Which one works on g815 was not asked |

## What the user sees

| Place | |
| --- | --- |
| Quick settings, tile `tv` | "TV", off, or the TV's name while the desktop is on it. A click opens the menu, and while it is on ends it. Its arrow then opens the menu, with Pause or Continue (Cast) and Stop |
| Its menu | the TVs by name, as they are found. It looks for them while the menu is open and never otherwise. With none after 5 s: "No TVs found", and it goes on looking |
| A click on a TV | the row says "Connecting". The picture is there without another question: the click was the answer |
| A TV with both protocols | one row. Cast is used. AirPlay is tried next only when the TV refuses the launch or the OFFER: never after a failed check of who it is, after Cancel, or when another sender took over |
| A TV that wants a code | a dialog: "Enter the code shown on “Living Room”", four digits, Cancel and Connect. Once for each TV. A wrong code says so, and the TV shows a new one |
| An AirPlay receiver with a screen that the rule above leaves out, and no Cast | a grey row with "Not supported" |
| While it is on | an item of its own in the panel, `Item::Tv`, beside the one for sharing: the TV's sign, its name as the tooltip, and a press stops it. The sharing item goes on ending the portal's shares alone, and neither touches the other |
| It failed or ended by itself | one notification: "“Living Room” did not answer", "“Living Room” could not prove that it is a Cast device", "“Living Room” can't show this desktop", "“Living Room” ended it", or "The connection to “Living Room” was lost" |

**Names come from the network.** They go through `text::one_line` as the names of monitors do, and a TV is known by its `id` or `deviceid`, never by its name.

### Which picture

* **The display whose quick settings were opened,** the whole of it, with the pointer. When it goes, the session stops, with the notification "The display on “Living Room” was disconnected". It never changes to another by itself: that one may show something else.
* **1920 by 1080,** fitted with black at the sides, as a [mirror](displays.md#apps) is. A smaller limit in the ANSWER wins. Text from a display of 2560 by 1440 is softer on the TV. 4K needs HEVC on most receivers and is left for later.
* **60 frames a second,** or what the ANSWER's `maxDimensions.frameRate`, `maxPixelsPerSecond` and AirPlay's `maxFPS` allow (this TV says 60). If the encoder can not keep up, 30.
* **Nothing moves on the desktop.** The TV is no output in the model, so no window and no app hears of it.
* **Mirrored first.** A display of its own needs an output without a connector in the compositor, its place in the layout and in Settings. None of that is needed to have "the whole desktop" on the TV, and the sending half stays the same for it.

### Private windows and protected films

The source is `recording_source` of `dwerg_desktop_v1` (version 9), whose every frame covers private windows and their popups. The shell's own notices are not in it. That holds always: there is no switch, no exception for the TV and no preview of its picture.

A film that a browser decodes in software is an ordinary picture, and goes to the TV like the rest. Dwerg does not claim otherwise to a receiver.

### The sound

It moves to the TV, as on a Mac. While the session has sound there is an output with the TV's name in the sound menu, it is the one in use, and the speakers are silent. The volume keys change it in the samples, and the TV's own volume stays as it is.

| | What is heard |
| --- | --- |
| The user stops it | what plays goes on from the output that was chosen before |
| It ends another way: lock with AirPlay, the TV, the network, the shell dies | the output goes as headphones that are pulled out. WirePlumber pauses the players it knows (`linking.pause-playback`, on unless the user changed it), and the rest goes on from the output chosen before |
| The user picks another output meanwhile | that one, and the TV goes silent. The picture stays. Picking the TV in Dwerg's menu brings the sound back to it |
| An app that was given an output of its own, or that refuses to be moved | stays where it is |
| Lock or Pause with Cast | nothing, here or on the TV |
| The TV takes no sound (no index of it in `sendIndexes`, or no ALAC in AirPlay) | everything stays as it was. No output is made |
| WirePlumber or [the hook](#the-output-and-its-hook) is missing | the speakers go on, and the TV plays the same a few hundred milliseconds later: an echo. Who does not want it mutes the speakers, and the TV keeps its sound |

### What ends it

| | |
| --- | --- |
| The user | the tile, Stop in its menu, the item in the panel, logging out. The TV goes back to its home screen |
| The TV | its remote, another app or another sender. Cast says it with `CLOSE` or a status without our session, also when another sender runs the same app. AirPlay closes the connection. No second try |
| The display | it was unplugged or turned off: see above |
| The network | Cast: 5 s without RTCP. AirPlay: 5 s without an answer to `/feedback`. Then it ends with the notification. It does not connect again by itself, or the desktop would appear on a TV that somebody else uses by then |
| Lock | Cast goes on with a black picture and no sound, and comes back after unlocking. AirPlay ends, and its notification says so after unlocking |
| Pause | as with lock, until Continue. AirPlay has no Pause |
| Sleep, the lid, logging out | it ends before the machine sleeps, and does not come back after it |

### Lock and pause

The cut is when the shell hears `locked` or Pause is pressed. After it no picture or sound of the session is given to the network:

1. `Session::hide` closes the gate that each send passes. It drops frames and sound that wait, frames that were sent in part, and everything kept for sending again.
2. The film is cut: its encoder is dropped, or its process killed, without the last picture and the draining that a recording gets. Without it `dwerg-film` would also repeat the last picture each 500 ms.
3. **Cast** sends a black key frame, and goes on until the TV has it: see below.
4. **AirPlay** closes the picture's TCP connection with `SO_LINGER` 0, so that the kernel drops what it holds and sends nothing again. A black frame would have to wait behind those bytes. So the session ends: TEARDOWN with its streams named, then the other connections, for 1 s at most and not on the shell's thread.
5. `Session::show` comes after the old film's thread has ended. A new film starts with a key frame, and nothing before that is taken.

A lock while it still connects ends it.

**The gate never waits for the network.** All sockets are nonblocking. The gate's lock is held for one `send` that returns at once. At `EWOULDBLOCK` the sender lets go of it, waits with `poll` outside, and then takes it again and looks whether its frame still belongs to the present run. `hide` starts a new run, so a write that was waiting finds itself out of date and is dropped. So a TV that has stopped reading can not keep the shell from the reset.

**The black frame must arrive.** It is the last frame of the picture, and if it is lost as a whole, no later number shows the TV that there is a gap. Reports would then keep the session alive with the desktop on it.

* Two black key frames are made when the session starts, with different `idr_pic_id`, by an encoder of its own and without a capture. Only the encoded bytes are kept. Each gets its number, its time and its encryption when it is sent.
* A frame gets its number when its first packet goes out, so the black one comes right after what was sent, and a receiver skips what was given up.
* After the cut only black frames can be sent again. Every 200 ms another one goes out under a new number, the two in turn, until the RTCP of the *picture's* stream confirms one. That of the sound and reports in general do not count.
* Without that after 2 s the session ends: STOP for our session, the connection closed, `Ended(Lost)`.
* If the TV asks for a key frame while it is hidden, it gets a black one.

**What can still be seen:** what the receiver has. With Cast that is the playout delay, 200 ms as offered, counted from when the black frame *arrives*. With AirPlay it is the 250 ms of the SETUP, and then whatever the TV does at a closed connection. How long a TV that is cut off from the network shows its last picture is up to the TV, and no delay that Dwerg asks for limits it. Packets that the network card already had can not be called back either. Cast's send buffer is 64 KiB at most for that reason.

## The parts

| Part | Where | Does |
| --- | --- | --- |
| Discovery | `crates/dwerg-tv/src/find.rs` | both service types with the crate `mdns-sd` 0.23 (Apache-2.0 or MIT). Joins what has the same address into one row. The address joins rows and proves nothing: a pairing belongs to AirPlay's `deviceid` and key |
| Cast | `crates/dwerg-tv/src/cast/{channel,message,auth,session,rtp,rtcp,crypt}.rs` | ported from sccast and omacast, with their notices in the head of each file and their licences in the crate. `auth.rs` is written from openscreen, with its notice |
| AirPlay | `crates/dwerg-tv/src/airplay/{info,pair,channel,session,picture,sound,clock}.rs` | written from the facts above |
| The sound | `crates/dwerg-tv/src/{sink,monitor}.rs` | the output and, without the hook, the capture stream. With the crate `pipewire` that the portal uses. The session makes Opus at 48 kHz of it for Cast, and ALAC at 44.1 kHz for AirPlay |
| The hook | `packaging/wireplumber/{dwerg-tv.lua,50-dwerg-tv.conf}` | has WirePlumber choose the output |
| Frames and encoder | `crates/dwerg-film`, extended by `tv-cast` | H.264 from `recording_source` |
| Joining them | `crates/dwerg-shell/src/tv.rs` | starts film, sound and session, keeps the pairings, hides and ends all three together |
| Tile and menu | `crates/dwerg-shell/src/quick/{tiles,menu}.rs` | `What::Tv`, `"tv"` in the settings' list |
| Code | `crates/dwerg-shell/src/dialogs/pairing.rs` | the dialog that Bluetooth has, with four digits |
| Panel | `crates/dwerg-shell/src/panel` | `Item::Tv` and `model.tv`. Its stop works when the network does not |

**Avahi is not used.** `dwerg-services` asks it for printers, but on the MacBook it does not run, and a TV has to be found there.

### The calls

`dwerg-tv` knows no Wayland, no GPU and no window. So its tests need no desktop.

```rust
pub struct Tv { pub id: String, pub name: String, pub ways: Vec<Way> }  // Way::Cast(addr), Way::AirPlay(addr), Way::Unsupported
pub fn find(tell: impl Fn(Vec<Tv>) + Send + 'static) -> io::Result<Find>;        // dropping it ends the search
pub fn start(tv: &Tv, known: Option<Pairing>, tell: impl Fn(Event) + Send + 'static) -> io::Result<Session>;

pub enum Event {
    Code { wrong: bool },                    // answer with Session::code
    Paired(Pairing),                         // to keep
    Started { size: (u32, u32), rate: u32, bits: u32, has_sound: bool, can_pause: bool }, // the picture was accepted, and this is what to encode
    KeyFrame,
    Bits(u32),
    Ended(End),                              // User, Tv, Lost, Refused, NotGenuine, Unreachable
}

impl Session {                               // dropping it ends the session on the TV
    pub fn code(&self, digits: &str);
    pub fn is_ready(&self) -> bool;          // whether to encode another frame
    pub fn picture(&self, packet: Packet);   // Annex B, the time of capture, whether it is a key frame
    pub fn sound(&self, samples: &[f32], at: Duration); // stereo at 48 kHz, from sink.rs or monitor.rs
    pub fn hide(&self, black: &[Packet; 2]) -> Hidden; // at once. Hidden::Black, or Hidden::Ended with AirPlay
    pub fn show(&self);                      // takes pictures again, from a key frame on
}
```

`can_pause` is true with Cast and false with AirPlay. The menu shows Pause by it alone, so a TV with both that ended up on AirPlay, with a kept pairing and no code, has none.

### What tv-cast adds to dwerg-film

`record-fast` is writing that crate. As it is now, `film(ask, stop, sink)` gives each `Packet` after it was encoded (Annex B, parameter sets before key frames, `CLOCK_MONOTONIC`). `Ask::size` only checks the source, the quality is constant, a key frame comes every 240 pictures, and the end pushes the last picture again and drains the encoder (`src/lib.rs:93-178`). Once it is committed, `tv-cast` adds:

| Call | Does |
| --- | --- |
| `Ask::fit: Option<(u32, u32)>` | scales the picture to this size, with black at the sides. 2560 by 1440 becomes 1280 by 720 for an ANSWER that says so |
| `Ask::rate: Option<u32>`, `Ask::bits: Option<u32>` | frames a second, and a bit rate in place of constant quality |
| `Ask::is_ready: Option<Arc<dyn Fn() -> bool + Send + Sync>>` | asked before a picture is encoded. `Arc`, since `Ask` is cloned. At no, the newest picture waits and older ones are dropped |
| `Ask::control: Option<Arc<Control>>` with `bits(u32)`, `key_frame()`, `cut()` | while it runs. `cut` ends the film without the last picture and the draining, and kills a child |
| `black(size) -> Result<[Packet; 2]>` | two key frames from OpenH264 with different `idr_pic_id`, without a capture |
| `Kind::Ave` | `apple_ave` through V4L2, with the bit rate mode set and no B-frames |

For a recording all of these stay unset, and nothing changes for it. **For a TV the encoders are `Ave`, then OpenH264** in the process, which has a call for key frames and takes a new bit rate through its raw interface. One that does not open (`EBUSY` included) or fails is replaced by the next, starting with a key frame. VA-API and NVENC run in an ffmpeg child, which takes neither request while it runs, so they are left out until their encoders are reached directly.

### A Cast session

1. **TLS.** The certificate is self-signed, so no chain is checked here, but the signature of the handshake is, with the functions of rustls' provider. omacast skips that (`channel.rs:33-60`), and then the next step would prove nothing.
2. **Who it is,** before anything else is sent. A challenge with 16 random bytes and SHA-256. The answer counts if its certificates lead to one of Google's two roots, are in date and may sign, and if the device's key (RSA, 2048 bits or more) signed the nonce and the certificate of *this* connection. That certificate has to be in date and to end within 4 days. As in openscreen, a device's certificate that was made for more than 5 years may be up to 15 years past its end, SHA-1 is accepted from old devices, and so is an answer without the nonce. Another nonce is refused. A certificate for sound alone (policy `1.3.6.1.4.1.11129.2.5.2`) is refused too.
3. **The first CONNECT,** to `receiver-0`. Then GET_STATUS, to know which sessions are there already.
4. **LAUNCH** of `0F5096E8`. LAUNCH_STATUS with our number in `launchRequestId` only says that it was allowed. What counts is a RECEIVER_STATUS with `0F5096E8`, a `sessionId` and a `transportId`: one that has our `requestId`, or one without a request whose session was not there before. Both IDs are kept. `LAUNCH_ERROR` and `INVALID_REQUEST` are refusals.
5. **The second CONNECT,** to that `transportId`. Without it the app does not hear the OFFER.
6. **OFFER and ANSWER** on it. `sendIndexes`, `maxDimensions` with its `frameRate`, `maxPixelsPerSecond`, `maxDelay` and both bounds of the bit rate count. **Without the picture's index the OFFER is refused,** also when the sound was taken: STOP for our session, and then the rule for a TV with both protocols. `Started` comes only with the picture, and the sound is taken from the desktop only after that and with its own index.
7. **Each RECEIVER_STATUS** is compared with our `sessionId`. Another one or none, with the same app too, stops the sending at once and ends it as `Tv`. STOP names our `sessionId` and is never sent for another.

**Each wait has an end:** 5 s for the connection, 5 s for the proof, 20 s from LAUNCH to both IDs, 5 s for the ANSWER, 10 s for the first RTCP. Cancel ends any of them at once for the user. If a launch was under way, its thread waits for the answer within that time and stops the session it names.

**The roots** are "Cast Root CA" and "Eureka Root CA", copied from openscreen's `cast/common/certificate/{cast_root_ca_cert_der,eureka_root_ca_der}-inc.h` under BSD-3-Clause, with its notice. They end in 2034 and 2032. Google's list of revoked devices is not read: it comes from the receiver itself, which may leave it out, and openscreen does not insist on it.

**What that proves** is a genuine Cast device at the other end of this connection. It does not prove which one: another genuine device can have the same name.

### The order of an AirPlay session

For an encrypted connection with CoreUtils ([doubletake](https://github.com/omarroth/doubletake/blob/456ae03/internal/airplay/mirror.go#L1148-L1355), behaviour only):

1. Our clock answers NTP on a UDP port before the first SETUP, since the TV may ask during it.
2. **SETUP of the session:** `deviceID`, `macAddress`, `sessionUUID`, `sourceVersion`, `name`, `model`, `isScreenMirroringSession` true, `timingProtocol` `NTP`, `timingPort`, `updateSessionRequest` false, `combinedGetInfoWithControlSetup` true. `macAddress` is a made-up one that is kept with the pairings.
3. Connect to the `eventPort` of the answer, and send three packets from our clock's port to its `timingPort`. They also open a firewall.
4. **RECORD,** with `Session`, `Range: npt=0-` and `RTP-Info`. If the answer is 455, it is sent after step 6 instead.
5. **SETUP of stream 96,** the sound: `streamConnectionID`, `ct`, `spf`, `sr` 44100, `audioFormat`, `audioMode`, `usingScreen` true, `latencyMin`, `latencyMax`, `controlPort` and its key `shk`. A receiver with bit 59 wants `streamConnections` in place of `controlPort`, and this TV has it off. Without sound the step is still made, and no packet follows: doubletake found receivers that wait for it.
6. **SETUP of stream 110,** the picture: `streamConnectionID`, `latencyMs`, `timestampInfo`, `shk` and `shiv`. Then its TCP connection.

**`shk` and `shiv` of step 6 are not the picture's key.** They are 16 bytes each, for the older AES streams, and doubletake [sends both](https://github.com/omarroth/doubletake/blob/456ae03/internal/airplay/mirror.go#L1324-L1355) on an encrypted connection although ChaCha20 then does not use them. Dwerg sends 16 random bytes in each, and nothing that is derived from a key in use. They go only over the encrypted connection.

If step 2 gets 400, 405, 406, 415, 455 or 501, doubletake tries an older order with the streams first. Dwerg does not, and ends as `Refused`.

| Channel | Key |
| --- | --- |
| requests | `Control-Salt`, one key for each direction |
| events | `Events-Salt`, one key for each direction |
| picture | `DataStream-Salt` and its `streamConnectionID`, from the secret of `/pair-verify`. Never `shk` |
| sound | `shk`, 32 random bytes sent in step 5 |

ALAC is used when `supportedFormats.screenStream` has `0x40000`, or bit 19 is on if the TV sends no `supportedFormats`. Else there is no sound.

### The output and its hook

**The output** is a PipeWire stream of the shell's process, made after `Started { has_sound: true }`: direction input, `media.class` `Audio/Sink`, `node.name` `dwerg.tv.` and 16 random letters, `node.description` the TV's name, `object.linger` false, and no `priority.session`. Its samples go to `Session::sound`, and nothing plays them here. A high priority would not do: what the user has saved [comes first](https://pipewire.pages.freedesktop.org/wireplumber/daemon/configuration/priorities.html).

**Who chooses it** is a hook for WirePlumber 0.5. The shell writes the output's name into the metadata `default` under `dwerg.tv.sink`. WirePlumber asks its hooks for the default output in the event `select-default-node`, and ours has the last word before it is applied. It changes the effective `default.audio.sink`. **`default.configured.audio.sink`, the user's choice, is not touched,** and neither is its file.

```lua
SimpleEventHook {
  name = "dwerg/select-tv-sink",
  after = "default-nodes/find-best-default-node",
  before = "default-nodes/apply-default-node",
  interests = { EventInterest {
    Constraint { "event.type", "=", "select-default-node" },
    Constraint { "default-node.type", "=", "audio.sink" },
  } },
  execute = function (event)
    -- the value of dwerg.tv.sink. Without it, or when event:get_data ("available-nodes") has no node of that name: return
    event:set_data ("selected-node", name)
  end
}:register ()

SimpleEventHook {
  name = "dwerg/tv-sink-changed",
  interests = { EventInterest {
    Constraint { "event.type", "=", "metadata-changed" },
    Constraint { "metadata.name", "=", "default" },
    Constraint { "event.subject.key", "=", "dwerg.tv.sink" },
  } },
  execute = function (event) event:get_source ():call ("schedule-rescan", "default-nodes") end
}:register ()
```

The names of the hooks are those of `src/scripts/default-nodes/{rescan,find-best-default-node,apply-default-node}.lua`. When the effective default changes, `linking/rescan-trigger` has the streams linked again, and those that follow the default move.

**Where it is:** `packaging/install` puts `dwerg-tv.lua` into `/usr/share/wireplumber/scripts/dwerg/` and `50-dwerg-tv.conf` into `/usr/share/wireplumber/wireplumber.conf.d/`. The script is *wanted* by a virtual component, and only that one is required by the profile. So an error in our script is a line in WirePlumber's log and never a machine without sound:

```
wireplumber.components = [
  { name = dwerg/dwerg-tv.lua, type = script/lua
    provides = hooks.dwerg.tv, requires = [ metadata.default ] }
  { type = virtual, provides = policy.dwerg.tv, wants = [ hooks.dwerg.tv ] }
]
wireplumber.profiles = { main = { policy.dwerg.tv = required } }
```

It is loaded when WirePlumber starts, so after the first installation that is the next login.

**Without a TV session it does nothing,** in Dwerg and in any other desktop on the machine: the key is not there, or it names an output that is gone, and the hook returns before it changes the event.

| When | The shell |
| --- | --- |
| It starts | makes the output, writes the key, and waits up to 1 s for `default.audio.sink` to have its name |
| That does not come | takes the key and the output away and uses the monitor |
| The user picks another output | takes the key away. It sees a press in Dwerg's menu, also on the output from before, and any change of `default.configured.audio.sink`. The output stays in the menu, and the TV gets silence |
| The user picks the TV in Dwerg's menu | writes the key again, and not the user's choice |
| The user stops it | takes the key away, waits until nothing is linked to the output, 1 s at most, and then removes it. So WirePlumber pauses nobody |
| It ends another way | removes the output at once, and then the key |
| The shell dies | nothing. PipeWire removes the output of a client that is gone, WirePlumber chooses again, and the key names nothing |
| WirePlumber starts again | writes the key again, and waits as at the start |

Picking the output from before in *another* program is not seen when it is still the saved one: PipeWire tells nobody of a value that did not change ([`impl-metadata.c`](https://github.com/PipeWire/pipewire/blob/8ccd870b/src/pipewire/impl-metadata.c#L161-L210)). Dwerg's menu works for that.

**The monitor, without the hook:** a capture stream with `stream.capture.sink = true` and no target, which follows the default output. It changes no routing. A monitor carries the sound before the volume unless `monitor.channel-volumes` is set ([PipeWire](https://docs.pipewire.org/page_man_pipewire-props_7.html)), so muting the speakers leaves the TV its sound.

### Rules for what is sent

* **A late frame is not encoded.** `is_ready` is false while the frames on their way fill the delay. A frame that was encoded is always sent, since the next ones are built on it. Only a cut drops it, and a key frame follows.
* **Key frames** at the start, when the TV asks (once a second at most), and after a cut. No fixed interval: each one is a burst.
* **The bit rate** starts at 10 Mbit/s for Cast, within the ANSWER's bounds, and at 12 Mbit/s for AirPlay. It falls by a quarter when 1 s long more than half the delay is under way, and rises again slowly. One slow write changes nothing.
* **The delay:** Cast offers 200 ms, AirPlay 250 ms, each in one constant, and the ANSWER's `maxDelay` wins. That suits films and slides. It is too late for games and a little late for the pointer. Lower values wait for the real TV.
* **A still picture** is sent again each 500 ms, as `dwerg-film` repeats it, and costs little. A Sender Report each 500 ms (Cast) and the heartbeat (AirPlay) keep the session.
* **AirPlay uses NTP from the start.** PTP would need the ports 319 and 320, which a user's program may not open.
* **A firewall** lets answers in, not questions. All of Cast is answers. For AirPlay, see step 3 above.
* **What comes from the network** has a limit everywhere: 64 KiB for a Cast message, 1 MiB for a property list, 64 TVs in the list. A wrong message ends the session and never the shell.

**AirPlay's pairings** hold the TV's key, and each later connection checks it. The signature in the last step of `/pair-setup` is checked too (pyatv leaves that out). They are in `$XDG_STATE_HOME/dwerg/tv.json`, readable by the user alone.

### New dependencies

All are MIT, Apache-2.0 or BSD: `mdns-sd` 0.23, `ctr` 0.9 (for the `aes` 0.8 that is there), `chacha20poly1305`, `x25519-dalek`, `plist` 1, `opus` 0.4 with libopus, `x509-parser` 0.18 for the certificates. `rustls`, `aws-lc-rs` (which checks RSA, with SHA-1 too), `ed25519-dalek`, `hkdf`, `sha2`, `num-bigint` and `pipewire` are in the lock file already. SRP is written with `num-bigint`, since its proof has HomeKit's form. ALAC needs no encoder: its format has frames that are not compressed, and 1.4 Mbit/s is nothing beside the picture. AAC-ELD is left alone, as its free encoder (fdk-aac) has a licence of its own.

## Tests

In CI, over loopback, with no TV and no desktop:

* **A Cast receiver,** `crates/dwerg-tv/tests/cast`: TLS, the messages, OFFER and ANSWER, RTP put together again, decrypted, and decoded with `openh264`, which is in the workspace. It compares the decoded picture with what was sent. It loses 5% of the packets, swaps some, asks for a key frame, sends a small limit, goes silent, answers without sound, and closes in the middle. It refuses LAUNCH before the CONNECT to `receiver-0` and OFFER before the one to its `transportId`, and answers LAUNCH with LAUNCH_STATUS first and RECEIVER_STATUS 500 ms later.
* **Who it is:** a root made by the test, a certificate of another connection, a wrong handshake signature, another nonce, a certificate that lasts 5 days. After each the receiver has got no LAUNCH, no OFFER and no packet. openscreen's own certificates (`test/data/cast/common/certificate`) check the chain. The test's root comes in through a feature of the crate, `testing`, which no package turns on.
* **The session:** a launch without an answer, Cancel during the launch and during the pairing, and another session of the same app without CLOSE. The sending stops, only our session gets STOP, and no AirPlay follows.
* **An ANSWER with sound alone:** no `Started`, no output and no capture, one STOP with our `sessionId`, and then AirPlay if the TV has it. With a kept pairing that starts without a code, `can_pause` is false and the menu has no Pause.
* **An AirPlay receiver,** `crates/dwerg-tv/tests/airplay`: the TV's `/info` with its bits and with names, keys and numbers made up, pairing with a right and a wrong code, a second connection without a code, a TV with another key under the same name or address (refused), the order above enforced, RECORD with 455, a SETUP of stream 110 refused without `shk` or `shiv` of 16 bytes, both streams decrypted (the picture with the key from `DataStream-Salt`, and a check that `shk` does not open it) and decoded, questions to our clock, a PTP answer without a clock, and a check that TEARDOWN names its streams.
* **Known values,** so that our sender and our receiver can not share one mistake: sccast's encrypted frame (`src/mirror/rtp.rs:271`), whose form a real TV has decoded, its two real ANSWERs, and a pairing recorded once between pyatv and its own test device, each with its notice. The pairing says nothing of the mirrored stream.
* **The list:** one TV with both protocols is one row, bit 12 or 14 changes nothing, no CoreUtils makes it grey, no bit 7 hides it, a name with line breaks or 10,000 letters stays one line.
* **The film,** before `tv-ui` starts: a source of 2560 by 1440 and an ANSWER of 1280 by 720 at 30, through `dwerg-film` into the Cast receiver. Size, rate, a new bit rate, a key frame on request, a receiver that reads slowly (pictures are dropped before the encoder), and an encoder that fails to open.
* **The desk,** in `tests/desk`: the colour test of [private-sharing.md](private-sharing.md) on the decoded frames of the Cast receiver. Two displays in two colours, and the chosen one goes: the session ends and the other colour never arrives.
* **The cut,** with a receiver that reads slowly and asks for lost packets, so that encoder, queue and resends are full. The sender notes the time of the cut and each send: after it only the black frame and reports go out. What the receiver decodes later was sent before. The same with Pause.
* **The cut with a TV that reads nothing:** the AirPlay receiver stops reading for good, until the kernel's buffer is full and a write waits. `hide` returns within 50 ms, the connection is reset, and no byte is written after it.
* **The black frame lost:** every packet of the first one is dropped, while reports and the confirmations of the sound go on. The next one is confirmed, and the receiver shows black. With all of them dropped the session ends within 2.5 s, and no frame of the desktop is sent again.
* **After Continue** the first frame is a key frame.
* **Stops:** a portal share and the TV together. Each item ends its own and leaves the other.
* **The sound,** with PipeWire, WirePlumber 0.5.21 and two null outputs, the second one chosen by the user. A player runs before the TV starts.
  * It moves: the tone comes out of the receiver within 20 ms of the picture of the same moment, and nothing goes to the null outputs. At Stop it plays on, in the second output, without a pause.
  * The process is killed: the effective default and the player's link are the second output again.
  * Another output is picked meanwhile: through Dwerg's menu the first one, then in a new session the second one, which is the saved one. Both win at once and stay after the end. Picking the TV brings it back.
  * In each case `default.configured.audio.sink` and WirePlumber's file have what the user chose and never the TV.
  * The hook is installed and there is no session: the log of `select-default-node` is the same as without it. With an error put into the script WirePlumber starts and plays.
  * Without the hook, and with another session manager: after 1 s the monitor is used, both play, and the output of ours is gone.

**With the real TV,** by the lead and when the owner has said that it is free: `cargo run -p dwerg-tv --example tv -- <name> [--airplay]` with a clip that flashes and beeps.

1. Cast proves itself and starts. Hash, nonce and the ANSWER are written down without addresses: size, rate, codecs, delay.
2. The delay, filmed with a phone that has both screens in view, at 400, 200 and 100 ms.
3. Picture and sound together for 30 minutes, over Wi-Fi.
4. AirPlay: the code, a second start without it, ten starts one after the other.
5. Each end: the remote, the TV off, Wi-Fi off, lock, sleep.
6. The MacBook's encoder: frames a second and processor time.

## Who builds it

1. **tv-cast:** the additions to `crates/dwerg-film`, `find.rs`, `cast`, `sink.rs`, `monitor.rs`, the hook and its two lines in `packaging/install`, the calls above, its receiver and the example. It starts when `record-fast` is committed.
2. **tv-airplay:** `airplay` and its receiver, in the same crate. It changes nothing in the calls.
3. **tv-ui:** `crates/dwerg-shell/src/tv.rs`, the tile, the dialog, `Item::Tv` and the tests on the desk. It starts when the test of the film passes, and can be built on Cast alone.

## What the reviews of the code must see

`rev-tv-cast` and `rev-tv-airplay` look for each of these in the code and in a test that fails without it.

| | Point | Review |
| --- | --- | --- |
| 1 | The gate's lock is never held while a socket is waited for. `hide` gets through with a full buffer and a TV that reads nothing | both |
| 2 | The black frame is numbered and stamped at the cut, alone can be sent again, and is repeated until the picture's RTCP confirms it, or the session ends after 2 s | cast |
| 3 | CONNECT to `receiver-0`, the IDs from RECEIVER_STATUS and not from LAUNCH_STATUS, CONNECT to `transportId`, and only then OFFER | cast |
| 4 | An ANSWER without the picture is a refusal: no `Started`, no sound taken, STOP for our session alone | cast |
| 5 | `can_pause` comes from the protocol that started, also after falling back without a code | both |
| 6 | Stream 110 has `shk` and `shiv`, random and only over the encrypted connection, and the picture's key comes from `DataStream-Salt` | airplay |
| 7 | The sound: the output is made only after sound was agreed on, the hook leaves `default.configured.audio.sink` alone and does nothing without the key, our script is wanted and not required, and the output comes back after Stop, a kill and a choice of the user | cast |

## Left out

* **FairPlay,** and with it every receiver that insists on it.
* **Remembering which Cast device a name was.**
* **A preview, "Show Everything" and a TV line in the popup** of private-sharing.md. None of that is built.
* **VA-API and NVENC for the TV.**
* **A TV as a display of its own.** After mirroring works.
* **One window on the TV.** `recording_source` can give one, but the owner asked for the whole desktop.
* **4K, HEVC and HDR.**
* **Handing a film's address to the TV** (Cast's media player, AirPlay video). The TV would fetch it itself, which is another feature.
* **Receiving.** Dwerg is no AirPlay or Cast receiver.
* **A TV on another network,** and adding one by its address.

## Not proven

* **Any picture on this TV.** Nothing was launched. That the mirroring app is there is known. Which size, rate and delay it takes is in its ANSWER, which comes only after a launch.
* **AirPlay on this TV,** FairPlay or not. Its bits offer what Dwerg needs, and no session has run.
* **How this TV proves itself:** with the nonce or without, SHA-256 or SHA-1. Both are taken.
* **That this TV skips to the black frame.** openscreen's receiver does. The TV's may be another.
* **The processor time of OpenH264** at 1080p60, which every machine without Apple's encoder needs.
* **AirPlay with status bit 10.** The Sony that works for doubletake does not have it. If the TV accepts only people of its Home, pairing fails, and the owner would have to change who may use AirPlay in the TV's settings. Cast does not depend on it.
* **That the bits mean what airplay-spec calls them.** The names are the work of others.
* **The delay** in use, for both, and whether 200 ms holds over Wi-Fi.
* **The hook.** It is written from WirePlumber's source and has not run. The names it uses are not promised to stay, so a new WirePlumber needs the tests again. If they change, the monitor takes over.
* **That this TV takes random bytes in `shk` and `shiv`.** doubletake's code does not use them with ChaCha20. What the TV does with them is not known.
* **Uncompressed ALAC on this TV.** The format has it. No report of a TV was found.
* **That the packet to `timingPort` opens a strict firewall** for the TV's questions.
* **Apple's encoder at work.** The driver is loaded on the MacBook and was not run. Its speed and the five frames it can hold are from its documentation.
* **A TV in standby:** whether it answers, and whether it turns on.
