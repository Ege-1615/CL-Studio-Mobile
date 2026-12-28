#!/bin/sh
# In Wine's source folder.
set -e
for file in server/request.c dlls/ntdll/unix/server.c; do
  sed -i "s|^#ifdef __ANDROID__  /\* there's no /tmp dir on Android \*/|#if 1  /* WL Studio: there's no /tmp dir on Android */|" "$file"
  grep -q 'WL Studio: there' "$file"
done
