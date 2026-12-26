// A clock that stands still, for the lock in a film that takes minutes to draw. It is ten past ten on 25 December 2037, a
// Friday as in 2026: a timer for the next minute would run out at once, again and again, if that had already been.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <time.h>

int clock_gettime(clockid_t clock, struct timespec *time) {
    static int (*real)(clockid_t, struct timespec *);
    if (clock == CLOCK_REALTIME) {
        *time = (struct timespec){.tv_sec = 2145348600};
        return 0;
    }
    if (!real) {
        real = (int (*)(clockid_t, struct timespec *))dlsym(RTLD_NEXT, "clock_gettime");
    }
    return real(clock, time);
}
