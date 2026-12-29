//! Tests of the whole desktop: the compositor in a process of its own with scripted clients or the real shell. Each package
//! has its own file here, and this list belongs to the core owner.
//!
//! | File | Package |
//! | --- | --- |
//! | `access`, `guests` | 1H |
//! | `auth` | 2L |
//! | `bench` | 1E |
//! | `binary`, `damage`, `frames`, `latch`, `shell` | the core owner |
//! | `idle`, `lock` | 2K |
//! | `cast`, `sharing` | 3B |
//! | `emoji` | 2I |
//! | `clipboard_history` | 4C |
//! | `frame_ring` | 2A |
//! | `memory` | 1G |
//! | `chimes`, `notices`, `osd` | 2F |
//! | `now_playing` | 2H |
//! | `input` | 2B |
//! | `overview` | 1F |
//! | `displays` | 2T |
//! | `drag` | 2Q |
//! | `costs`, `dash`, `panel`, `previews`, `search`, `stage` | 1D |
//! | `private` | 3N |
//! | `protocols` | 2D |
//! | `results` | 3C |
//! | `settings` | 2G |
//! | `settings_app` | 3G |
//! | `roles`, `windows` | 1C |
//! | `tiling` | 2S |
//! | `session` | 2E |
//! | `title_bars`, `window_frames` | 2N |
//! | `hanging`, `switcher`, `window_menu`, `wm` | 2C |
//! | `x11` | 2O |

#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at the first thing that is wrong")]

mod access;
mod auth;
mod bench;
mod binary;
mod cast;
mod chimes;
mod clipboard_history;
mod costs;
mod damage;
mod dash;
mod displays;
mod drag;
mod emoji;
mod ends;
#[allow(dead_code, reason = "the app's own tests use the rest")]
#[path = "../../apps/dwerg-settings/tests/fprintd/mod.rs"]
mod fprintd;
mod frame_ring;
mod frames;
mod guests;
mod hanging;
mod idle;
mod input;
mod latch;
mod lock;
mod memory;
mod notices;
mod now_playing;
mod osd;
mod overview;
mod panel;
mod plugin_layout;
mod previews;
mod private;
mod protocols;
mod quick;
mod results;
mod roles;
mod search;
mod session;
mod settings;
mod settings_app;
mod sharing;
mod shell;
mod stage;
mod switcher;
mod tiling;
mod title_bars;
mod uploads;
mod window_border;
mod window_frames;
mod window_menu;
mod windows;
mod wm;
mod x11;
