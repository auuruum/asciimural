# Fonts

Bundled so the app never depends on system fonts (`docs/design.md`). Both are
under the SIL Open Font License 1.1; the license texts are next to the fonts.

| Files | Font | Source | License |
|---|---|---|---|
| `Inter-{Regular,Medium,SemiBold,Bold,ExtraBold}.ttf` | Inter 4.1 | [rsms/inter v4.1](https://github.com/rsms/inter/releases/tag/v4.1), `extras/ttf/` | `Inter-OFL.txt` |
| `JetBrainsMonoNL-{Regular,SemiBold}.ttf` | JetBrains Mono 2.304 | [JetBrains/JetBrainsMono v2.304](https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304), `fonts/ttf/` | `JetBrainsMono-OFL.txt` |

We ship the **NL** ("no ligatures") cut of JetBrains Mono: same design, but
character pairs like `->` or `==` are never merged into one glyph, which
would break ASCII art.
