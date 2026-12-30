/* Launcher for the jlinked runtime included in the public Linux release.
 * JLI_Launch ABI: OpenJDK jdk-25-ga, src/java.base/share/native/libjli/java.h.
 * No application code is modified. */
extern int JLI_Launch(int, char **, int, const char **, int, const char **,
    const char *, const char *, const char *, const char *,
    unsigned char, unsigned char, unsigned char, int);
int main(int argc, char **argv) {
    return JLI_Launch(argc, argv, 0, 0, 0, 0, "25", "25",
                      "java", "java", 0, 1, 0, 0);
}
