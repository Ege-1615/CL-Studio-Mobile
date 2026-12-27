Name "Synth"
OutFile "nsis.exe"
InstallDir "$PROGRAMFILES\Synth"
SetCompressor /SOLID lzma
Section
SetOutPath "$INSTDIR"
File Synth64.dll
SetOutPath "$COMMONFILES64\VST3"
File Synth.vst3
SetOutPath "$INSTDIR\Presets"
File Presets\Kick.wav
SectionEnd
