//! A client whose every object is at hand and whose every event is kept as text, for protocols that `ScriptedClient`
//! does not speak.

use std::{
    collections::BTreeSet,
    fs::File,
    io::{ErrorKind, Write},
    os::{fd::AsFd, unix::fs::FileExt},
};

use dwerg_protocol::client::{
    dwerg_desktop_v1::DwergDesktopV1,
    dwerg_drag_v1::DwergDragV1,
    dwerg_input_method_v1::DwergInputMethodV1,
    dwerg_lock_v1::DwergLockV1,
    dwerg_shell_v1::{DwergShellV1, Role},
    dwerg_surface_v1::{self, DwergSurfaceV1},
};
use dwerg_protocol::hotkey::client::{xx_hotkey_manager_v1::XxHotkeyManagerV1, xx_hotkey_v1::XxHotkeyV1};
use dwerg_protocol::items::client::{
    dwerg_drag_item_offer_v1::DwergDragItemOfferV1, dwerg_drag_item_source_v1::DwergDragItemSourceV1,
    dwerg_drag_items_manager_v1::DwergDragItemsManagerV1,
};
use dwerg_protocol::origin::client::{
    dwerg_open_origin_manager_v1::DwergOpenOriginManagerV1, dwerg_open_origin_v1::DwergOpenOriginV1,
};
use dwerg_protocol::saved::client::{
    dwerg_forgetting_v1::DwergForgettingV1, dwerg_saved_session_v1::DwergSavedSessionV1,
};
use dwerg_protocol::session::client::{
    xdg_session_manager_v1::XdgSessionManagerV1, xdg_session_v1::XdgSessionV1,
    xdg_toplevel_session_v1::XdgToplevelSessionV1,
};
use dwerg_protocol::share::client::{
    dwerg_control_v1::DwergControlV1, dwerg_share_manager_v1::DwergShareManagerV1, dwerg_share_v1::DwergShareV1,
};
use rustix::fs::MemfdFlags;
use wayland_client::{
    Connection, Dispatch, DispatchError, EventQueue, Proxy, QueueHandle,
    backend::{ObjectId, WaylandError},
    protocol::{
        wl_buffer::WlBuffer, wl_callback::WlCallback, wl_compositor::WlCompositor, wl_data_device,
        wl_data_device::WlDataDevice, wl_data_device_manager::WlDataDeviceManager, wl_data_offer::WlDataOffer,
        wl_data_source, wl_data_source::WlDataSource, wl_keyboard::WlKeyboard, wl_output::WlOutput,
        wl_pointer::WlPointer, wl_region::WlRegion, wl_registry, wl_registry::WlRegistry, wl_seat::WlSeat, wl_shm,
        wl_shm::WlShm, wl_shm_pool::WlShmPool, wl_subcompositor::WlSubcompositor, wl_subsurface::WlSubsurface,
        wl_surface::WlSurface, wl_touch::WlTouch,
    },
};
use wayland_protocols::{
    ext::{
        background_effect::v1::client::{
            ext_background_effect_manager_v1::ExtBackgroundEffectManagerV1,
            ext_background_effect_surface_v1::ExtBackgroundEffectSurfaceV1,
        },
        data_control::v1::client::{
            ext_data_control_device_v1::ExtDataControlDeviceV1, ext_data_control_manager_v1::ExtDataControlManagerV1,
            ext_data_control_offer_v1::ExtDataControlOfferV1, ext_data_control_source_v1::ExtDataControlSourceV1,
        },
        foreign_toplevel_list::v1::client::{
            ext_foreign_toplevel_handle_v1::ExtForeignToplevelHandleV1,
            ext_foreign_toplevel_list_v1::ExtForeignToplevelListV1,
        },
        idle_notify::v1::client::{
            ext_idle_notification_v1::ExtIdleNotificationV1, ext_idle_notifier_v1::ExtIdleNotifierV1,
        },
        image_capture_source::v1::client::{
            ext_foreign_toplevel_image_capture_source_manager_v1::ExtForeignToplevelImageCaptureSourceManagerV1,
            ext_image_capture_source_v1::ExtImageCaptureSourceV1,
            ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
        },
        image_copy_capture::v1::client::{
            ext_image_copy_capture_cursor_session_v1::ExtImageCopyCaptureCursorSessionV1,
            ext_image_copy_capture_frame_v1::ExtImageCopyCaptureFrameV1,
            ext_image_copy_capture_manager_v1::ExtImageCopyCaptureManagerV1,
            ext_image_copy_capture_session_v1::ExtImageCopyCaptureSessionV1,
        },
    },
    wp::{
        commit_timing::v1::client::{
            wp_commit_timer_v1::WpCommitTimerV1, wp_commit_timing_manager_v1::WpCommitTimingManagerV1,
        },
        content_type::v1::client::{
            wp_content_type_manager_v1::WpContentTypeManagerV1, wp_content_type_v1::WpContentTypeV1,
        },
        cursor_shape::v1::client::{
            wp_cursor_shape_device_v1::WpCursorShapeDeviceV1, wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
        },
        fifo::v1::client::{wp_fifo_manager_v1::WpFifoManagerV1, wp_fifo_v1::WpFifoV1},
        fractional_scale::v1::client::{
            wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, wp_fractional_scale_v1::WpFractionalScaleV1,
        },
        idle_inhibit::zv1::client::{
            zwp_idle_inhibit_manager_v1::ZwpIdleInhibitManagerV1, zwp_idle_inhibitor_v1::ZwpIdleInhibitorV1,
        },
        keyboard_shortcuts_inhibit::zv1::client::{
            zwp_keyboard_shortcuts_inhibit_manager_v1::ZwpKeyboardShortcutsInhibitManagerV1,
            zwp_keyboard_shortcuts_inhibitor_v1::ZwpKeyboardShortcutsInhibitorV1,
        },
        linux_dmabuf::zv1::client::{
            zwp_linux_buffer_params_v1::ZwpLinuxBufferParamsV1, zwp_linux_dmabuf_feedback_v1,
            zwp_linux_dmabuf_feedback_v1::ZwpLinuxDmabufFeedbackV1, zwp_linux_dmabuf_v1::ZwpLinuxDmabufV1,
        },
        pointer_constraints::zv1::client::{
            zwp_confined_pointer_v1::ZwpConfinedPointerV1, zwp_locked_pointer_v1::ZwpLockedPointerV1,
            zwp_pointer_constraints_v1::ZwpPointerConstraintsV1,
        },
        pointer_gestures::zv1::client::{
            zwp_pointer_gesture_hold_v1::ZwpPointerGestureHoldV1,
            zwp_pointer_gesture_pinch_v1::ZwpPointerGesturePinchV1,
            zwp_pointer_gesture_swipe_v1::ZwpPointerGestureSwipeV1, zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
        },
        pointer_warp::v1::client::wp_pointer_warp_v1::WpPointerWarpV1,
        presentation_time::client::{
            wp_presentation::WpPresentation, wp_presentation_feedback::WpPresentationFeedback,
        },
        primary_selection::zv1::client::{
            zwp_primary_selection_device_manager_v1::ZwpPrimarySelectionDeviceManagerV1,
            zwp_primary_selection_device_v1::ZwpPrimarySelectionDeviceV1,
            zwp_primary_selection_offer_v1::ZwpPrimarySelectionOfferV1,
            zwp_primary_selection_source_v1::ZwpPrimarySelectionSourceV1,
        },
        relative_pointer::zv1::client::{
            zwp_relative_pointer_manager_v1::ZwpRelativePointerManagerV1, zwp_relative_pointer_v1::ZwpRelativePointerV1,
        },
        security_context::v1::client::{
            wp_security_context_manager_v1::WpSecurityContextManagerV1, wp_security_context_v1::WpSecurityContextV1,
        },
        tablet::zv2::client::{
            zwp_tablet_manager_v2::ZwpTabletManagerV2,
            zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
            zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
            zwp_tablet_v2::ZwpTabletV2,
        },
        tearing_control::v1::client::{
            wp_tearing_control_manager_v1::WpTearingControlManagerV1, wp_tearing_control_v1::WpTearingControlV1,
        },
        text_input::zv3::client::{
            zwp_text_input_manager_v3::ZwpTextInputManagerV3, zwp_text_input_v3::ZwpTextInputV3,
        },
        viewporter::client::{wp_viewport::WpViewport, wp_viewporter::WpViewporter},
    },
    xdg::{
        activation::v1::client::{xdg_activation_token_v1::XdgActivationTokenV1, xdg_activation_v1::XdgActivationV1},
        decoration::zv1::client::{
            zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1,
        },
        dialog::v1::client::{xdg_dialog_v1::XdgDialogV1, xdg_wm_dialog_v1::XdgWmDialogV1},
        foreign::zv2::client::{
            zxdg_exported_v2::ZxdgExportedV2, zxdg_exporter_v2::ZxdgExporterV2, zxdg_imported_v2::ZxdgImportedV2,
            zxdg_importer_v2::ZxdgImporterV2,
        },
        shell::client::{
            xdg_popup::XdgPopup,
            xdg_positioner::{Anchor, Gravity, XdgPositioner},
            xdg_surface::{self, XdgSurface},
            xdg_toplevel::XdgToplevel,
            xdg_wm_base::{self, XdgWmBase},
        },
        toplevel_drag::v1::client::{
            xdg_toplevel_drag_manager_v1::XdgToplevelDragManagerV1, xdg_toplevel_drag_v1::XdgToplevelDragV1,
        },
        xdg_output::zv1::client::{zxdg_output_manager_v1::ZxdgOutputManagerV1, zxdg_output_v1::ZxdgOutputV1},
    },
};
use wayland_protocols_misc::{
    server_decoration::client::{
        org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        org_kde_kwin_server_decoration_manager::OrgKdeKwinServerDecorationManager,
    },
    zwp_input_method_v2::client::{
        zwp_input_method_keyboard_grab_v2::ZwpInputMethodKeyboardGrabV2,
        zwp_input_method_manager_v2::ZwpInputMethodManagerV2, zwp_input_method_v2::ZwpInputMethodV2,
        zwp_input_popup_surface_v2::ZwpInputPopupSurfaceV2,
    },
    zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    },
};
use wayland_protocols_wlr::{
    foreign_toplevel::v1::client::{
        zwlr_foreign_toplevel_handle_v1::ZwlrForeignToplevelHandleV1,
        zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
    },
    layer_shell::v1::client::{
        zwlr_layer_shell_v1::ZwlrLayerShellV1,
        zwlr_layer_surface_v1::{self, ZwlrLayerSurfaceV1},
    },
    screencopy::v1::client::{
        zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
    },
};

