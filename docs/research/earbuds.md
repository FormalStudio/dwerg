# Headphones: what they can do on Linux, and how Dwerg talks to them

AirPods, Nothing and CMF. What each model has is in the tables, how the panel shows it is in
`docs/design/earbuds/spec.md`. Checked on 2026-12-24 against the makers' pages, the Nothing X app 3.10.7, the protocol
projects named under Sources, and the AirPods Pro 3 the owner uses with BlueZ 5.88.

## Decision

**One module in the shell, `crates/dwerg-services/src/headphones`, speaks both protocols and gives the panel one typed
headset.** It runs on the thread and the async-io executor the other D-Bus services use.

| Part | Where it comes from |
| --- | --- |
| Nothing and CMF frames | The `protocol` folder of `nothingctl`. It does no I/O of its own and has over 900 recorded frames as tests. It becomes a library crate in the nothingctl repo and Dwerg pins it. |
| AirPods packets | New, `headphones/aacp`, written from the facts below. FormalShell reads another program's status file here, so it has no protocol code to carry over. |
| Connections | New. AirPods: an L2CAP `SEQPACKET` socket on the shared executor. Nothing: BlueZ hands over an RFCOMM socket through `org.bluez.Profile1`. |
| Pairing, connecting, model ids | The Bluetooth service of package 2F, from FormalShell's `fs-bluez`. |

Turned down:

* **nothingctl as it is, linked or as a child process.** Its `session.rs` and `transport/` are tokio and `bluer`. The
  shell has one async stack and no tokio. As a child process it would be a second copy of the state behind a text pipe.
* **librepods as a daemon beside the shell.** It is GPL, so Dwerg could only run it, not link it. FormalShell does, and
  pays with a status file, a control socket and a panel that says "No daemon".
* **A Dwerg daemon.** The architecture has services inside the shell. The connection reopens by itself after a shell
  restart, and the buds send their full state on connect, so there is nothing for a daemon to keep.

Work this leaves for package 2J: the library split in nothingctl, and the frames nothingctl has no command for
(see Nothing and CMF).

## The model

```rust
pub struct Headset {
    pub id: HeadsetId,                      // Bluetooth address, never shown
    pub name: SharedString,
    pub model: Option<&'static Model>,      // the row of the table below, with its pictures
    pub link: Link,
    pub battery: Batteries,                 // One(Level) or Buds { left, right, case }
    pub noise: Option<Noise>,
    pub settings: Settings,                 // a field per feature, None when the model lacks it
    pub heart_rate: Option<HeartRate>,
}

pub enum Link { Away, Connecting, Connected, OnAnotherDevice, ControlHeld, BondLost }

pub struct Level { pub percent: u8, pub place: Place, pub charging: bool, pub read_at: Instant }
pub enum Place { InEar, Out, InCase, Unknown }

pub struct Noise {
    pub modes: &'static [NoiseMode],        // in the order the switch shows them
    pub mode: Confirmed<NoiseMode>,
    pub strength: Option<Strength>,         // Steps(Low | Mid | High) or Amount(0..=100)
    pub ready: Result<(), NotReady>,        // NotWorn
}

pub struct Confirmed<T> { pub value: T, pub wanted: Option<T> }

pub enum Event { Added(HeadsetId), Changed(HeadsetId), Removed(HeadsetId), CaseOpened(HeadsetId) }
```

* **The device pushes, nothing is polled.** AirPods send battery, wearing and settings after one request for
  notifications. Nothing and CMF send battery, noise control and connected-device changes on their own (`0xE0xx`) and
  answer one read of each value at connect.
* **A feature a model lacks is `None`, not a disabled control.** The panel draws what is there and never asks for a
  vendor.
* **A write shows at once and is then confirmed.** `wanted` holds the new value until the device reports it. AirPods echo
  every setting. Nothing does not answer writes, so the module reads the value back. No confirmation in 2 s puts the old
  value back.
* Commands are methods with typed arguments: `set_noise`, `set_strength`, `set(Setting)`, `connect`, `disconnect`,
  `pair_again`. There is no way to send raw bytes from the panel.
* A headset neither protocol knows has a name and BlueZ's `Battery1` percentage, if it reports one, and nothing else.

**Tests replay recorded packets over a socket pair.** Each recording is a text file of direction, milliseconds and hex,
with the Bluetooth address and serial number replaced. The test plays the headset. One recording per case: connect,
taking a bud out, one bud in the case, a mode change made on the bud, a mode change refused, the link dropping halfway
through a packet, the Pro 3 heart rate warm-up. The nothingctl frames come along as they are, and FormalShell's head
motion capture (`docs/superpowers/plans/2026-11-05-earbuds-head-motion.md`) is the first sensor recording.

## One program per pair of AirPods

