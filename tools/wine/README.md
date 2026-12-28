# Windows plugins on a phone

`wl-bridge.exe` (`crates/bridge`) hosts VST3, VST2 and CLAP plugins. On an ARM phone it runs under
[Wine](https://www.winehq.org) (LGPL-2.1-or-later), which runs under [Box64](https://github.com/ptitSeb/box64) (MIT), which
runs on the GNU C library (LGPL-2.1-or-later). The files here build that runtime from their sources;
`.github/workflows/wine-runtime.yml` runs them and publishes the result, which the app downloads once.

- `wine.patch.sh`: Wine keeps its server's folder in its prefix, as an Android app has no `/tmp`.
- `box64.patch.sh`: Box64 starts its children through the app's launcher, and a system call Android refuses fails as an
  unknown one instead of ending the program.
- `glibc-for-android.py`: the four system calls of the GNU C library that Android's app filter ends a program for, made to
  fail as on an old kernel.
- `launcher.c`: the app's own program, which Android lets it run: it starts Box64 with the libraries of the runtime.
- `jail.py`, `jail.c`: Android's app filter, to try the runtime under on any ARM Linux.