/// What the compositor said, in order.
#[derive(Default)]
pub struct Heard {
    pub globals: Vec<(u32, String, u32)>,
    /// Those that are gone, by the same numbers.
    pub removed: Vec<u32>,
    events: Vec<(ObjectId, String)>,
    serials: Vec<(ObjectId, u32)>,
    /// What the compositor made: the object it came through, and it.
    made: Vec<(ObjectId, Made)>,
    /// What this client has on offer, which whoever asks is sent at once.
    pub copied: Vec<(ObjectId, Vec<u8>)>,
    /// The windows in the lists that were asked for.
    pub listed: Vec<ZwlrForeignToplevelHandleV1>,
    /// What each object said of buffers, all of it that came before a `done`.
    pub offers: Vec<(ObjectId, Offer)>,
    /// What came since then, with the table: kinds of pixels and modifiers.
    offer: (Offer, Vec<(u32, u64)>),
}

/// Which buffers suit a client or one of its surfaces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    /// The number of the GPU to draw with, which only the tranches have since version 6.
    pub main: u64,
    /// The best one first: for which device, whether for its display, and the modifiers.
    pub tranches: Vec<(u64, bool, Vec<u64>)>,
    /// The kinds of pixels in all of them.
    pub codes: BTreeSet<u32>,
}

