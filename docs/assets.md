# Assets

## Logo and app icon

- **`app/assets/parley-logo.svg`** is the master artwork: two overlapping speech bubbles, hand-drawn vector on a transparent 1024 canvas. The front one (indigo, #6158F0 → #2723A0 diagonal) has its tail bottom-left and holds a white geometric "P" (76-unit strokes, concentric bowl). The back one (lavender, #A39BFC → #6E65EE) has its tail bottom-right. The welcome / sign-in screen shows it (`include_bytes!` in `app/src/shell.rs`).
- **`app/assets/parley-icon.svg`** is the macOS app icon: the logo on Apple's icon grid (an 824 px squircle tile on a 1024 canvas, white → #EDECF7, soft drop shadow). The logo paths are copied inline, so edit both files together. A lavender tile was tried too; white reads better against the back bubble in light and dark Docks.
- **`app/assets/Parley.icns`** is generated from `parley-icon.svg` and committed, so bundling needs no extra tools. Regenerate after editing the artwork with `scripts/make-icons.sh` (needs `rsvg-convert` from `brew install librsvg`, and `iconutil`). It renders 16–512 px at @1x and @2x into a fresh temporary `.iconset`.
- `scripts/bundle-macos.sh` copies the .icns into `Contents/Resources` and sets `CFBundleIconFile`. A bare `target/*/parley` run (not in a bundle) sets the same icon at startup (`platform::set_app_icon`), which the Dock and the About alert use.

## Menu bar (tray) icon

- **File:** `app/assets/tray-icon.svg`, the only place the icon comes from. It is compiled into the binary (`include_str!` in `app/src/tray.rs`), so rebuild after replacing it.
- **Format:** SVG (macOS 14+ loads it natively), drawn on an **18 × 18 pt** canvas (`viewBox="0 0 18 18"`); it is shown at 18 × 18 pt.
- **It must work as a template image:** monochrome, black (any opaque colour) on transparent. Only the alpha channel is used: macOS tints it for light and dark menu bars and the selected state. Colours and greys are lost.
- **Unread dot:** while there are unread chats, the app draws a dot at the top-right corner (centre 15,3, radius 3) and cuts a ring around it out of the artwork. A new icon should leave that corner light, or look fine with it cut.
- The current icon is the logo simplified: the front bubble solid with the "P" cut out (even-odd fill), and the back bubble solid but only partly visible, separated from the front by a 1.1 pt gap (a mask). The dot ring cuts the back bubble's top, which still reads. Don't use Microsoft's Teams logo or anything resembling it.
- Keep strokes and holes at least about 1.2 pt (2.4 px at @2x), or they blur away.

To check a new icon without finding it in a crowded menu bar: `PARLEY_DEBUG_TRAY="15:shot:/tmp/tray.png" ./target/debug/parley` saves the menu bar button as a PNG after 15 s.
