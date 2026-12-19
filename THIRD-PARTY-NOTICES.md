# Third-party notices

Rust Player is released under the MIT License (`LICENSE`). It is built from the
Rust ecosystem and links third-party crates.

`Cargo.lock` records the resolved package names, versions, sources and checksums;
it does **not** record license expressions. Declared license expressions come from
each crate's own manifest and can be inspected with `cargo metadata --locked`.
Licenses that apply to a built binary can depend on the selected features and the
final dependency graph, so this notice does not assign a single license to the
whole application.

The direct dependencies are eframe/egui, rfd, CPAL, Symphonia, rtrb, Rubato,
Lofty, image, Serde/serde_json, tempfile, walkdir, rand, ureq, encoding_rs, url,
Rhai, ttf-parser, raw-window-handle, the Windows crate, bs1770, ape-decoder,
dsd-reader, dsd-pcm, id3, wavpack and symphonia-opus (MPL-2.0, with the
Symphonia 0.6 core it is built on), notify (CC0-1.0), egui_dock (MIT),
clack-host and clack-extensions (MIT OR Apache-2.0, the CLAP plugin host with
clap-sys), base64 (MIT OR Apache-2.0), zip (MIT, for ZIP archives) and
sevenz-rust2 with lzma-rust2 (Apache-2.0, for 7z archives) and socket2 (MIT OR
Apache-2.0, for the UPnP announcements); winresource is a build dependency on
Windows. egui_kittest (MIT OR Apache-2.0, with kittest and AccessKit's
consumer) is a development dependency for the headless UI tests and is not part
of the program. Their transitive dependencies are resolved in `Cargo.lock`. The
`wavpack` crate builds the bundled reference libwavpack, which is distributed
under the BSD-3-Clause license; its upstream license text is collected with the
other crate license texts during packaging.

The optional `asio` feature, which release builds leave off, adds CPAL's ASIO
host with asio-sys (Apache-2.0) and bindgen (BSD-3-Clause). asio-sys compiles
Steinberg's ASIO SDK into the program. Steinberg offers that SDK under GPLv3 or
under its own license agreement; a build with the feature is therefore subject
to the SDK's terms as well and must not be distributed as MIT alone.

Each dependency remains subject to its own terms. This notice does not replace
the license texts distributed by the upstream projects. The release script
generates `THIRD-PARTY-LICENSES.txt` from the local Cargo package sources used
for that build: it copies LICENSE/LICENCE/COPYING/NOTICE files verbatim where
they exist, and lists the declared license plus the crates.io URL where a crate
does not ship a license file in its package source. No license text is invented
here. The complete upstream terms, including current versions, remain available
from the crate source or its crates.io record.

## Jellyfin integration icon

[Original transparent icon](https://github.com/jellyfin/jellyfin-ux/blob/master/branding/web/icon-transparent.png) by the Jellyfin project, [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). The original PNG is bundled unchanged and scaled for display. It identifies the Jellyfin service only. Rust Player is an independent client.
