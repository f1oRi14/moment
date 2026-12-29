# Contributing

Thanks for helping. You can write in English or Spanish.

**Problems and ideas** go in [Issues](https://github.com/f1oRi14/moment/issues/new/choose).
Reports from AMD and Intel graphics are especially useful: the author cannot try them.

**Code.** For anything bigger than a small fix, open an issue first, so that you do not
work on something that will not fit. moment should stay light, fast and simple, with few
options. One rule has no exceptions: the original videos are never changed or deleted.

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how the code is organized and what
is easy to break. The tests need FFmpeg, which `.\scripts\get-ffmpeg.ps1` downloads. Before a
pull request, run:

```powershell
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

If you changed the export or the preview, also run the tests that need a real clip of 30
seconds or more, which is only read, and say which graphics card and version of Windows
you used:

```powershell
$env:MOMENT_TEST_CLIP = "C:\path\to\clip.mp4"
cargo test a_real_clip -- --ignored --nocapture --test-threads 1
```
