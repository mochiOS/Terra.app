//! Terra's worker-backed client for the independently installed WebKit library.
//! Painting only reads retained frames. All C API calls stay on one worker.
use std::io::Write as _;
use super::abi::*;
use super::{Command, Engine, Event, Features, NavigationId, Security, TabId};
use appcore::prelude::*;
use appcore::viewkit::{
    dispatch::{UiNotifier, UiSubscription},
    event::{EventContext, EventResult, ViewEvent},
    platform::PointerButton,
    view::{Constraints, MeasureContext, PaintContext},
};
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, VecDeque},
    ffi::c_void,
    ptr,
    rc::Rc,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Receiver, SyncSender, TryRecvError},
    },
    thread,
    time::{Duration, Instant},
};
mod files;
mod transport;

pub(super) fn serve(api: Api) -> Result<(), String> {
    transport::serve(api)
}

const PREPARE_FEATURE: u64 = 32;
const PREPARE_COMMAND: u32 = 8;
const TICK: Duration = Duration::from_millis(16);
// ViewKit drains notifications on the UI thread and requests a redraw.
// Retain a slow watchdog for a lost platform wake, or the original cadence
// if the UI notification registry was already full when we started.
fn poll_interval(updates: Option<&UiSubscription>) -> Duration {
    if updates.is_some() {
        Duration::from_secs(1)
    } else {
        TICK
    }
}

