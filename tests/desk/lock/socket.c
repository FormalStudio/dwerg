// A PAM module that finds nobody to be the user while a program that a module starts would inherit a socket: the one at
// standard input is the lock's, which takes any answer for PAM's.
#include <fcntl.h>
#include <sys/stat.h>

int pam_sm_authenticate(void *handle, int flags, int count, const char **words) {
    (void)handle, (void)flags, (void)count, (void)words;
    struct stat file;
    for (int fd = 0; fd < 1024; fd++) {
        if (fstat(fd, &file) == 0 && S_ISSOCK(file.st_mode) && !(fcntl(fd, F_GETFD) & FD_CLOEXEC)) {
            return 7; // PAM_AUTH_ERR
        }
    }
    return 25; // PAM_IGNORE
}

int pam_sm_setcred(void *handle, int flags, int count, const char **words) {
    (void)handle, (void)flags, (void)count, (void)words;
    return 25;
}
