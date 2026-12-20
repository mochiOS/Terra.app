# Terra

Native browser chrome built with AppCore and ViewKit. WebKit is a separately
installed library, never embedded in Terra. The optional `webkit-engine` native
build connects the major-1 `libwebkit.so.1` ABI. Default and Linux previews remain
shell-only. A previous candidate passed the native engine probe. The file/IME workflow
extensions have host contracts and native build checks; they still require a
fresh VM/physical-browser test and do not inherit that earlier runtime pass.

## Browser features

- Navigation and compact tabs share the integrated system title bar, beside
  protected window controls; there is no second toolbar in the page content.
  Empty title-bar space drags the window. Compact title tabs expand into an
  address editor when selected or with Ctrl+L.
  Local suggestions search bookmarks, history and Reading List. No remote
  autocomplete requests are made. Narrow windows put secondary actions in More.
- Start Page displays saved bookmarks and links to the browser libraries.
- Create, close, reopen, duplicate, pin, move and bulk-close tabs. Pinned tabs
  survive bulk closure. Right-click a tab for its actions. Tabs also has a native
  actions menu and named groups (up to 16 groups / 64 total tabs).
- Bookmarks can be added by address before an engine is attached, edited, searched
  and removed. History records only actual committed navigations; no synthetic
  visits are inserted. Reading List stores links, not offline page contents.
- Bookmarks, history, Reading List, groups, selected tab, pin/zoom preferences and
  search settings persist per user. Previous tabs restore as uncommitted URLs;
  a connected engine loads the selected tab and lazily loads other restored tabs.
  No transport-security assertion or loaded-document state is restored.
- Browser Settings offers address-only mode, Google, DuckDuckGo and Bing. Search
  is opt-in; queries are encoded and submitted only on explicit navigation.
  Restore Previous Tabs can be disabled independently of saved libraries.
- Back, Forward, Reload, Stop, loading progress, failures and connection state
  are driven by actual engine state. HTTP(S), hostnames, ports, IPv6 and IDNs
  are supported; script/file URLs and embedded credentials are rejected.
- Find on Page has native keyboard focus, next/previous results and match counts.
  Late results are scoped to both the committed document and search request.
- Per-tab zoom (50–300%), Reader and Print requests are available only when the
  adapter advertises support. A failed tool request does not destroy the page.
- Downloads has separate offered, active, completed, failed and cancelled states.
  Save requires explicit acceptance. The adapter must obtain its output through
  the system file broker; a page-provided filename never grants write access.
  No file is auto-opened. Completion requires an actual adapter success event.
- User-initiated links can request foreground/background tabs. Requests from
  stale documents and unsolicited popups are blocked.

## Keyboard

Ctrl+L: address; Ctrl+T / Ctrl+W: new / close; Ctrl+Shift+T: reopen;
Ctrl+Tab / Ctrl+Shift+Tab: next / previous in the active group;
Ctrl+1–8 / Ctrl+9: numbered / last tab; Ctrl+R: reload;
Alt+Left / Alt+Right: back / forward; Ctrl+D: bookmark;
Ctrl+B / Ctrl+H / Ctrl+J: bookmarks / history / downloads;
Ctrl+F: find; Ctrl+G / Ctrl+Shift+G: next / previous match;
Ctrl+Plus / Ctrl+Minus / Ctrl+0: zoom; Escape: dismiss editing/find or stop loading.

## Storage

The versioned JSON store is bounded to 2 MiB. Saves validate the model, compare
with the last loaded revision under an exclusive sibling lock, and atomically
replace the file. A second process, damaged data, an unknown schema or an existing
lock produces an explicit error instead of silently discarding saved data.
Writes are coalesced for 500 ms; final state is also saved on shutdown. This is a
small local store, not an account-sync service. Search drafts are not saved as URLs.

Linux previews use `$MOCHIOS_PREVIEW_CONFIG_ROOT/terra/browser-v1.json`, falling
back to `$HOME/.local/share/mochios/terra/browser-v1.json`. mochiOS uses AppCore
`ApplicationData` with compare-before-replace for `browser-v1.json`. The OS imports
the previous per-user file on first access, leaving the original intact.
The manifest declares ordinary user-filesystem and clipboard capabilities; no
network or privileged storage right is added.

## Engine adapter contract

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

## Validation / preview