/// An object that came with an event.
#[derive(Clone, Debug, PartialEq)]
pub enum Made {
    Offer(WlDataOffer),
    Primary(ZwpPrimarySelectionOfferV1),
    Control(ExtDataControlOfferV1),
    Window(ExtForeignToplevelHandleV1),
    Tablet(ZwpTabletV2),
    Tool(ZwpTabletToolV2),
}

/// The connection and what every test needs of it.
pub struct App {
    pub handle: QueueHandle<Heard>,
    pub compositor: WlCompositor,
    pub subcompositor: WlSubcompositor,
    pub shm: WlShm,
    pub wm: XdgWmBase,
    pub seat: WlSeat,
    pub pointer: WlPointer,
    pub keyboard: WlKeyboard,
    pub touch: WlTouch,
    pub outputs: Vec<WlOutput>,
    pub shell: Option<DwergShellV1>,
    registry: WlRegistry,
    queue: EventQueue<Heard>,
    pub heard: Heard,
}

/// A window with all its objects.
#[derive(Clone)]
pub struct Window {
    pub surface: WlSurface,
    pub xdg: XdgSurface,
    pub toplevel: XdgToplevel,
}

/// A popup with all its objects.
#[derive(Clone)]
pub struct Popup {
    pub surface: WlSurface,
    pub xdg: XdgSurface,
    pub popup: XdgPopup,
}

/// A surface with a role.
#[derive(Clone)]
pub struct Part {
    pub surface: WlSurface,
    pub role: DwergSurfaceV1,
}

