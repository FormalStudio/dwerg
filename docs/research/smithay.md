# Dwerg's Smithay: the `dwerg` branch

Dwerg pins a revision of the branch `dwerg` of github.com/FormalSnake/smithay. The branch is upstream
master plus a short queue of patches, one commit per fix. It replaces the pin `ace96d66` of the branch `formal`,
which ShojiWM keeps using and which nothing here touches.

* Base: upstream `907cdaa7` (2026-12-22). `formal` left upstream at `5fb12b87` (2026-07-29), 169 commits earlier.
* Head: `09195117c3dc49b03f99a40e4a02a85eac4e4e67`.
* wayland-rs: the fork's `b3c04229` stays. Upstream asks for `wayland-backend ^0.3.15`; the fork's is 0.3.16 and `cargo tree`
  shows it in use. crates.io has 0.3.17, which adds `Send` and `Sync` to the client's `ReadEventsGuard` and has neither of the fork's two fixes. So no `dwerg` branch there.

## The patches

| Commit | What | Why Dwerg needs it | Upstream |
| --- | --- | --- | --- |
| `cf49319f` | Tearing page flips, with a synced flip when the driver refuses, and the refusal reported | Games that ask for tearing | No |
| `5b8c453d` | A frame the driver rejects with VRR on goes out again without it | One bad connector and mode pair must not freeze an output | No |
| `02fcb532` | `update_cursor_position` moves the cursor plane without a render | Pointer motion on Intel, AMD and NVIDIA | No |
| `5955fbdc` | Opaque regions round inwards | Dark line at the edge of GTK windows at fractional scales | No |
| `65b1eb9d` | `framebuffer_capture_region`: an effect says what it reads outside its geometry | Blur without trails | No |
| `184334d7` | A texture keeps its framebuffer object | NVIDIA stalls in `glDeleteFramebuffers`; blur binds textures every frame | No |
| `448f23fe` | An element that appears does not damage what is below it | A popup's first frame redrew the whole output | No |
| `4f8b75f9` | Text input stays reachable in three cases when the compositor is the input method | Emoji picker | No |
| `f07b5d22` | `TextInputHandle::text_field` | Emoji picker at the caret, nothing remembered from password fields | No |
| `0235c49b` | A paste that leaves the clipboard with its owner | Emoji into apps without text-input | No |
| `2ed2dc40` | `UnderlyingStorage::Dmabuf` | The compositor's own cursor on Apple's overlay plane | No |
| `09195117` | Two clippy fixes for `184334d7` and `448f23fe` | Fold them into those two at the next rebase | |

Two of these came out different from `formal`:

* **Framebuffer reuse.** `formal` freed framebuffers through a queue shared by the whole EGL share group.
  Framebuffer names belong to one context, so a second renderer could delete one of its own. Each renderer now has its own queue.
* **`update_cursor_position` with VRR on.** `formal` refused it. A cursor-only commit does refresh a VRR panel,
  which is right on a desktop and wrong in a game, so the caller decides.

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

`offer_data_device_paste(dh, seat, mime_types, user_data)` offers the compositor's own data to the focused client as
its selection. `end_data_device_paste` offers the real one again. The owner's source is never cancelled, and a focus change ends the
paste by itself. The request for the data arrives in `SelectionHandler::send_selection` with `user_data`, as for a compositor
selection. End the paste after that call, not after a fixed delay: a client that asks later gets the old clipboard.
Clipboard managers on `wlr-data-control` or `ext-data-control` do not see the offer.

## Text input when the compositor is the input method

`TextInputHandle::set_compositor_input_method` is upstream. It sends `enter` and `leave` without an input method client,
and `commit_string` and `delete_surrounding_text` work through the handle. It gave no way to read what the field says about itself.
`TextInputHandle::text_field()` returns the enabled field's surface, caret rectangle (surface coordinates), content hint and purpose.

## Dropped from `formal`

| Patch | Reason |
| --- | --- |
| `3e794be0` refresh rate override per client | ShojiWM tells its Xwayland the refresh rate of another output with it. Nothing in Dwerg's plan for X11 inside the compositor ([gaming-x11.md](gaming-x11.md)) asks for that. If it turns out to be needed, try upstream's `Output::create_global_with_filter` first, which can show one client a `wl_output` of its own |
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
  `update_cursor_position` keep their names. The last one no longer refuses with VRR on.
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

* `cargo test --features test_all_features`: 100 unit tests and 98 doc tests pass, 11 doc tests are marked ignored upstream.
* Clippy with `-D warnings` passes for smithay, anvil, smallvil and smithay-drm-extras. anvil and `wlcs_anvil` build.
* These feature sets check: Dwerg's four (`wayland_frontend, renderer_gl, use_system_lib, desktop`), `backend_drm` alone, `backend_drm, backend_gbm`.
* wlcs against anvil: the same result for each of 1,237 tests on upstream `907cdaa7` and on the branch (196 pass, 701 fail, 340 skipped). The four
  filters upstream's CI runs have no failure. Most of the 701 stop early: 341 test windows attach a buffer before the first
  configure, which Smithay refuses, and 266 time out. What such a test would have checked after that point is not compared.
* Nothing here ran on a display: tearing, the VRR retry, the cursor moves and the overlay cursor compile and, where noted, have tests of
  their bookkeeping. The NVIDIA framebuffer stall was found and fixed on `formal`; this version of the patch has not run on NVIDIA.

## What could go upstream

Upstream's `AI.md` wants AI-written code named as such in the commit message, a submitter who understands every line, and issue
and pull request text written by a person. So the owner decides and sends; nothing has been sent.

* Ready as they are, each a bug with a test or a small diff: opaque region rounding, the three text input fixes, the damage of an appearing element.
* Needs an API discussion first: `text_field`, `framebuffer_capture_region`, the paste offer, `UnderlyingStorage::Dmabuf`, `update_cursor_position`.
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
