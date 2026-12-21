//! A source-only queue on winit's display. The compositor requires the serial
//! of the press on this exact surface. winit does not expose it to Slint.
use super::Report;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use smithay_client_toolkit::{
    data_device_manager::WritePipe,
    reexports::{
        calloop::{
            channel,
            timer::{TimeoutAction, Timer},
            EventLoop, LoopHandle, PostAction,
        },
        calloop_wayland_source::WaylandSource,
        client::{
            delegate_noop, event_created_child,
            protocol::{
                wl_callback, wl_data_device,
                wl_data_device_manager::{DndAction, WlDataDeviceManager},
                wl_data_offer::WlDataOffer,
                wl_data_source, wl_pointer, wl_registry, wl_seat,
                wl_surface::WlSurface,
            },
            Connection, Dispatch, Proxy, QueueHandle, WEnum,
        },
    },
};
use std::{collections::HashMap, io::Write, sync::Arc, thread, time::Duration};
use wayland_backend::client::{Backend, ObjectId};

const URI: &str = "text/uri-list";
const UNAVAILABLE: &str = "This window can't start a Wayland file drag.";

pub(super) struct Source {
    sender: channel::Sender<Option<Arc<[u8]>>>,
    worker: Option<thread::JoinHandle<()>>,
    // Keep both raw pointers alive until the worker is joined.
    _window: slint::WindowHandle,
}

impl Source {
    pub(super) fn new(window: &slint::WindowHandle, report: Report) -> Result<Self, String> {
        let (Ok(display), Ok(handle)) = (window.display_handle(), window.window_handle()) else {
            return Err(UNAVAILABLE.into());
        };
        let (RawDisplayHandle::Wayland(display), RawWindowHandle::Wayland(handle)) =
            (display.as_raw(), handle.as_raw())
        else {
            return Err(UNAVAILABLE.into());
        };
        // SAFETY: both pointers belong to this live winit window. We only
        // drive our own event queue and drop it before releasing the window.
        let (conn, id) = unsafe {
            let backend = Backend::from_foreign_display(display.display.as_ptr().cast());
            let id = ObjectId::from_ptr(WlSurface::interface(), handle.surface.as_ptr().cast())
                .map_err(|_| UNAVAILABLE)?;
            (Connection::from_backend(backend), id)
        };
        let surface = WlSurface::from_id(&conn, id).map_err(|_| UNAVAILABLE)?;
        let (sender, receiver) = channel::channel();
        let worker = thread::Builder::new()
            .name("Wayland file drag".into())
            .spawn(move || {
                if let Err(error) = run(conn, surface, receiver, report) {
                    eprintln!("Wayland file drag stopped: {error}");
                }
            })
            .map_err(|_| UNAVAILABLE)?;
        Ok(Self {
            sender,
            worker: Some(worker),
            _window: window.clone(),
        })
    }