`mmake ui` includes Terra. `mmake preview-app APP=terra` launches it independently;
`mmake ui-check` builds the shared preview workspace. Tests use an explicitly
injected engine adapter to verify routing and failures. Default builds use the disconnected backend. A native feature build requires the
independent engine package and a compatible shared SDK.

## Independent mochiOS build and distribution

Terra owns its build entry point and engine dependencies. The OS exports a generic
SDK and does not build or include Terra in the base image. Linux `mmake ui` still
discovers Terra for UI development.

Prepare the generic SDK from the OS workspace, then build from this repository:

```sh
mmake app-sdk
cd applications/terra
python3 tools/build.py build --sdk ../../out/newlib-port/sdk/share/app-build.json --shell-only
```

Package that build using the standard MPKG tool:

```sh
python3 tools/build.py package --sdk ../../out/newlib-port/sdk/share/app-build.json --shell-only --mpack ../../out/mmake/host-tools/release/mpack
```

`--binary <ELF>` reuses an existing native build instead of compiling again.
`out/product/` contains the named `Terra.app` artifact, the digest-bound manifest,
MPKG payload and `artifacts.json`. `out/Terra.mpkg` is unsigned unless an explicit
`--msign <tool> --identity <selector>` is supplied. Signing can run separately in
the release environment; no key or workstation identity is needed for building.

WebKit is distributed independently by mochiOS/libs. Terra never embeds or
repackages its engine. `--engine-prefix` is rejected with migration guidance;
use `--shell-only` while the native adapter is unavailable. Only Terra.app is
packaged here, and no shell build claims a working browsing engine.

The built-in App Store owns the initial-application plan. On a session with the
browser missing, Binder opens its declared setup handler, and App Store directs
the user to the normal release/Get flow. Downloads and package installation use
the existing verification and package service. Unavailable catalog entries remain
unavailable; the setup does not claim installation or create a substitute browser.
A published, signed release and working OS network are needed for a real download.

