# Third-party notices

What VoxType is built on, and under what terms. VoxType's own code is **source-available**, not
OSI-approved open source, under a custom licence that reproduces the Apache License 2.0 verbatim and adds
the NA-STRICT-1.1.471 addendum — `LicenseRef-Apache-2.0NA-Strict-1.1.471`, see [LICENSE](LICENSE). That
licence reaches only the code VoxType itself adds; nothing below changes the terms of anything it links.

| | |
|---|---|
| `server/`, `desktop/`, `frontend/`, the build scripts, `docs/` | `LicenseRef-Apache-2.0NA-Strict-1.1.471` |
| TinyASR — runtime, models, everything upstream | Apache-2.0 |
| Qt 6.8.3 | `LicenseRef-Qt-Commercial OR LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only`; used under LGPL-3.0 |

## TinyASR — the recognition engine

The runtime, the models and the HTTP server are [TinyASR](https://github.com/dkaraush/tinyasr), by
Dmytro Karaush, under **Apache-2.0**. VoxType does not fork or modify the recognizer: it links the
runtime as a crate, drives the same streaming session the official web demo uses, and ships the same
model files.

`runtime/` is a **Git submodule** pinned to upstream, not a copy:

| | |
|---|---|
| Repository | <https://github.com/dkaraush/tinyasr.git> |
| Pinned commit | `c2e03f26442ab2e4b9e14c3919a85eede2f86d84` (`main`, "Update README.md: Zipformer mention") |
| Local changes | none — the checkout is byte-for-byte upstream |
| Licence | Apache-2.0; upstream's own `runtime/LICENSE` travels with it |

A clone therefore needs `--recursive`, or `git submodule update --init` afterwards, or the runtime
directory is empty and the build stops with a message saying exactly that. The portable release does not
depend on Git at all: it carries the compiled binaries, and `package-portable.ps1` reads the submodule
from whatever checkout it is run in.

The model files — `ar.tzf.gz`, `en-ru-uk.tzf.gz`, `tinylid.bin.gz`, `silero_vad.onnx.gz`,
`tinypar.tpar.gz` — are that project's own and are redistributed unchanged under Apache-2.0.

What VoxType adds on top is its own, and carries the custom licence instead:

- `server/` — `tinyasr-server`, the OpenAI-compatible HTTP server.
- `desktop/` — the Rust backend: capture, streaming dictation, text insertion, server supervision.
- `frontend/` — the Qt 6 interface.
- the build and packaging scripts, and `docs/`.

The name TinyASR appears on screen in the navigation rail ("powered by TinyASR") and in the API, which
still answers to the `tinyasr-*` model identifiers. Renaming the desktop application did not rename the
engine, and the credit is meant to stay visible.

The model files sit under that same grant — upstream says so in as many words: *"tinyasr, including the
model files in `models/`, is licensed under the Apache License 2.0"* (`runtime/README.md`, §License). Two
attributions travel with them, and the licence the models carry does not discharge either:

| | |
|---|---|
| Training corpus | **YODAS v3** (ESPnet), a corpus of Creative Commons-licensed YouTube audio under **CC BY 3.0** — <https://huggingface.co/datasets/espnet/yodas3>. Per-source attribution is that dataset's own card. |
| Voice activity detection | **Silero VAD**, **MIT** — <https://github.com/snakers4/silero-vad>. `silero_vad.onnx` is redistributed unchanged inside the model files, not linked separately. |

## Qt 6.8.3 — the interface toolkit

The desktop interface links **Qt 6.8.3** (Qt Base: QtCore, QtGui, QtWidgets, QtNetwork). Qt is available
under a commercial licence or the **GNU Lesser General Public License v3.0 only**
(<https://www.qt.io/licensing/>). VoxType uses it under the LGPL.

The obligations that follows from that, and how they are met:

| Obligation | How |
|---|---|
| Relink with a modified Qt | The Qt libraries are shipped as separate unmodified DLLs (`Qt6Core.dll`, `Qt6Gui.dll`, `Qt6Widgets.dll`, `Qt6Network.dll`) and the application links against them dynamically. Replacing them with a rebuilt Qt relinks the application; no static linking is done. |
| Provide the licence text | This file, plus the licence files that ship inside the release package. |
| Do not restrict reverse engineering for debugging modified Qt | VoxType's own source is published in full, and the custom licence adds no restriction on reverse engineering for debugging a modified Qt — its restrictions concern use of the Work with Anthropic products, not inspection of a binary. The shipped Qt DLLs are unmodified in any case. |
| Identify the Qt version | `Qt 6.8.3` is recorded here and in the release package. |

The complete component list for the Qt build this release was made against is the SPDX bill of materials
Qt ships with it, `sbom/qtbase-6.8.3.spdx`, which is included in the release package. Reading it, the
licences that apply inside Qt are:

| Licence | Where |
|---|---|
| `LicenseRef-Qt-Commercial OR LGPL-3.0-only OR GPL-2.0-only OR GPL-3.0-only` | the Qt Base modules themselves — VoxType relies on the LGPL-3.0-only branch |
| `MIT` | third-party components bundled inside Qt |
| `BSD-2-Clause`, `BSD-3-Clause` | third-party components bundled inside Qt |
| `Zlib` | third-party components bundled inside Qt |
| `IJG AND BSD-3-Clause` | the Independent JPEG Group code |
| `Libpng AND libpng-2.0` | the PNG reference library |
| `FTL OR GPL-2.0-only` | FreeType |
| `Unicode-3.0` | the Unicode data tables |
| `CC0-1.0` | SPDX metadata |

Nothing from Qt is statically linked, and no Qt module outside QtCore, QtGui, QtWidgets and QtNetwork is
shipped: `package-portable.ps1` trims the deployment to what the interface actually loads.

## How the two licences meet

The addendum warns (§10.2) that additional restrictions can conflict with the permissions of the original
licence, "particularly … for copyleft licenses with limitations on additional restrictions". Three things
keep that from reaching anything listed above:

- **The custom licence is scoped to VoxType's own code.** It is adopted only where the rights holder owns
  the rights — `server/`, `desktop/`, `frontend/`, the scripts and the docs. It does not purport to
  re-license TinyASR, Qt or the models, which is what §10.2 asks: use the template only for rights the
  adopting rights holder owns or is authorized to license.
- **Qt keeps LGPL-3.0-only, with its own terms.** The DLLs are shipped unmodified and linked dynamically,
  so the right to relink that LGPL protects is intact, and no term of the custom licence restricts a
  recipient from replacing or inspecting those DLLs — the one place a copyleft licence forbids an added
  restriction. The bundled `sbom/qtbase-6.8.3.spdx` lists every component licence inside Qt.
- **TinyASR keeps Apache-2.0 in its own right.** It is a separate work, pinned as a submodule and linked
  as a crate; the addendum does not attach to it, and upstream's own `runtime/LICENSE` travels with it.

The one restriction the addendum does place on a VoxType recipient is the Anthropic one in Sections 2 and
3. It is a condition on the licensed project as a whole rather than on any dependency, it is stated in
[LICENSE](LICENSE) and summarised in the README, and it is not presented as a technical access control.

## Windows SDK and the C runtime

The application is built with MSVC and links the Visual C++ runtime DLLs `vcruntime140.dll`,
`vcruntime140_1.dll` and `msvcp140.dll`. Those three ship unmodified beside the executable under the
terms of the Visual C++ runtime licence that permits free distribution of these redistributable files,
which is what lets the folder run on a Windows that has never had the redistributable installed.

## Everything else

No other third-party code is distributed. The application has no network dependencies at run time, no
telemetry, and no bundled font: the interface uses fonts already present on Windows.