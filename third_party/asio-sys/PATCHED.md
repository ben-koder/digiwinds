This is `asio-sys` 0.4.0 from crates.io (Apache-2.0, RustAudio/cpal) with three changes in
`build.rs`: the library is recompiled on every MinGW run (else `libstdc++` is not linked), `.layout_tests(false)` on the bindgen builder, so the crate can be cross-compiled for
`x86_64-pc-windows-gnu`, and the SDK root on the include path, which newer ASIO SDKs need.
Used through `[patch.crates-io]` in the workspace `Cargo.toml`.
It does not contain the Steinberg ASIO SDK, which is downloaded at build time (`scripts/fetch-asio-sdk.sh`).