impl App {
    /// On a socket, or as the client that a `ScriptedClient` is.
    pub fn new(connection: Connection) -> Self {
        let mut queue = connection.new_event_queue::<Heard>();
        let handle = queue.handle();
        let registry = connection.display().get_registry(&handle, ());
        let mut heard = Heard::default();
        queue.roundtrip(&mut heard).unwrap();
        let find = |name: &str| heard.globals.iter().find(|g| g.1 == name).map(|g| (g.0, g.2));
        let seat: WlSeat = registry.bind(find("wl_seat").unwrap().0, 5, &handle, ());
        let shell = find("dwerg_shell_v1").map(|(name, version)| registry.bind(name, version, &handle, ()));
        let outputs = heard.globals.iter().filter(|g| g.1 == "wl_output");
        let mut app = Self {
            compositor: registry.bind(find("wl_compositor").unwrap().0, 6, &handle, ()),
            subcompositor: registry.bind(find("wl_subcompositor").unwrap().0, 1, &handle, ()),
            shm: registry.bind(find("wl_shm").unwrap().0, 1, &handle, ()),
            wm: registry.bind(find("xdg_wm_base").unwrap().0, 6, &handle, ()),
            pointer: seat.get_pointer(&handle, ()),
            keyboard: seat.get_keyboard(&handle, ()),
            touch: seat.get_touch(&handle, ()),
            outputs: outputs.map(|g| registry.bind(g.0, 4, &handle, ())).collect(),
            seat,
            shell,
            registry,
            handle,
            queue,
            heard,
        };
        app.sync();
        app
    }

    /// A global by its interface.
    pub fn bind<I: Proxy + 'static>(&self) -> I
    where
        Heard: Dispatch<I, ()>,
    {
        self.bind_as(I::interface().version)
    }

    /// The same as a client that knows no version after this one.
    pub fn bind_as<I: Proxy + 'static>(&self, version: u32) -> I
    where
        Heard: Dispatch<I, ()>,
    {
        let global = self.heard.globals.iter().find(|g| g.1 == I::interface().name).unwrap();
        self.registry.bind(global.0, global.2.min(version), &self.handle, ())
    }

    /// Whether a global is announced to it.
    pub fn sees(&self, interface: &str) -> bool {
        self.heard.globals.iter().any(|global| global.1 == interface)
    }

    /// How many of a global are there.
    pub fn count(&self, interface: &str) -> usize {
        let there = |global: &&(u32, String, u32)| global.1 == interface && !self.heard.removed.contains(&global.0);
        self.heard.globals.iter().filter(there).count()
    }

    /// Binds the output with this number in the order they were announced in, whether it is still there or not.
    pub fn output(&self, index: usize) -> WlOutput {
        let global = self.heard.globals.iter().filter(|g| g.1 == "wl_output").nth(index).unwrap();
        self.registry.bind(global.0, 4, &self.handle, ())
    }

    /// Sends everything and waits until the compositor has done it.
    pub fn sync(&mut self) {
        loop {
            match self.queue.roundtrip(&mut self.heard) {
                // There is no room yet after very many requests.
                Err(DispatchError::Backend(WaylandError::Io(error))) if error.kind() == ErrorKind::WouldBlock => {
                    std::thread::yield_now();
                }
                done => {
                    done.unwrap();
                    // What was answered to an event on the way.
                    self.queue.flush().ok();
                    return;
                }
            }
        }
    }

    /// Sends everything and does not wait.
    pub fn flush(&self) {
        self.queue.flush().unwrap();
    }

    /// Sends everything as soon as there is room for it. After each request of very many, since a client that fills its own
    /// buffer is ended by its library. False when the compositor has ended this client.
    pub fn push(&self) -> bool {
        loop {
            match self.queue.flush() {
                Ok(()) => return true,
                Err(WaylandError::Io(error)) if error.kind() == ErrorKind::WouldBlock => std::thread::yield_now(),
                Err(_) => return false,
            }
        }
    }

    /// The interface and code of the protocol error that the requests so far have to lead to.
    pub fn error(&mut self) -> (String, u32) {
        match self.queue.roundtrip(&mut self.heard) {
            Err(DispatchError::Backend(WaylandError::Protocol(e))) => (e.object_interface, e.code),
            other => panic!("no protocol error: {other:?}"),
        }
    }

    /// Whether the compositor has ended this client, with or without an error it could read.
    pub fn is_dead(&mut self) -> bool {
        (0..3).any(|_| self.queue.roundtrip(&mut self.heard).is_err())
    }

