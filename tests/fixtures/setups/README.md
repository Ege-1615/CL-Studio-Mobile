Small setups for the tests of `src/plugins/unpack.rs`, made of a few bytes that only have plugin names: `nsis.exe` from
`s.nsi` (makensis 3.09), `s.msi` from `s.wxs` (wixl), `s.7z`, `s.cab`, and `nested.zip` with `nsis.exe` in it. `inno/*.iss` are
compiled where Inno Setup runs, in the Windows job of `.github/workflows/android-apk.yml`.
