#!/usr/bin/env python3
"""`glibc-for-android.py <library>...`: patches ARM64 libraries of the GNU C library in place.

Android's filter for apps ends a program at `set_robust_list`, `rseq`, `clone3` and `faccessat2`, which the library calls
as it starts, before any handler. Each has a way round for kernels without it: the call becomes that kernel's answer."""

import struct
import sys

ENOSYS = 0x928004A0  # mov x0, #-38
ZERO = 0xD2800000  # mov x0, #0
SVC = 0xD4000001
ANSWERS = {99: ZERO, 293: ENOSYS, 435: ENOSYS, 439: ENOSYS}

for path in sys.argv[1:]:
    data = bytearray(open(path, "rb").read())
    words = list(struct.unpack_from(f"<{len(data) // 4}I", data))
    done = {number: 0 for number in ANSWERS}
    for number, answer in ANSWERS.items():
        # mov x8, #number, or mov w8, #number
        loads = {0xD2800008 | number << 5, 0x52800008 | number << 5}
        for i, word in enumerate(words):
            if word not in loads:
                continue
            for j in range(i + 1, min(i + 24, len(words))):
                if words[j] == SVC:
                    struct.pack_into("<I", data, 4 * j, answer)
                    done[number] += 1
                    break
                if words[j] & 0xFFE0001F in (0xD2800008, 0x52800008):
                    break
    open(path, "wb").write(data)
    print(path, done)
