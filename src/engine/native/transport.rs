//! Private, request/reply transport between the Terra UI worker and the
//! signed engine host. Only one exchange can be outstanding. Descriptors,
//! engine pointers and filesystem paths are never taken from the wire.
use super::*;
use appcore::process::{Command as ProcessCommand, Executable};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsFd, FromRawFd},
};

const HOST_FD: i32 = 3;
const MAX_CONTROL: usize = 2 * 1024 * 1024;
const MAX_BATCH: usize = 64;
const MAX_SIZE: u32 = 8192;

#[derive(Serialize, Deserialize)]
enum Action {
    Browser(Command),
    Input(TabId, InputData),
    Size(TabId, u64),
}
#[derive(Serialize, Deserialize)]
struct Batch {
    first: Option<TabId>,
    actions: Vec<Action>,
}
#[derive(Serialize, Deserialize)]
struct Pixels {
    tab: TabId,
    width: u32,
    height: u32,
    bytes: u32,
    runs: bool,
}
#[derive(Serialize, Deserialize)]
struct Reply {
    events: Vec<Event>,
    frame: Option<Pixels>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid Terra engine message")
}
fn send(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    let mut packet = Vec::from([0u8; 4]);
    serde_json::to_writer(&mut packet, value).map_err(|_| invalid())?;
    let len = packet.len() - 4;
    if len > MAX_CONTROL {
        return Err(invalid());
    }
    packet[..4].copy_from_slice(&(len as u32).to_le_bytes());
    out.write_all(&packet)
}
fn receive<T: serde::de::DeserializeOwned>(input: &mut impl Read) -> io::Result<T> {
    let mut prefix = [0; 4];
    input.read_exact(&mut prefix)?;
    let len = u32::from_le_bytes(prefix) as usize;
    if len == 0 || len > MAX_CONTROL {
        return Err(invalid());
    }
    let mut packet = vec![0; len];
    input.read_exact(&mut packet)?;
    serde_json::from_slice(&packet).map_err(|_| invalid())
}

// Keep text and solid areas cheap over a local stream. No compression for
// noisy frames once their representation would exceed the raw RGBA length.
fn encode(pixels: &[u8]) -> Option<Vec<u8>> {
    let mut encoded = Vec::new();
    let mut rest = pixels;
    while !rest.is_empty() {
        let first = &rest[..4];
        let mut count = 1usize;
        while count < u16::MAX as usize && rest.get(count * 4..count * 4 + 4) == Some(first) {
            count += 1;
        }
        if encoded.len() + 6 >= pixels.len() {
            return None;
        }
        encoded.extend_from_slice(&(count as u16).to_le_bytes());
        encoded.extend_from_slice(first);
        rest = &rest[count * 4..];
    }
    Some(encoded)
}
fn decode(input: &mut impl Read, frame: &Pixels) -> io::Result<ImageData> {
    let (w, h) = (frame.width, frame.height);
    if !(1..=MAX_SIZE).contains(&w) || !(1..=MAX_SIZE).contains(&h) {
        return Err(invalid());
    }
    let total = w as usize * h as usize * 4;
    let bytes = frame.bytes as usize;
    if total > MAX_FRAME_BYTES
        || bytes == 0
        || bytes > total
        || (frame.runs && bytes % 6 != 0)
        || (!frame.runs && bytes != total)
    {
        return Err(invalid());
    }
    let mut data = vec![0; bytes];
    input.read_exact(&mut data)?;
    if frame.runs {
        let mut raw = Vec::with_capacity(total);
        for run in data.chunks_exact(6) {
            let count = u16::from_le_bytes([run[0], run[1]]) as usize;
            if count == 0 || count * 4 > total - raw.len() {
                return Err(invalid());
            }
            if run[2..].iter().all(|&b| b == run[2]) {
                raw.resize(raw.len() + count * 4, run[2]);
            } else {
                for _ in 0..count {
                    raw.extend_from_slice(&run[2..]);
                }
            }
        }
        if raw.len() != total {
            return Err(invalid());
        }
        data = raw;
    }
    ImageData::from_premultiplied_rgba8(w, h, data).map_err(|_| invalid())
}

fn pair() -> io::Result<(File, File)> {
    let mut fds = [-1; 2];
    // Both ends start close-on-exec. The signed launch delegates only the
    // host end, and the host reestablishes CLOEXEC before launching WPE.
    if unsafe {
        libc::socketpair(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_CLOEXEC,
            0,
            fds.as_mut_ptr(),
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: socketpair returned two distinct owned descriptors.
    Ok(unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) })
}