    /// What an object was told, in order.
    pub fn told(&self, object: &impl Proxy) -> Vec<&str> {
        let id = object.id();
        self.heard.events.iter().filter(|(of, _)| *of == id).map(|(_, event)| event.as_str()).collect()
    }

    /// The last event of an object that begins like this.
    pub fn last(&self, object: &impl Proxy, event: &str) -> Option<&str> {
        self.told(object).into_iter().rfind(|told| told.starts_with(event))
    }

    /// The names of the events of some objects, in the order they came in.
    pub fn order(&self, objects: &[ObjectId]) -> Vec<&str> {
        let events = self.heard.events.iter().filter(|(of, _)| objects.contains(of));
        events.filter_map(|(_, event)| event.split([' ', '(']).next()).collect()
    }

    /// What the compositor made with events of an object, the last one at the end.
    pub fn made(&self, by: &impl Proxy) -> Vec<Made> {
        let by = by.id();
        self.heard.made.iter().filter(|(of, _)| *of == by).map(|(_, made)| made.clone()).collect()
    }

    /// Forgets the events so far.
    pub fn forget(&mut self) {
        self.heard.events.clear();
    }

    /// The serial of the last event of an object that had one.
    pub fn serial(&self, object: &impl Proxy) -> u32 {
        let id = object.id();
        self.heard.serials.iter().rfind(|(of, _)| *of == id).expect("no event with a serial").1
    }

    /// Acknowledges the last configure.
    pub fn ack(&self, xdg: &XdgSurface) {
        xdg.ack_configure(self.serial(xdg));
    }

    pub fn surface(&self) -> WlSurface {
        self.compositor.create_surface(&self.handle, ())
    }

    /// A buffer with a colour for each pixel, 0xAARRGGBB, multiplied by alpha.
    pub fn buffer(&self, (width, height): (i32, i32), color: impl Fn(i32, i32) -> u32) -> WlBuffer {
        let mut file = File::from(rustix::fs::memfd_create("dwerg-test", MemfdFlags::CLOEXEC).unwrap());
        let pixels = (0..height).flat_map(|y| (0..width).map(move |x| (x, y)));
        file.write_all(&pixels.flat_map(|(x, y)| color(x, y).to_le_bytes()).collect::<Vec<_>>()).unwrap();
        let pool = self.shm.create_pool(file.as_fd(), width * height * 4, &self.handle, ());
        let buffer = pool.create_buffer(0, width, height, width * 4, wl_shm::Format::Argb8888, &self.handle, ());
        pool.destroy();
        buffer
    }

    /// Attaches a picture of one colour, which the next commit shows.
    pub fn paint(&self, surface: &WlSurface, size: (i32, i32), color: u32) {
        self.paint_with(surface, size, |_, _| color);
    }

    /// Attaches a picture with a colour for each pixel.
    pub fn paint_with(&self, surface: &WlSurface, size: (i32, i32), color: impl Fn(i32, i32) -> u32) {
        surface.attach(Some(&self.buffer(size, color)), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    }

    /// A window that has asked for its first configure and got it.
    pub fn bare_window(&mut self) -> Window {
        let surface = self.surface();
        let xdg = self.wm.get_xdg_surface(&surface, &self.handle, ());
        let toplevel = xdg.get_toplevel(&self.handle, ());
        surface.commit();
        self.sync();
        self.ack(&xdg);
        Window { surface, xdg, toplevel }
    }

    /// A window of one colour.
    pub fn window(&mut self, size: (i32, i32), color: u32) -> Window {
        let window = self.bare_window();
        self.paint(&window.surface, size, color);
        window.surface.commit();
        self.sync();
        window
    }

    /// A positioner for a popup that hangs from the lower left corner of a rectangle.
    pub fn below(&self, size: (i32, i32), (x, y, width, height): (i32, i32, i32, i32)) -> XdgPositioner {
        let positioner = self.wm.create_positioner(&self.handle, ());
        positioner.set_size(size.0, size.1);
        positioner.set_anchor_rect(x, y, width, height);
        positioner.set_anchor(Anchor::BottomLeft);
        positioner.set_gravity(Gravity::BottomRight);
        positioner
    }

    /// A popup before its first commit.
    pub fn bare_popup(&self, parent: Option<&XdgSurface>, positioner: &XdgPositioner) -> Popup {
        let surface = self.surface();
        let xdg = self.wm.get_xdg_surface(&surface, &self.handle, ());
        let popup = xdg.get_popup(parent, positioner, &self.handle, ());
        Popup { surface, xdg, popup }
    }

    /// Gives a popup its picture, once it knows its size.
    pub fn show_popup(&mut self, popup: &Popup, size: (i32, i32), color: u32) {
        popup.surface.commit();
        self.sync();
        self.ack(&popup.xdg);
        self.paint(&popup.surface, size, color);
        popup.surface.commit();
        self.sync();
    }

    /// Asks for a role and waits for the first configure.
    pub fn part(&mut self, role: Role, name: &str, output: Option<usize>, size: (i32, i32)) -> Part {
        let surface = self.surface();
        let shell = self.shell.as_ref().expect("not the shell");
        let output = output.map(|i| &self.outputs[i]);
        let role = shell.get_surface(&surface, role, name.into(), output, &self.handle, ());
        role.set_size(size.0, size.1);
        surface.commit();
        self.sync();
        Part { surface, role }
    }

    /// Shows a picture of one colour in a surface with a role.
    pub fn fill(&mut self, part: &Part, size: (i32, i32), color: u32) {
        self.paint(&part.surface, size, color);
        part.surface.commit();
        self.sync();
    }
}

impl Dispatch<WlRegistry, ()> for Heard {
    fn event(
        heard: &mut Self,
        _: &WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global { name, interface, version } => heard.globals.push((name, interface, version)),
            wl_registry::Event::GlobalRemove { name } => heard.removed.push(name),
            _ => {}
        }
    }
}

