//! Xdnd v3–5 source. An independent connection keeps selection requests,
//! pointer capture and timeouts out of winit's event queue.
use super::Report;
use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use std::{
    os::fd::AsRawFd,
    thread,
    time::{Duration, Instant},
};
use x11_dl::{keysym::XK_Escape, xlib::Xlib};
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{xproto::*, Event},
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
    CURRENT_TIME, NONE,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const UNAVAILABLE: &str = "Couldn't start a file drag on this display.";

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware, XdndProxy, XdndSelection, XdndEnter, XdndPosition, XdndStatus,
        XdndLeave, XdndDrop, XdndFinished, XdndActionCopy, XdndActionList,
        TARGETS, UriList: b"text/uri-list",
    }
}

pub(super) fn start(
    window: &slint::WindowHandle,
    uris: Vec<u8>,
    report: Report,
) -> std::result::Result<(), String> {
    let (Ok(handle), Ok(display)) = (window.window_handle(), window.display_handle()) else {
        return Err(UNAVAILABLE.into());
    };
    let (RawWindowHandle::Xlib(handle), RawDisplayHandle::Xlib(display)) =
        (handle.as_raw(), display.as_raw())
    else {
        return Err(UNAVAILABLE.into());
    };
    let app = Window::try_from(handle.window).map_err(|_| UNAVAILABLE)?;
    let xlib = Xlib::open().map_err(|_| UNAVAILABLE)?;
    let display = display.display.ok_or(UNAVAILABLE)?.as_ptr().cast();
    // SAFETY: use winit's live Xlib display on its own thread. Release
    // the implicit press grab before the drag source takes over.
    let escape = unsafe {
        (xlib.XUngrabPointer)(display, CURRENT_TIME.into());
        (xlib.XSync)(display, 0);
        (xlib.XKeysymToKeycode)(display, XK_Escape.into())
    };
    thread::Builder::new()
        .name("X11 file drag".into())
        .spawn(move || {
            if let Err(error) = run(app, escape, uris) {
                eprintln!("X11 file drag: {error}");
                report(UNAVAILABLE.into());
            }
        })
        .map_err(|_| UNAVAILABLE)?;
    Ok(())
}