pub(super) fn connect(
    active: TabId,
    requests: Receiver<Request>,
    output: &SyncSender<Event>,
    stop: &AtomicBool,
    notifier: Option<&UiNotifier>,
) -> io::Result<()> {
    let (socket, host) = pair()?;
    let mut command = ProcessCommand::new(Executable::main("terra-engine")?);
    command
        .env_clear()
        .env("LANG", "C.UTF-8")
        .env("FONTCONFIG_FILE", "/system/libraries/webkit/fonts.conf")
        .env("FONTCONFIG_PATH", "/system/libraries/webkit")
        .env("GIO_USE_TLS", "mochios")
        .env("WEBKIT_SKIA_ENABLE_CPU_RENDERING", "1")
        .env(
            "LD_LIBRARY_PATH",
            "/system/libraries:/system/libraries/webkit",
        );
    command.inherit_fd(host.as_fd(), HOST_FD)?;
    let mut child = super::super::processes::spawn_helper(|| command.spawn())?;
    drop(command);
    drop(host);
    let result = session(socket, active, requests, output, stop, notifier);
    // EOF requests orderly shutdown of the host and both signed children.
    let deadline = Instant::now() + Duration::from_millis(1500);
    while child.try_wait()?.is_none() {
        if Instant::now() >= deadline {
            child.terminate()?;
            child.wait()?;
            break;
        }
        thread::sleep(TICK);
    }
    result
}

