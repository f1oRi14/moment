# How moment works

```text
clips ─► pieces ─┬─► preview: Media Foundation ─► window
                 │            WASAPI (sound and clock)
                 └─► export:  FFmpeg ─► MP4
```

An edit is a list of pieces of videos, in order. Nothing is written until the export, which
encodes again: that is what makes the cuts exact.

## Where things are

| | |
|---|---|
| `src/main.rs` | Startup and files dropped from the Explorer |
| `src/app.rs` | Connects the window with everything else, on the window's thread |
| `src/project.rs` | Pieces, cuts, joins and undo, without files or Windows |
| `src/player.rs` | Preview: still images, playback, sound and clock |
| `src/reader.rs` | Reads images and sound with Media Foundation |
| `src/export.rs` | Chooses size and bitrate, and exports |
| `src/ffmpeg.rs` | Runs FFmpeg and ffprobe |
| `src/setup.rs` | Downloads FFmpeg the first time, if it is missing |
| `src/update.rs` | Looks for a new version and installs it |
| `src/report.rs` | The report of a problem, without private data |
| `src/settings.rs` | `%APPDATA%\moment\settings.json` |
| `src/script.rs` | Only in debug: drives the window from a file, to check it |
| `ui/` | The window, in Slint |

The code and its comments are in English and so are the texts of the window.

## Exporting

Each graphics card encoder is tried for real with a short video, in the order NVIDIA, AMD
and Intel. The processor (x264) is the last choice, also when one of them fails halfway.

- **Discord** has 20 MB. If a fixed quality should fit, it uses that and the video weighs what
  it needs. Otherwise it goes for the bitrate that fits, and `LADDER` chooses the size of
  the picture. The numbers come from comparing game clips with VMAF.
- **Original** keeps the size of the picture, with a high bitrate.

The video is written to a `.moment-*.tmp` file, checked, and only then given its name. An
existing file is never replaced.

## Things that are easy to break

- **Cuts.** Media Foundation times have to be rounded, not cut short, or an image from before
  the cut gets in.
- **Playback.** The sound is the clock. The next video opens before the current one ends, so
  the join is not noticed. Waiting with `recv_timeout` can wake up 15 ms late and lose images.
- **FFmpeg.** Its two outputs are read in separate threads: a full pipe would stop it. It
  belongs to a job object, so Windows closes it if moment closes.
- **Text.** Everything uses `Label`. A Slint `Text` that centers itself draws some letters one
  pixel higher.
- **Dragging.** `moved` also arrives with the other mouse buttons, so it looks at `pressed`
  first.
- **Shadows** are cut by the `clip` of what contains them.
- **Dashed border.** Slint has none. The one in `ui/start.slint` is a path for one exact size.

## Updates

When it starts, moment reads `update.json` from the latest release: version, size and SHA-256
of `moment.exe`, signed with ECDSA P-256. `src/update.rs` has the public key. The private one
is not in this repository. The new program is checked in memory, takes the name of the old
one, and is opened. If it does not open, the old one goes back to its place.

A copy of moment that publishes its own versions needs its own key (`scripts/new-key.ps1`) and
its own address, both in `src/update.rs`.

## FFmpeg

moment looks for the `ffmpeg` folder next to `moment.exe`, and then in
`%LOCALAPPDATA%\moment-ffmpeg`. If it is in neither, it takes it from the ZIP of release
**v1.0.0**, with its SHA-256 written in `src/setup.rs`. That release cannot be deleted.

## Publishing a version

Change the version in `Cargo.toml` and run:

```powershell
.\scripts\build.ps1
.\scripts\package.ps1
.\scripts\release.ps1
```

The last one signs, and leaves in `dist\publicar-X.Y.Z` the three files of the release:
`moment.exe` and `update.json`, for whoever already has moment, and the ZIP for new users. They
keep their names. Pre-releases are not offered.

## Variables for testing

Only in debug builds:

| | |
|---|---|
| `MOMENT_SCRIPT` | A file with orders for the window; see `src/script.rs` |
| `MOMENT_UPDATE_SOURCE` | Another address for the updates, which can be `http://` |
| `MOMENT_UPDATE_KEY` | Another public key |
