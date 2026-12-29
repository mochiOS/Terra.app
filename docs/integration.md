# Native integration fixture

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
