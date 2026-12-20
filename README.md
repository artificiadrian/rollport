<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/mark-dark.svg">
    <img src="docs/mark.svg" width="128" alt="">
  </picture>
</p>

<h1 align="center">Rollport — Free, Open-Source iPhone Photo Importer</h1>

<p align="center">
  Transfer original photos, videos and Live Photos from your iPhone over USB without iCloud. Rollport runs on Windows, macOS and Linux.<br>
  Nothing on the phone is deleted.
</p>

<p align="center">
  <a href="https://artificiadrian.github.io/rollport/">Website</a>
  &nbsp;&nbsp;
  <a href="https://artificiadrian.github.io/rollport/download">Download</a>
  &nbsp;&nbsp;
  <a href="https://artificiadrian.github.io/rollport/help">Help</a>
  &nbsp;&nbsp;
  <a href="https://artificiadrian.github.io/rollport/privacy">Privacy</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/rollport-dark.webp">
    <img src="docs/rollport.webp" width="544" alt="The Rollport window: 312 new photos and videos, an import that deals them onto a fan of prints, and the report when it is done">
  </picture>
</p>

## Features

- Rollport copies only the photos and videos it has not copied before, even
  after you delete or move files in the folder.
- Rollport copies the original files, such as HEIC, ProRAW, Live Photos,
  videos, GIFs and camera RAW, and never converts them.
- You choose how files are named: with the date in the name, in year and month
  folders, or with a pattern of your own.
- You can import a range of dates, and choose which kinds to import: photos,
  Live Photos and their videos, videos, screenshots, and screen recordings.
- Mark favorites in Photos on your iPhone, then choose **Only favorites** in
  Rollport to import just those photos and videos. Rollport 0.4.0 and earlier
  don’t have this option.
- Photos in the Hidden album stay on the iPhone unless you choose to import
  them.
- A photo you edited on the iPhone comes with its edit, saved beside the
  original.
- You can stop an import at any time and continue it later. Unplugging the
  iPhone during an import loses nothing.
- Rollport remembers each iPhone's folder. To switch folders, drop a folder on
  the window.
- On the keyboard, <kbd>⌘</kbd>/<kbd>Ctrl</kbd>+<kbd>Enter</kbd> imports,
  <kbd>⌘</kbd>/<kbd>Ctrl</kbd>+<kbd>.</kbd> stops,
  <kbd>⌘</kbd>/<kbd>Ctrl</kbd>+<kbd>+</kbd>/<kbd>−</kbd>/<kbd>0</kbd> zooms,
  and <kbd>⌘</kbd><kbd>?</kbd> or <kbd>F1</kbd> opens the help.
- Rollport runs on Windows, macOS and Linux.
- Rollport is free and open source, needs no account, and works offline.
- When Rollport opens and the computer is online, Rollport asks GitHub whether
  a newer version is out. Rollport installs a newer version only when you click
  **Update**. To stop the check, untick **Check for updates automatically** in
  the cog menu.

See the [help](https://artificiadrian.github.io/rollport/help) for everything
Rollport does.

## Download

Get the newest version from the
[download page](https://artificiadrian.github.io/rollport/download), or pick a
file here:

| Windows                  | macOS      | Linux                |
| ------------------------ | ---------- | -------------------- |
| [Installer][setup.exe]   | [DMG][dmg] | [AppImage][appimage] |
| [Portable][portable.exe] |            | [DEB][deb]           |
|                          |            | [RPM][rpm]           |

[setup.exe]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport-setup.exe
[portable.exe]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport.exe
[dmg]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport.dmg
[appimage]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport.AppImage
[deb]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport.deb
[rpm]: https://github.com/artificiadrian/rollport/releases/latest/download/Rollport.rpm

Older versions are on the
[releases page](https://github.com/artificiadrian/rollport/releases).

- macOS: one DMG for Apple silicon and Intel. The app isn't notarized, so
  macOS blocks it the first time. Allow it in
  System Settings → Privacy & Security.
- Windows: requires [Apple Devices](https://apps.microsoft.com/detail/9np83lwlpz9k)
  (Microsoft Store) or iTunes. The app isn't signed, so SmartScreen warns
  you; click More info, then Run anyway.
- Linux: requires `usbmuxd` (`apt install usbmuxd` / `dnf install usbmuxd`).
  Make the AppImage runnable first: `chmod +x Rollport.AppImage`.

The iPhone has to be unlocked. The first time you connect it, tap Trust on the
phone. Trust only your own computer, or one you know. [Get started](https://artificiadrian.github.io/rollport/help/getting-started)
has every step for each system.

Rollport imports what is on the iPhone. With Optimize iPhone Storage on, many
originals are only in iCloud;
[download them to the iPhone first](https://artificiadrian.github.io/rollport/help/troubleshooting#icloud).

## Environment variables

Rollport reads these, and sets only the first. A value you set yourself always
wins.

| Variable                                                            | What Rollport does with it                                                                                                                                                                        |
| ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `__NV_DISABLE_EXPLICIT_SYNC`                                        | Linux: set to `1` when the NVIDIA driver is loaded and you have not set it. This stops WebKitGTK's Wayland crash ("Error 71") and keeps the GPU drawing. Set `0` to turn it off.                  |
| `WEBKIT_DISABLE_DMABUF_RENDERER`, `WEBKIT_DISABLE_COMPOSITING_MODE` | Linux: never set by Rollport. If you set one (to anything but `0`), WebKitGTK draws without the GPU, and Rollport changes screens without animation, because the animation would crash WebKitGTK. |
| `APPIMAGE`                                                          | Linux: set by the AppImage. Rollport then changes screens without animation, because the AppImage's older WebKitGTK crashes on it.                                                                |
| `USBMUXD_SOCKET_ADDRESS`                                            | Where usbmuxd listens: a socket path or `host:port`. The default is `/var/run/usbmuxd`, or `127.0.0.1:27015` on Windows.                                                                          |

## Why I made this

The Windows Photos app kept crashing when I imported from my iPhone, and I
never liked using it anyway. I looked for something else and found nothing
that worked the same on Windows, macOS and Linux. So I wrote
[dcimport](https://github.com/artificiadrian/dcimport), a command-line tool,
and then Rollport: the same idea, as an app anyone can use.

## Building

Requirements: [Rust](https://rustup.rs), [Node.js](https://nodejs.org) ≥ 22.23.4,
[pnpm](https://pnpm.io/installation), and the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/).

```sh
pnpm install
pnpm tauri dev
```

`pnpm tauri build` builds the installer. See
[CONTRIBUTING.md](CONTRIBUTING.md) for the rest.

## Licence

The code and the site are under the MIT licence, so you are welcome to copy,
change and share them.

The name Rollport and its icon belong to this project. If you publish a changed
version, please give it a name and an icon of its own, so people can tell it
apart from this one.

---

iPhone is a trademark of Apple Inc., registered in the U.S. and other
countries and regions. Rollport is not affiliated with or endorsed by Apple.
