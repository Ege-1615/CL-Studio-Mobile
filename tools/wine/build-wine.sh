#!/bin/sh
# `build-wine.sh <Wine's sources> <where to>`, on x86-64 Linux with MinGW: Wine for 64-bit Windows programs without a
# screen, sound or fonts of the system, and a prefix made with it, whose system32 is Wine's only copy of its libraries.
set -e
here=$(cd "$(dirname "$0")" && pwd)
source=$1
to=$2
(cd "$source" && sh "$here/wine.patch.sh")
mkdir -p "$source/../wine-build" "$to"
cd "$source/../wine-build"
"$source/configure" --prefix=/ --libdir=/lib --enable-archs=x86_64 --disable-tests --without-alsa --without-capi --without-coreaudio \
  --without-cups --without-dbus --without-ffmpeg --without-fontconfig --without-freetype --without-gettext --without-gnutls \
  --without-gphoto --without-gssapi --without-gstreamer --without-inotify --without-krb5 --without-netapi --without-opencl \
  --without-opengl --without-oss --without-pcap --without-pcsclite --without-pulse --without-sane --without-sdl --without-udev \
  --without-unwind --without-usb --without-v4l2 --without-vulkan --without-wayland --without-x CFLAGS="-O2" CROSSCFLAGS="-O2" >configure.log ||
  { tail -30 configure.log; exit 1; }
make -j"$(nproc)" >make.log 2>&1 || { tail -40 make.log; exit 1; }
make install DESTDIR="$to/wine" >install.log 2>&1 || { tail -20 install.log; exit 1; }
cd "$to"
ls wine wine/bin
[ -e wine/bin/wine ] || cp wine/bin/wine64 wine/bin/wine
find wine -name '*.a' -delete
rm -rf wine/share/man wine/share/applications wine/include
find wine/lib/wine/x86_64-windows -type f -exec x86_64-w64-mingw32-strip --strip-unneeded {} + 2>/dev/null || true
find wine/bin wine/lib/wine/x86_64-unix -type f -exec strip --strip-unneeded {} + 2>/dev/null || true
# The prefix.
export WINEPREFIX="$to/prefix" WINEDEBUG=-all WINEDLLOVERRIDES="mscoree,mshtml="
timeout 600 wine/bin/wine wineboot -i
wine/bin/wineserver -w || true
echo disable >prefix/.update-timestamp
rm -rf prefix/.wineserver prefix/dosdevices prefix/drive_c/users
# Its user is `phone`, as the app says.
sed -i "s/$(id -un)/phone/g" prefix/*.reg
home=prefix/drive_c/users/phone
for folder in Documents Desktop Music Downloads Pictures Videos AppData/Roaming AppData/LocalLow AppData/Local/Temp ../Public/Documents; do
  mkdir -p "$home/$folder"
done
windows=prefix/drive_c/windows
cp -a wine/lib/wine/x86_64-windows/. $windows/system32/
rm -rf wine/lib/wine/x86_64-windows $windows/Installer $windows/Microsoft.NET
du -sh wine prefix
