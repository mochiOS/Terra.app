# Terra

Native browser chrome built with AppCore and ViewKit. WebKit is a separately
installed library, never embedded in Terra. The optional `webkit-engine` native
build connects the major-1 `libwebkit.so.1` ABI. Default and Linux previews remain
shell-only. A previous candidate passed the native engine probe. The file/IME workflow
extensions have host contracts and native build checks; they still require a
fresh VM/physical-browser test and do not inherit that earlier runtime pass.

## Validation / preview

`mmake ui` includes Terra. `mmake preview-app APP=terra` launches it independently;
`mmake ui-check` builds the shared preview workspace. Tests use an explicitly
injected engine adapter to verify routing and failures. Default builds use the disconnected backend. A native feature build requires the
independent engine package and a compatible shared SDK.

- [Browser controls and storage](docs/browser.md)
- [Engine adapter contract](docs/engine.md)
- [Native builds and distribution](docs/distribution.md)
- [Native integration fixture](docs/integration.md)