fn run(app: Window, escape: Keycode, uris: Vec<u8>) -> Result<()> {
    let (conn, screen) = x11rb::connect(None)?;
    if uris.len() + 28 > conn.maximum_request_bytes() {
        return Err("The file list exceeds this display's property size.".into());
    }
    let root = conn.setup().roots[screen].root;
    conn.change_window_attributes(
        app,
        &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
    )?;
    let atoms = Atoms::new(&conn)?.reply()?;
    let owner = conn.generate_id()?;
    conn.create_window(
        0,
        owner,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &Default::default(),
    )?;
    conn.change_property32(
        PropMode::REPLACE,
        owner,
        atoms.XdndActionList,
        AtomEnum::ATOM,
        &[atoms.XdndActionCopy],
    )?;
    let db = x11rb::resource_manager::new_from_default(&conn)?;
    let theme = x11rb::cursor::Handle::new(&conn, screen, &db)?.reply()?;
    let cursor = |names: &[&str]| {
        names
            .iter()
            .filter_map(|name| theme.load_cursor(&conn, name).ok())
            .find(|cursor| *cursor != NONE)
            .unwrap_or(NONE)
    };
    let copy = cursor(&["dnd-copy", "copy", "plus"]);
    let reject = cursor(&["dnd-none", "no-drop", "not-allowed", "X_cursor"]);
    let mask = EventMask::POINTER_MOTION | EventMask::BUTTON_RELEASE | EventMask::LEAVE_WINDOW;
    let grab = conn
        .grab_pointer(
            false,
            app,
            mask,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
            NONE,
            reject,
            CURRENT_TIME,
        )?
        .reply()?;
    if grab.status != GrabStatus::SUCCESS {
        return Err("The pointer is already in use.".into());
    }
    // If the user has already released, abort and close this connection,
    // automatically freeing all grabs and per-drag server resources.
    let initial = conn.query_pointer(root)?.reply()?;
    if !initial.mask.contains(KeyButMask::BUTTON1) {
        return Ok(());
    }
    if escape != 0 {
        conn.grab_key(
            false,
            app,
            ModMask::ANY,
            escape,
            GrabMode::ASYNC,
            GrabMode::ASYNC,
        )?;
    }
    conn.set_selection_owner(owner, atoms.XdndSelection, CURRENT_TIME)?;
    let source = Source {
        conn,
        atoms,
        app,
        root,
        owner,
        uris,
    };
    let c = &source.conn;
    let a = &source.atoms;
    let mut target: Option<Target> = None;
    let mut point = (initial.root_x, initial.root_y, CURRENT_TIME);
    let mut position = None;
    let mut offer = Offer::default();
    let mut released = false;
    let mut dropped = false;
    let mut showing_copy = false;
    let mut deadline = Instant::now() + Duration::from_secs(120);
    let mut readable = libc::pollfd {
        fd: c.stream().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };

    loop {
        while let Some(event) = c.poll_for_event()? {
            match event {
                Event::MotionNotify(e) if !released => point = (e.root_x, e.root_y, e.time),
                Event::ButtonRelease(e) if e.detail == 1 && !released => {
                    c.ungrab_pointer(e.time)?;
                    if escape != 0 {
                        c.ungrab_key(escape, app, ModMask::ANY)?;
                    }
                    point = (e.root_x, e.root_y, e.time);
                    deadline = Instant::now() + Duration::from_millis(500);
                    released = true;
                }
                Event::KeyPress(e) if e.detail == escape && !released => {
                    return source.leave(target)
                }
                Event::LeaveNotify(e) if e.mode == NotifyMode::UNGRAB && !released => {
                    return source.leave(target)
                }
                Event::SelectionClear(_) | Event::DestroyNotify(_) | Event::UnmapNotify(_) => {
                    return source.leave(target.filter(|_| !dropped));
                }
                Event::SelectionRequest(e)
                    if e.owner == owner && e.selection == a.XdndSelection && target.is_some() =>
                {
                    source.reply(e)?;
                }
                Event::ClientMessage(e) if e.window == owner && e.format == 32 => {
                    let data = e.data.as_data32();
                    if !target.is_some_and(|t| t.window == data[0]) {
                        continue;
                    }
                    if e.type_ == a.XdndFinished && dropped {
                        return Ok(());
                    }
                    if e.type_ == a.XdndStatus && !dropped {
                        offer.status(data[1] & 1 != 0 && data[4] == a.XdndActionCopy);
                    }
                }
                _ => {}
            }
        }

        if Instant::now() >= deadline {
            return source.leave(target.filter(|_| !dropped));
        }
        let (x, y, time) = point;
        let moved = !dropped && position != Some((x, y));
        if !dropped {
            if moved {
                let next = source.target(x, y);
                if next != target {
                    source.leave(target)?;
                    target = next;
                    offer = Offer::default();
                    if let Some(t) = target {
                        source.send(t, a.XdndEnter, [owner, t.version << 24, a.UriList, 0, 0])?;
                    }
                }
                position = Some((x, y));
                offer.changed = true;
            }
            if let Some(t) = target {
                if offer.request_position() {
                    let xy = (u32::from(x as u16) << 16) | u32::from(y as u16);
                    source.send(t, a.XdndPosition, [owner, 0, xy, time, a.XdndActionCopy])?;
                }
                if !released && showing_copy != offer.accepted {
                    showing_copy = offer.accepted;
                    c.change_active_pointer_grab(
                        if showing_copy { copy } else { reject },
                        CURRENT_TIME,
                        mask,
                    )?;
                }
                if released && !offer.pending {
                    if !offer.accepted {
                        return source.leave(target);
                    }
                    source.send(t, a.XdndDrop, [owner, 0, time, 0, 0])?;
                    dropped = true;
                    deadline = Instant::now() + Duration::from_secs(5);
                }
            } else if released {
                return Ok(());
            } else if showing_copy {
                c.change_active_pointer_grab(reject, CURRENT_TIME, mask)?;
                showing_copy = false;
            }
        }
        c.flush()?;
        // Target lookups may have queued more events inside x11rb. Drain
        // them before waiting on the socket. No idle polling during a drag.
        if !moved {
            let timeout = deadline
                .saturating_duration_since(Instant::now())
                .as_millis() as i32;
            // SAFETY: a single initialized pollfd, borrowed from the live connection.
            if unsafe { libc::poll(&mut readable, 1, timeout) } < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() != std::io::ErrorKind::Interrupted {
                    return Err(error.into());
                }
            }
        }
    }
}

