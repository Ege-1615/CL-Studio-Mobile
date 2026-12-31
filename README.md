<p align="center"><img src="https://raw.githubusercontent.com/MysticMoonless/WL-Studio-Mobile/android-build/assets/branding/honeydew.svg" width="160" alt="WL Studio logo"></p>
<h1 align="center">WL Studio (WaterLemon Studio)</h1>
<p align="center">An FL Studio Mobile-like music studio for Android and Windows, made from Honeydew's source code.</p>

<p align="center"><img src="https://raw.githubusercontent.com/MysticMoonless/WL-Studio-Mobile/android-build/assets/screenshots/wl-studio-plugins.webp" width="100%" alt="Nine of the WL Studio Plugins"><br><b>WL Studio Plugins</b></p>

<p align="center"><img src="https://raw.githubusercontent.com/MysticMoonless/WL-Studio-Mobile/android-build/assets/screenshots/wl-studio-pc.webp" width="100%" alt="The PC interface"><br><b>The PC interface</b> (the Mobile one is a setting away)</p>

## Download

**[Latest version](https://github.com/MysticMoonless/WL-Studio-Mobile/releases/latest)**, Android and Windows together:

| | File | |
|---|---|---|
| **Android** 8 or later (64-bit or 32-bit ARM) | `WL-Studio-<version>-Android.apk` | Open it on the phone and allow the installation |
| **Windows** 10 / 11 (64-bit) | `WL-Studio-Setup-<version>.exe` | Installs it and opens `.flp`, `.flm` and `.mid` files with it |
| **Windows**, no installation | `WL-Studio-<version>-Windows.zip` | Extract it and run `WL Studio.exe` |

The installer isn't signed, so Windows SmartScreen may ask first. WL Studio offers to download its sound library (about
740 MB) once. Later versions show up under Main menu > UPDATES. Windows VST3, VST2 and CLAP plugins work in the
Windows version and, as an experiment, on 64-bit Android phones.

## What it does

- Two interfaces, Mobile and PC (SETTINGS > `Interface:`)
- Opens `.flp`, `.flm` and `.mid` projects and saves `.flp` with slide notes
- FLP files keep FL Studio's own SoundFont Player, Slicex, Fruity Slicer, DirectWave, FPC and Sytrus channels, and the
  settings of most of its mixer effects; Gross Beat opens as `WL Beat Bender` with the project's own patterns, and the
  synthesizers whose settings can't be read get one of WL Studio's
- FLP mixer inserts keep their routing, and instrument plugins you don't have become DW Sampler channels
- 49 WL Studio Plugins (synths, samplers, effects, with an OTT-like compressor) and six effects of its own
- Master pitch with automation, and reversed samples, also from an FLP
- Plugin presets listed under `VSTS/<plugin>/Presets`: the ones a plugin tells, `.vstpreset` files, and FabFilter, Valhalla,
  Vital and Surge XT's own
- DWP creator: a `.dwp` instrument of your own samples
- WL Library Player: opens Kontakt instruments (`.nki` with `.wav`, `.aif` or `.ncw` samples) without Kontakt, on the phone and
  the PC. Encrypted libraries and the libraries' own scripts and windows aren't supported
- VST2, VST3 and CLAP plugins on Windows, with slide notes, and on 64-bit Android phones (experimental: SETTINGS >
  Plugins > `Download`, without the plugins' own windows); `.sf2` and `.dwp` instruments from
  your own library and SoundFont folders
- Time stretch and pitch for samples, and a smooth-sound mode for heavy projects
- Download Plugin: unpacks a plugin's setup file; phones without plugin support take the sounds and presets out of it
- Automation clips, tempo changes, a slicer with slide notes
- English, Turkish, Spanish, Vietnamese, Japanese and Russian (not every screen is translated yet)

## Source code

It's in the [`android-build`](https://github.com/MysticMoonless/WL-Studio-Mobile/tree/android-build) branch, which also builds
every release.

## Credits and licence

GPL-3.0-or-later. WL Studio is a modified version of [Honeydew](https://github.com/daijro/honeydew) by The Honeydew
contributors, and the WL Studio Plugins are modified versions of
[Lemon Studio](https://github.com/ItsAlphaNeon/Lemon-Studio)'s by ItsAlphaNeon. The DirectWave and Kontakt formats are read as
[ConvertWithMoss](https://github.com/git-moss/ConvertWithMoss) (LGPL-3.0) by Jürgen Moßgraber does. It isn't connected to Image-Line, the
maker of FL Studio.
