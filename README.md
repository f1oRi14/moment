<div align="center">

<img src="assets/moment_logo.png" width="96" alt="">

# moment.

Cut, split and join game clips on Windows, and make them light enough for Discord.

[![Release](https://img.shields.io/github/v/release/f1oRi14/moment?color=5fbf7f)](https://github.com/f1oRi14/moment/releases/latest)
[![Build](https://github.com/f1oRi14/moment/actions/workflows/windows.yml/badge.svg?branch=main)](https://github.com/f1oRi14/moment/actions/workflows/windows.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue)](LICENSE)

**[Download for Windows](https://github.com/f1oRi14/moment/releases/latest)** · [Leer en español](README.es.md)

[![Buy me a coffee on cafecito.app](https://cdn.cafecito.app/imgs/buttons/button_5.svg)](https://cafecito.app/f1ori14)

![The moment window](docs/screenshot.png)

</div>

- Free and open source. No account, ads or telemetry.
- One portable `.exe`, with nothing to install. It updates itself when you say so.
- Exact cuts, on any image and not only on some of them.
- Several clips can become one video.
- Two ways to export, each with its size: **Discord**, always under 20 MB, and
  **Original**, with the best quality.
- It exports with NVIDIA, AMD or Intel graphics, or with the processor.
- Your original videos are never changed or deleted.

It needs Windows 10 or 11, 64-bit. Windows N also needs the Media Feature Pack.
So far it has been tried on a few PCs, and nobody has
confirmed AMD or Intel graphics yet.

moment is the sibling of [clipzy](https://github.com/f1oRi14/clipzy), which records the
clips. It opens videos from anywhere: MP4, MKV, MOV, AVI, WebM and others.

## Use

1. Download `moment.exe` from [Releases](https://github.com/f1oRi14/moment/releases/latest) and
   open it. Windows may warn that it does not know the program, because it is not signed.
   The first time, moment downloads FFmpeg (85 MB), which it needs to read and export
   videos. The ZIP has it inside, for a PC without internet: extract all of it.
2. Drop your clips on the window.
3. Go to a moment and press `I` where the video should start and `O` where it should end.
4. Press `Ctrl+E` to export. The new video goes to the folder of the clip, or to the one
   you choose.

| | |
|---|---|
| `Space` | Play and pause |
| `←` `→` | One image back or forward; with `Shift`, one second |
| `I` `O` | Start here, end here |
| `Ctrl+B` | Split in two |
| `Delete` | Take out the chosen piece, or bring it back |
| `Ctrl+Z` `Ctrl+Shift+Z` | Undo, redo |
| `F` | Larger or smaller video |
| `Ctrl+E` | Export |

To join clips, drag one from the list to the timeline, or press its `+`. The three dots
of a piece move it to another place.

With **Discord**, short clips take only what they need to look almost like the original.
When that does not fit in 20 MB, moment lowers the quality, and in long videos also the
size of the picture; it says so before exporting.

The volume next to the time is only for listening while you edit: the exported video keeps
its own. The menu in the top-left corner changes the color of the window.

When there is a new version, the start screen says so in green, and a green arrow shows in
the top-right corner while you edit. Click it to install it.
To know this, moment asks GitHub for the latest version when it starts. It sends nothing
about you or your clips, and installs nothing until you accept.

## Problems

Open the menu in the top-left corner and choose `REPORT A PROBLEM`. GitHub opens
with your version of moment and Windows, your graphics card and the last errors already
written; you tell what happened. Without a GitHub account, `COPY` lets you send it some
other way. moment sends nothing by itself.

If moment does not open, [open an issue](https://github.com/f1oRi14/moment/issues/new/choose).

## Build

With [Rust](https://rustup.rs) and the Visual Studio C++ build tools:

```powershell
.\scripts\get-ffmpeg.ps1
cargo test
.\scripts\build.ps1
.\scripts\package.ps1
```

The first one downloads FFmpeg, which is not in the repository, and the last one makes
the ZIP. Some tests need a real clip or the internet and only run with `-- --ignored`.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the code is organized, and
[CONTRIBUTING.md](CONTRIBUTING.md) how to help.

## Support

moment is free and will stay free. If you like it, you can
[buy me a coffee on Cafecito](https://cafecito.app/f1ori14), a site from
Argentina that charges in Argentine pesos.

## License

[MIT](LICENSE). The libraries, the fonts and FFmpeg have their own licenses, listed in
[THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt). FFmpeg (GPL) is a separate program that
moment runs. The window uses [Slint](https://slint.dev) under its royalty-free license,
which asks to keep the Slint logo in the About card.
