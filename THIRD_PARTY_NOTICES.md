# Third-party notices

## Bundled mpv (Windows release)

The Windows release executable embeds an unmodified `mpv.exe` so users do not
have to install mpv separately. On first launch it is extracted to the user's
cache directory and executed as a separate process.

- Project: https://github.com/mpv-player/mpv
- Windows build: https://github.com/zhongfly/mpv-winbuild
- License: GPLv2 or later (mpv), plus the licenses of its bundled libraries
  (FFmpeg and others). See the upstream `Copyright` file and
  `mpv --version` for the exact build configuration.
- Corresponding source: https://github.com/mpv-player/mpv and
  https://github.com/zhongfly/mpv-winbuild

tuitone itself is MIT-licensed; it talks to mpv over its JSON IPC interface and
does not link against mpv code.
