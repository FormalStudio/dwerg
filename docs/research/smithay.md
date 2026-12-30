# Dwerg's Smithay: the `dwerg` branch

Dwerg pins a revision of the branch `dwerg` of github.com/FormalSnake/smithay. The branch is upstream
master plus a short queue of patches, one commit per fix. It replaces the pin `ace96d66` of the branch `formal`,
which ShojiWM keeps using and which nothing here touches.

* Base: upstream `907cdaa7` (2026-12-22). `formal` left upstream at `5fb12b87` (2026-07-29), 169 commits earlier.
* Head: `20d6daf4b50589b055878f86c085b8d42fc45841`. The tags `dwerg-2026-12-24` (`09195117`) and `dwerg-2026-12-24-2` (`2507dfec`)
  keep the heads from before the two reviews, for whoever still pins them.
* wayland-rs: the fork's `a7bbd722`. Upstream asks for `wayland-backend ^0.3.15`; the fork's is 0.3.16 and `cargo tree`
  shows it in use. crates.io has 0.3.17, which adds `Send` and `Sync` to the client's `ReadEventsGuard` and has none of the fork's three fixes. So no `dwerg` branch there.
  The third, `a7bbd722`, is for the question about overlays: a global with a filter that is made while clients are connected was announced to all of them.

## The patches

