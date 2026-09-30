# Third-party notices

Seiton is licensed GPL-3.0-or-later (see `LICENSE`). It incorporates or is derived from the
following works, each used under its own licence.

## Ported logic and features (GPL-3.0)

- **Seanime** (<https://github.com/5rahim/seanime>) and **habari**
  (<https://github.com/5rahim/habari>), GPL-3.0: the filename parser, title normalisation, matching
  and hydration logic in `seiton-parse` and `seiton-matching` are ported from these projects,
  including their test tables.
- **Taiga** (<https://github.com/erengy/taiga>), GPL-3.0: Seiton's feature set, update-queue
  semantics and list/recognition behaviour follow Taiga. No Taiga code or assets are bundled.

GPL-3.0 text: <https://www.gnu.org/licenses/gpl-3.0.txt>

## Zeron design system (MIT)

Design tokens, layout constants, motion presets and component recipes in `crates/ui` are
re-implemented from **Zeron** (<https://github.com/zeronsh/zeron>), and the Geist fonts and some
icons were copied from its repository.

```
MIT License

Copyright (c) 2026 Wing

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## GPUI and gpui-component (Apache-2.0)

- **gpui**, **gpui_platform**, **gpui_tokio** from the `zeronsh/zui` fork
  (<https://github.com/zeronsh/zui>), derived from Zed's GPUI, Copyright Zed Industries, Inc.
- **gpui-base** from `zeronsh/gpui-component`
  (<https://github.com/zeronsh/gpui-component>), a fork of longbridge's gpui-component.

Licensed under the Apache License, Version 2.0: <https://www.apache.org/licenses/LICENSE-2.0>.
The GPUI crates are unmodified dependencies; Seiton uses only the Apache-2.0 crates of the fork.

## Geist and Geist Mono fonts (SIL OFL 1.1)

Copyright 2024 The Geist Project Authors (<https://github.com/vercel/geist-font>), embedded from
`crates/ui/assets/fonts/`. Licensed under the SIL Open Font License, Version 1.1; the full text is
in `crates/ui/assets/fonts/Geist-OFL.txt` and at <https://openfontlicense.org>.

## Solar Icons (CC BY 4.0)

Most icons in `crates/ui/assets/icons/` are from **Solar Icons** (Linear weight) by **480 Design /
R4IN80W** (<https://www.figma.com/community/file/1166831539721848736>), licensed under Creative
Commons Attribution 4.0 International: <https://creativecommons.org/licenses/by/4.0/>. They were
copied via Zeron's `crates/ui/assets/icons`; a few glyphs (`plus`, `minus`, `spinner`) are
hand-drawn in the same style and released under Seiton's licence.