AirPods accept one control channel (L2CAP, PSM `0x1001`) per computer. A second program that opens it gets refused, or
takes it from the first.

1. The module claims the session bus name `org.dwerg.Headphones` before it opens a channel, so two Dwerg shells never
   compete. Only the active logind session holds it: on a user switch the shell closes the channel and gives up the name.
2. The shell's unit has `Conflicts=` for `librepods.service`, `linuxpods-daemon.service` and `earport-daemon.service`,
   so starting Dwerg stops them.
3. Refused anyway: two more tries, 1 s and 4 s later, then `Link::ControlHeld`. The panel keeps the battery from the
   Bluetooth advertisement and says that another app controls these AirPods. It tries again when a watched bus name goes
   away or the panel opens.

Which error the kernel gives for a refused second channel is written down nowhere. Measure it first and record it
in the test. Nothing and CMF have the same rule for their RFCOMM channel, without known competitors on Linux.

## AirPods

### Reading and setting

Everything runs over the control channel unless the table says otherwise. Packets are `04 00 04 00`, an opcode of two
bytes (low byte first), then data. A setting is opcode `0x09` with an id and a value.

| Feature | How | Limits |
| --- | --- | --- |
| Battery per bud and case | pushed, `0x04`, in steps of 1 % | The case reports only while its lid is open or a bud is in it |
| Battery without a connection | advertisement, company `0x004C` type `0x07` | Steps of 10 %. The encrypted part has 1 % and needs the key the buds give once (`0x31`) |
| In ear, out, in the case | pushed, `0x06` | |
| Noise control | setting `0x0D`: 1 off, 2 noise cancelling, 3 transparency, 4 adaptive | Ignored while no bud is in an ear. The Pro 3 has no Off and ignores it |
| Adaptive level | setting `0x2E`, 0 to 100 | |
| Noise cancelling with one bud | setting `0x1B` | |
| Conversation awareness | setting `0x28`, level pushed as `0x4B` | The shell lowers the volume itself |
| Personalised volume | setting `0x26` | |
| Pause when taken out | from `0x06`, over MPRIS | Resumes only what it paused |
| Pause when asleep | setting `0x35` | |
| Press and hold, per bud | settings `0x16` and `0x1A` | Noise control or assistant |
| Swipe for volume | settings `0x25` and `0x23` | |
| Equaliser | `0x63`, three bands of 0 to 100 | |
| Name | `0x1A` | BlueZ keeps its own alias, set both |
| Firmware version | in the device information, `0x1D` | Read only. Apple updates the firmware through its own devices |
| Heart rate | sensor service 20 over `0x17`, once a second | Pro 3 with a bud in. The service only shows on a fresh connection, so it can be missing until the next one. A reconnect costs about 5 s of sound: never force it |
| Nod and shake | sensor service 16 over `0x17`, 25 per second | Streams only while a notification or call is up |
| Which device plays | pushed, `0x0E` | Gives an address, no name |
| Case opened | the advertisement | Only fresh while the buds are not connected here |

### By model

| | Noise control | Adaptive, conversation awareness | Personalised volume, sleep | Swipe | Nod, shake | Heart rate |
| --- | --- | --- | --- | --- | --- | --- |
| AirPods 1, 2 | | | | | | |
| AirPods 3 | | | | | yes | |
| AirPods 4 | | | yes | | yes | |
| AirPods 4 (ANC), AirPods 5 | yes | yes | yes | | yes | |
| AirPods 5 with Wireless Charging Case | yes | yes | yes | yes | yes | |
| AirPods Pro 1 | no adaptive | | | | | |
| AirPods Pro 2 | yes | yes | yes | yes | yes | |
| AirPods Pro 3 | yes, no Off | yes | yes | yes | yes | yes |
| AirPods Max 1 | no adaptive | | | | | |
| AirPods Max 2 | yes | yes | yes | | | |

Battery, wearing, name and version work on all of them. AirPods Max have one battery.

### Pairing again

BlueZ answers `br-connection-key-missing` when the buds have forgotten this computer (`fs-bluez` has it as
`is_bond_lost`). BlueZ's half of the pairing has to go before the buds can pair again. How to put them in pairing mode
differs, and the panel shows the text for the model:

* 1, 2, 3, Pro 1, Pro 2: both buds in the case, lid open, hold the button on the back for about 5 seconds.
* 4, 5, Pro 3: both buds in the case, lid open, tap the front of the case twice.
* Max: hold the noise control button for about 5 seconds.

### AirPods case advertisements

