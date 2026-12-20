# JFFI third-party notices

The [JFFI license](LICENSE) covers the project's own code. Dependencies and
embedded assets retain their respective licenses. [Cargo.lock](gpui/Cargo.lock)
pins the Rust packages. The list includes dependencies for other platforms.

| Component | Attribution and terms |
| --- | --- |
| [GPUI](https://github.com/zed-industries/gpui) and [GPUI Kit](https://gpui-kit.com/) | Apache-2.0. JFFI uses the full GPUI Kit icon catalog. [Lucide](https://lucide.dev/) icons use ISC and the icons derived from [Feather](https://feathericons.com/) use MIT. See `gpui-kit-assets/LICENSE-LUCIDE` for the individual credits. |
| [Hayro](https://github.com/LaurenzV/hayro) PDF rendering | MIT or Apache-2.0. The embedded Foxit substitute fonts from PDFium and the Adobe character maps have separate BSD-style notices. The bundled color profiles are available under CC0-1.0. |
| [Image](https://github.com/image-rs/image) | This software is based in part on the work of the Independent JPEG Group. |
| [SQLite](https://sqlite.org/copyright.html) | The engine compiles the public-domain [SQLite 3.55.0 amalgamation](https://www.sqlite.org/2026/sqlite-amalgamation-3550000.zip) pinned and checksum-verified by [jffi.py](jffi.py). |
| Rust and Zig runtimes | The binary notices include the Rust standard library credits, Zig and musl notices, and the MinGW-w64 notice on Windows. |

The source for the unmodified MPL-2.0 packages is available from crates.io
under the [Mozilla Public License 2.0](https://www.mozilla.org/MPL/2.0/).
Both platforms use [option-ext 0.2.0](https://static.crates.io/crates/option-ext/option-ext-0.2.0.crate).
The macOS build also uses [cbindgen 0.28.0](https://static.crates.io/crates/cbindgen/cbindgen-0.28.0.crate)
to generate headers at build time.

## Packaging binaries

After a locked release build, run the following from the repository root with
the same Rust and Zig toolchains on `PATH`.

```sh
python3 scripts/notices.py
```

On Windows use `python` in place of `python3`. The script reads Cargo's local
cache offline and writes `gpui/target/release/THIRD_PARTY_NOTICES.txt`. It
defaults to the Rust host triple. Use `--target` for a different fetched
target, `--output` to choose a file, or `--zig-root` for an unpacked Zig
distribution outside `PATH`. If the cache is incomplete, run
`cargo fetch --locked --target <triple>` from `gpui` first.

Ship the generated text, this overview and `LICENSE` with the Windows executables or in
`JFFI.app/Contents/Resources` before signing the macOS bundle. Keep the
corresponding source available alongside each release. The generated list
includes build dependencies. Review new dependencies, embedded data,
source-file notices and any local modifications when updating the lockfile
or toolchains.