const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
#[derive(Clone, Copy, Default)]
struct InputContext {
    editable: bool,
    private: bool,
    caret: [f32; 4],
}
#[derive(Default)]
struct PageState {
    size: AtomicU64,
    navigation: AtomicU64,
    image: Mutex<Option<ImageData>>,
    input: Mutex<InputContext>,
    input_busy: AtomicBool,
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct InputData {
    kind: u32,
    flags: u32,
    modifiers: u32,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    key: u32,
    button: u32,
    text: String,
}
impl Default for InputData {
    fn default() -> Self {
        Self {
            kind: 0,
            flags: 0,
            modifiers: 0,
            x: 0.,
            y: 0.,
            dx: 0.,
            dy: 0.,
            key: 0,
            button: 0,
            text: String::new(),
        }
    }
}
enum Request {
    Browser(Command),
    Create(TabId, Arc<PageState>),
    Input(TabId, InputData),
    FileChosen(TabId, u64, Option<appcore::DocumentFile>),
    DownloadChosen(u64, Option<appcore::DocumentFile>),
    Composition(TabId, appcore::viewkit::components::CompositionUpdate),
}
struct Page {
    id: TabId,
    state: Arc<PageState>,
    send: SyncSender<Request>,
    focused: Cell<bool>,
    pressed: Cell<bool>,
    modifiers: Cell<u32>,
    ime_enabled: bool,
    ime: RefCell<appcore::viewkit::components::InputMethodClient>,
    ime_document: Cell<u64>,
}
pub(super) struct Native {
    first_frame: Option<SyncSender<TabId>>,
    send: SyncSender<Request>,
    events: Receiver<Event>,
    pages: BTreeMap<TabId, Rc<Page>>,
    updates: Option<UiSubscription>,
    exit: Arc<std::sync::OnceLock<std::io::ErrorKind>>,
    zoom: bool,
    transfers: bool,
    ime: bool,
    prompts: Rc<files::Prompts>,
    downloads: BTreeMap<u64, String>,
    stop: Arc<AtomicBool>,
    worker: Option<thread::JoinHandle<()>>,
    diagnostics: Arc<super::processes::Diagnostics>,
}
impl Native {
    /// Starts a session using a validated library-owned table that outlives the process.
    /// No engine object or borrowed callback pointer crosses the worker boundary.
    pub(super) fn start(api: Api) -> Result<Self, String> {
        if !api.compatible() || api.features & 8 == 0 {
            return Err("The installed WebKit library has an incompatible ABI.".into());
        }
        Self::with_backend(Some(api))
    }
    pub(super) fn connect_remote() -> Result<Self, String> {
        Self::with_backend(None)
    }
    fn with_backend(api: Option<Api>) -> Result<Self, String> {
        let (present, first_frame) = mpsc::sync_channel(1);
        let (send, requests) = mpsc::sync_channel(256);
        let (output, events) = mpsc::sync_channel(256);
        // The queue and retained frames already hold the data. ViewKit
        // invalidates the window after draining this coalesced notification.
        let updates = UiSubscription::new(|| {}).ok();
        let notifier = updates.as_ref().map(UiSubscription::notifier);
        let exit = Arc::new(std::sync::OnceLock::new());
        let reason = exit.clone();
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let diagnostics = Arc::new(super::processes::Diagnostics::default());
        let observations = diagnostics.clone();
        // The normalized function table is owned by the worker; the actual
        // engine functions remain startup-linked for the process lifetime.
        let worker = thread::Builder::new()
            .name("Terra WebKit".into())
            .spawn(move || {
                // UI setup can queue requests before the first present. Keep
                // their order, including restored tabs and their navigations.
                let Ok(active) = first_frame.recv() else { return };
                if stopped.load(Ordering::Acquire) {
                    return;
                }
                if let Some(api) = api {
                    // SAFETY: startup-linked functions stay valid throughout this worker.
                    unsafe {
                        worker(&api, active, requests, output, stopped, observations, notifier.as_ref());
                    }
                } else if let Err(error) = transport::connect(active, requests, &output, &stopped, notifier.as_ref()) {
                    let _ = reason.set(if error.raw_os_error() == Some(libc::ENOMEM) {
                        std::io::ErrorKind::OutOfMemory
                    } else {
                        error.kind()
                    });
                }
                reason.get_or_init(|| std::io::ErrorKind::UnexpectedEof);
                if let Some(ui) = notifier {
                    ui.notify();
                }
            })
            .map_err(|e| format!("Could not start WebKit: {e}"))?;
        Ok(Self {
            first_frame: Some(present),
            send,
            events,
            pages: BTreeMap::new(),
            updates,
            exit,
            zoom: api.is_none_or(|api| api.features & 2 != 0),
            ime: api.is_some_and(|api| api.features & 4 != 0),
            transfers: api.is_some_and(|api| api.features & 16 != 0 && api.file_choose.is_some() && api.download_control.is_some() && api.download_read.is_some()),
            prompts: Rc::new(files::Prompts::default()),
            downloads: BTreeMap::new(),
            stop,
            worker: Some(worker),
            diagnostics,
        })
    }
    fn enqueue(&self, request: Request) -> Result<(), String> {
        self.send
            .try_send(request)
            .map_err(|_| "WebKit is busy or has stopped. Please try again.".into())
    }
}
impl Engine for Native {
    fn first_frame_presented(&mut self, active: TabId) {
        if let Some(start) = self.first_frame.take() {
            let _ = start.try_send(active);
        }
    }
    fn available(&self) -> bool {
        self.exit.get().is_none()
    }
    fn stop_reason(&self) -> Option<std::io::ErrorKind> {
        self.exit.get().copied()
    }
    fn features(&self) -> Features {
        Features {
            zoom: self.zoom,
            downloads: self.transfers,
            ..Features::default()
        }
    }
    fn send(&mut self, command: Command) -> Result<(), String> {
        match command {
            Command::AcceptDownload(id) if self.transfers => {
                let name = self.downloads.get(&id).ok_or("This download is no longer available.")?;
                self.prompts.download(id, name, self.send.clone())
            }
            Command::CancelDownload(id) if self.transfers => {
                self.downloads.remove(&id);
                self.enqueue(Request::DownloadChosen(id, None))
            }
            Command::Create(id) => {
                if id == 0 || self.pages.contains_key(&id) {
                    return Err("Invalid page identity.".into());
                }
                let state = Arc::new(PageState::default());
                self.enqueue(Request::Create(id, state.clone()))?;
                self.pages.insert(
                    id,
                    Rc::new(Page {
                        id,
                        state,
                        send: self.send.clone(),
                        focused: Cell::new(false),
                        pressed: Cell::new(false),
                        modifiers: Cell::new(0),
                        ime_enabled: self.ime,
                        ime: RefCell::new(Default::default()),
                        ime_document: Cell::new(0),
                    }),
                );
                Ok(())
            }
            Command::Close(id) => {
                self.enqueue(Request::Browser(Command::Close(id)))?;
                self.pages.remove(&id);
                Ok(())
            }
            other => {
                if !matches!(other, Command::Activate(_)) && operation(&other).is_none() {
                    return Err("This WebKit feature is not supported yet.".into());
                }
                let generation = operation(&other).map(|(id, op)| (id, op.navigation));
                self.enqueue(Request::Browser(other))?;
                if let Some((id, nav)) = generation {
                    if let Some(p) = self.pages.get(&id) {
                        p.state.navigation.store(nav, Ordering::Release);
                    }
                }
                Ok(())
            }
        }
    }
    fn poll(&mut self) -> Option<Event> {
        if self
            .pages
            .values()
            .any(|p| p.state.input_busy.swap(false, Ordering::AcqRel))
        {
            return Some(Event::FileOperationFailed {
                message: "WebKit is busy. Please try that input again.".into(),
            });
        }
        for _ in 0..64 {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            match event {
                Event::InputContext {
                    tab,
                    document,
                    editable,
                    private,
                    caret,
                } => {
                    if let Some(page) = self
                        .pages
                        .get(&tab)
                        .filter(|p| p.state.navigation.load(Ordering::Acquire) == document)
                    {
                        if let Ok(mut input) = page.state.input.lock() {
                            *input = InputContext {
                                editable,
                                private,
                                caret,
                            };
                        }
                    }
                }
                Event::FileChooserRequested { tab, document, id } => {
                    let current = self
                        .pages
                        .get(&tab)
                        .is_some_and(|p| p.state.navigation.load(Ordering::Acquire) == document);
                    if !current || self.prompts.upload(tab, id, self.send.clone()).is_err() {
                        let _ = self.enqueue(Request::FileChosen(tab, id, None));
                        return Some(Event::FileOperationFailed {
                            message: "The file request expired or another file panel is open."
                                .into(),
                        });
                    }
                }
                Event::DownloadOffered { id, ref name, .. } => {
                    self.downloads.insert(id, name.clone());
                    return Some(event);
                }
                Event::DownloadFinished { id }
                | Event::DownloadCancelled { id }
                | Event::DownloadFailed { id, .. } => {
                    self.downloads.remove(&id);
                    return Some(event);
                }
                other => return Some(other),
            }
        }
        if !self.available() {
            for (&id, p) in &self.pages {
                let nav = p.state.navigation.swap(0, Ordering::AcqRel);
                if nav != 0 {
                    return Some(failure(id, nav, "The WebKit engine stopped.".into()));
                }
            }
        }
        None
    }
    fn overlay(&self) -> Option<Rc<dyn View>> {
        self.prompts.visible().then(|| {
            Rc::new(files::Overlay {
                prompts: self.prompts.clone(),
                sender: self.send.clone(),
            }) as Rc<dyn View>
        })
    }
    fn page(&self, tab: TabId) -> Option<Rc<dyn View>> {
        self.pages.get(&tab).map(|v| v.clone() as Rc<dyn View>)
    }
    fn next_poll_at(&self) -> Option<Instant> {
        if self.pages.is_empty() || !self.available() {
            return None;
        }
        Some(Instant::now() + poll_interval(self.updates.as_ref()))
    }
}
impl Drop for Native {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Closing the window before first present must wake the parked worker.
        drop(self.first_frame.take());
        if let Some(worker) = self.worker.take() {
            let deadline = Instant::now() + Duration::from_secs(2);
            while !worker.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(2));
            }
            if worker.is_finished() {
                let _ = worker.join();
            } else {
                let _ = writeln!(std::io::stderr(), "Terra: engine shutdown exceeded its deadline.");
            }
        }
    }
}
impl View for Page {
    fn measure(&self, c: Constraints, _: &mut MeasureContext<'_>) -> Size {
        c.constrain(c.maximum)
    }
    fn paint(&self, b: Rect, c: &mut PaintContext<'_>) {
        let w = b.size.width.ceil().clamp(1., 8192.) as u32;
        let h = b.size.height.ceil().clamp(1., 8192.) as u32;
        self.state
            .size
            .store((u64::from(w) << 32) | u64::from(h), Ordering::Release);
        if let Ok(image) = self.state.image.try_lock() {
            if let Some(image) = image.as_ref() {
                Image::new(image.clone())
                    .content_mode(ImageContentMode::Stretch)
                    .paint(b, c);
            }
        }
        if self.ime_enabled && self.focused.get() {
            if let Ok(input) = self.state.input.try_lock() {
                if input.editable && !input.private {
                    let [x, y, width, height] = input.caret;
                    let anchor = Rect::new(
                        b.origin.x + x.clamp(0., b.size.width),
                        b.origin.y + y.clamp(0., b.size.height),
                        width.max(1.).min(b.size.width),
                        height.max(1.).min(b.size.height),
                    );
                    self.ime.borrow_mut().paint_candidates(anchor, c);
                }
            }
        }
        // Page is a focusable native viewport, not a set of host HTML controls.
        let mut node = AccessibilityNode::new(AccessibilityRole::Group, b);
        node.focusable = true;
        node.focused = self.focused.get();
        c.record_accessibility(node);
    }
    fn handle_event(&self, b: Rect, e: &ViewEvent, c: &mut EventContext<'_>) -> EventResult {
        let document = self.state.navigation.load(Ordering::Acquire);
        if self.ime_document.replace(document) != document {
            self.ime.borrow_mut().reset();
        }
        if self.focused.get()
            && matches!(e, ViewEvent::KeyPressed { key: Key::Character('v' | 'V'), modifiers } if modifiers.shortcut())
        {
            if let Some(text) = appcore::viewkit::platform::clipboard::text() {
                // Pasted bytes are already committed; do not romanize them.
                let previous = self.ime.borrow().clone();
                let request = if self.ime_enabled {
                    let mut update = self
                        .ime
                        .borrow_mut()
                        .process(&ViewEvent::FocusChanged { focused: false }, false)
                        .unwrap_or_default();
                    self.ime.borrow_mut().reset();
                    update.committed.push_str(&text);
                    update.preedit.clear();
                    update.forward_event = false;
                    Request::Composition(self.id, update)
                } else {
                    Request::Input(
                        self.id,
                        InputData {
                            kind: 7,
                            text,
                            ..Default::default()
                        },
                    )
                };
                return if self.send.try_send(request).is_ok() {
                    EventResult::Consumed
                } else {
                    *self.ime.borrow_mut() = previous;
                    self.state.input_busy.store(true, Ordering::Release);
                    c.request_redraw();
                    EventResult::Ignored
                };
            }
        }
        if self.ime_enabled && self.focused.get() {
            let context = self
                .state
                .input
                .lock()
                .map(|input| *input)
                .unwrap_or_default();
            if context.editable {
                let lost_focus = matches!(e, ViewEvent::PointerFocusRequested { position } if !b.contains(*position))
                    || matches!(e, ViewEvent::KeyboardFocusRequested { bounds } if *bounds != Some(b));
                let blur = ViewEvent::FocusChanged { focused: false };
                let previous = self.ime.borrow().clone();
                let update = self
                    .ime
                    .borrow_mut()
                    .process(if lost_focus { &blur } else { e }, context.private);
                if let Some(update) = update {
                    let forward = update.forward_event;
                    if self
                        .send
                        .try_send(Request::Composition(self.id, update))
                        .is_err()
                    {
                        *self.ime.borrow_mut() = previous;
                        self.state.input_busy.store(true, Ordering::Release);
                        c.request_redraw();
                        return EventResult::Ignored;
                    }
                    c.request_redraw();
                    if !forward {
                        return EventResult::Consumed;
                    }
                }
            } else {
                self.ime.borrow_mut().reset();
            }
        }
        let mut input = InputData {
            modifiers: self.modifiers.get(),
            ..InputData::default()
        };
        if let Some(p) = e.position() {
            input.x = f64::from(p.x - b.origin.x);
            input.y = f64::from(p.y - b.origin.y);
        }
        match e {
            ViewEvent::ModifiersChanged { modifiers } => {
                self.modifiers.set(u32::from(modifiers.bits()));
                return EventResult::Ignored;
            }
            ViewEvent::PointerFocusRequested { position } => {
                let focus = b.contains(*position);
                self.focused.set(focus);
                input.kind = 10;
                input.flags = u32::from(focus);
            }
            ViewEvent::KeyboardFocusRequested { bounds } => {
                let focus = bounds.is_some_and(|target| target == b);
                self.focused.set(focus);
                input.kind = 10;
                input.flags = u32::from(focus);
            }
            ViewEvent::FocusChanged { focused: false } => {
                self.focused.set(false);
                self.pressed.set(false);
                input.kind = 10;
            }
            ViewEvent::PointerPressed { position, button }
            | ViewEvent::PointerReleased { position, button }
                if b.contains(*position)
                    || (self.pressed.get() && matches!(e, ViewEvent::PointerReleased { .. })) =>
            {
                self.pressed
                    .set(matches!(e, ViewEvent::PointerPressed { .. }));
                if matches!(e, ViewEvent::PointerPressed { .. }) {
                    c.request_keyboard_focus(b);
                }
                input.kind = if matches!(e, ViewEvent::PointerPressed { .. }) {
                    2
                } else {
                    3
                };
                input.button = match button {
                    PointerButton::Primary => 1,
                    PointerButton::Middle => 2,
                    PointerButton::Secondary => 3,
                    _ => return EventResult::Ignored,
                };
            }
            ViewEvent::PointerMoved { position } if b.contains(*position) || self.pressed.get() => {
                input.kind = 1
            }
            ViewEvent::Scroll {
                position,
                delta_x,
                delta_y,
            } if b.contains(*position) => {
                input.kind = 4;
                input.dx = f64::from(*delta_x);
                input.dy = f64::from(*delta_y);
            }
            ViewEvent::TextInput { text } if self.focused.get() => {
                input.kind = 7;
                input.text = text.clone();
            }
            ViewEvent::KeyPressed { key, modifiers }
            | ViewEvent::KeyReleased { key, modifiers }
                if self.focused.get() =>
            {
                input.kind = if matches!(e, ViewEvent::KeyPressed { .. }) {
                    5
                } else {
                    6
                };
                input.modifiers = u32::from(modifiers.bits());
                input.key = match key {
                    Key::Enter => 40,
                    Key::Escape => 41,
                    Key::Backspace => 42,
                    Key::Tab => 43,
                    Key::Delete => 76,
                    Key::Home => 74,
                    Key::End => 77,
                    Key::ArrowRight => 79,
                    Key::ArrowLeft => 80,
                    Key::ArrowDown => 81,
                    Key::ArrowUp => 82,
                    Key::PageUp => 75,
                    Key::PageDown => 78,
                    Key::Character(ch) if modifiers.control() || modifiers.super_key() => {
                        let ch = ch.to_ascii_lowercase();
                        if !ch.is_ascii_lowercase() { return EventResult::Ignored; }
                        u32::from(ch) - u32::from('a') + 4
                    }
                    _ => return EventResult::Ignored,
                };
            }
            _ => return EventResult::Ignored,
        }
        match self.send.try_send(Request::Input(self.id, input)) {
            Ok(()) => EventResult::Consumed,
            Err(_) => EventResult::Ignored,
        }
    }
}
struct Callback {
    queue: VecDeque<Event>,
    local: BTreeMap<TabId, NavigationId>,
    overflow: bool,
    #[cfg(feature = "engine-probe")]
    diagnostics: Arc<super::processes::Diagnostics>,
}
unsafe extern "C" fn notification(user: *mut c_void, event: *const Notification) {
    if user.is_null() || event.is_null() {
        return;
    }
    // SAFETY: callback/user are live only during worker dispatch; copy borrowed UTF-8.
    if unsafe { *event.cast::<u32>() } < size_of::<Notification>() as u32 {
        return;
    }
    let e = unsafe { &*event };
    let cb = unsafe { &mut *(user as *mut Callback) };
    if cb.overflow || cb.queue.len() >= 512 {
        cb.overflow = true;
        return;
    }
    if e.text.len > 32 * 1024 || (e.text.len != 0 && e.text.data.is_null()) {
        return;
    }
    let text = if e.text.len == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(e.text.data, e.text.len) })
            .into_owned()
    };
    let text =
        if e.kind == 2 && (e.history & 4 != 0 || cb.local.get(&e.view) == Some(&e.navigation)) {
            "terra:///engine-check".into()
        } else {
            text
        };
    if e.kind == 2 {
        if e.history & 4 != 0 {
            cb.local.insert(e.view, e.navigation);
        } else if cb.local.get(&e.view) != Some(&e.navigation) {
            cb.local.remove(&e.view);
        }
    }
    #[cfg(feature = "engine-probe")]
    if e.kind == 7 && e.view == 1 {
        cb.diagnostics.process_exit_reported.store(true, Ordering::Release);
    }
    if e.kind == 13 {
        if let Some(event) = input_context_event(e.view, e.navigation, &text) {
            cb.queue.push_back(event);
        }
        return;
    }
    if (8..=12).contains(&e.kind) {
        if let Some(event) = file_event(e.kind, e.view, e.navigation, &text) {
            cb.queue.push_back(event);
        }
        return;
    }
    let event = match e.kind {
        2 => Event::Committed {
            tab: e.view,
            navigation: e.navigation,
            url: text,
            title: String::new(),
            security: if e.history & 8 != 0 { Security::Secure } else if e.history & 16 != 0 { Security::Insecure } else { Security::Unknown },
            can_back: e.history & 1 != 0,
            can_forward: e.history & 2 != 0,
        },
        3 => Event::Finished {
            tab: e.view,
            navigation: e.navigation,
        },
        4 | 7 => Event::Failed {
            tab: e.view,
            navigation: e.navigation,
            message: text,
        },
        6 => Event::TitleChanged {
            tab: e.view,
            document: e.navigation,
            title: text,
        },
        _ => return,
    };
    cb.queue.push_back(event);
}
fn input_context_event(tab: TabId, document: NavigationId, payload: &str) -> Option<Event> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let mut caret = [0.; 4];
    for (index, name) in ["x", "y", "width", "height"].iter().enumerate() {
        let number = value.get(name)?.as_f64()?;
        if !number.is_finite() || number.abs() > 1_000_000. {
            return None;
        }
        caret[index] = number as f32;
    }
    Some(Event::InputContext {
        tab,
        document,
        editable: value.get("editable")?.as_bool()?,
        private: value.get("private")?.as_bool()?,
        caret,
    })
}
fn file_event(kind: u32, tab: TabId, document: NavigationId, payload: &str) -> Option<Event> {
    let value: serde_json::Value = serde_json::from_str(payload).ok()?;
    let id = value
        .get("id")?
        .as_u64()
        .filter(|id| *id > 0 && *id <= 1024)?;
    Some(match kind {
        8 => Event::FileChooserRequested { tab, document, id },
        9 => Event::DownloadOffered {
            id,
            tab,
            document,
            url: value.get("url")?.as_str()?.to_owned(),
            name: value.get("name")?.as_str()?.to_owned(),
            total: value.get("total")?.as_u64().filter(|n| *n > 0),
        },
        10 => Event::DownloadProgress {
            id,
            received: value.get("received")?.as_u64()?,
        },
        11 => Event::DownloadReady { id },
        12 => Event::DownloadFailed {
            id,
            message: value.get("message")?.as_str()?.to_owned(),
        },
        _ => return None,
    })
}
// Only accelerate the dispatches immediately following an accepted load.
// Count dispatches, not wall time: a synchronous helper launch may block
// the worker for the whole startup interval. Idle views retain the 16 ms tick.
#[derive(Default)]
struct FirstFrame(u8);