Offsets start after the little-endian company number `4C 00` in the manufacturer data. The layout and the activity
values come from [LibrePods' Linux BLE reader](https://github.com/FormalStudio/librepods/tree/ed9ea365278340a0fc3a81f6343d5c5e12160503/linux/ble).

| Byte | Meaning |
| --- | --- |
| 0 to 2 | `07 19 01`, proximity pairing, 25 payload bytes, version 1 |
| 3, 4 | Product ID, little-endian |
| 5 | `0x40` reporting bud in case, `0x20` left primary, `0x04` both in case |
| 6 | Low nibble primary, high nibble secondary battery in tens of percent. Values over 10 are unavailable |
| 7 | Low nibble case battery. Charging flags `0x10` primary, `0x20` secondary, `0x40` case |
| 8 | With the reporting bud docked, bit 3 set means closed. Bits 0 to 2 count openings |
| 9 | Colour |
| 10 | 0 disconnected, 4 linked and idle, 5 music, 6 call, 7 ringing, 9 hanging up |
| 11 to 26 | Encrypted data, unused here |

Only an open case, both buds docked and both charging, with activity 0 or 4, permits automatic connection.
A paused phone with a bud out gets the Connect button. The first sighting of buds already out can offer Connect
during the first ten seconds of login or wake. Restarting BlueZ does not start that clock.

The paired public address and the advertising address may be separate BlueZ devices. On the paired AAP channel,
[operation 0x30 requests the keys and 0x31 returns them](https://github.com/kavishdevar/librepods/blob/main/docs/opcodes.md).
The request payload is `05 00`. The response starts with a count. Each 20-byte record has a two-byte type and
two-byte length in little-endian order, then 16 bytes. Type 1 is the identity resolving key, least significant
octet first. Keep only this key in the user's keyring. Match the private address with
[Bluetooth Core, Vol 3, Part H, §2.2.2 and sample D.7](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-60/out/en/host/security-manager-specification.html)
and require the same adapter and product. Retry a locked lookup or failed write on keyring unlock, on the next
sighting or on reconnect. Check unresolved sightings again when the key arrives.

### Workarounds on BlueZ

* **Monitor availability.** [BlueZ 5.88](https://github.com/bluez/bluez/blob/5.88/src/main.conf) exposes
  [AdvertisementMonitor1](https://github.com/bluez/bluez/blob/5.88/doc/org.bluez.AdvertisementMonitor.rst) with
  `Experimental=true` under `[General]`. The package supplies the equivalent `bluetoothd --experimental` in a
  systemd drop-in. An explicit local setting takes precedence. Enter at −77 dBm for one second and leave after
  eight seconds without a signal of at least −85 dBm. The drop-in excludes the extra
  [5.88 plugins](https://github.com/bluez/bluez/blob/5.88/Makefile.plugins) so Dwerg can open the Fast Pair
  message stream and PipeWire keeps the hands-free role.

* **Battery.** BlueZ has no `Battery1` for AirPods. All of it comes from the control channel or the advertisement.
* **Advertisements beside a live connection.** Active discovery makes the sound crackle. Use
  `org.bluez.AdvertisementMonitor1`, which filters in the controller. The owner's librepods branch
  `linux-ble-adv-monitor` shows it works.
* **Microphone.** Opening it switches the headset from A2DP to HFP and drops the sound quality. That is the profile, not
  something the panel can fix.

### Left out

* **Hearing aid, tuning transparency, loud sound reduction, sound from two hosts at once.** The buds only offer these to
  Apple devices. They need a false vendor id in `/etc/bluetooth/main.conf`, as root and for every Bluetooth device.
* **Ringing the buds and spatial audio with head tracking.** Ringing goes over Apple's Find My network. Nobody has either
  working on Linux.

## Nothing and CMF

The control channel is RFCOMM, service `aeac4a03-dff5-498f-843a-34487cf133eb`. A frame is `55 60 01`, a command, a
length, an operation number, the data and a CRC-16. Replies are `0x40xx`, writes `0xF0xx`, pushes `0xE0xx`. The colour
and model come from Google Fast Pair (`df21fe2c-2515-4fdb-8886-f12c4d67927c`) and are read, never written.

In [Fast Pair service data](https://developers.google.com/nearby/fast-pair/specifications/service/provider)
(`FE2C`), byte 0 is the version and flags. In version 0, walk the following fields by their high-nibble length.
[Battery notifications](https://developers.google.com/nearby/fast-pair/specifications/extensions/batterynotification)
use `33` to show and `34` to hide. The next three bytes give left, right and case. Bit 7 means charging and
bits 0 to 6 hold the percentage, with 127 unknown. Hide can mean removal or closing. Only two charging buds
confirm closing. The RFCOMM channel supplies no Fast Pair account key. Accept only a paired device with the
Nothing control service that BlueZ has already identified. Keep its confirmed model for the session. Automatic
connection requires a model with distinct left and right buds in the catalog. Headbands, neckbands and unknown
models get the Connect button even when the advertisement includes two charging readings.

### Reading and setting

| Feature | In nothingctl | Limits |
| --- | --- | --- |
| Battery per bud and case, or one | yes, pushed | |
| Noise control: transparency, off, adaptive, noise cancelling at low, mid or high | yes, pushed | Some models have fewer, see below |
| In-ear detection | yes | |
| Equaliser: presets, and bass, middle and treble from -6 to +6 | yes | |
| Bass boost | yes | |
| Low latency | yes | |
| Spatial audio | yes | |
| Personal sound, personalised noise control | yes | Turns on a profile made in the Nothing X app. Without one there is nothing to turn on |
| Firmware version | yes | Read only. No updates from Linux |
| Button, slider and roller actions | **no** | The options per control are in the app's own list |
| Connected devices: list, connect, disconnect | **no** | Pushed as `0xE00E`, set with `0xF01B`. Gives names |
| Ringing | **no** | `0xF002` on the buds. Not tried on the Headphone Pro |
| Codec, long battery mode, two connections on the older models | **no** | The headset restarts, so they are left out |

The three that the panel wants and nothingctl lacks (actions, connected devices, ringing) need a recording from a real
device first. Ringing stays out of the panel until one exists.

### By model

| Model | Noise control | Bass | Spatial | In ear | Personal sound |
| --- | --- | --- | --- | --- | --- |
| Ear (1) | no adaptive, two strengths | | | yes | |
| Ear (stick) | on or off, on some firmware | | | yes | |
| Ear (2) | all | | | yes | yes |
| Ear | all | yes | | yes | yes |
| Ear (a) | all | yes | | yes | |
| Ear (open) | | | | | |
| Ear (3) | all | yes | yes | yes | yes |
| Ear (3a) | all | | yes | yes | |
| Ear (note) | not known | | | | |
| Headphone (1) | all | yes | yes, head tracking | yes | yes |
| Headphone (1) Pro | all | | yes, head tracking | yes | yes |
| Headphone (a) | all | yes | yes | | |
| CMF Buds, Buds 2a | no adaptive, one strength | yes | | Buds | |
| CMF Buds Pro | no adaptive | | | yes | |
| CMF Buds Pro 2, Buds 2 | all | yes | yes | yes | |
| CMF Buds 2 Plus | all | yes | yes | yes | yes |
| CMF Buds Neo | all | yes | yes | | |
| CMF Neckband Pro | all | yes | yes | | |
| CMF Clip Pro | | yes | yes | | |
| **CMF Headphone Pro** | all | | yes | **no** | yes |

"All" is transparency, off, adaptive and three strengths. nothingctl does not know six numbers in the picture table
yet: B183, B187 and B198 are regional versions of models it has, B201 is a later Ear (3), B193 is the Buds Neo (India,
August 2026) and B191 is the Ear (note) (December 2026). The app has no feature list for the Ear (note), so until
somebody records one it shows battery only.

### Workarounds on BlueZ

* A headphone that has just connected refuses the channel with `br-connection-busy` for up to 40 s while its audio
  profiles start. FormalShell measured this on the Headphone Pro. Wait 2 s, then try every 2 s for the first 90 s.
* RFCOMM channels come through `Profile1` with the role `client`, so BlueZ looks up the channel number and passes the
  socket on. No raw SDP.

## Pictures

Official product pictures, one set for each of the 106 models and colours, 324 files and 2.7 MB in total. The set is not in
the repository. It is built when the package is built, as FormalShell does:

```
python3 dev/earbuds-art/prepare.py CACHE OUT
python3 -m unittest discover dev/earbuds-art
```

* `dev/earbuds-art/models.json` holds the address and SHA-256 of every original. A changed original stops the build.
* Buds and cases are all 4 pixels per millimetre, so they stand next to each other at their true size at 2 logical pixels
  per millimetre and a scale of 2. Headphones are 280 px high. `duo` is both buds in one 96 px picture for a row.
* Every file has 8 px around the thing with a soft shadow of its outline. That is what separates white plastic from the
  light surface.
* The test fails when a model or colour below has no picture, and when this table and the list differ.
* `docs/design/earbuds/pictures-dark.png` and `pictures-light.png` show the whole set.

**Which picture belongs to a headset.** AirPods: the product id in BlueZ's `Modalias` (`v004Cp2027` is the Pro 3).
Nothing and CMF: the Fast Pair id, which has the colour in it. AirPods Max tell their colour only in the advertisement (byte
`00` white, `02` red, `03` blue, `04` pink, `06` silver, `09` space gray and so on). The codes of the newer Max colours are
published nowhere, so an unknown code shows the first colour of the model. Unknown models get the `audio-headphones` icon.

**Missing:** the case of the black Ear (note). It is in the app and not in any shop, and no picture of its case exists.
**Shown open:** the case of the white Ear (note), the only picture the maker has.

Heights are Apple's own figures for AirPods. Nothing publishes no sizes, so its heights are 31 mm for a bud and 55.5 mm for
a square case, with 47.6 mm confirmed for the Ear (a).

The names in ear-web for the two Ear (2) colours are swapped: `ACC520` is black. The table follows the pictures in the app.

| Model | Number | Colour | Id | Parts | Source | Set |
| --- | --- | --- | --- | --- | --- | --- |
| AirPods 1 | A1523 A1722 | White | `2002` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_1_left.png) | `airpods_1` |
| AirPods 2 | A2032 A2031 | White | `200F` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_2_left.png) | `airpods_2` |
| AirPods 3 | A2565 A2564 | White | `2013` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_3_left.png) | `airpods_3` |
| AirPods 4 | A3053 A3050 A3054 | White | `2019` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_4_left.png) | `airpods_4` |
| AirPods 4 (ANC) | A3056 A3055 A3057 | White | `201B` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_4_anc_left.png) | `airpods_4_anc` |
| AirPods 5 | A3531 A3532 A3533 | White | `2036` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_5_left.png) | `airpods_5` |
| AirPods 5 with Wireless Charging Case | A3439 A3440 A3441 | White | `2030` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_5_wireless_left.png) | `airpods_5_wireless` |
| AirPods Pro 1 | A2084 A2083 | White | `200E` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_pro_1_left.png) | `airpods_pro_1` |
| AirPods Pro 2 | A2931 A2699 A2698 A3047 A3048 A3049 | White | `2014` `2024` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_pro_2_left.png) | `airpods_pro_2` |
| AirPods Pro 3 | A3063 A3064 A3065 | White | `2027` `2028` | left, right, case, duo | [librepods](https://raw.githubusercontent.com/kavishdevar/librepods/89356c08cea3db0b6b54792d9329d09a87cc85fa/android/app/src/main/res-apple/drawable/airpods_pro_3_left.png) | `airpods_pro_3` |
| AirPods Max 1 | A2096 | Silver | `200A` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-silver-202011?wid=1200&fmt=png-alpha) | `airpods_max_1_silver` |
| AirPods Max 1 | A2096 | Space Gray | `200A` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-spacegray-202011?wid=1200&fmt=png-alpha) | `airpods_max_1_space_gray` |
| AirPods Max 1 | A2096 | Sky Blue | `200A` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-skyblue-202011?wid=1200&fmt=png-alpha) | `airpods_max_1_sky_blue` |
| AirPods Max 1 | A2096 | Pink | `200A` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-pink-202011?wid=1200&fmt=png-alpha) | `airpods_max_1_pink` |
| AirPods Max 1 | A2096 | Green | `200A` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-green-202011?wid=1200&fmt=png-alpha) | `airpods_max_1_green` |
| AirPods Max 1 (USB-C) | A3184 | Midnight | `201F` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-midnight_FV1?wid=1200&fmt=png-alpha) | `airpods_max_1_usb_c_midnight` |
| AirPods Max 1 (USB-C) | A3184 | Starlight | `201F` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-starlight_FV1?wid=1200&fmt=png-alpha) | `airpods_max_1_usb_c_starlight` |
| AirPods Max 1 (USB-C) | A3184 | Blue | `201F` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-blue_FV1?wid=1200&fmt=png-alpha) | `airpods_max_1_usb_c_blue` |
| AirPods Max 1 (USB-C) | A3184 | Purple | `201F` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-purple_FV1?wid=1200&fmt=png-alpha) | `airpods_max_1_usb_c_purple` |
| AirPods Max 1 (USB-C) | A3184 | Orange | `201F` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-orange_FV1?wid=1200&fmt=png-alpha) | `airpods_max_1_usb_c_orange` |
| AirPods Max 2 | A3454 | Midnight | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-midnight_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_midnight` |
| AirPods Max 2 | A3454 | Starlight | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-starlight_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_starlight` |
| AirPods Max 2 | A3454 | Blue | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-blue_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_blue` |
| AirPods Max 2 | A3454 | Purple | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-purple_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_purple` |
| AirPods Max 2 | A3454 | Orange | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-select-202409-orange_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_orange` |
| AirPods Max 2 | A3454 | Silver (RED) | `202D` | whole | [Apple Store](https://store.storeimages.cdn-apple.com/1/as-images.apple.com/is/airpods-max-finish-select-202611-red_FV1?wid=1200&fmt=png-alpha) | `airpods_max_2_red` |
| Nothing Ear (2) | B155 | Black | `ACC520` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744032893637_Model=ear%20%282%29_Black,%20Status=L.png) | `b155_black` |
| Nothing Ear (2) | B155 | White | `DEE8C0` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744032848953_Model=ear%20%282%29_White,%20Status=L.png) | `b155_white` |
| Nothing Ear (stick) | B157 | White | `1016DD` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749145424_Model=ear%20%281%29_Stick,%20Status=L.png) | `b157_white` |
| Nothing Ear (a) | B162 | Black | `03464E` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749877131_Model=Cleffa_Black,%20Status=L.png) | `b162_black` |
| Nothing Ear (a) | B162 | White | `5E3FBC` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749824041_Model=Cleffa_White,%20Status=L.png) | `b162_white` |
| Nothing Ear (a) | B162 | Yellow | `8B6380` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749930809_Model=Cleffa_Yellow,%20Status=L.png) | `b162_yellow` |
| Nothing Headphone (1) | B170 | Black | `C19ECD` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1750670100575_Elekid-Black.png) | `b170_black` |
| Nothing Headphone (1) | B170 | White | `2D6FDA` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1750670036075_Elekid-White.png) | `b170_white` |
| Nothing Ear | B171 | Black | `A20444` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749604309_Model=Entei_Black,%20Status=L.png) | `b171_black` |
| Nothing Ear | B171 | White | `FEB1C7` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741749521806_Model=Entei_White,%20Status=L.png) | `b171_white` |
| Nothing Ear (3) | B173 | Black | `7D46E5` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1756373565755_Fera_Black_transparent%201.png) | `b173_black` |
| Nothing Ear (3) | B173 | White | `C1EBFD` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1756373547450_Fera_Black_transparent%201%282%29.png) | `b173_white` |
| Nothing Ear (open) | B174 | Blue | `CC3444` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1777347516615_Bule%20left.png) | `b174_blue` |
| Nothing Ear (open) | B174 | White | `FC3AAF` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1743688041865_1730719703745_left.png) | `b174_white` |
| Nothing Ear (1) | B181 | Black | `624011` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741748587328_Model=ear%20%281%29_Black,%20Status=L.png) | `b181_black` |
| Nothing Ear (1) | B181 | White | `31D53D` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741748382720_Model=ear%20%281%29_White,%20Status=L.png) | `b181_white` |
| Nothing Ear (a) | B183 | Black | `C34F3B` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741770389466_Model=Cleffa_Black,%20Status=L.png) | `b183_black` |
| Nothing Ear (a) | B183 | White | `404D6D` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741770432876_Model=Cleffa_White,%20Status=L.png) | `b183_white` |
| Nothing Ear (a) | B183 | Yellow | `839E9A` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741770484942_Model=Cleffa_Yellow,%20Status=L.png) | `b183_yellow` |
| Nothing Headphone (a) | B186 | Black | `BFD53B` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408980339_Elekid%20-%20Black.png) | `b186_black` |
| Nothing Headphone (a) | B186 | Pink | `98D02B` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408841600_Elekid%20-%20Pink.png) | `b186_pink` |
| Nothing Headphone (a) | B186 | White | `DE8953` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408937554_Elekid%20-%20White.png) | `b186_white` |
| Nothing Ear (3a) | B190 | Black | `E9C3BE` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1780404738097_L%403x%20%287%29_%E5%89%AF%E6%9C%AC.png) | `b190_black` |
| Nothing Ear (3a) | B190 | Pink | `148887` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1780405080315_L%403x%20%287%29_%E5%89%AF%E6%9C%AC2.png) | `b190_pink` |
| Nothing Ear (3a) | B190 | White | `7B2328` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1780404770588_L%403x%20%287%29.png) | `b190_white` |
| Nothing Ear (3a) | B190 | Yellow | `DB45D3` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1780405717071_L%403x%20%287%29_%E5%89%AF%E6%9C%AC3.png) | `b190_yellow` |
| Nothing Ear (note) | B191 | Black | `3824DB` | left, right, duo; no case | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1795680639550_20261126-160228.png) | `b191_black` |
| Nothing Ear (note) | B191 | White | `F5C1ED` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1795680600028_20261126-160232.png), [nothing.tech](https://cdn.shopify.com/s/files/1/0376/5420/0459/files/Ear_note_White.webp) | `b191_white` |
| Nothing Headphone (1) Pro | B192 | Black | `CDFDEC` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1789900111015_Lanturn-black@2x.png) | `b192_black` |
| Nothing Headphone (1) Pro | B192 | White | `086485` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1789900099084_Lanturn-Sliver@2x.png) | `b192_white` |
| Nothing Headphone (a) | B198 | Black | `6F6C71` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408980339_Elekid%20-%20Black.png) | `b198_black` |
| Nothing Headphone (a) | B198 | Pink | `A292C6` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408841600_Elekid%20-%20Pink.png) | `b198_pink` |
| Nothing Headphone (a) | B198 | White | `810478` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408937554_Elekid%20-%20White.png) | `b198_white` |
| Nothing Headphone (a) | B198 | Yellow | `97EF75` `79B3A9` | whole | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1769408702018_Elekid%20-%20Yellow.png) | `b198_yellow` |
| Nothing Ear (3) | B201 | Black | `056133` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1756373565755_Fera_Black_transparent%201.png) | `b201_black` |
| Nothing Ear (3) | B201 | White | `77FDD8` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1756373547450_Fera_Black_transparent%201%282%29.png) | `b201_white` |
| CMF Buds Pro | B163 | Dark Grey | `ADD2C4` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741768231346_Model=Buds%20Pro_Black,%20Status=L.png) | `b163_black` |
| CMF Buds Pro | B163 | Orange | `5F8F82` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741767800646_Model=Buds%20Pro_Orange,%20Status=L.png) | `b163_orange` |
| CMF Buds Pro | B163 | Light Grey | `2EB1CA` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741768151340_Model=Buds%20Pro_White,%20Status=L.png) | `b163_white` |
| CMF Neckband Pro | B164 | Dark Grey | `AE35FD` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769049849_Colour=Black.png) | `b164_black` |
| CMF Neckband Pro | B164 | Orange | `4DFC4A` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741768937776_Colour=Orange.png) | `b164_orange` |
| CMF Neckband Pro | B164 | Light Grey | `26C190` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741768999178_Colour=White.png) | `b164_white` |
| CMF Buds | B168 | Dark Grey | `150A27` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769684575_Model=Buds_Black,%20Status=L.png) | `b168_black` |
| CMF Buds | B168 | Orange | `D35E18` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769556972_Model=Buds_Orange,%20Status=L.png) | `b168_orange` |
| CMF Buds | B168 | Light Grey | `ACCE54` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769629537_Model=Buds_White,%20Status=L.png) | `b168_white` |
| CMF Buds Pro 2 | B172 | Dark Grey | `F29566` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769767533_Model=Buds%20Pro%202_Black,%20Status=L.png) | `b172_black` |
| CMF Buds Pro 2 | B172 | Blue | `2B353E` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769974381_Model=Buds%20Pro%202_Blue,%20Status=L.png) | `b172_blue` |
| CMF Buds Pro 2 | B172 | Orange | `A7B220` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769919101_Model=Buds%20Pro%202_Orange,%20Status=L.png) | `b172_orange` |
| CMF Buds Pro 2 | B172 | Light Grey | `CA36A6` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1741769879819_Model=Buds%20Pro%202_White,%20Status=L.png) | `b172_white` |
| CMF Headphone Pro | B175 | Dark Grey | `1EFB39` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1755252113794_01.png) | `b175_black` |
| CMF Headphone Pro | B175 | Light Green | `563DA5` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1755252068443_06.png) | `b175_green` |
| CMF Headphone Pro | B175 | Light Grey | `73C9EB` | whole | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1755252092399_02.png) | `b175_white` |
| CMF Buds 2 | B179 | Dark Grey | `19EF24` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011122235_Buds%202_Dark%20grey,%20Status=L.png) | `b179_black` |
| CMF Buds 2 | B179 | Light Green | `FF2AB0` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011152872_Buds%202_Light%20green,%20Status=L.png) | `b179_green` |
| CMF Buds 2 | B179 | Orange | `D9AB5D` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011177616_Buds%202_Orange,%20Status=L.png) | `b179_orange` |
| CMF Buds 2 Plus | B184 | Blue | `5C587F` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744788228544_Buds2plusL.png) | `b184_blue` |
| CMF Buds 2 Plus | B184 | Light Grey | `4AEB6E` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744787153263_20250416-150405.png) | `b184_white` |
| CMF Buds 2a | B185 | Dark Grey | `70F8E3` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744791169589_blackleftbuds.png) | `b185_black` |
| CMF Buds 2a | B185 | Orange | `509CAE` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744790726489_orange%20left%20buds.png) | `b185_orange` |
| CMF Buds 2a | B185 | Light Grey | `ED5412` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744791094331_lightgreyleft%20buds.png) | `b185_white` |
| CMF Buds Pro 2 | B187 | Dark Grey | `2F45F5` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438265979_Model=Buds%20Pro%202_Black,%20Status=L.png) | `b187_black` |
| CMF Buds Pro 2 | B187 | Blue | `0F1A4F` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438483077_Model=Buds%20Pro%202_Blue,%20Status=L.png) | `b187_blue` |
| CMF Buds Pro 2 | B187 | Orange | `1253C0` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438425779_Model=Buds%20Pro%202_Orange,%20Status=L.png) | `b187_orange` |
| CMF Buds Pro 2 | B187 | Light Grey | `E1BE45` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438313765_Model=Buds%20Pro%202_White,%20Status=L.png) | `b187_white` |
| CMF Clip Pro | B189 | Dark Grey | `DA1280` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1781425432677_Igglybuff%20-%20Black%20-%20L@2x.png) | `b189_black` |
| CMF Clip Pro | B189 | Light Blue | `8F28ED` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1781453563444_Igglybuff%20-%20Blue%20-%20L@2x.png) | `b189_blue` |
| CMF Clip Pro | B189 | Coral | `E6673A` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1781452772098_Igglybuff%20-%20Grey%20-%20L@2x_%E5%89%AF%E6%9C%AC.png) | `b189_orange` |
| CMF Clip Pro | B189 | Light Grey | `DCD2CB` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1781451637061_Igglybuff%20-%20Grey%20-%20L@2x.png) | `b189_white` |
| CMF Buds Neo | B193 | Black | `B9A055` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1778846770910_L@3x.png) | `b193_black` |
| CMF Buds Neo | B193 | Dark Blue | `7EFA9B` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1778846941588_L@3x%20%286%29.png) | `b193_blue` |
| CMF Buds Neo | B193 | White | `8919B6` | left, right, case, duo | [Nothing X](https://d1zc89dd4u2mk2.cloudfront.net/device_sku/1778846869980_L@3x%20%285%29.png) | `b193_white` |
| CMF Buds Pro 2 | B195 | Dark Grey | `F51D3D` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438265979_Model=Buds%20Pro%202_Black,%20Status=L.png) | `b195_black` |
| CMF Buds Pro 2 | B195 | Blue | `1D07D4` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438483077_Model=Buds%20Pro%202_Blue,%20Status=L.png) | `b195_blue` |
| CMF Buds Pro 2 | B195 | Green | `53BFE6` | left, right, case, duo | [ear-web](https://raw.githubusercontent.com/radiance-project/ear-web/d076e1371572fbf0a14b441f9b3cafbf9a237e04/res/assets/b187_green_left.webp) | `b195_green` |
| CMF Buds Pro 2 | B195 | Orange | `9EAC04` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438425779_Model=Buds%20Pro%202_Orange,%20Status=L.png) | `b195_orange` |
| CMF Buds Pro 2 | B195 | Pink | `072714` | left, right, case, duo | [ear-web](https://raw.githubusercontent.com/radiance-project/ear-web/d076e1371572fbf0a14b441f9b3cafbf9a237e04/res/assets/b187_pink_left.webp) | `b195_pink` |
| CMF Buds Pro 2 | B195 | Light Grey | `A544CE` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1742438313765_Model=Buds%20Pro%202_White,%20Status=L.png) | `b195_white` |
| CMF Buds 2 | B197 | Dark Grey | `3B1320` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011122235_Buds%202_Dark%20grey,%20Status=L.png) | `b197_black` |
| CMF Buds 2 | B197 | Light Green | `359A7D` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011152872_Buds%202_Light%20green,%20Status=L.png) | `b197_green` |
| CMF Buds 2 | B197 | Orange | `00FDED` | left, right, case, duo | [Nothing X](https://dmen2t88o28qi.cloudfront.net/device_sku/1744011177616_Buds%202_Orange,%20Status=L.png) | `b197_orange` |

## Sources

Facts only from the GPL and AGPL projects, no code.

* [nothingctl](https://github.com/FormalSnake/nothingctl) 0.2.0 and FormalShell, both MIT and the owner's.
* [librepods](https://github.com/kavishdevar/librepods) at `89356c08` (GPL): AirPods packets, settings and features.
  LinuxPods and librepods-gnome (GPL): which services compete for the channel.
* [ear-web](https://github.com/radiance-project/ear-web) at `d076e137` and `108c8545` (AGPL): Nothing frames, Fast Pair ids.
* Nothing X 3.10.7 for Android: `devices_info_list.json` (models, colours, ids, pictures) and `ear_white_list.json`
  (features per model).
* Apple: [identify your AirPods](https://support.apple.com/en-us/109525) (model numbers, 2026-09-25), the
  [AirPods User Guide](https://support.apple.com/guide/airpods/welcome/web) (pairing), the specification pages (sizes) and
  the store (pictures). [AppleDB](https://appledb.dev) for product ids.
* BlueZ D-Bus documentation: `org.bluez.Profile`, `org.bluez.AdvertisementMonitor`, `org.bluez.Device`.
* Measured by the owner: the Pro 3 ignores Off, ignores mode changes while out of the ears, and applies them within 2 s
  in the ear; the Headphone Pro's wait after connecting.
