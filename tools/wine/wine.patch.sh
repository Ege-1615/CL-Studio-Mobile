#!/bin/sh
# In Wine's source folder.
set -e
for file in server/request.c dlls/ntdll/unix/server.c; do
  sed -i "s|^#ifdef __ANDROID__  /\* there's no /tmp dir on Android \*/|#if 1  /* WL Studio: there's no /tmp dir on Android */|" "$file"
  grep -q 'WL Studio: there' "$file"
done
# Android lets an app into /storage/emulated/0 and not list the folders above it: a name that is not found there is not there,
# where Wine says that access is denied, which ends a plugin that only looks for its files.
file=dlls/ntdll/unix/file.c
sed -i 's|^    if (!(dir = opendir( unix_name ))) return errno_to_status( errno );|    if (!(dir = opendir( unix_name )))\n    {\n        if (errno == EACCES) goto not_found;  /* WL Studio */\n        return errno_to_status( errno );\n    }|' $file
[ "$(grep -c 'goto not_found;  /\* WL Studio \*/' $file)" = 1 ]
