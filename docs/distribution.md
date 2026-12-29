# Native builds and distribution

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
See [vendor/readme.md](../vendor/readme.md). Terra does not invoke the OS build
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