// Xdnd allows one unanswered Position at a time. Coalesce moves until the
// matching Status arrives, including a move immediately before release.
#[derive(Default)]
struct Offer {
    changed: bool,
    pending: bool,
    accepted: bool,
}

impl Offer {
    fn request_position(&mut self) -> bool {
        if self.pending || !self.changed {
            return false;
        }
        self.changed = false;
        self.pending = true;
        true
    }

    fn status(&mut self, copy: bool) {
        if self.pending {
            self.pending = false;
            self.accepted = copy;
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
struct Target {
    window: Window,
    recipient: Window,
    version: u32,
}

struct Source {
    conn: RustConnection,
    atoms: Atoms,
    app: Window,
    root: Window,
    owner: Window,
    uris: Vec<u8>,
}

impl Source {
    fn property(&self, window: Window, key: Atom, ty: AtomEnum) -> Option<u32> {
        let reply = self
            .conn
            .get_property(false, window, key, ty, 0, 1)
            .ok()?
            .reply()
            .ok()?;
        reply.value32().and_then(|mut values| values.next())
    }

    fn target(&self, x: i16, y: i16) -> Option<Target> {
        let proxy = |w| self.property(w, self.atoms.XdndProxy, AtomEnum::WINDOW);
        let child = |w| {
            self.conn
                .translate_coordinates(self.root, w, x, y)
                .ok()?
                .reply()
                .ok()
                .map(|r| r.child)
        };
        let mut window = child(self.root)?;
        if window == NONE {
            window = self.root;
        }
        loop {
            if window == self.app {
                return None;
            }
            let recipient = proxy(window)
                .filter(|p| *p != NONE && proxy(*p) == Some(*p))
                .unwrap_or(window);
            if let Some(version) = self.property(recipient, self.atoms.XdndAware, AtomEnum::ATOM) {
                if version >= 3 {
                    return Some(Target {
                        window,
                        recipient,
                        version: version.min(5),
                    });
                }
            }
            if window == self.root {
                return None;
            }
            window = child(window).filter(|w| *w != NONE)?;
        }
    }

    fn send(&self, target: Target, kind: Atom, data: [u32; 5]) -> Result<()> {
        let message = ClientMessageEvent::new(32, target.window, kind, data);
        self.conn
            .send_event(false, target.recipient, EventMask::NO_EVENT, message)?;
        Ok(())
    }

    fn leave(&self, target: Option<Target>) -> Result<()> {
        if let Some(t) = target {
            self.send(t, self.atoms.XdndLeave, [self.owner, 0, 0, 0, 0])?;
            self.conn.flush()?;
        }
        Ok(())
    }

    fn reply(&self, request: SelectionRequestEvent) -> Result<()> {
        let property = if request.property == NONE {
            request.target
        } else {
            request.property
        };
        let accepted = if request.target == self.atoms.TARGETS {
            self.conn.change_property32(
                PropMode::REPLACE,
                request.requestor,
                property,
                AtomEnum::ATOM,
                &[self.atoms.TARGETS, self.atoms.UriList],
            )?;
            true
        } else if request.target == self.atoms.UriList {
            self.conn.change_property8(
                PropMode::REPLACE,
                request.requestor,
                property,
                request.target,
                &self.uris,
            )?;
            true
        } else {
            false
        };
        let event = SelectionNotifyEvent {
            response_type: SELECTION_NOTIFY_EVENT,
            sequence: 0,
            time: request.time,
            requestor: request.requestor,
            selection: request.selection,
            target: request.target,
            property: if accepted { property } else { NONE },
        };
        self.conn
            .send_event(false, request.requestor, EventMask::NO_EVENT, event)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::Offer;

    #[test]
    fn latest_drag_position_requires_its_own_acknowledgement() {
        let mut offer = Offer::default();
        offer.status(true);
        assert!(!offer.accepted);
        offer.changed = true;
        assert!(offer.request_position());
        offer.changed = true;
        assert!(!offer.request_position());
        offer.status(true);
        assert!(offer.request_position());
        assert!(offer.pending);
        offer.status(false);
        assert!(!offer.accepted);
        assert!(!offer.pending);
    }
}
