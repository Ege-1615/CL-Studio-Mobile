// The one program of the runtime that Android lets the app run, as it lies among the app's own libraries: it starts Box64
// (in WL_RUNTIME) with the runtime's C library, through that library's loader, which lies beside this. Box64 starts each
// child of a Windows program the same way (WL_LAUNCHER). Bionic or static: it needs nothing of the runtime itself.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    static char self[4096], loader[4200], libraries[4200], box64[4200];
    const char *runtime = getenv("WL_RUNTIME");
    ssize_t length = readlink("/proc/self/exe", self, sizeof self - 1);
    if (!runtime || length <= 0) {
        fprintf(stderr, "launcher: WL_RUNTIME is not set\n");
        return 126;
    }
    setenv("WL_LAUNCHER", self, 1);
    char *slash = strrchr(self, '/');
    snprintf(loader, sizeof loader, "%.*s/libwlloader.so", (int)(slash - self), self);
    snprintf(libraries, sizeof libraries, "%s/lib", runtime);
    snprintf(box64, sizeof box64, "%s/box64", runtime);
    char **args = calloc(argc + 4, sizeof *args);
    int n = 0;
    args[n++] = loader;
    args[n++] = "--library-path";
    args[n++] = libraries;
    args[n++] = box64;
    for (int i = 1; i < argc; i++) args[n++] = argv[i];
    execv(loader, args);
    perror(loader);
    return 127;
}