    pub(super) fn start(&self, uris: Vec<u8>) -> Result<(), String> {
        self.sender
            .send(Some(uris.into()))
            .map_err(|_| UNAVAILABLE.into())
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        let _ = self.sender.send(None);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(
    conn: Connection,
    surface: WlSurface,
    receiver: channel::Channel<Option<Arc<[u8]>>>,
    report: Report,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut events = EventLoop::<State>::try_new()?;
    let queue = conn.new_event_queue::<State>();
    let qh = queue.handle();
    let display = conn.display();
    let _registry = display.get_registry(&qh, ());
    WaylandSource::new(conn, queue).insert(events.handle())?;
    events
        .handle()
        .insert_source(receiver, move |event, _, state| {
            if let channel::Event::Msg(Some(uris)) = event {
                // Process any pending pointer events before consuming a press.
                display.sync(&qh, uris);
            } else {
                state.stop = true;
            }
        })?;
    let mut state = State {
        loop_handle: events.handle(),
        surface,
        seats: HashMap::new(),
        manager: None,
        press: None,
        report,
        stop: false,
    };
    while !state.stop {
        events.dispatch(None, &mut state)?;
    }
    Ok(())
}

struct State {
    loop_handle: LoopHandle<'static, Self>,
    surface: WlSurface,
    seats: HashMap<u32, Seat>,
    manager: Option<WlDataDeviceManager>,
    press: Option<(u32, u32)>,
    report: Report,
    stop: bool,
}

struct Seat {
    seat: wl_seat::WlSeat,
    pointer: Option<wl_pointer::WlPointer>,
    focused: bool,
}

impl Drop for Seat {
    fn drop(&mut self) {
        if let Some(pointer) = self.pointer.take() {
            pointer.release();
        }
        self.seat.release();
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        s: &mut Self,
        registry: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        match e {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "wl_seat" if version >= 5 => {
                    s.seats.insert(
                        name,
                        Seat {
                            seat: registry.bind(name, 5, q, name),
                            pointer: None,
                            focused: false,
                        },
                    );
                }
                "wl_data_device_manager" if version >= 3 => {
                    s.manager = Some(registry.bind(name, 3, q, ()));
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                s.seats.remove(&name);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, u32> for State {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        e: wl_seat::Event,
        id: &u32,
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        let Some(info) = s.seats.get_mut(id) else {
            return;
        };
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = e
        {
            if caps.contains(wl_seat::Capability::Pointer) {
                info.pointer.get_or_insert_with(|| seat.get_pointer(q, *id));
            } else if let Some(pointer) = info.pointer.take() {
                pointer.release();
                info.focused = false;
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, u32> for State {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(info) = s.seats.get_mut(id) else {
            return;
        };
        const BTN_LEFT: u32 = 0x110;
        match e {
            wl_pointer::Event::Enter { surface, .. } => info.focused = surface == s.surface,
            wl_pointer::Event::Leave { .. } => {
                info.focused = false;
                if s.press.is_some_and(|(seat, _)| seat == *id) {
                    s.press = None;
                }
            }
            wl_pointer::Event::Button {
                button: BTN_LEFT,
                serial,
                state,
                ..
            } if info.focused => {
                s.press = (state == WEnum::Value(wl_pointer::ButtonState::Pressed))
                    .then_some((*id, serial));
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_callback::WlCallback, Arc<[u8]>> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        uris: &Arc<[u8]>,
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        let Some(manager) = &s.manager else {
            (s.report)(UNAVAILABLE.into());
            return;
        };
        let Some((id, serial)) = s.press.take() else {
            return;
        };
        let Some(info) = s.seats.get(&id).filter(|info| info.focused) else {
            return;
        };
        // Bind a data device only for this one drag. Never offer Move, even
        // when the drop target would otherwise prefer a same-disk move.
        let device = manager.get_data_device(&info.seat, q, ());
        let source = manager.create_data_source(q, (device.clone(), uris.clone()));
        source.offer(URI.into());
        source.set_actions(DndAction::Copy);
        device.start_drag(Some(&source), &s.surface, None, serial);
    }
}

type Payload = (wl_data_device::WlDataDevice, Arc<[u8]>);

impl Dispatch<wl_data_source::WlDataSource, Payload> for State {
    fn event(
        s: &mut Self,
        source: &wl_data_source::WlDataSource,
        e: wl_data_source::Event,
        data: &Payload,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_data_source::Event::Send { mime_type, fd } if mime_type == URI => {
                let bytes = data.1.clone();
                let mut offset = 0;
                // Only write up to PIPE_BUF when the target is ready. A slow
                // receiver must never stall pointer events or window teardown.
                let result = s
                    .loop_handle
                    .insert_source(WritePipe::from(fd), move |_, pipe, _| {
                        let end = (offset + libc::PIPE_BUF).min(bytes.len());
                        match (&**pipe).write(&bytes[offset..end]) {
                            Ok(0) | Err(_) => return PostAction::Remove,
                            Ok(n) => offset += n,
                        }
                        if offset == bytes.len() {
                            PostAction::Remove
                        } else {
                            PostAction::Continue
                        }
                    });
                let Ok(token) = result else {
                    (s.report)("Couldn't send the selected files.".into());
                    return;
                };
                // Discard incomplete writes if a target never drains its pipe.
                let timer = Timer::from_duration(Duration::from_secs(5));
                if s.loop_handle
                    .insert_source(timer, move |_, _, state| {
                        state.loop_handle.remove(token);
                        TimeoutAction::Drop
                    })
                    .is_err()
                {
                    s.loop_handle.remove(token);
                }
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                source.destroy();
                data.0.release();
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_data_device::WlDataDevice, ()> for State {
    event_created_child!(State, wl_data_device::WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, ())
    ]);
    fn event(
        _: &mut Self,
        _: &wl_data_device::WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // No inbound transfers or clipboard reads on this device.
        match e {
            wl_data_device::Event::Enter {
                id: Some(offer),
                serial,
                ..
            } => {
                offer.accept(serial, None);
                offer.destroy();
            }
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlDataOffer);
delegate_noop!(State: WlDataDeviceManager);