impl FirstFrame {
    fn command(&mut self, kind: u32, status: u32) {
        match kind {
            1..=4 | 7 => self.0 = if status == 0 { 32 } else { 0 },
            5 => self.0 = 0,
            _ => {}
        }
    }

    fn presented(&mut self) {
        self.0 = 0;
    }

    fn next_delay(&mut self) -> Duration {
        if self.0 == 0 {
            return TICK;
        }
        self.0 -= 1;
        Duration::from_millis(2)
    }
}

struct WorkerPage {
    first_frame: FirstFrame,
    raw: *mut c_void,
    state: Arc<PageState>,
    navigation: NavigationId,
    size: u64,
    serial: u64,
}
fn failure(tab: TabId, navigation: NavigationId, message: String) -> Event {
    Event::Failed {
        tab,
        navigation,
        message,
    }
}
fn operation(command: &Command) -> Option<(TabId, Operation)> {
    let (tab, id, kind, text, value) = match command {
        Command::Navigate {
            tab,
            navigation,
            url,
        } if url == "terra:///engine-check" => (
            *tab,
            *navigation,
            7,
            include_str!("../../resources/engine-check.html"),
            0.,
        ),
        Command::Navigate {
            tab,
            navigation,
            url,
        } => (*tab, *navigation, 1, url.as_str(), 0.),
        Command::Back { tab, navigation } => (*tab, *navigation, 2, "", 0.),
        Command::Forward { tab, navigation } => (*tab, *navigation, 3, "", 0.),
        Command::Reload { tab, navigation } => (*tab, *navigation, 4, "", 0.),
        Command::Stop { tab, navigation } => (*tab, *navigation, 5, "", 0.),
        Command::SetZoom {
            tab,
            document,
            percent,
        } => (*tab, *document, 6, "", f64::from(*percent) / 100.),
        _ => return None,
    };
    Some((
        tab,
        Operation {
            size: size_of::<Operation>() as u32,
            kind,
            navigation: id,
            text: Bytes::new(text),
            value,
        },
    ))
}
/// Copies a checked leased frame; row padding is excluded from ViewKit pixels.
unsafe fn copy_frame(frame: &Frame) -> Result<ImageData, String> {
    let row = (frame.width as usize)
        .checked_mul(4)
        .ok_or("Invalid frame width")?;
    let total = row
        .checked_mul(frame.height as usize)
        .ok_or("Invalid frame height")?;
    let storage = frame
        .stride
        .checked_mul(frame.height as usize)
        .ok_or("Invalid frame stride")?;
    if frame.size < size_of::<Frame>() as u32
        || frame.format != 1
        || frame.width == 0
        || frame.height == 0
        || frame.reference.is_null()
        || frame.pixels.is_null()
        || frame.stride < row
        || frame.len < storage
        || total > MAX_FRAME_BYTES
        || storage > MAX_FRAME_BYTES
        || !frame.scale.is_finite()
        || frame.scale <= 0.
    {
        return Err("WebKit returned an invalid frame.".into());
    }
    let bytes = unsafe { std::slice::from_raw_parts(frame.pixels, storage) };
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(total)
        .map_err(|_| "Not enough memory for the browser frame.".to_owned())?;
    if row == frame.stride {
        pixels.extend_from_slice(bytes);
    } else {
        for line in bytes.chunks_exact(frame.stride) {
            pixels.extend_from_slice(&line[..row]);
        }
    }
    ImageData::from_premultiplied_rgba8(frame.width, frame.height, pixels)
        .map_err(|e| e.to_string())
}
unsafe fn worker(
    api: &Api,
    active: TabId,
    requests: Receiver<Request>,
    output: SyncSender<Event>,
    stop: Arc<AtomicBool>,
    diagnostics: Arc<super::processes::Diagnostics>,
    notifier: Option<&UiNotifier>,
) {
    let mut callback = Box::new(Callback {
        queue: VecDeque::new(),
        local: BTreeMap::new(),
        overflow: false,
        #[cfg(feature = "engine-probe")]
        diagnostics: diagnostics.clone(),
    });
    let mut helpers = Box::new(super::processes::Helpers::new());
    helpers.diagnostics = diagnostics;
    let options = Options {
        size: size_of::<Options>() as u32,
        reserved: 0,
        user: (&mut *callback as *mut Callback).cast(),
        wake: None,
        event: Some(notification),
        process_user: (&mut *helpers as *mut super::processes::Helpers).cast(),
        launch: Some(super::processes::launch),
        terminate: Some(super::processes::terminate),
    };
    let mut context = ptr::null_mut();
    // SAFETY: the complete table was validated; every operation below stays on this thread.
    helpers.diagnostics.observe(1);
    let status = unsafe { api.create.unwrap()(&options, &mut context) };
    helpers.diagnostics.observe(2);
    let mut pages = BTreeMap::<TabId, WorkerPage>::new();
    let mut downloads = BTreeMap::<u64, appcore::DocumentFile>::new();
    let mut shutdown = false;
    let mut visible = active;
    let mut prepare = (api.features & PREPARE_FEATURE != 0).then_some(active);
    while !shutdown && !stop.load(Ordering::Acquire) {
        for _ in 0..64 {
            match requests.try_recv() {
                Err(TryRecvError::Disconnected) => {
                    shutdown = true;
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Ok(Request::Create(id, state)) => {
                    let mut raw = ptr::null_mut();
                    let result = if status == 0 && !context.is_null() {
                        helpers.diagnostics.observe(3);
                        let result = unsafe { api.view_create.unwrap()(context, id, &mut raw) };
                        helpers.diagnostics.observe(4);
                        result
                    } else {
                        status.max(3)
                    };
                    if result == 0 && !raw.is_null() {
                        pages.insert(
                            id,
                            WorkerPage {
                                first_frame: FirstFrame::default(),
                                raw,
                                state,
                                navigation: 0,
                                size: 0,
                                serial: 0,
                            },
                        );
                    }
                }
                Ok(Request::Browser(Command::Close(id))) => {
                    if let Some(p) = pages.remove(&id) {
                        unsafe { api.view_destroy.unwrap()(p.raw) };
                    }
                }
                Ok(Request::Browser(Command::Activate(id))) => {
                    if id != visible {
                        // WebKit retains the latest surface. Drop only our ViewKit copy
                        // and force a fresh lease when this tab becomes visible again.
                        if let Some(page) = pages.get_mut(&visible) {
                            if let Ok(mut image) = page.state.image.lock() {
                                *image = None;
                            }
                            page.serial = 0;
                        }
                        visible = id;
                    }
                }
                Ok(Request::Browser(cmd)) => {
                    if let Some((id, mut op)) = operation(&cmd) {
                        if op.kind == 4 && callback.local.contains_key(&id) {
                            op.kind = 7;
                            op.text = Bytes::new(include_str!("../../resources/engine-check.html"));
                        }
                        if op.kind == 7 {
                            callback.local.insert(id, op.navigation);
                        } else if (1..=4).contains(&op.kind) {
                            callback.local.remove(&id);
                        }
                        let result = if let Some(p) = pages.get_mut(&id) {
                            p.navigation = op.navigation;
                            helpers.diagnostics.observe(5);
                            let result = unsafe { api.command.unwrap()(p.raw, &op) };
                            helpers.diagnostics.observe(6);
                            p.first_frame.command(op.kind, result);
                            result
                        } else {
                            3
                        };
                        if result != 0 {
                            callback.queue.push_back(failure(id,op.navigation,format!("WebKit rejected this request (status {result}). Check that the engine package and its helpers are installed.")));
                        }
                    }
                }
                Ok(Request::Composition(id, update)) => {
                    if let Some(page) = pages.get(&id) {
                        for (kind, text) in [(9, update.committed), (8, update.preedit)] {
                            if kind == 9 && text.is_empty() { continue; }
                            let input = Input { size: size_of::<Input>() as u32, kind, flags: 0, modifiers: 0, x: 0., y: 0., dx: 0., dy: 0., key: 0, button: 0, text: Bytes::new(&text), start: 0, end: text.len() as u32 };
                            let status = unsafe { api.input.unwrap()(page.raw, &input) };
                            if status != 0 { callback.queue.push_back(Event::FileOperationFailed { message: format!("WebKit could not apply text input (status {status}).") }); break; }
                        }
                    }
                }
                Ok(Request::FileChosen(id, request, file)) => {
                    if let Some(page) = pages.get(&id) {
                        if let Some(choose) = api.file_choose {
                            let empty = Bytes::new("");
                            let result = file.map(|file| {
                                let name = file.path().file_name().and_then(|s| s.to_str()).unwrap_or("Upload").to_owned();
                                file.read_limited(files::LIMIT).map(|bytes| (name, bytes)).map_err(|e| e.to_string())
                            }).transpose();
                            match result {
                                Ok(Some((name, bytes))) => {
                                    let result = unsafe { choose(page.raw, request, Bytes::new(&name), Bytes { data: bytes.as_ptr(), len: bytes.len() }, 1) };
                                    if result != 0 { callback.queue.push_back(Event::FileOperationFailed { message: format!("The file could not be uploaded (WebKit status {result}).") }); }
                                }
                                other => {
                                    unsafe { choose(page.raw, request, empty, empty, 0) };
                                    if let Err(message) = other { callback.queue.push_back(Event::FileOperationFailed { message: format!("The selected file could not be read: {message}") }); }
                                }
                            }
                        }
                    }
                }
                Ok(Request::DownloadChosen(id, file)) => {
                    if let Some(control) = api.download_control {
                        if let Some(file) = file {
                            let result = unsafe { control(context, id, 1) };
                            if result == 0 { downloads.insert(id, file); }
                            else { callback.queue.push_back(Event::DownloadFailed { id, message: format!("The download could not start (WebKit status {result}).") }); unsafe { control(context, id, 2) }; }
                        } else {
                            unsafe { control(context, id, 2) }; downloads.remove(&id);
                            callback.queue.push_back(Event::DownloadCancelled { id });
                        }
                    }
                }
                Ok(Request::Input(id, event)) => {
                    if let Some(p) = pages.get(&id) {
                        let input = Input {
                            size: size_of::<Input>() as u32,
                            kind: event.kind,
                            flags: event.flags,
                            modifiers: event.modifiers,
                            x: event.x,
                            y: event.y,
                            dx: event.dx,
                            dy: event.dy,
                            key: event.key,
                            button: event.button,
                            text: Bytes::new(&event.text),
                            start: 0,
                            end: 0,
                        };
                        unsafe { api.input.unwrap()(p.raw, &input) };
                    }
                }
            }
        }
        // Drain the initial batch first. A restored page or immediate user
        // navigation already starts the helpers and has priority over the hint.
        if !shutdown {
            if let Some(page) = prepare.take().and_then(|id| pages.get(&id)) {
                if page.navigation == 0 {
                    let hint = Operation {
                        size: size_of::<Operation>() as u32,
                        kind: PREPARE_COMMAND,
                        navigation: 0,
                        text: Bytes::new(""),
                        value: 0.,
                    };
                    // Optional. Rejecting this hint must leave navigation usable.
                    unsafe { api.command.unwrap()(page.raw, &hint) };
                }
            }
        }
        let mut sent_events = false;
        while let Some(mut event) = callback.queue.pop_front() {
            if let Event::DownloadReady { id } = event {
                let result = downloads.remove(&id).ok_or_else(|| "The download destination is no longer available.".to_owned())
                    .and_then(|file| unsafe { files::save_download(api, context, id, &file) });
                if let Some(control) = api.download_control { unsafe { control(context, id, 3) }; }
                event = match result { Ok(()) => Event::DownloadFinished { id }, Err(message) => Event::DownloadFailed { id, message } };
            } else if let Event::DownloadFailed { id, .. } = event {
                downloads.remove(&id);
                if let Some(control) = api.download_control { unsafe { control(context, id, 2) }; }
            }
            match output.try_send(event) {
                Ok(()) => sent_events = true,
                Err(mpsc::TrySendError::Full(e)) => {
                    callback.queue.push_front(e);
                    break;
                }
                Err(_) => {
                    shutdown = true;
                    break;
                }
            }
        }
        // Dispatch may synchronously start a helper. Show pending changes first.
        if let Some(ui) = notifier.filter(|_| sent_events) {
            ui.notify();
        }
        let cycle = std::time::Instant::now();
        let mut delay = TICK;
        if !context.is_null() && callback.queue.len() < 256 {
            for (&id, p) in pages.iter_mut() {
                let size = p.state.size.load(Ordering::Acquire);
                if size != 0 && size != p.size {
                    let result =
                        unsafe { api.resize.unwrap()(p.raw, (size >> 32) as u32, size as u32, 1.) };
                    if result == 0 {
                        p.size = size;
                    } else {
                        callback.queue.push_back(failure(
                            id,
                            p.navigation,
                            format!("WebKit resize failed ({result})."),
                        ));
                    }
                }
            }
            helpers.diagnostics.observe(7);
            let result = unsafe { api.dispatch.unwrap()(context, 32) };
            helpers.diagnostics.observe(8);
            helpers.reap();
            let helper_error = helpers.take_error();
            if result != 0 || callback.overflow || helper_error.is_some() {
                for (&id, p) in &pages {
                    callback.queue.push_back(failure(
                        id,
                        p.navigation,
                        if let Some(error) = &helper_error {
                            error.clone()
                        } else if callback.overflow {
                            "WebKit produced too many events; the session was stopped.".into()
                        } else {
                            format!("WebKit dispatch failed ({result}).")
                        },
                    ));
                }
                shutdown = true;
            }
            let mut new_frame = false;
            for (&id, p) in pages.iter_mut() {
                if id != visible { continue; }
                let mut frame: Frame = unsafe { std::mem::zeroed() };
                frame.size = size_of::<Frame>() as u32;
                if unsafe { api.acquire.unwrap()(p.raw, &mut frame) } == 0 {
                    if frame.serial != p.serial || p.serial == 0 {
                        if let Ok(image) = unsafe { copy_frame(&frame) } {
                            if let Ok(mut target) = p.state.image.lock() {
                                *target = Some(image);
                                p.serial = frame.serial;
                                p.first_frame.presented();
                                new_frame = true;
                            }
                        } else {
                            callback.queue.push_back(failure(
                                id,
                                p.navigation,
                                "WebKit returned an invalid frame.".into(),
                            ));
                            shutdown = true;
                        }
                    }
                    unsafe { api.release.unwrap()(context, frame.reference) };
                }
                delay = delay.min(p.first_frame.next_delay());
            }
            // Never issue a wake while holding an image mutex or a frame lease.
            if let Some(ui) = notifier.filter(|_| new_frame) {
                ui.notify();
            }
        }
        // Dispatch and surface acquisition count towards the frame interval.
        // Always leave time for the WebProcess and compositor under load.
        thread::sleep(delay.saturating_sub(cycle.elapsed()).max(Duration::from_millis(2)));
    }
    for event in callback.queue.drain(..) {
        let _ = output.try_send(event);
    }
    if let Some(ui) = notifier {
        ui.notify();
    }
    for p in pages.values() {
        unsafe { api.view_destroy.unwrap()(p.raw) };
    }
    let helpers_stopped = helpers.shutdown();
    if !context.is_null() {
        // Drain cancellation callbacks before releasing their user data.
        for _ in 0..64 {
            unsafe { api.dispatch.unwrap()(context, 32) };
            if unsafe { api.destroy.unwrap()(context) } == 0 {
                if !helpers_stopped {
                    Box::leak(helpers);
                }
                return;
            }
            thread::sleep(TICK);
        }
        // Keep callback memory valid if a broken engine refuses to quiesce.
        let _ = writeln!(std::io::stderr(), "Terra: WebKit did not finish shutdown; retaining callback storage.");
        Box::leak(callback);
        Box::leak(helpers);
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dispatch_burst_is_bounded_and_ends_at_the_first_new_frame() {
        let mut wait = FirstFrame::default();
        assert_eq!(wait.next_delay(), TICK);
        wait.command(1, 3);
        assert_eq!(wait.next_delay(), TICK);
        for kind in [1, 2, 3, 4, 7] {
            wait.command(kind, 0);
            for _ in 0..32 {
                assert_eq!(wait.next_delay(), Duration::from_millis(2));
            }
            assert_eq!(wait.next_delay(), TICK);
            wait.command(kind, 0);
            wait.presented();
            assert_eq!(wait.next_delay(), TICK);
        }
        wait.command(7, 0);
        wait.command(5, 0);
        assert_eq!(wait.next_delay(), TICK);
        wait.command(6, 0);
        assert_eq!(wait.next_delay(), TICK);
    }

    #[test]
    fn notifications_replace_fast_polling_only_while_registered() {
        let updates = UiSubscription::new(|| {}).unwrap();
        assert_eq!(poll_interval(Some(&updates)), Duration::from_secs(1));
        let notifier = updates.notifier();
        assert!(notifier.notify());
        drop(updates);
        assert!(!notifier.notify());
        assert_eq!(poll_interval(None), TICK);
    }

    #[cfg(feature = "engine-probe")]
    #[test]
    fn probe_requires_a_process_exit_event_instead_of_a_snapshot_error() {
        let diagnostics = Arc::new(super::super::processes::Diagnostics::default());
        let mut callback = Callback {
            queue: VecDeque::new(),
            local: BTreeMap::new(),
            overflow: false,
            diagnostics: diagnostics.clone(),
        };
        let mut event = Notification {
            size: size_of::<Notification>() as u32,
            kind: 4,
            view: 1,
            navigation: 1,
            status: 1,
            history: 0,
            text: Bytes::new("Web content process terminated"),
        };
        unsafe { notification((&mut callback as *mut Callback).cast(), &event) };
        assert!(!diagnostics.process_exit_reported.load(Ordering::Acquire));
        event.kind = 7;
        event.text = Bytes::new("a different process-exit explanation");
        event.view = 2;
        unsafe { notification((&mut callback as *mut Callback).cast(), &event) };
        assert!(!diagnostics.process_exit_reported.load(Ordering::Acquire));
        event.view = 1;
        unsafe { notification((&mut callback as *mut Callback).cast(), &event) };
        assert!(diagnostics.process_exit_reported.load(Ordering::Acquire));
    }
    #[test]
    fn frame_validation_excludes_padding_and_rejects_overflow() {
        let pixels = [1, 2, 3, 255, 9, 9, 9, 9, 4, 5, 6, 255, 9, 9, 9, 9];
        let mut f = Frame {
            size: size_of::<Frame>() as u32,
            format: 1,
            width: 1,
            height: 2,
            stride: 8,
            len: 16,
            pixels: pixels.as_ptr(),
            scale: 1.,
            serial: 1,
            reference: 1usize as *mut c_void,
        };
        let image = unsafe { copy_frame(&f) }.unwrap();
        assert_eq!(image.width(), 1);
        assert_eq!(image.height(), 2);
        assert_eq!(image.premultiplied_rgba8(), &[1, 2, 3, 255, 4, 5, 6, 255]);
        f.stride = usize::MAX;
        assert!(unsafe { copy_frame(&f) }.is_err());
        f.stride = 8;
        f.scale = f64::NAN;
        assert!(unsafe { copy_frame(&f) }.is_err());
    }
    #[test]
    fn navigation_preserves_original_id_and_copies_no_security_claim() {
        let cmd = Command::Navigate {
            tab: 7,
            navigation: 91,
            url: "https://example.test/".into(),
        };
        let (id, op) = operation(&cmd).unwrap();
        assert_eq!((id, op.navigation, op.kind), (7, 91, 1));
        let mut cb = Callback {
            queue: VecDeque::new(),
            local: BTreeMap::new(),
            overflow: false,
            #[cfg(feature = "engine-probe")]
            diagnostics: Default::default(),
        };
        let text = "https://example.test/";
        let event = Notification {
            size: size_of::<Notification>() as u32,
            kind: 2,
            view: 7,
            navigation: 91,
            status: 0,
            history: 1,
            text: Bytes::new(text),
        };
        unsafe { notification((&mut cb as *mut Callback).cast(), &event) };
        assert!(matches!(
            cb.queue.pop_front(),
            Some(Event::Committed {
                tab: 7,
                navigation: 91,
                security: Security::Unknown,
                can_back: true,
                ..
            })
        ));
    }
}

#[cfg(test)]
mod worker_tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PREPARED: AtomicUsize = AtomicUsize::new(0);
    static LEASES: AtomicUsize = AtomicUsize::new(0);
    static RELEASED: AtomicUsize = AtomicUsize::new(0);
    struct Context {
        options: Options,
        owner: thread::ThreadId,
    }
    struct ViewHandle {
        context: *mut Context,
        id: u64,
        navigation: u64,
    }
    unsafe extern "C" fn create(options: *const Options, out: *mut *mut c_void) -> u32 {
        LIVE.fetch_add(1, Ordering::SeqCst);
        unsafe {
            *out = Box::into_raw(Box::new(Context {
                options: ptr::read(options),
                owner: thread::current().id(),
            }))
            .cast();
        }
        0
    }
    unsafe extern "C" fn destroy(context: *mut c_void) -> u32 {
        let ctx = unsafe { Box::from_raw(context.cast::<Context>()) };
        assert_eq!(ctx.owner, thread::current().id());
        LIVE.fetch_sub(1, Ordering::SeqCst);
        0
    }
    unsafe extern "C" fn dispatch(context: *mut c_void, _: u32) -> u32 {
        assert_eq!(
            unsafe { &*context.cast::<Context>() }.owner,
            thread::current().id()
        );
        0
    }
    unsafe extern "C" fn view_create(context: *mut c_void, id: u64, out: *mut *mut c_void) -> u32 {
        unsafe {
            *out = Box::into_raw(Box::new(ViewHandle {
                context: context.cast(),
                id,
                navigation: 0,
            }))
            .cast();
        }
        0
    }
    unsafe extern "C" fn view_destroy(view: *mut c_void) -> u32 {
        drop(unsafe { Box::from_raw(view.cast::<ViewHandle>()) });
        0
    }
    unsafe extern "C" fn command(view: *mut c_void, op: *const Operation) -> u32 {
        let view = unsafe { &mut *view.cast::<ViewHandle>() };
        let op = unsafe { &*op };
        if op.kind == PREPARE_COMMAND {
            assert_eq!((view.id, op.navigation, op.text.len), (42, 0, 0));
            assert_eq!(unsafe { &*view.context }.owner, thread::current().id());
            PREPARED.fetch_add(1, Ordering::SeqCst);
            return 2; // An unsupported hint never causes a navigation failure.
        }
        view.navigation = op.navigation;
        let ctx = unsafe { &*view.context };
        assert_eq!(ctx.owner, thread::current().id());
        let uri = "https://example.test/";
        for kind in [2, 3] {
            let e = Notification {
                size: size_of::<Notification>() as u32,
                kind,
                view: view.id,
                navigation: op.navigation,
                status: 0,
                history: 0,
                text: Bytes::new(uri),
            };
            unsafe { ctx.options.event.unwrap()(ctx.options.user, &e) };
        }
        0
    }
    unsafe extern "C" fn resize(_: *mut c_void, _: u32, _: u32, _: f64) -> u32 {
        0
    }
    unsafe extern "C" fn input(_: *mut c_void, _: *const Input) -> u32 {
        0
    }
    unsafe extern "C" fn acquire(view: *mut c_void, out: *mut Frame) -> u32 {
        if unsafe { &*view.cast::<ViewHandle>() }.navigation == 0 {
            return 3;
        }
        static PIXELS: [u8; 4] = [2, 3, 4, 255];
        LEASES.fetch_add(1, Ordering::SeqCst);
        unsafe {
            *out = Frame {
                size: size_of::<Frame>() as u32,
                format: 1,
                width: 1,
                height: 1,
                stride: 4,
                len: 4,
                pixels: PIXELS.as_ptr(),
                scale: 1.,
                serial: 1,
                reference: 1usize as *mut c_void,
            };
        }
        0
    }
    unsafe extern "C" fn release(_: *mut c_void, _: *mut c_void) -> u32 {
        LEASES.fetch_sub(1, Ordering::SeqCst);
        RELEASED.fetch_add(1, Ordering::SeqCst);
        0
    }
    static API: Api = Api {
        size: size_of::<Api>() as u32,
        major: 1,
        features: 9,
        create: Some(create),
        destroy: Some(destroy),
        dispatch: Some(dispatch),
        view_create: Some(view_create),
        view_destroy: Some(view_destroy),
        command: Some(command),
        resize: Some(resize),
        input: Some(input),
        acquire: Some(acquire),
        release: Some(release),
        file_choose: None,
        download_control: None,
        download_read: None,
    };
    #[test]
    fn worker_preserves_ids_copies_frames_releases_leases_and_quiesces() {
        let eligible = Api { features: API.features | PREPARE_FEATURE, ..API };
        {
            let mut closed = Native::start(eligible).unwrap();
            closed.send(Command::Create(42)).unwrap();
            drop(closed);
            assert_eq!(LIVE.load(Ordering::SeqCst), 0);
            assert_eq!(PREPARED.load(Ordering::SeqCst), 0);
        }
        {
            let mut fresh = Native::start(eligible).unwrap();
            fresh.send(Command::Create(41)).unwrap();
            fresh.send(Command::Create(42)).unwrap();
            assert_eq!(LIVE.load(Ordering::SeqCst), 0);
            fresh.first_frame_presented(42);
            fresh.first_frame_presented(41);
            let limit = Instant::now() + Duration::from_secs(3);
            while PREPARED.load(Ordering::SeqCst) == 0 && Instant::now() < limit {
                thread::sleep(TICK);
            }
            assert_eq!(PREPARED.load(Ordering::SeqCst), 1);
            assert!(fresh.poll().is_none());
            assert!(fresh.pages[&42].state.image.lock().unwrap().is_none());
        }
        let mut engine = Native::start(eligible).unwrap();
        engine.send(Command::Create(42)).unwrap();
        engine
            .send(Command::Navigate {
                tab: 42,
                navigation: 8,
                url: "https://example.test/".into(),
            })
            .unwrap();
        engine.first_frame_presented(42);
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut committed = false;
        let mut finished = false;
        while Instant::now() < deadline {
            while let Some(e) = engine.poll() {
                match e {
                    Event::Committed {
                        tab: 42,
                        navigation: 8,
                        ..
                    } => committed = true,
                    Event::Finished {
                        tab: 42,
                        navigation: 8,
                    } => finished = true,
                    _ => {}
                }
            }
            if committed && finished && engine.pages[&42].state.image.lock().unwrap().is_some() {
                break;
            }
            thread::sleep(TICK);
        }
        assert!(committed && finished);
        // The real navigation was queued before first present and won.
        assert_eq!(PREPARED.load(Ordering::SeqCst), 1);
        assert!(engine.pages[&42].state.image.lock().unwrap().is_some());
        assert!(RELEASED.load(Ordering::SeqCst) > 0);
        engine.send(Command::Create(43)).unwrap();
        engine.send(Command::Navigate {
            tab: 43, navigation: 9, url: "https://example.test/".into(),
        }).unwrap();
        for (active, hidden) in [(43, 42), (42, 43)] {
            engine.send(Command::Activate(active)).unwrap();
            let until = Instant::now() + Duration::from_secs(2);
            while engine.pages[&active].state.image.lock().unwrap().is_none() && Instant::now() < until {
                thread::sleep(TICK);
            }
            assert!(engine.pages[&hidden].state.image.lock().unwrap().is_none());
            assert!(engine.pages[&active].state.image.lock().unwrap().is_some());
        }
        // Even a retained page and a saturated input queue must not retain the worker.
        let retained_page = engine.page(42).unwrap();
        for _ in 0..512 {
            let _ = engine
                .send
                .try_send(Request::Input(42, InputData::default()));
        }
        drop(engine);
        while LIVE.load(Ordering::SeqCst) != 0 && Instant::now() < deadline {
            thread::sleep(TICK);
        }
        assert_eq!(LIVE.load(Ordering::SeqCst), 0);
        assert_eq!(LEASES.load(Ordering::SeqCst), 0);
        drop(retained_page);
    }
    #[test]
    fn brokered_download_is_finished_only_after_the_destination_is_written() {
        use std::sync::atomic::{AtomicU8, Ordering};
        static MODE: AtomicU8 = AtomicU8::new(0);
        unsafe extern "C" fn read(
            _: *mut c_void,
            _: u64,
            offset: u64,
            out: *mut u8,
            capacity: usize,
            count: *mut usize,
        ) -> u32 {
            match MODE.load(Ordering::SeqCst) {
                1 => return 6,
                2 => {
                    unsafe { *count = capacity + 1 };
                    return 0;
                }
                _ => {}
            }
            let data = b"downloaded content";
            let offset = (offset as usize).min(data.len());
            let length = capacity.min(data.len() - offset);
            unsafe {
                std::ptr::copy_nonoverlapping(data[offset..].as_ptr(), out, length);
                *count = length;
            }
            0
        }
        let api = Api {
            download_read: Some(read),
            ..API
        };
        let root = std::env::temp_dir().join(format!("terra-download-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("selected.txt");
        let file = appcore::DocumentFile::create(&path).unwrap();
        for mode in [1, 2, 0] {
            std::fs::write(&path, b"old content").unwrap();
            MODE.store(mode, Ordering::SeqCst);
            let result = unsafe { files::save_download(&api, ptr::null_mut(), 9, &file) };
            if mode == 0 {
                result.unwrap();
                assert_eq!(std::fs::read(&path).unwrap(), b"downloaded content");
            } else {
                assert!(result.is_err());
                assert_eq!(std::fs::read(&path).unwrap(), b"old content");
            }
        }
        drop(file);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn file_events_require_structured_ids_and_keep_their_source_document() {
        assert!(file_event(9, 1, 3, "not JSON").is_none());
        assert!(
            file_event(
                9,
                1,
                3,
                r#"{"id":0,"url":"https://example.test","name":"file","total":0}"#
            )
            .is_none()
        );
        assert!(file_event(9, 1, 3, r#"{"id":1,"url":false,"name":"file","total":0}"#).is_none());
        assert!(matches!(
            file_event(8, 4, 17, r#"{"id":2}"#),
            Some(Event::FileChooserRequested {
                tab: 4,
                document: 17,
                id: 2
            })
        ));
        assert!(matches!(
            file_event(
                9,
                4,
                17,
                r#"{"id":2,"url":"https://example.test/file","name":"file.txt","total":0}"#
            ),
            Some(Event::DownloadOffered {
                total: None,
                tab: 4,
                document: 17,
                ..
            })
        ));
    }
    #[test]
    fn transport_status_comes_from_engine_validation_flags() {
        for (history, expected) in [
            (0, Security::Unknown),
            (8, Security::Secure),
            (16, Security::Insecure),
        ] {
            let mut cb = Callback {
                queue: VecDeque::new(),
                local: BTreeMap::new(),
                overflow: false,
                #[cfg(feature = "engine-probe")]
                diagnostics: Default::default(),
            };
            let event = Notification {
                size: size_of::<Notification>() as u32,
                kind: 2,
                view: 1,
                navigation: 2,
                status: 0,
                history,
                text: Bytes::new("https://example.test"),
            };
            unsafe { notification((&mut cb as *mut Callback).cast(), &event) };
            assert!(
                matches!(cb.queue.pop_front(), Some(Event::Committed { security, .. }) if security == expected)
            );
        }
    }
    #[test]
    fn historical_and_partial_api_tables_never_read_optional_fields() {
        let legacy = Api {
            size: Api::V1_SIZE as u32,
            ..API
        };
        let mut storage = [0u64; 13];
        unsafe {
            std::ptr::copy_nonoverlapping(
                (&legacy as *const Api).cast::<u8>(),
                storage.as_mut_ptr().cast::<u8>(),
                Api::V1_SIZE,
            );
        }
        let copy = unsafe { Api::copy_from_library(storage.as_ptr().cast()) }.unwrap();
        assert!(copy.compatible());
        assert!(copy.file_choose.is_none());
        assert!(copy.download_read.is_none());
        storage[0] = (storage[0] & !u64::from(u32::MAX)) | 104;
        let partial = unsafe { Api::copy_from_library(storage.as_ptr().cast()) }.unwrap();
        assert!(partial.compatible());
        assert!(partial.file_choose.is_none());
        storage[0] = (storage[0] & !u64::from(u32::MAX)) | 95;
        assert!(unsafe { Api::copy_from_library(storage.as_ptr().cast()) }.is_none());
        assert!(unsafe { Api::copy_from_library(std::ptr::null()) }.is_none());
    }
    #[test]
    fn c_layouts_match_the_major_one_x86_64_contract() {
        assert_eq!(size_of::<Api>(), 120);
        assert_eq!(std::mem::offset_of!(Api, file_choose), 96);
        assert_eq!(size_of::<Options>(), 56);
        assert_eq!(size_of::<Notification>(), 48);
        assert_eq!(size_of::<Operation>(), 40);
        assert_eq!(size_of::<Input>(), 80);
        assert_eq!(size_of::<Frame>(), 64);
        let mut broken = Api {
            create: None,
            ..API
        };
        assert!(!broken.compatible());
        broken.create = Some(create);
        broken.major = 2;
        assert!(!broken.compatible());
    }
}

#[cfg(feature = "engine-probe")]
static PROBE_FAULT_LOG: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

#[cfg(all(feature = "engine-probe", target_os = "mochios"))]
fn probe_allocation_failure(layout: std::alloc::Layout) {
    use std::io::Write;
    if let Some(file) = PROBE_FAULT_LOG.get() {
        let mut output = file;
        let _ = writeln!(output, "ALLOCATION FAILURE size={} align={}", layout.size(), layout.align());
    }
}

#[cfg(feature = "engine-probe")]
pub(super) fn run_probe(api: Api) -> Result<(), String> {
    use std::io::Write;
    let mut log = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open("/tmp/terra-engine-results.log")
        .map_err(|e| e.to_string())?;
    writeln!(log, "TERRA-ENGINE BEGIN").map_err(|e| e.to_string())?;
    let faults = std::fs::OpenOptions::new().write(true).create_new(true)
        .open("/tmp/terra-engine-faults.log").map_err(|e| e.to_string())?;
    PROBE_FAULT_LOG.set(faults).map_err(|_| "Probe fault logger already installed")?;
    std::panic::set_hook(Box::new(|info| {
        if let Some(file) = PROBE_FAULT_LOG.get() {
            let mut output = file;
            let _ = writeln!(output, "PANIC {info}");
        }
    }));
    #[cfg(target_os = "mochios")]
    std::alloc::set_alloc_error_hook(probe_allocation_failure);
    use std::os::fd::AsRawFd;
    let stderr = std::fs::OpenOptions::new()
        .write(true).create_new(true).open("/tmp/terra-engine-stderr.log")
        .map_err(|e| e.to_string())?;
    // Only the disposable native fixture redirects stdio; normal Terra keeps
    // the launching session's descriptors. Signed children inherit this log.
    if unsafe { libc::dup2(stderr.as_raw_fd(), 2) } < 0
        || unsafe { libc::dup2(stderr.as_raw_fd(), 1) } < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let mut engine = match Native::start(api) {
        Ok(engine) => engine,
        Err(error) => {
            writeln!(log, "TERRA-ENGINE FAIL {error}").map_err(|e| e.to_string())?;
            return Err(error);
        }
    };
    let diagnostics = engine.diagnostics.clone();
    let outcome = (|| -> Result<(), String> {
        engine.send(Command::Create(1))?;
        engine.pages[&1]
            .state
            .size
            .store((800u64 << 32) | 600, Ordering::Release);
        engine.send(Command::Navigate {
            tab: 1,
            navigation: 1,
            url: "terra:///engine-check".into(),
        })?;
        engine.first_frame_presented(1);
        let deadline = Instant::now() + Duration::from_secs(1200);
        let mut finished = false;
        let mut next_status = Instant::now();
        while Instant::now() < deadline {
            if Instant::now() >= next_status {
                writeln!(log, "STATE phase={} web={} network={} live={}", diagnostics.phase.load(Ordering::Acquire), diagnostics.web.load(Ordering::Acquire), diagnostics.network.load(Ordering::Acquire), diagnostics.live.load(Ordering::Acquire)).map_err(|e| e.to_string())?;
                let open_fds = (0..256)
                    .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } >= 0)
                    .count();
                writeln!(log, "FD COUNT {open_fds}").map_err(|e| e.to_string())?;
                next_status = Instant::now() + Duration::from_secs(10);
            }
            while let Some(event) = engine.poll() {
                writeln!(log, "{event:?}").map_err(|e| e.to_string())?;
                match event {
                    Event::Finished { navigation: 1, .. } => finished = true,
                    Event::Failed { message, .. } => {
                        // Inspect before dropping the engine and closing its FDs.
                        // This is confined to the disposable native probe.
                        let descriptors: Vec<_> = (0..256)
                            .filter(|fd| unsafe { libc::fcntl(*fd, libc::F_GETFD) } >= 0)
                            .collect();
                        writeln!(log, "FD INVENTORY before cleanup: {descriptors:?}")
                            .map_err(|e| e.to_string())?;
                        return Err(message);
                    }
                    _ => {}
                }
            }
            let frame = engine.pages[&1]
                .state
                .image
                .lock()
                .map_err(|_| "frame lock")?
                .is_some();
            if finished
                && frame
                && diagnostics.web.load(Ordering::Acquire) > 0
                && diagnostics.network.load(Ordering::Acquire) > 0
            {
                writeln!(log, "HELPERS + IPC + FRAME PASS").map_err(|e| e.to_string())?;
                let pid = diagnostics.web_pid.load(Ordering::Acquire);
                if pid <= 0 || diagnostics.process_exit_reported.load(Ordering::Acquire) {
                    return Err("Web process unavailable before termination test".into());
                }
                let started = Instant::now();
                let deadline = started + Duration::from_secs(15);
                diagnostics.kill.store(pid, Ordering::Release);
                let mut last = None;
                while Instant::now() < deadline {
                    while let Some(event) = engine.poll() {
                        writeln!(log, "AFTER TERMINATION: {event:?}").map_err(|e| e.to_string())?;
                    }
                    let state = (
                        diagnostics.kill_sent.load(Ordering::Acquire) == pid,
                        diagnostics.kill_reaped.load(Ordering::Acquire),
                        diagnostics.process_exit_reported.load(Ordering::Acquire),
                    );
                    if last != Some(state) {
                        let (sent, reaped, notified) = state;
                        writeln!(log, "WEB EXIT pid={pid} elapsed_ms={} sent={sent} reaped={reaped} notified={notified}", started.elapsed().as_millis())
                            .map_err(|e| e.to_string())?;
                        last = Some(state);
                    }
                    if state == (true, true, true) {
                        writeln!(log, "ABNORMAL EXIT REPORTED: native process-exited event")
                            .map_err(|e| e.to_string())?;
                        return Ok(());
                    }
                    thread::sleep(TICK);
                }
                return Err(format!("Web process exit timed out after 15s (pid={pid}, sent={}, reaped={}, notified={})",
                    diagnostics.kill_sent.load(Ordering::Acquire) == pid,
                    diagnostics.kill_reaped.load(Ordering::Acquire),
                    diagnostics.process_exit_reported.load(Ordering::Acquire)));
            }
            thread::sleep(TICK);
        }
        Err("Real engine did not finish the native IPC/frame probe".into())
    })();
    drop(engine);
    let deadline = Instant::now() + Duration::from_secs(15);
    while !diagnostics.stopped.load(Ordering::Acquire) && Instant::now() < deadline {
        thread::sleep(TICK);
    }
    let outcome = outcome.and_then(|()| {
        if diagnostics.stopped.load(Ordering::Acquire)
            && diagnostics.live.load(Ordering::Acquire) == 0
        {
            Ok(())
        } else {
            Err("Owned WebKit helpers did not quiesce".into())
        }
    });
    match &outcome {
        Ok(()) => writeln!(log, "TERRA-ENGINE PASS"),
        Err(e) => writeln!(log, "TERRA-ENGINE FAIL {e}"),
    }
    .map_err(|e| e.to_string())?;
    outcome
}
