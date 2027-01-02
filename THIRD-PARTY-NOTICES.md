# Third-party notices

Rust Player is released under the MIT License (`LICENSE`). It is built from the
Rust ecosystem and links third-party crates.

`Cargo.lock` records the resolved package names, versions, sources and checksums;
it does **not** record license expressions. Declared license expressions come from
each crate's own manifest and can be inspected with `cargo metadata --locked`.
Licenses that apply to a built binary can depend on the selected features and the
final dependency graph, so this notice does not assign a single license to the
whole application.

The local compat/paste adapter re-exports pastey for Lofty and egui_dock.

The direct dependencies include eframe/egui, rfd, CPAL, Symphonia, rtrb, Rubato,
Lofty, image, Serde/serde_json, tempfile, walkdir, rand, ureq, encoding_rs, url,
Rhai, skrifa, ring, Playwire (Linux), raw-window-handle, memmap2 (Windows),
the Windows crate, bs1770, ape-decoder,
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

## Inter

Inter Regular and SemiBold are bundled under the SIL Open Font License 1.1.

Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)

This Font Software is licensed under the SIL Open Font License, Version 1.1.
This license is copied below, and is also available with a FAQ at:
http://scripts.sil.org/OFL

-----------------------------------------------------------
SIL OPEN FONT LICENSE Version 1.1 - 26 February 2007
-----------------------------------------------------------

PREAMBLE
The goals of the Open Font License (OFL) are to stimulate worldwide
development of collaborative font projects, to support the font creation
efforts of academic and linguistic communities, and to provide a free and
open framework in which fonts may be shared and improved in partnership
with others.

The OFL allows the licensed fonts to be used, studied, modified and
redistributed freely as long as they are not sold by themselves. The
fonts, including any derivative works, can be bundled, embedded,
redistributed and/or sold with any software provided that any reserved
names are not used by derivative works. The fonts and derivatives,
however, cannot be released under any other type of license. The
requirement for fonts to remain under this license does not apply
to any document created using the fonts or their derivatives.

DEFINITIONS
"Font Software" refers to the set of files released by the Copyright
Holder(s) under this license and clearly marked as such. This may
include source files, build scripts and documentation.

"Reserved Font Name" refers to any names specified as such after the
copyright statement(s).

"Original Version" refers to the collection of Font Software components as
distributed by the Copyright Holder(s).

"Modified Version" refers to any derivative made by adding to, deleting,
or substituting -- in part or in whole -- any of the components of the
Original Version, by changing formats or by porting the Font Software to a
new environment.

"Author" refers to any designer, engineer, programmer, technical
writer or other person who contributed to the Font Software.

PERMISSION AND CONDITIONS
Permission is hereby granted, free of charge, to any person obtaining
a copy of the Font Software, to use, study, copy, merge, embed, modify,
redistribute, and sell modified and unmodified copies of the Font
Software, subject to the following conditions:

1) Neither the Font Software nor any of its individual components,
in Original or Modified Versions, may be sold by itself.

2) Original or Modified Versions of the Font Software may be bundled,
redistributed and/or sold with any software, provided that each copy
contains the above copyright notice and this license. These can be
included either as stand-alone text files, human-readable headers or
in the appropriate machine-readable metadata fields within text or
binary files as long as those fields can be easily viewed by the user.

3) No Modified Version of the Font Software may use the Reserved Font
Name(s) unless explicit written permission is granted by the corresponding
Copyright Holder. This restriction only applies to the primary font name as
presented to the users.

4) The name(s) of the Copyright Holder(s) or the Author(s) of the Font
Software shall not be used to promote, endorse or advertise any
Modified Version, except to acknowledge the contribution(s) of the
Copyright Holder(s) and the Author(s) or with their explicit written
permission.

5) The Font Software, modified or unmodified, in part or in whole,
must be distributed entirely under this license, and must not be
distributed under any other license. The requirement for fonts to
remain under this license does not apply to any document created
using the Font Software.

TERMINATION
This license becomes null and void if any of the above conditions are
not met.

DISCLAIMER
THE FONT SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO ANY WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT
OF COPYRIGHT, PATENT, TRADEMARK, OR OTHER RIGHT. IN NO EVENT SHALL THE
COPYRIGHT HOLDER BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
INCLUDING ANY GENERAL, SPECIAL, INDIRECT, INCIDENTAL, OR CONSEQUENTIAL
DAMAGES, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING
FROM, OUT OF THE USE OR INABILITY TO USE THE FONT SOFTWARE OR FROM
OTHER DEALINGS IN THE FONT SOFTWARE.