WebKit source acquisition and builds are owned by [mochiOS/libs](https://github.com/mochiOS/libs).
See [vendor/README.md](vendor/README.md). Terra does not invoke the OS build
system or fetch an engine source tree. The native product requires the independent
engine package in the System image. Verify the full launch and rendering path on
mochiOS after changing either component.

A native engine build uses an independently installed prefix and shared SDK:

```sh
python3 tools/build.py build --sdk /path/to/rust-sdk/share/app-build.json \
  --webkit-prefix /path/to/verified-engine-prefix \
  --shared-sdk /path/to/shared-cxx-sdk
```

The identity file contains the five existing `library_dependency` fields:
`package`, `developer`, `subject_key_id`, `provenance`, `abi`. Use the actual
installed engine package identity; no example signing identity is assumed.
The build uses the ordinary SDK for the UI and the shared SDK driver for the
companion. Both preserve source path remapping. Packaging checks each ELF's
DT_NEEDED entries. It rejects a WebKit dependency in the UI executable and
requires one in the companion. Shell packages omit the dependency. Engine assets are
never copied into Terra. These build options still require native link/runtime
validation before release. No release or signing operation is performed by build.

The engine-linked package also declares `webkit-web-process` and
`webkit-network-process` executable dependencies against that same reviewed
publisher/key/provenance/ABI. Their exports are `web-process` and
`network-process`. Process creation uses AppCore signed executable references;
there is no `PATH` fallback. The UI passes the private connection to the host
as FD 3. The host moves it to a close-on-exec descriptor before launching WPE
children with their own sockets. Each parent retains its child handles and
reaps or stops the processes it owns.
The public engine is `/system/libraries/libwebkit.so.1`; private engine DSOs and helpers use `/system/libraries/webkit/`. Shell builds retain
their original capability requirements. The engine-linked parent's capability
ceiling includes network/tmp/time/random needed by its declared helper subsets;
the Web helper itself receives no `net.connect` capability.

The provisional C ABI requires feature bit 8 (host-owned helper launch). Older
engine artifacts are explicitly rejected, rather than using unsafe legacy
helper spawning. The complete updated engine and final Terra link must be built
before testing `terra:///engine-check`; a successful headless IPC fixture does
not establish HTML rendering. Fonts and other non-code runtime assets still
require reviewed delegation before production distribution.

WebKit is an immutable System component updated with the OS. AppStore distributes
Terra, which uses the built-in dependency identity in
`resources/webkit-dependency.toml` by default. This is the existing System-image
verification identity, not a separately invented publisher or signing key.
`--engine-dependency` explicitly overrides that identity for reviewed alternate
builds. The child library search path contains `/system/libraries` and
`/system/libraries/webkit`; code selection still uses signed executable references.
Installing Terra does not install, replace, or mutate System WebKit.


### Native integration fixture

`engine-probe` is an explicit development feature, separate from the normal
`webkit-engine` application. Build it with the same reviewed native SDK and
verified engine prefix:

```sh
python3 tools/build.py build --sdk /path/to/rust-sdk/share/app-build.json \
  --webkit-prefix /path/to/verified-engine-prefix \
  --shared-sdk /path/to/shared-cxx-sdk --engine-probe
```

This produces `out/native-probe/entry.elf`, without an installable package.
The command rejects packaging, shell mode, and reuse of an unknown binary.
Run only in a fresh disposable mochiOS VM with the normal signed Terra library
and helper dependencies. The fixture uses the ordinary AppCore executable
references and inherited IPC socket. It requires no broad filesystem access.

The fixture loads the real built-in `resources/engine-check.html` through the
normal `terra:///engine-check` adapter path, without requiring a host HTTP server.
Both real helper kinds remain mandatory. It creates `/tmp/terra-engine-results.log` once:
existing logs are rejected. A pass requires completed navigation, a retained
engine frame, both real helper kinds, detection of termination of the owned web
process, and successful termination/reaping of every owned helper. A startup,
IPC, rendering or cleanup error cannot produce `TERRA-ENGINE PASS`.

This is mechanism verification. Visual correctness and interactions must be
checked separately with the normal application at `terra:///engine-check`.
A successful link or offline ELF preparation does not establish a VM pass.
The development SDK used for verification can differ from a published SDK;
record its runtime hash and source commits with the test result.

The first-page integration deadline is 20 minutes for initial native bring-up.
This budget does not establish acceptable launch performance; record actual
startup duration separately. Normal application behavior is unaffected.

For a source mochiOS workspace, `tools/stage_probe.py` binds the dedicated
`native-probe/entry.elf` output into a private System overlay using the existing
built-in verification identity. It does not produce a store package or publish
anything. From the OS workspace root, after building the fixture services and
probe above:

```sh
python3 applications/terra/tools/stage_probe.py \
  --probe out/terra-probe/native-probe/entry.elf \
  --output out/terra-probe-overlay \
  --msign out/mmake/host-tools/release/msign
python3 services/posix/tests/executable-reference/image.py \
  --native-directory out/native-fixtures/target/x86_64-unknown-mochios/release \
  --overlay out/terra-probe-overlay --system-libraries \
  --output out/terra-probe-image
python3 services/posix/tests/executable-reference/run_vm.py \
  --image out/terra-probe-image/image/ab-layout.img \
  --directory out/terra-probe-vm --timeout 1320 \
  --result /tmp/terra-engine-results.log \
  --pass-line 'TERRA-ENGINE PASS' --fail-line 'TERRA-ENGINE FAIL' \
  --required-line 'HELPERS + IPC + FRAME PASS'
```

The native fixture itself also requires abnormal helper termination to be
reported and all owned helpers to stop before writing its final success line.
The private System library stage must match `build/system-libraries.toml`;
this harness never substitutes a different engine or grants broad filesystem
access to Terra.

The opt-in probe writes Rust panic and allocation-failure details to
`/tmp/terra-engine-faults.log`, in addition to the C/C++ stderr log. Allocation
failure observation uses a nightly-only hook exclusively in the native test
feature. Normal Terra does not install these hooks. The private OS fixture also
provides the ordinary root-owned diagnostics directory for existing local
termination reports; these records are not transmitted.

For manual verification, build the normal product without `--engine-probe`,
then use `tools/stage_probe.py --manual-product <product-directory>` instead of
`--probe`. This validates that the product links the engine and stages the same
verified dependencies, but does not install the headless launcher configuration.
Merge that overlay with the ordinary desktop overlay produced by the OS
`scripts/testing/stage_desktop_overlay.py` tool. Assemble it using the ordinary
service directory and `image.py --without-probe-apps --system-libraries`.
This private development image is not an AppStore package. Open Terra and visit
`terra:///engine-check` to check the real page visually; a successful desktop
boot alone does not establish correct rendering.
