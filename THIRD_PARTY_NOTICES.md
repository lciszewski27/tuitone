# Third-party notices

## libmpv (linked in-process)

Playback uses libmpv embedded in the tuitone process (Rust bindings:
`libmpv2` / `libmpv2-sys` by kohsine, LGPL-2.1). On Linux/macOS/BSD the
system `libmpv` shared library is linked dynamically. The Windows release
ships an unmodified `libmpv-2.dll` next to `tuitone.exe` (same dynamic
arrangement), from the mpv-winbuild project.

- Project: https://github.com/mpv-player/mpv
- Windows build: https://github.com/zhongfly/mpv-winbuild
- License: GPLv2 or later (mpv), plus the licenses of its bundled libraries
  (FFmpeg and others). See the upstream `Copyright` file for the exact
  build configuration. The GPL terms apply to the libmpv component as
  distributed; libmpv is loaded as a separate shared library and can be
  replaced by the user.
- Corresponding source: https://github.com/mpv-player/mpv and
  https://github.com/zhongfly/mpv-winbuild

tuitone itself is MIT-licensed.
