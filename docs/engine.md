# Engine adapter contract

The browser-specific boundary is `src/engine.rs`, inside Terra, not AppCore.
The mochiOS product builds `entry.elf` with `engine-client` and a signed
`engine.elf` companion with `webkit-engine`. After ViewKit presents the first
window, the UI worker launches the companion through the package's
`terra-engine` export. The UI accepts input while WebKit starts. The companion
can prepare a new view before the first navigation if the adapter advertises
feature bit 32. A queued navigation takes priority.

`src/engine/native/transport.rs` sends bounded control messages over a private
socket pair and returns premultiplied RGBA frames. Only one exchange can be
in flight. The UI paints the latest immutable frame without waiting for IPC.
The companion owns the WebKit worker and both WPE children. The current
transport supports navigation, zoom and basic input. File transfers and IME
composition need separate protocols and are disabled in this configuration.

The adapter supports navigation, history commands, zoom, pointer/scroll,
committed text, native mochiOS IME composition and brokered file workflows.
Tabs within one browser context share an ephemeral network session, including
cookies/authentication; session cookies are not persisted across app restarts.
Find, Reader, printing and page accessibility are not advertised. TLS status is
reported only from WebKit's certificate-verification result; an HTTPS string does
not create a padlock. Certificate failures are surfaced without accepting them.
Unsupported operations return errors.

Native upload requests open AppCore's OpenPanel. Its selected DocumentFile is
read on the engine worker; only those approved bytes and a basename are staged
for the existing tmp-authorized helpers. No user-directory path or broader
filesystem authority is delegated. This first version selects one file and
limits a file to 64 MiB, with 128 MiB/32 retained upload staging entries per
browser context. Staging uses private 0700 directories and 0600 files; normal
context shutdown removes it. Abrupt process/system termination is not a promise
of immediate cleanup of the OS temporary area.

Downloads are offered in the native Downloads panel. Save opens SavePanel;
only after destination selection does the engine receive acceptance and a
worker-owned temporary destination. Transfers are limited to 64 MiB and 16
outstanding downloads; progress is throttled. Completion is reported after the
broker-selected DocumentFile has been successfully written and synchronized,
not merely when WebKit finishes the temporary transfer. Cancellation and I/O
failures remain explicit. Blob URLs are metadata scoped to a source document,
not address-bar navigation or file authority.

The major-1 C table retains its original 96-byte x86_64 prefix and appends three
file-transfer operations (120 bytes total). The historical prefix remains usable for ordinary browsing;
file transfers activate only when the engine provides the complete extension
and feature bit. Existing System engines do not gain these new features merely
by updating Terra. No engine package is installed by Terra.
IME candidates reuse ViewKit's InputMethodClient; password-purpose fields bypass
candidate lookup. Ctrl+V inserts committed clipboard text without romanizing it.

`terra:///engine-check` is the sole local test address. Its bundled UTF-8 HTML is
sent through the host-only Load HTML command with an opaque origin; no arbitrary
`file:` URL or filesystem privilege is introduced. It contains a text input, a
JavaScript button and a scrolling document for testing in Terra itself.

The companion links WebKit at startup. WPE/Epoxy dependencies use initial-exec
TLS and require the normal authenticated initial ELF graph. The UI executable
has no WebKit load dependency.

1. `Create`, `Activate`, `Close` manage retained page sessions. Closed tab IDs
   must never be reused. Dispose all sessions when the adapter drops.
2. `send` enqueues operations without blocking the UI thread. Navigation events
   echo the supplied tab and generation IDs, including redirects. `Committed`
   contains the final URL, title, real transport status and history availability.
   `Finished` / `Failed` terminate a load. No commit means no history visit.
3. `page(tab)` supplies a retained native ViewKit view that implements rendering,
   pointer/key/scroll input, IME, clipboard, accessibility and resizing. Nothing in
   the shell pretends to render HTML.
4. `features()` defaults to no optional support. Advertise `find`, `zoom`,
   `downloads`, `reader` and `printing` only when actually implemented. Page-tool
   commands carry a committed-document ID. `FindResult` also echoes its request ID.
5. `DownloadOffered` must precede transfer or file writing. IDs are unique for the
   engine lifetime. `AcceptDownload` starts the brokered save flow; cancellation
   must stop it. Emit `DownloadFinished` only after successful file output.
6. `OpenTabRequested` identifies the source document and attests a user gesture.
   The shell validates URLs and preserves the foreground tab for background opens.
7. `poll` is nonblocking. `next_poll_at` or a platform wakeup must arrange event
   draining when work arrives. At most 64 events are processed per paint. Idle,
   disconnected shells do not continuously poll.

Engine sandboxing, network/certificate handling, cookies, storage, permissions,
web dialogs and actual download destinations remain the adapter/platform's
responsibility. Cloud sync, extensions, translation, password autofill, website
permissions UI, bookmark folders/import/export and saved offline articles are
not implemented. This is a browser shell with integration contracts, not a claim
of complete Safari parity or working web access without an engine.
