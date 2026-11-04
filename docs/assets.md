# Assets

## Menu bar (tray) icon

- **File:** `app/assets/tray-icon.svg`, the only place the icon comes from. It is compiled into the binary (`include_str!` in `app/src/tray.rs`), so rebuild after replacing it.
- **Format:** SVG (macOS 14+ loads it natively), drawn on an **18 × 18 pt** canvas (`viewBox="0 0 18 18"`); it is shown at 18 × 18 pt.
- **It must work as a template image:** monochrome, black (any opaque colour) on transparent. Only the alpha channel is used: macOS tints it for light and dark menu bars and the selected state. Colours and greys are lost.
- **Unread dot:** while there are unread chats, the app draws a dot at the top-right corner (centre 15,3, radius 3) and cuts a ring around it out of the artwork. A new icon should leave that corner light, or look fine with it cut.
- The current icon is a placeholder (a speech bubble outline). Don't use Microsoft's Teams logo or anything resembling it.

To check a new icon without finding it in a crowded menu bar: `MSTEAMS_DEBUG_TRAY="15:shot:/tmp/tray.png" ./target/debug/msteams` saves the menu bar button as a PNG after 15 s.
