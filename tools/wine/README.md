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

`runtime.tag`, `runtime.sha256`, `runtime.mb` and `loader.sha256` name the published runtime the app takes and check it. A new
one: raise the tag here and `libwlloader.so` with it, push to the branch `wine-runtime`, then put the new sums here.

Tried on Android 13 in a container on an ARM server, with Surge XT (VST3, CLAP) and Dragonfly Reverb (VST2), under the app
filters of Android 11, 13 and 16. SELinux was off there: phones enforce it, and may refuse something this trial did not see.