impl Dispatch<XdgWmBase, ()> for Heard {
    fn event(_: &mut Self, wm: &XdgWmBase, event: xdg_wm_base::Event, (): &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            wm.pong(serial);
        }
    }
}

impl Dispatch<XdgSurface, ()> for Heard {
    fn event(
        heard: &mut Self,
        xdg: &XdgSurface,
        event: xdg_surface::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let xdg_surface::Event::Configure { serial } = event {
            heard.serials.push((xdg.id(), serial));
        }
        heard.events.push((xdg.id(), format!("{event:?}")));
    }
}

impl Dispatch<DwergSurfaceV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        role: &DwergSurfaceV1,
        event: dwerg_surface_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let dwerg_surface_v1::Event::Configure { serial, .. } = event {
            role.ack_configure(serial);
            heard.serials.push((role.id(), serial));
        }
        if let dwerg_surface_v1::Event::Update { serial, .. } = event {
            heard.serials.push((role.id(), serial));
        }
        heard.events.push((role.id(), format!("{event:?}")));
    }
}

impl Dispatch<ZwpLinuxDmabufFeedbackV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        object: &ZwpLinuxDmabufFeedbackV1,
        event: zwp_linux_dmabuf_feedback_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_linux_dmabuf_feedback_v1::{Event, TrancheFlags};
        let number = |bytes: Vec<u8>| u64::from_ne_bytes(bytes.try_into().unwrap());
        let (offer, table) = &mut heard.offer;
        match event {
            Event::MainDevice { device } => offer.main = number(device),
            Event::FormatTable { fd, size } => {
                let mut entries = vec![0; size as usize];
                File::from(fd).read_exact_at(&mut entries, 0).unwrap();
                let code = |entry: &[u8]| u32::from_ne_bytes(entry[..4].try_into().unwrap());
                *table = entries.chunks(16).map(|entry| (code(entry), number(entry[8..].into()))).collect();
            }
            Event::TrancheTargetDevice { device } => offer.tranches.push((number(device), false, Vec::new())),
            Event::TrancheFlags { flags } => {
                let scanout = flags.into_result().unwrap().contains(TrancheFlags::Scanout);
                offer.tranches.last_mut().unwrap().1 = scanout;
            }
            Event::TrancheFormats { indices } => {
                let modifiers = &mut offer.tranches.last_mut().unwrap().2;
                for i in indices.chunks(2) {
                    let (code, modifier) = table[usize::from(u16::from_ne_bytes([i[0], i[1]]))];
                    offer.codes.insert(code);
                    if !modifiers.contains(&modifier) {
                        modifiers.push(modifier);
                    }
                }
            }
            Event::Done => heard.offers.push((object.id(), std::mem::take(offer))),
            _ => {}
        }
    }
}

/// Keeps the events of an interface that brings objects.
macro_rules! makes {
    ($($interface:ty, $event:pat => $made:expr, $opcode:path => $child:ty;)+) => {$(
        impl Dispatch<$interface, ()> for Heard {
            fn event(
                heard: &mut Self,
                object: &$interface,
                event: <$interface as Proxy>::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $event = &event {
                    heard.made.push((object.id(), $made));
                }
                heard.events.push((object.id(), format!("{event:?}")));
            }

            wayland_client::event_created_child!(Heard, $interface, [$opcode => ($child, ())]);
        }
    )+};
}

