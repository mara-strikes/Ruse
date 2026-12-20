# Ruse artwork

The mark is a folded lowercase r: a continuous ribbon with diagonal returns.
The colour lockup uses warm ivory and dusty orchid; the Windows icon uses a
neutral version so the profile's tray badge remains the only status colour.

| Colour | Hex | Role |
| --- | --- | --- |
| OLED | `#000000` | Main canvas |
| Ivory | `#f4eee9` | Mark and readable text |
| Orchid | `#c6a4ca` | Ribbon facet, focus, default profile accent |
| Ink | `#171419` | Raised controls and icon tile |

- `ruse.svg`: colour mark on its dark tile.
- `ruse-small.svg` / `ruse-tiny.svg`: neutral and monochrome size variants.
- `ruse-lockup.svg` / `social-preview.svg`: editable vector artwork for their
  matching PNG exports. The wordmark and social copy are outlines.
- `../src-tauri/icon-source.svg`: neutral Windows app-icon artwork. Its PNG
  and the checked-in icon set are exports, including 16 and 32 pixel ICO
  frames. The runtime uses this neutral app icon plus its existing profile
  badge; the tray PNGs are standalone artwork.
- `../src-tauri/src/palette.rs`: shell palette reference. Keep the owned HTML
  surfaces in step with it; never recolour the hosted page beyond the existing
  opt-in OLED switch.

The SVGs are the masters, and the exported PNG and ICO files are checked in.
No asset generation is required at build time.
