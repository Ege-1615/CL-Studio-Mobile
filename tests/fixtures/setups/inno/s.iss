[Setup]
AppName=Synth
AppVersion=1.0
DefaultDirName={pf}\Synth
OutputDir=.
OutputBaseFilename=inno
Compression=lzma2
Uninstallable=no
SetupIconFile=
[Files]
Source: "Synth32.dll"; DestDir: "{app}"; DestName: "Synth.dll"; Check: not IsWin64
Source: "Synth64.dll"; DestDir: "{app}"; DestName: "Synth.dll"; Check: IsWin64
Source: "Synth.vst3"; DestDir: "{commoncf64}\VST3"
Source: "Presets\Kick.wav"; DestDir: "{app}\Presets"