makes! {
    WlDataDevice, wl_data_device::Event::DataOffer { id } => Made::Offer(id.clone()),
        wl_data_device::EVT_DATA_OFFER_OPCODE => WlDataOffer;
    ZwpPrimarySelectionDeviceV1, zwp_primary_selection_device_v1::Event::DataOffer { offer } => Made::Primary(offer.clone()),
        zwp_primary_selection_device_v1::EVT_DATA_OFFER_OPCODE => ZwpPrimarySelectionOfferV1;
    ExtDataControlDeviceV1, ext_data_control_device_v1::Event::DataOffer { id } => Made::Control(id.clone()),
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => ExtDataControlOfferV1;
    ExtForeignToplevelListV1, ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } => Made::Window(toplevel.clone()),
        ext_foreign_toplevel_list_v1::EVT_TOPLEVEL_OPCODE => ExtForeignToplevelHandleV1;
}

/// Writes what was copied to whoever asks. An event is kept without its pipe.
macro_rules! gives {
    ($($interface:ty, $send:path;)+) => {$(
        impl Dispatch<$interface, ()> for Heard {
            fn event(
                heard: &mut Self,
                object: &$interface,
                event: <$interface as Proxy>::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                if let $send { mime_type, fd } = event {
                    let copied = heard.copied.iter().find(|(of, _)| *of == object.id());
                    if let Some((_, content)) = copied {
                        // Whoever pastes can change its mind.
                        let written = File::from(fd).write_all(content);
                        let is_left =
                            |error: &std::io::Error| error.kind() == ErrorKind::BrokenPipe && content.len() > 1 << 16;
                        assert!(written.as_ref().err().is_none_or(is_left), "{written:?}");
                    }
                    return heard.events.push((object.id(), format!("Send {mime_type}")));
                }
                heard.events.push((object.id(), format!("{event:?}")));
            }
        }
    )+};
}

gives! {
    WlDataSource, wl_data_source::Event::Send;
    ZwpPrimarySelectionSourceV1, zwp_primary_selection_source_v1::Event::Send;
    ExtDataControlSourceV1, ext_data_control_source_v1::Event::Send;
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for Heard {
    fn event(
        heard: &mut Self,
        manager: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } => heard.listed.push(toplevel),
            _ => heard.events.push((manager.id(), format!("{event:?}"))),
        }
    }

    wayland_client::event_created_child!(Heard, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwpTabletSeatV2, ()> for Heard {
    fn event(
        heard: &mut Self,
        seat: &ZwpTabletSeatV2,
        event: zwp_tablet_seat_v2::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let made = match event {
            zwp_tablet_seat_v2::Event::TabletAdded { id } => Made::Tablet(id),
            zwp_tablet_seat_v2::Event::ToolAdded { id } => Made::Tool(id),
            _ => return,
        };
        heard.made.push((seat.id(), made));
    }

    wayland_client::event_created_child!(Heard, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
    ]);
}

/// Keeps the events of these interfaces, and the serial of those that have one.
macro_rules! keep {
    ($($interface:ty $([$($event:path),+])?,)+) => {$(
        impl Dispatch<$interface, ()> for Heard {
            fn event(
                heard: &mut Self,
                object: &$interface,
                event: <$interface as Proxy>::Event,
                (): &(),
                _: &Connection,
                _: &QueueHandle<Self>,
            ) {
                $(match &event {
                    $($event { serial, .. } => heard.serials.push((object.id(), *serial)),)+
                    _ => {}
                })?
                heard.events.push((object.id(), format!("{event:?}")));
            }
        }
    )+};
}

use wayland_client::protocol::{wl_keyboard, wl_pointer, wl_touch};
use wayland_protocols::ext::{
    data_control::v1::client::{ext_data_control_device_v1, ext_data_control_source_v1},
    foreign_toplevel_list::v1::client::ext_foreign_toplevel_list_v1,
};
use wayland_protocols::wp::primary_selection::zv1::client::{
    zwp_primary_selection_device_v1, zwp_primary_selection_source_v1,
};