| Commit | What | Why Dwerg needs it | Upstream |
| --- | --- | --- | --- |
| `cf49319f` | Tearing page flips, with a synced flip when the driver refuses, and the refusal reported | Games that ask for tearing | No |
| `9b1ef871` | A frame the driver rejects with VRR on goes out again without it | One bad connector and mode pair must not freeze an output | No |
| `33c9f8d3` | `update_cursor_position` moves the cursor plane without a render | Pointer motion on Intel, AMD and NVIDIA | No |
| `8596c1ca` | Opaque regions round inwards | Dark line at the edge of GTK windows at fractional scales | No |
| `887e4c70` | `framebuffer_capture_region`: an effect says what it reads outside its geometry | Blur without trails | No |
| `b76414c4` | A texture keeps its framebuffer object | NVIDIA stalls in `glDeleteFramebuffers`; blur binds textures every frame | No |
| `16c4ae98` | An element that appears does not damage what is below it | A popup's first frame redrew the whole output | No |
| `2b65a073` | Text input stays reachable, and is taken back, in the cases `set_compositor_input_method` misses when the compositor is the input method | Emoji picker | No |
| `b203536e` | `TextInputHandle::text_field` | Emoji picker at the caret, nothing remembered from password fields | No |
| `66ca0109` | A paste that leaves the clipboard with its owner | Emoji into apps without text-input | No |
| `4053a978` | `inject_text_keysyms` sends its keymaps to the focused client only | Typing into a Wayland app must not undo what is bound for X11 apps | No |
| `f8c9ec85` | `UnderlyingStorage::Dmabuf` | The compositor's own cursor on Apple's overlay plane | No |
| `8e5fa26a` | `X11Wm::connection` | Emoji into X11 apps, see below | No |
| `1a0a899b` | `TouchHandle::cancel` reaches fingers that are held still | A gesture or a drag that takes over a touch has to end it for the client | No |
| `d6f6dd7b` | A read of a framebuffer leaves it readable | Follows from `b76414c4`: the next blit from a texture whose pixels were read copied nothing | No |
| `012462ac` | The damage of a buffer that a client turned is where its surface shows it | The wrong part of such a window was drawn again | No |
| `d4dffed5` | An anchor rectangle without a size is allowed | An app that places a popup at a point was ended | No |
| `714adde9` | A subsurface moves with its parent's commit, and only what it committed is shown | Video and web content out of step with the window around it | No |
| `9e60f632` | A viewport made after the first picture is checked for whole sizes. A second viewport or fractional scale is an error of the object that was asked | Our own check in `surface/mod.rs` can go | No |
| `292f4c27` | A new buffer scale or transform counts without a new buffer | It was ignored until the next picture | No |
| `d00ee84a` | Tests for the four above, from a client's side | | No |
| `0d0a9af1` | A test for `d6f6dd7b` on a window's own framebuffer | A pbuffer stands in for the window | No |
| `b9feb6dd` | A new subsurface and the order of subsurfaces wait for the parent's commit, like the position since `714adde9` | It was shown at 0,0 until the parent committed | No |
| `3eae2724` | A viewport or a crop on a turned buffer draws the right part, and the damage and opaque parts of memory and texture elements follow the transform | Whatever is drawn with an element of Smithay; `picture.rs` inverts itself and does not change | No |
| `2e20cd69` | A drag by touch that is cancelled ends the touch for the client | It went on getting motion and up | No |
| `777bc415` | `CompositorHandler::subsurface_destroyed` | A video stayed on the page after its subsurface was destroyed, until the window committed | No |
| `7a151ba7` | A surface that goes gives back the buffers of its held commits | A client that destroyed a surface while a commit waited never got that buffer back, nor its release point | No |
| `c1f87de0` | An error of fifo and commit-timing names its object, and a time with a second or more in its nanoseconds is refused | The error reached the client on another object | No |
| `7c4dec0c` | Tests for both | | No |
| `68f3e9e1` | A layer surface may ask for a size over `i32::MAX` | The compositor panicked | No |
| `95549006` | The names of the mime types a source can have are bounded, and its client is told | One client could fill the memory of the compositor and of all others | No |
| `747711f0` | The same for what an X11 client offers. Only with the feature `xwayland`, and no test drives the X11 path yet | | No |
| `262409f1` | A buffer with a release point that a later commit replaces before it was applied is released, also when that commit has no buffer or no points | A synchronized subsurface that did so before its parent committed never got that buffer back | No |
| `2814f87b` | A client that lost the keyboard still sets the selection, when its serial is that of a key, button or touch it was sent and nothing was selected since | Electron answers Ctrl+C some 50 ms later, and the copy was lost when another window had the keyboard by then | No |
| `4ea005f5` | The serial of a late copy may be that of any event; the latest key, button or touch up to it counts | GTK 3 names the last serial it saw, which is often that of the keyboard or the pointer leaving, so Firefox lost its copy | No |
| `c4e76ff5` | Framebuffers are let go with `CLOSEFB`, and with `RMFB` where the kernel has no such call | `RMFB` takes the locks of all outputs while the buffer is on a plane, so one display's change made another miss frames | No |
| `cfcf2fc5` | The blob with the mode is destroyed with the atomic surface that made it | Each display that went left one in the kernel, and each blob takes a number | No |
| `41709c95` | `FrameFlags::SKIP_TESTS` renders a frame without a test commit | A test commit waits for the locks that setting the mode of another display holds, and the main thread with it | No |
| `d38e4a91` | `shm::BufferMemory` lets another thread read a buffer without its `wl_buffer`, and says when the file was too short | The thread that uploads must not post errors or send the last release: a client's objects belong to the main thread | No |
| `8ecf9578` | A reset of an atomic surface waits for the commits and tests of other threads | It destroys the mode's blob, which their request may name. Dwerg waits by itself, and the fork should not count on that | No |
| `8c33b9b0` | `zwp_linux_dmabuf_v1` is offered in version 5, not 6 | Version 6 has no `main_device` event. Mesa from 26.3 on binds it and then ignores what a window is told of its display's plane, so no fullscreen OpenGL or Vulkan window is scanned out. **Goes back to 6** when Mesa takes feedback without a main device. It has not been reported to Mesa. For 2R: below 6 a client does not say which GPU its buffer is for (`set_sampling_device`), so `dmabuf_imported` goes on asking each, and `NodeFilter::Node` would keep clients' buffers from the planes | No |
| `61d999a5` | `XdgActivationHandler::request_activation_unknown_token` | An app that activates its window with a token that was used or is too old got nothing, where its window should ask for attention | No |
| `4e094435` | Damage of a surface is cut to the surface before it is turned and scaled | Toolkits say "everything" with the largest numbers there are. On a buffer that is turned or has a scale the far corner went over what 32 bits hold, and the damage was lost | No |
| `198116ea` | `TextInputActivation::input_method_may_use`: a field that is withheld tells an input method nothing and gets nothing from it | A password dialog, the lock, and fields of the shell's for a password. Smithay forwarded the text around the caret whatever the compositor said | No |
| `157203c4` | The grab of an input method gets no keys while a field is withheld from it | It would read the password from the keys | No |
| `d27ef0e4` | An export of xdg-foreign remembers all children that were made of it | It remembered the last one, so that the other dialogs of an app kept a parent that was taken back | No |
| `3ca89f5e` | A key whose press went to the grab of an input method is not among those that are down for the next focus | It stayed down there: the release goes to the grab as well | No |
| `881daf71` | `InputMethodHandler::keyboard_is_private`: a grab that is taken then, or in a withheld field, is told of no modifiers, and of those that changed without it before its next key | A program that let go of its grab and took it again could read Shift and Ctrl from the lock | No |
| `364565fe` | Only the grab in use ends the keyboard's grab when it goes | One of a second input method, which was refused, took the keyboard from the first | No |
| `20d6daf4` | `InputMethodHandle::instance_id` | One that takes the place of another within a turn has to be told of the field in use | No |
| `c6633ff2` | `XWayland::spawn_with_sockets` takes listening sockets that the compositor keeps | Xwayland starts with the first X11 client and again after its end, always under the same number | No |
| `ccb10a13` | `XwmHandler::dispatch` is around all that the window manager does by itself | A panic in it is caught there, and a clock runs, so that neither costs more than the X11 apps | No |
| `bf54eb37` | A panic while the state of a surface is held does not poison it | The compositor that caught one panicked again when it removed the surface | No |
| `fd3f966e` | The names of atoms are not asked for what is only logged | Each was a wait for Xwayland, and any client could end the window manager with a name that is not UTF-8 | No |
| `6432578b` | The source of X11's focus release ends with the window manager | It held its own ping, so every start of Xwayland left a descriptor open | No |
| `1f00160e` | The window manager's connection does not count for Xwayland's `-terminate`, and has said so before clients can come | Xwayland never ended, since it always had one client left | No |
| `4f5f512d` | Each commit of the active field is answered with `done`, which repeats what is being composed. What an input method had not finished is taken back when its field goes | Chromium sends its caret and its text only when the serial of a `done` is the number of its commits, so the emoji picker did not hang at the caret there and could take nothing back. Mutter answers too | No |
| `5dd89f68` | A plane turns a buffer as it would be drawn on a turned output | A mirrored output asked the plane for a mirror without a turn, which the kernel refuses, so a game was never scanned out there. With a quarter turn as well it was mirrored the wrong way, and a buffer that is upside down was mirrored from left to right | No |
| `6cd7a1f1` | The pointer keeps its plane on a turned output. A buffer that is larger than what a client shows of it is not copied to the plane | The pointer was drawn into the picture, which ended the scanout of a game whenever it moved | No |
| `c8870f62` | `X11Wm::prepare_wm` and `accept_clients`, which `start_wm` does in one | An app that connected at once read no size of text and no list of what the window manager can do, and most read them once | No |
| `13778759` | `WaylandDndGrabHandler::dnd_grab` and the `origin` of `dnd_requested`. `WlOfferData` has `choose_action`, `is_heard`, `is_answered`, `action`, `give_up` and `wl_offers`. A source hears of each answer and of one end | Smithay's own grab ends with the button, drops the other fingers and forgets the drag at the drop. Dwerg holds a drag itself, until the picture is home, and asks for the action again when a key changes. A target that went between the drop and its `finish` left the source waiting, and a `finish` before the drop told the source of a move to delete | No |
| `b44d45f2` | A buffer in one of Intel's layouts needs the bytes of its tiles, and not its stride times its height | Mesa 26.3 leaves out the tiles of the last row that lie beyond the width. Each Vulkan program with a window of such a size was ended, Dwerg's own shell at the start first of all | No |
| `8cc2b482` | A frame makes one GL fence for all the textures it was drawn from, when it is finished, and not one after each draw. Another renderer that wants to write to one waits until then, and gets an error after half a second | On an M4 the driver hands over what was drawn so far with each fence. A frame was three jobs or four for the GPU, and the jobs of a client ran between them | No |