fn session(
    mut socket: File,
    active: TabId,
    requests: Receiver<Request>,
    output: &SyncSender<Event>,
    stop: &AtomicBool,
    notifier: Option<&UiNotifier>,
) -> io::Result<()> {
    let mut pages = BTreeMap::new();
    let mut first = Some(active);
    let mut navigated = false;
    while !stop.load(Ordering::Acquire) {
        let mut actions = Vec::new();
        // There is no page to present before the first navigation. Park the
        // UI-side worker while the engine initializes, without a stream of
        // empty requests competing with the loader. Any user action wakes it.
        let mut pending = None;
        if first.is_none() {
            let timeout = if navigated {
                TICK
            } else {
                Duration::from_millis(100)
            };
            match requests.recv_timeout(timeout) {
                Ok(request) => pending = Some(request),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) if !navigated => continue,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
        for _ in 0..MAX_BATCH {
            let request = match pending.take().map(Ok).unwrap_or_else(|| requests.try_recv()) {
                Ok(request) => request,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Ok(()),
            };
            actions.push(match request {
                Request::Create(id, state) => {
                    pages.insert(id, (state, 0));
                    Action::Browser(Command::Create(id))
                }
                Request::Browser(command) => {
                    navigated |= matches!(&command, Command::Navigate { .. });
                    if let Command::Close(id) = &command {
                        pages.remove(id);
                    }
                    Action::Browser(command)
                }
                Request::Input(id, input) => Action::Input(id, input),
                // Transfers and IME require a separate file/IME protocol.
                _ => return Err(invalid()),
            });
        }
        for (&id, (state, last)) in &mut pages {
            let size = state.size.load(Ordering::Acquire);
            if size != 0 && *last != size && actions.len() < MAX_BATCH {
                actions.push(Action::Size(id, size));
                *last = size;
            }
        }
        send(
            &mut socket,
            &Batch {
                first: first.take(),
                actions,
            },
        )?;
        let response: Reply = receive(&mut socket)?;
        if response.events.len() > MAX_BATCH {
            return Err(invalid());
        }
        let changed = !response.events.is_empty() || response.frame.is_some();
        if let Some(frame) = response.frame {
            let state = &pages.get(&frame.tab).ok_or_else(invalid)?.0;
            let image = decode(&mut socket, &frame)?;
            *state.image.lock().map_err(|_| invalid())? = Some(image);
        }
        for event in response.events {
            // The current bridge exposes navigation only. In particular a
            // remote process cannot acquire UI-side file handles.
            if !matches!(
                event,
                Event::Committed { .. }
                    | Event::Progress { .. }
                    | Event::Finished { .. }
                    | Event::Failed { .. }
                    | Event::TitleChanged { .. }
                    | Event::FileOperationFailed { .. }
            ) {
                return Err(invalid());
            }
            output.try_send(event).map_err(|_| invalid())?;
        }
        if changed {
            if let Some(ui) = notifier {
                ui.notify();
            }
        }
    }
    Ok(())
}

pub(super) fn serve(api: Api) -> Result<(), String> {
    // Pin and validate the inherited descriptor before taking ownership.
    let fd = unsafe { libc::fcntl(HOST_FD, libc::F_DUPFD_CLOEXEC, HOST_FD + 1) };
    if fd < 0 {
        return Err(io::Error::last_os_error().to_string());
    }
    // SAFETY: successful duplication produced a fresh descriptor and the
    // launch contract reserves HOST_FD for this connection alone.
    let mut socket = unsafe {
        libc::close(HOST_FD);
        File::from_raw_fd(fd)
    };
    let mut engine = Native::start(api)?;
    serve_session(&mut socket, &mut engine).map_err(|e| e.to_string())
}

fn serve_session(socket: &mut File, engine: &mut Native) -> io::Result<()> {
    let mut previous = BTreeMap::new();
    let mut initial = true;
    loop {
        let batch: Batch = match receive(socket) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            other => other?,
        };
        if batch.actions.len() > MAX_BATCH || initial != batch.first.is_some() {
            return Err(invalid());
        }
        initial = false;
        for action in batch.actions {
            match action {
                Action::Browser(cmd) => {
                    if let Command::Close(id) = &cmd {
                        previous.remove(id);
                    }
                    engine.send(cmd).map_err(io::Error::other)?;
                }
                Action::Input(id, event) => {
                    engine
                        .enqueue(Request::Input(id, event))
                        .map_err(io::Error::other)?;
                }
                Action::Size(id, size) => {
                    if !(1..=MAX_SIZE).contains(&((size >> 32) as u32))
                        || !(1..=MAX_SIZE).contains(&(size as u32))
                    {
                        return Err(invalid());
                    }
                    let page = engine.pages.get(&id).ok_or_else(invalid)?;
                    page.state.size.store(size, Ordering::Release);
                }
            }
        }
        if let Some(id) = batch.first {
            engine.first_frame_presented(id);
        }
        let mut events = Vec::new();
        for _ in 0..MAX_BATCH {
            let Some(event) = engine.poll() else { break };
            events.push(event);
        }
        let mut reply = Reply {
            events,
            frame: None,
        };
        let mut next = None;
        for (&tab, page) in &engine.pages {
            let latest = page.state.image.lock().map_err(|_| invalid())?.clone();
            if let Some(image) = latest {
                if previous.get(&tab) != Some(&image) {
                    next = Some((tab, image));
                    break;
                }
            }
        }
        if let Some((tab, image)) = next {
            let raw = image.premultiplied_rgba8();
            let encoded = encode(raw);
            let bytes = encoded.as_deref().unwrap_or(raw);
            reply.frame = Some(Pixels {
                tab,
                width: image.width(),
                height: image.height(),
                bytes: bytes.len() as u32,
                runs: encoded.is_some(),
            });
            send(socket, &reply)?;
            socket.write_all(bytes)?;
            previous.insert(tab, image);
        } else {
            send(socket, &reply)?;
        }
        if !engine.available() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_forwards_early_navigation_and_installs_only_framed_pixels() {
        let (ui, mut host) = pair().unwrap();
        let (tx, requests) = mpsc::sync_channel(8);
        let (output, events) = mpsc::sync_channel(8);
        let page = Arc::new(PageState::default());
        page.size.store((2u64 << 32) | 1, Ordering::Release);
        tx.send(Request::Create(7, page.clone())).unwrap();
        tx.send(Request::Browser(Command::Navigate {
            tab: 7,
            navigation: 1,
            url: "https://example.test/".into(),
        }))
        .unwrap();
        let client =
            thread::spawn(move || session(ui, 7, requests, &output, &AtomicBool::new(false), None));
        let batch: Batch = receive(&mut host).unwrap();
        assert_eq!(batch.first, Some(7));
        assert!(matches!(
            batch.actions.as_slice(),
            [
                Action::Browser(Command::Create(7)),
                Action::Browser(Command::Navigate {
                    tab: 7,
                    navigation: 1,
                    ..
                }),
                Action::Size(7, _)
            ]
        ));
        send(
            &mut host,
            &Reply {
                events: vec![Event::Finished {
                    tab: 7,
                    navigation: 1,
                }],
                frame: Some(Pixels {
                    tab: 7,
                    width: 2,
                    height: 1,
                    bytes: 8,
                    runs: false,
                }),
            },
        )
        .unwrap();
        host.write_all(&[255; 8]).unwrap();
        assert!(matches!(
            events.recv_timeout(Duration::from_secs(2)).unwrap(),
            Event::Finished {
                tab: 7,
                navigation: 1
            }
        ));
        assert_eq!(page.image.lock().unwrap().as_ref().unwrap().width(), 2);
        drop(tx);
        // Drain a possible poll in flight while the UI closed.
        if let Ok(batch) = receive::<Batch>(&mut host) {
            assert!(batch.first.is_none());
            send(
                &mut host,
                &Reply {
                    events: vec![],
                    frame: None,
                },
            )
            .unwrap();
        }
        client.join().unwrap().unwrap();
    }

    #[test]
    fn prepared_host_is_idle_until_user_navigation() {
        use std::os::unix::net::UnixStream;

        let (ui, host) = pair().unwrap();
        let mut host = UnixStream::from(std::os::fd::OwnedFd::from(host));
        let (tx, requests) = mpsc::sync_channel(8);
        let (output, _events) = mpsc::sync_channel(8);
        tx.send(Request::Create(9, Arc::new(PageState::default()))).unwrap();
        let client =
            thread::spawn(move || session(ui, 9, requests, &output, &AtomicBool::new(false), None));
        let first: Batch = receive(&mut host).unwrap();
        assert_eq!(first.first, Some(9));
        let empty = Reply {
            events: vec![],
            frame: None,
        };
        send(&mut host, &empty).unwrap();
        host.set_read_timeout(Some(Duration::from_millis(220))).unwrap();
        assert!(matches!(
            host.read(&mut [0; 1]).unwrap_err().kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ));
        host.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        tx.send(Request::Browser(Command::Navigate {
            tab: 9,
            navigation: 1,
            url: "https://example.test/".into(),
        }))
        .unwrap();
        let next: Batch = receive(&mut host).unwrap();
        assert!(matches!(next.actions.as_slice(), [Action::Browser(Command::Navigate { .. })]));
        drop(tx);
        send(&mut host, &empty).unwrap();
        client.join().unwrap().unwrap();
    }

    #[test]
    fn frames_round_trip_and_ranges_are_checked() {
        let mut raw = vec![255; 65537 * 4];
        raw[64..68].copy_from_slice(&[10, 20, 30, 255]);
        let packet = encode(&raw).unwrap();
        let mut frame = Pixels {
            tab: 1,
            width: 256,
            height: 256,
            bytes: packet.len() as u32,
            runs: true,
        };
        assert!(decode(&mut packet.as_slice(), &frame).is_err());
        raw.extend_from_slice(&[0; 255 * 4]);
        let packet = encode(&raw).unwrap();
        frame.height = 257;
        frame.bytes = packet.len() as u32;
        assert_eq!(
            decode(&mut packet.as_slice(), &frame)
                .unwrap()
                .premultiplied_rgba8(),
            raw
        );
        frame.bytes = 6;
        assert!(decode(&mut [0; 6].as_slice(), &frame).is_err());
        frame.width = u32::MAX;
        assert!(decode(&mut [1; 6].as_slice(), &frame).is_err());
        assert!(encode(&[1, 2, 3, 255, 4, 5, 6, 255]).is_none());
    }

    #[test]
    fn control_packets_are_bounded_and_ordered() {
        let mut bytes = Vec::new();
        send(
            &mut bytes,
            &Batch {
                first: Some(4),
                actions: vec![Action::Browser(Command::Create(4))],
            },
        )
        .unwrap();
        send(
            &mut bytes,
            &Batch {
                first: None,
                actions: vec![Action::Size(4, 800 << 32 | 600)],
            },
        )
        .unwrap();
        let mut input = bytes.as_slice();
        assert_eq!(receive::<Batch>(&mut input).unwrap().first, Some(4));
        assert!(matches!(
            receive::<Batch>(&mut input).unwrap().actions[0],
            Action::Size(4, _)
        ));
        assert!(input.is_empty());
        assert!(receive::<Batch>(&mut u32::MAX.to_le_bytes().as_slice()).is_err());
    }
}