keep! {
    DwergControlV1,
    DwergShareManagerV1,
    DwergShareV1,
    ExtBackgroundEffectManagerV1,
    ExtBackgroundEffectSurfaceV1,
    ExtForeignToplevelImageCaptureSourceManagerV1,
    ExtImageCaptureSourceV1,
    ExtImageCopyCaptureCursorSessionV1,
    ExtImageCopyCaptureFrameV1,
    ExtImageCopyCaptureManagerV1,
    ExtImageCopyCaptureSessionV1,
    ExtOutputImageCaptureSourceManagerV1,
    WlBuffer,
    WlCallback,
    WlCompositor,
    WlDataDeviceManager,
    WlDataOffer,
    WlKeyboard [wl_keyboard::Event::Enter, wl_keyboard::Event::Key],
    WlOutput,
    WlPointer [wl_pointer::Event::Enter, wl_pointer::Event::Button],
    WlRegion,
    WlSeat,
    WlShm,
    WlShmPool,
    WlSubcompositor,
    WlSubsurface,
    WlSurface,
    WlTouch [wl_touch::Event::Down],
    WpCommitTimerV1,
    WpCommitTimingManagerV1,
    WpContentTypeManagerV1,
    WpContentTypeV1,
    ZwpIdleInhibitManagerV1,
    ZwpIdleInhibitorV1,
    ExtIdleNotifierV1,
    ExtIdleNotificationV1,
    WpCursorShapeDeviceV1,
    WpCursorShapeManagerV1,
    WpFifoManagerV1,
    WpFifoV1,
    WpFractionalScaleManagerV1,
    WpFractionalScaleV1,
    WpPresentation,
    WpPresentationFeedback,
    WpTearingControlManagerV1,
    WpTearingControlV1,
    WpViewport,
    WpViewporter,
    WpSecurityContextManagerV1,
    WpSecurityContextV1,
    XdgActivationTokenV1,
    XdgActivationV1,
    XdgDialogV1,
    XdgWmDialogV1,
    XdgPopup,
    XdgPositioner,
    XdgToplevel,
    XdgToplevelDragManagerV1,
    XdgToplevelDragV1,
    ZwpTabletManagerV2,
    ZwpTabletToolV2 [zwp_tablet_tool_v2::Event::ProximityIn, zwp_tablet_tool_v2::Event::Down],
    ZwpTabletV2,
    ZwlrForeignToplevelHandleV1,
    ZwlrLayerShellV1,
    ZwlrLayerSurfaceV1 [zwlr_layer_surface_v1::Event::Configure],
    ZxdgOutputManagerV1,
    ZxdgOutputV1,
    ZwpLinuxBufferParamsV1,
    ZwpLinuxDmabufV1,
    WpPointerWarpV1,
    ZwpConfinedPointerV1,
    ZwpLockedPointerV1,
    ZwpPointerConstraintsV1,
    XdgSessionManagerV1,
    XdgSessionV1,
    XdgToplevelSessionV1,
    XxHotkeyManagerV1,
    XxHotkeyV1,
    ZwpInputMethodKeyboardGrabV2,
    ZwpInputMethodManagerV2,
    ZwpInputMethodV2,
    ZwpInputPopupSurfaceV2,
    ZwpVirtualKeyboardManagerV1,
    ZwpVirtualKeyboardV1,
    ZwpKeyboardShortcutsInhibitManagerV1,
    ZwpKeyboardShortcutsInhibitorV1,
    ZwpRelativePointerManagerV1,
    ZwpRelativePointerV1,
    ZwpPointerGestureHoldV1,
    ZwpPointerGesturePinchV1,
    ZwpPointerGestureSwipeV1,
    ZwpPointerGesturesV1,
    ZwpPrimarySelectionDeviceManagerV1,
    ZwpPrimarySelectionOfferV1,
    ZwpTextInputManagerV3,
    OrgKdeKwinServerDecoration,
    OrgKdeKwinServerDecorationManager,
    ZwlrScreencopyFrameV1,
    ZwlrScreencopyManagerV1,
    ZwpTextInputV3,
    ZxdgDecorationManagerV1,
    ZxdgToplevelDecorationV1,
    ZxdgExportedV2,
    ZxdgExporterV2,
    ZxdgImportedV2,
    ZxdgImporterV2,
    ExtDataControlManagerV1,
    ExtDataControlOfferV1,
    ExtForeignToplevelHandleV1,
    DwergShellV1,
    DwergDragItemOfferV1,
    DwergDragItemSourceV1,
    DwergDragItemsManagerV1,
    DwergOpenOriginManagerV1,
    DwergOpenOriginV1,
    DwergForgettingV1,
    DwergSavedSessionV1,
    DwergDragV1,
    DwergLockV1,
    DwergInputMethodV1,
    DwergDesktopV1,
}