A client that never commits the parent does not get its subsurface shown since `b9feb6dd`. wlroots (`subsurface_handle_parent_commit`) and
Mutter (`meta_wayland_surface_apply_placement_ops`) do the same, and mpv (`flip_page`), GTK (`has_pending_subsurface_commits`), Chromium
(`WaylandFrameManager`) and Firefox (`moz_container_wayland_invalidate`) commit the parent after they make one.

These came out different from `formal`:

* **Opaque regions.** `formal` rounds inwards with a plain `floor`, and a product just below a whole number loses a pixel: a
  fullscreen window on 3024x1964 at scale 1.25 claims 3023x1963. It then fails the test for covering the output, the wallpaper stays an element
  of the frame, and the window is not scanned out on the primary plane. Edges within 1e-4 of a pixel now count as on it. A test sweeps 13 display
  sizes over all scales from 0.5 to 4 in steps of 1/120. `formal` still has this; 2560x1440 at 1 and 2560x2880 at 1.25 come out whole.
* **VRR rejection.** The retry without VRR also covers `commit_frame` and `update_cursor_position`; on `formal` a cursor move that is refused fails for good.
  Plane tests carry the VRR flag, so failures from before are forgotten when it changes, or scanout stays off after the retry.

* **Framebuffer reuse.** `formal` freed framebuffers through a queue shared by the whole EGL share group.
  Framebuffer names belong to one context, so a second renderer could delete one of its own. Each renderer now has its own queue.
  A texture remembers the framebuffer of the first renderer that binds it. A second renderer that draws to the same texture still makes and frees one per
  bind, which is the stall on NVIDIA again: let one renderer draw to a texture, and give each GPU's renderer textures of its own.
