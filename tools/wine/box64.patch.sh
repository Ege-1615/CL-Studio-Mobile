#!/bin/sh
# In Box64's source folder.
set -e
python3 - <<'P'
path = "src/core.c"
s = open(path).read()
at = "    my_context->box64path = ResolveFile(argv[0], &my_context->box64_path);\n"
assert s.count(at) == 1
s = s.replace(at, at + """    // WL Studio: children start through the app's launcher, the only program Android lets it run.
    if(getenv("WL_LAUNCHER")) {
        box_free(my_context->box64path);
        my_context->box64path = box_strdup(getenv("WL_LAUNCHER"));
    }
""")
open(path, "w").write(s)
path = "src/main.c"
s = open(path).read()
at = "int main(int argc, const char **argv, char **env) {\n"
assert s.count(at) == 1
s = s.replace(at, """#define _GNU_SOURCE
#include <errno.h>
#include <signal.h>
#include <string.h>
#include <sys/syscall.h>
#include <ucontext.h>
#include <unistd.h>

// WL Studio: Android's filter raises SIGSYS for a system call an app may not make. `accept` is made as `accept4`, which it
// may; any other fails as one the kernel does not know.
static void refused(int sig, siginfo_t* info, void* context) {
    (void)sig;
    unsigned long long* regs = (unsigned long long*)((ucontext_t*)context)->uc_mcontext.regs;
    int error = errno;
    if(info->si_syscall==SYS_accept) {
        long made = syscall(SYS_accept4, regs[0], regs[1], regs[2], 0);
        regs[0] = (made<0)?-errno:made;
    } else
        regs[0] = -ENOSYS;
    errno = error;
}

""" + at + """    struct sigaction action;
    memset(&action, 0, sizeof(action));
    action.sa_sigaction = refused;
    action.sa_flags = SA_SIGINFO | SA_NODEFER | SA_ONSTACK;
    sigaction(SIGSYS, &action, NULL);
""")
open(path, "w").write(s)
P
# A program that takes over the signal would undo that.
python3 - <<'P'
import re
path = "src/libtools/signals.c"
s = open(path).read()
names = re.findall(r"\nint EXPORT my_sigaction\([^)]*\)\n\{\n", s)
assert len(names) == 1, names
s = s.replace(names[0], names[0] + "    if(signum==SIGSYS) return 0;    // WL Studio: see main.c\n")
open(path, "w").write(s)
P
