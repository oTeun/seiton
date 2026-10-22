# Upstream recon notes

Seiton ports behaviour from a few open-source projects. These notes record what that behaviour
is, with the constants, algorithms and source paths the port relies on, so maintainers do not
have to dig through the upstream code again. They describe the upstream projects as they were
read (commit noted at the top of each file), not Seiton itself; for Seiton see
[`ARCHITECTURE.md`](../ARCHITECTURE.md) and [`FEATURES.md`](../FEATURES.md).

| File | Project | Licence | Used for |
|---|---|---|---|
| [`taiga_core.md`](taiga_core.md), [`taiga_gui.md`](taiga_gui.md), [`menu.xml`](menu.xml) | [Taiga](https://github.com/erengy/taiga) | GPL-3.0 | Feature set, list and update-queue semantics, Taiga import |
| [`seanime_matching.md`](seanime_matching.md) | [Seanime](https://github.com/5rahim/seanime), [habari](https://github.com/5rahim/habari) | GPL-3.0 | Filename parser, title matching, hydration |
| [`zeron_design.md`](zeron_design.md) | [Zeron](https://github.com/zeronsh/zeron) | MIT | Design tokens, motion, component recipes |

What was copied or ported, and under which licence, is listed in
[`THIRD_PARTY_NOTICES.md`](../../THIRD_PARTY_NOTICES.md).
