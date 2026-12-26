// The system's list of users, from a file that is written like /etc/passwd.
#include <pwd.h>
#include <stdio.h>
#include <stdlib.h>

static FILE *file;

void setpwent(void) {
    if (file) {
        fclose(file);
    }
    file = fopen(getenv("DWERG_TEST_PEOPLE"), "r");
}

struct passwd *getpwent(void) {
    return file ? fgetpwent(file) : NULL;
}

void endpwent(void) {
    if (file) {
        fclose(file);
    }
    file = NULL;
}
