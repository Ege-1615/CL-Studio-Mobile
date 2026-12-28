#!/usr/bin/env python3
"""`jail.py <folder with bionic's libc lists> > jail.h`: the system calls Android lets an ARM64 app make."""

import re
import sys
from pathlib import Path

folder = Path(sys.argv[1])


def calls(*names):
    found = set()
    for name in names:
        path = folder / name
        if not path.exists():
            continue
        for line in path.read_text().splitlines():
            line = line.split("#")[0].strip()
            match = re.match(r"(?:\S+\s+)*?(?:\*?)([\w:|,]+)\(.*\)\s*(\S*)$", line)
            if not match:
                continue
            arches = match.group(2).split(",")
            if not {"all", "lp64", "arm64"} & set(arches):
                continue
            name = match.group(1)
            # `__name:syscall|alias`: the kernel's name is after the colon.
            found.add(re.split(r"[|,]", name.split(":")[-1])[0].lstrip("*"))
    return found


allowed = calls("SYSCALLS.TXT")
allowed -= calls("SECCOMP_BLOCKLIST_COMMON.TXT", "SECCOMP_BLOCKLIST_APP.TXT", "SECCOMP_BLACKLIST_COMMON.TXT", "SECCOMP_BLACKLIST_APP.TXT")
allowed |= calls("SECCOMP_ALLOWLIST_COMMON.TXT", "SECCOMP_ALLOWLIST_APP.TXT", "SECCOMP_WHITELIST_COMMON.TXT", "SECCOMP_WHITELIST_APP.TXT")
for name in sorted(allowed):
    print(f"#ifdef __NR_{name}\nALLOW(__NR_{name})\n#endif")