* **`update_cursor_position` with VRR on.** `formal` refused it. A cursor-only commit does refresh a VRR panel,
  which is right on a desktop and wrong in a game, so the caller decides.

## Not needed

An `xdg_output` with a size of its own for one client. Dwerg makes outputs for Xwayland alone (`Output::create_global_with_filter`) and leaves its `client_scale` at 1 ([ARCHITECTURE.md](../ARCHITECTURE.md#sizes-in-x11)).

## A cursor on an overlay plane

Apple's display controller has a primary and an overlay plane per CRTC and no cursor plane. Upstream's overlay
path already takes `Kind::Cursor` elements, asks the driver with a test-only atomic commit and composites the
element when the driver says no. What it lacked is a buffer: only a client's `wl_buffer` could be exported.

A render element now returns `UnderlyingStorage::Dmabuf(&dmabuf)` from `underlying_storage`, with
`Kind::Cursor` as its kind, and its `draw` stays the fallback. Rules for the caller:

* The dmabuf has an explicit modifier, and its node matches the exporter's `NodeFilter`, as for clients' buffers.
* Drawing to it is finished before the element is handed over. The plane gets no acquire fence.
* Keep the `Dmabuf` handle. The framebuffer is cached per handle, so exporting the same buffer again makes a new one.
* `Dmabuf::is_shared` is true while a frame still holds the buffer. Draw the next picture into another one until it is false.
* A new picture is a new buffer and a new commit counter. Moving the cursor changes neither.
* `FrameFlags::SKIP_CURSOR_ONLY_UPDATES` covers a cursor on an overlay too.
* `update_cursor_position` answers `NotApplicable` without a cursor plane. Motion goes through `render_frame` there.

**Tested:** export of the storage, one framebuffer per buffer, the cache entry going away with the buffer, the hold
until the frame is replaced, a y-inverted buffer, and the refusal of a buffer without modifier.

**Not tested, needs the hardware:** the skaibox has no vkms module and its DRM card is closed to this account, so no
test assigns a plane. Whether Apple's driver takes ARGB8888 with the cursor's modifier on its overlay, at positions partly off
screen, unscaled at every size, and next to a client buffer on the primary plane, has to be seen on the mbp14.

## A paste that leaves the clipboard alone

For Wayland clients without text-input. `offer_data_device_paste(dh, seat, mime_types, user_data)` offers the compositor's own data to the
focused client as its selection. The owner's source is never cancelled, and clipboard managers on `wlr-data-control` or
`ext-data-control` do not see the offer. The request for the data arrives in `SelectionHandler::send_selection` with `user_data`.

There is no timer. The paste ends, and the client gets the real clipboard back:

* at a new selection, from whatever client. Smithay does this.
* when the focused surface changes. Smithay does this in `set_data_device_focus`, also when it names the same client again, so
  Dwerg calls that for every change of the surface and not only of the client.
* at the user's next key press or button. Dwerg calls `end_data_device_paste` for that, before it passes the key on. The keys of the paste shortcut
  it sends itself do not count.

A client that has read the offer can read it again, so the read is no sign to end it. One that reads late, from the offer it already has, still gets the data.

**When the focused app owns the clipboard, Dwerg types.** GTK 4, Qt and Chromium ignore every offer while a source of their own is the selection, so the
app would paste what the user copied in it. `offer_data_device_paste` offers nothing then and returns `false`, and Dwerg calls
`KeyboardHandle::inject_text_keysyms` in place of the paste shortcut.

**Why the paste stays the first choice.** Typing would do without a clipboard and without knowing the app's paste shortcut, but it does not arrive everywhere:
Chromium's `KeyEvent::GetCharacter` drops characters above U+FFFF, which most emoji are. GTK 4 and Qt take them. Current Chromium has text-input-v3 on by
default and needs neither way; an Electron app without it needs the paste. This was read in the toolkits' sources, not run.

One case is left without an answer: such an Electron app that owns the clipboard itself. A typed emoji above U+FFFF does not appear in it. Taking the clipboard
from it would work and lose what the user copied, so Dwerg does not.

## Typing into X11 apps

The paste does not reach them: it goes to `wl_data_device`, and X11 apps get the clipboard from `X11Wm`, whose `new_selection` takes the
ownership from the X11 app that has it. So Dwerg types the text, and the clipboard is not involved. The work is in 2I and 2O. What Smithay has for it was read
in its source and in Xwayland 24.1's, and not run:

1. **Find a spare keycode.** `X11Wm::connection()` (our patch) is the window manager's `x11rb` connection. `get_keyboard_mapping` shows the keycodes
   without keysyms.
2. **Let earlier keymaps arrive.** A new `wl_keyboard.keymap`, at a change of layout, replaces the map of Xwayland's keyboard and every binding with it. One that still
   sits in the Wayland buffer would go out together with the key and undo the binding just before it. So call `flush_clients()` on the display, and then ask something on the X connection: a
   server that is busy with this connection reads its next request without looking at the Wayland socket. The answer leaves when it goes back to polling, and there it
   reads the Wayland events before any further request.
3. **Bind it.** `change_keyboard_mapping` with two keysyms per keycode, the same one twice: `0x01000000` plus the code point, or the code point itself for Latin-1. A single keysym
   with a case is expanded to its small and capital form, so É would be typed as é. Twice the same gives É with and without Shift. The server applies it to the core keyboard and to every device behind it, Xwayland's own included. Press nothing before Xwayland has answered a later request: from then on the binding
   holds for every key that comes on any socket. Dwerg does not block for either answer, `x11/asks.rs` says how.
4. **Press it over `wl_keyboard`**, with `KeyboardHandle::input_forward`, or `input_forward_bypassing_grab` while the picker borrows the keyboard. Real keys take the same way,
   so the order between them is the order of the calls. XTEST is the wrong way in: its requests come over another socket, with no order against real keys, and it is another device, so the
   server swaps the core keymap at each change between the two.
5. **Do not restore at once.** An app that hears of a new mapping asks the server for it, and gets the one of that moment. A binding taken back right after the key is gone by then, and the app
   sees no character. Leave it: the keycode had no use. A text with several code points takes a keycode for each, and the next text takes others, oldest first.

A held Ctrl, Alt or Super still applies to the key, so type when `modifier_state()` has none. Bind before every text, since a change of layout in between has taken the
bindings away, and change no keymap between step 2 and the last key.

`KeyboardHandle::inject_text_keysyms` (upstream) types keysyms into the focused client with a keymap of its own and puts the seat's keymap back in the same burst. That is point 5,
so it suits Wayland clients, which take the events in order, and not X11 ones. Upstream sends those keymaps to every client, Xwayland too, which would take the bindings away; our
patch sends them to the focused client alone.

## Text input when the compositor is the input method

`TextInputHandle::set_compositor_input_method` is upstream. It sends `enter` and `leave` without an input method client,
and `commit_string` and `delete_surrounding_text` work through the handle. It gave no way to read what the field says about itself.
`TextInputHandle::text_field()` returns the enabled field's surface, caret rectangle (surface coordinates), content hint and purpose.

Before the picker remembers what was inserted, it checks the hints `HiddenText` and `SensitiveData` and the purposes `Password` and `Pin`: a client can say it
in either place. The hint `None` with the purpose `Normal` is also what a client that said nothing has. It means unknown, not harmless.

## When `frame_submitted` fails

`DrmCompositor::frame_submitted` marks the pending frame as shown and then submits the queued one. When that fails, it returns the error, and the `user_data` of
the frame that was just shown is lost, together with the frame that was queued. Upstream has the same. So Dwerg gives `queue_frame` no presentation feedback to
keep. Its `user_data` is a frame number, and the feedback waits in the output's own queue by that number. The vblank belongs to the oldest frame
in that queue whatever `frame_submitted` returns: on an error Dwerg sends its feedback, discards the feedback of the frame that did not go out, and
renders again.

## Dropped from `formal`

| Patch | Reason |
| --- | --- |
| `3e794be0` refresh rate override per client | Not needed. Xwayland is one client for all X11 apps, also with `X11Wm` in the compositor, and was feared to pace them to one monitor. Under anvil with a 60 Hz and a 240 Hz screen each X11 window got the rate of its own ([gaming-x11.md](gaming-x11.md#on-the-real-screens)). 2O checks it again |
| `bbc5c5f8`, `a04c9a0c` `render_texture_to_texture`, `with_deferred_frame_flushes` | Dwerg writes its own blur, and `GlesRenderer::with_context` with `GlesTexture::tex_id` is enough for that |
| `36d6aecc` `Output::set_subpixel` | No use in Dwerg |
| `5f0e6ebf` `Space::refresh_with` | Dwerg does not use `Space` |
| `9580beee` session lock: invalid unlock | Upstream has it (`8d33fec9`, `70f04625`, `fea33c8f`) |
| `2d5b862f` keymap updates for input method grabs | Upstream has it (`8a270232`) |
| `c3e30785`, second half: order of nested effects | Upstream has it (`6054b787`). Its rule that transparent elements add no damage fits ShojiWM only |

## API changes from `ace96d66`

The modules lifted from ShojiWM hardly notice them: screencopy, colour management, DRM colour metadata, ICC, VRR, foreign buffers,
scanout feedback, tearing, output power, GPU memory and thread priority use none of the changed names. This was read from
their imports, not compiled. Three places need a look:

* **presentation**: `send_frames_surface_tree` sends no frame callback to a surface without a buffer any more, nor to its
  subsurfaces. ShojiWM's own throttling sits on top of it.
* **flip clock and frame submit (from `tty.rs`)**: `queue_frame_tearing`, `take_async_rejection`, `take_vrr_rejection`, `use_vrr` and
  `update_cursor_position` keep their names. The last one no longer refuses with VRR on, and falls back without it.
* **anything that matches on `UnderlyingStorage` or `ExportBuffer`** has the new `Dmabuf` variant.

What Dwerg's own code meets:

| Area | Change |
| --- | --- |
| Input times | `backend::input::InputTime` replaces `u32` and `u64`; `InputTime::now()` for made-up events |
| Keyboard | `input_intercept` takes a `KeyboardSource` first and returns an `Option`, `None` when the key was already in that state. `KeyboardTarget::key_repeat` and `KeyboardGrab::input_repeat` are required. `KeyboardInnerHandle::current_focus` returns a clone, `keysym_handle` became `xkb()` |
| Grabs | Grabs have their own mutex. `PointerInnerHandle::current_pressed` returns a `Vec`. `KeyboardGrab` is `Send` |
| Text input | `TextInputActivation` has to be implemented |
| Virtual keyboard | Sends nothing to clients itself: `VirtualKeyboardHandler` receives input events |
| Pointer constraints | `remove_constraint` gets a `ConstraintRemove` reason |
| Session lock | `lock_destroyed` is required, `new_surface` can come from several lock attempts, `LockSurface::ext_session_lock` tells them apart |
| Decoration | `XdgDecorationHandler::decoration_destroyed` is required |
| X11 | `WmWindowProperty::Other` forwards unknown properties, `XWayland::spawn_with_inherited_env` passes the whole environment, XSETTINGS can be removed and cleared |
| DRM lease | `drm_lease_state` returns an `Option` |
| Tablet | `with_tools` became `get_tools`; pads have button, ring and strip events |
| New | `wayland::virtual_pointer`, `input::keyboard::repeat`, `Renderer::invalidate_caches`, `Output::create_global_with_filter` |

### spikes/foundation against the branch

The compositor half (`comp`, features `wayland_frontend, renderer_gl, use_system_lib, desktop`) in a scratch copy needed two changes:

* `impl PointerConstraintsHandler for State {}`: a `wl_surface` as pointer focus requires it now, and all its methods have defaults.
* `InputTime::from_millis(..)` for the time given to `KeyboardHandle::input`.

`delegate_dispatch2!`, `Dispatch2` and `GlobalDispatch2` work as before.

## Checks

Run on 2026-12-24 in the `dwerg-dev` image on the skaibox.

* `cargo test --features test_all_features`: 107 unit tests and 98 doc tests pass, 11 doc tests are marked ignored upstream.
* Clippy with `-D warnings` passes for smithay, anvil, smallvil and smithay-drm-extras. anvil and `wlcs_anvil` build.
* These feature sets check: Dwerg's four (`wayland_frontend, renderer_gl, use_system_lib, desktop`), `backend_drm` alone, `backend_drm, backend_gbm`.
* wlcs against anvil, 1,225 tests: 196 pass, 695 fail, 334 skipped, on upstream `907cdaa7` and on the branch. Before the review's fixes each test had the same result on
  both; after the first review's the three counts are the same. It was not run again after the second review's. The four
  filters upstream's CI runs have no failure. Most of the 695 stop early: 341 test windows attach a buffer before the first
  configure, which Smithay refuses, and 266 time out. What such a test would have checked after that point is not compared.
* Nothing here ran on a display: tearing, the VRR retry, the cursor moves and the overlay cursor compile and, where noted, have tests of
  their bookkeeping. The NVIDIA framebuffer stall was found and fixed on `formal`; this version of the patch has not run on NVIDIA.

## What could go upstream

Upstream's `AI.md` wants AI-written code named as such in the commit message, a submitter who understands every line, and issue
and pull request text written by a person. So the owner decides and sends; nothing has been sent.

* Ready as they are, each a bug with a test or a small diff: opaque region rounding, the text input fixes, the keymaps of `inject_text_keysyms`, the damage of an appearing element.
* Needs an API discussion first: `text_field`, `framebuffer_capture_region`, the paste offer, `UnderlyingStorage::Dmabuf`, `X11Wm::connection`, `update_cursor_position`.
* Needs proof on hardware first: tearing flips, the VRR retry, framebuffer reuse (this version has not run on NVIDIA).

## Moving the branch forward

1. `git fetch https://github.com/Smithay/smithay.git master`, and read `git log <base>..FETCH_HEAD` and the diff of `CHANGELOG.md`.
2. In a worktree on a new local branch: `git rebase --onto FETCH_HEAD <base>`. Drop a patch as soon as upstream has the fix. Fold a correction into the
   patch it corrects, so the queue stays one commit per fix.
3. Test in the `dwerg-dev` image: `cargo test --features test_all_features`, clippy with `-D warnings`, `cargo build -p anvil`, and wlcs's anvil
   suite on both the new base and the branch. Compare the two result lists, not the number of failures: plain upstream fails most of
   wlcs, and its CI runs four filters.
4. Dwerg pins a revision, so an old one must stay reachable. Tag the old head (`dwerg-<date>`) and push the tag before the branch is replaced.
   Replacing the branch is a force push: the owner confirms it.
5. Compare the version of `wayland-backend` upstream asks for with the wayland-rs fork's. Cargo ignores a `[patch]` whose version does not
   fit and only warns, so check with `cargo tree -i wayland-backend`.
