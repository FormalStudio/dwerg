// A PAM module that says and returns what pam_fprintd does, for the word in a file that is named after the lock's process.
#include <security/pam_modules.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>

static void say(pam_handle_t *handle, int style, const char *text) {
    const struct pam_conv *way = NULL;
    const struct pam_message message = {style, text};
    const struct pam_message *messages = &message;
    struct pam_response *answers = NULL;
    if (pam_get_item(handle, PAM_CONV, (const void **)&way) == PAM_SUCCESS && way) {
        way->conv(1, &messages, &answers, way->appdata_ptr);
    }
}

int pam_sm_authenticate(pam_handle_t *handle, int flags, int count, const char **words) {
    (void)flags, (void)count, (void)words;
    char name[64], word[32] = "";
    // It asks for no finger where it takes none.
    snprintf(name, sizeof name, "/tmp/dwerg-finger-%d", getppid());
    FILE *begins = fopen(name, "r");
    if (begins) {
        fscanf(begins, "%31s", word);
        fclose(begins);
    }
    int refuses = !strcmp(word, "after-boot");
    if (!refuses) {
        say(handle, PAM_TEXT_INFO, "Place your finger on the reader");
    }
    snprintf(name, sizeof name, "/tmp/dwerg-readers-%d", getppid());
    FILE *readers = fopen(name, "a");
    if (!readers) {
        return PAM_AUTHINFO_UNAVAIL;
    }
    fprintf(readers, "%d\n", getpid());
    fclose(readers);
    if (refuses) {
        say(handle, PAM_ERROR_MSG, "Your password is required to enable Touch ID.");
        return PAM_AUTHINFO_UNAVAIL;
    }
    snprintf(name, sizeof name, "/tmp/dwerg-finger-%d", getppid());
    for (;; usleep(50000)) {
        FILE *finger = fopen(name, "r");
        if (!finger) {
            continue;
        }
        int found = fscanf(finger, "%31s", word);
        fclose(finger);
        if (found != 1) {
            continue;
        }
        if (!strcmp(word, "right")) {
            return PAM_SUCCESS;
        }
        if (!strcmp(word, "wrong")) {
            return PAM_MAXTRIES;
        }
        if (!strcmp(word, "no-match")) {
            say(handle, PAM_ERROR_MSG, "Failed to match fingerprint");
            say(handle, PAM_TEXT_INFO, "Place your finger on the reader");
            unlink(name);
        }
    }
}

int pam_sm_setcred(pam_handle_t *handle, int flags, int count, const char **words) {
    (void)handle, (void)flags, (void)count, (void)words;
    return PAM_IGNORE;
}
