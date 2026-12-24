#include "process.h"
#include "wave.h"

#include <errno.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern const uint32_t sx_test_count;
extern const char *const sx_test_names[];
/* What the directives on each test ask of the runner. */
extern const uint32_t sx_test_flags[];
enum { SX_TEST_SHOULD_FAIL = 1, SX_TEST_IGNORE = 2 };
extern uint32_t sx_runtime_warning_count(void);

static int sx_is_vcd(const char *path) {
    const char *dot = 0;
    for (const char *part = path; *part; ++part)
        if (*part == '.') dot = part;
    if (!dot) return 0;
    return (dot[1] == 'v' || dot[1] == 'V') &&
           (dot[2] == 'c' || dot[2] == 'C') &&
           (dot[3] == 'd' || dot[3] == 'D') && !dot[4];
}

static const char sx_usage[] =
    "[FILTER] [OPTIONS]\n"
    "\n"
    "Runs the tests whose name contains FILTER, or all of them.\n"
    "\n"
    "  --list                 print the names of the tests, run none\n"
    "  --ignored              run only the tests marked #[ignore]\n"
    "  --include-ignored      run the tests marked #[ignore] too\n"
    "  --arg NAME[=VALUE]     give the tests an argument, which\n"
    "                         std::env::arg(\"NAME\") reads (repeatable; the\n"
    "                         last one of a name counts)\n"
    "  -o, --output PATH      write a waveform: VCD to a .vcd file, else FST\n"
    "  --stop-delta N         fail a test after N delta cycles at one time;\n"
    "                         0 is no limit (default 10000)\n"
    "  -h, --help             print this\n";

int main(int argc, char **argv) {
    const char *filter = 0;
    const char *vcd_path = 0;
    const char *fst_path = 0;
    int list = 0;
    int ignored = 0;
    int include_ignored = 0;
    /* The arguments of the tests, in the places of the options read. */
    const char **arguments = (const char **)argv;
    int argument_count = 0;
    for (int argument = 1; argument < argc; ++argument) {
        const char *path = 0;
        if (!strcmp(argv[argument], "-o") ||
            !strcmp(argv[argument], "--output")) {
            if (++argument == argc) {
                fprintf(stderr, "%s requires a path\n", argv[argument - 1]);
                return 2;
            }
            path = argv[argument];
        } else if (!strncmp(argv[argument], "--output=", 9)) {
            path = argv[argument] + 9;
        } else if (!strncmp(argv[argument], "-o", 2) && argv[argument][2]) {
            path = argv[argument] + 2;
        } else if (!strcmp(argv[argument], "--stop-delta") ||
                   !strncmp(argv[argument], "--stop-delta=", 13)) {
            const char *text = argv[argument][12] ? argv[argument] + 13 : 0;
            if (!text && ++argument < argc) text = argv[argument];
            char *end = 0;
            errno = 0;
            unsigned long long limit = 0;
            if (text && *text >= '0' && *text <= '9')
                limit = strtoull(text, &end, 10);
            if (!end || *end || errno) {
                fprintf(stderr, "--stop-delta requires a number of delta "
                                "cycles; 0 is no limit\n");
                return 2;
            }
            sx_runtime_stop_delta(limit);
        } else if (!strcmp(argv[argument], "--arg") ||
                   !strncmp(argv[argument], "--arg=", 6)) {
            const char *text = argv[argument][5] ? argv[argument] + 6 : 0;
            if (!text && ++argument < argc) text = argv[argument];
            if (!text || !*text || *text == '=') {
                fprintf(stderr, "--arg requires NAME=VALUE or NAME, which "
                                "std::env::arg(\"NAME\") reads\n");
                return 2;
            }
            arguments[argument_count++] = text;
        } else if (!strcmp(argv[argument], "--ignored")) {
            ignored = 1;
        } else if (!strcmp(argv[argument], "--include-ignored")) {
            include_ignored = 1;
        } else if (!strcmp(argv[argument], "-h") ||
                   !strcmp(argv[argument], "--help")) {
            printf("Usage: %s %s", argv[0], sx_usage);
            return 0;
        } else if (!strcmp(argv[argument], "--list")) {
            list = 1;
        } else if (!filter) {
            filter = argv[argument];
        } else {
            fprintf(stderr, "unexpected argument: %s\n"
                            "a value for the tests is given as --arg "
                            "NAME=VALUE; see --help\n", argv[argument]);
            return 2;
        }
        if (path) {
            if (sx_is_vcd(path)) {
                if (vcd_path) {
                    fprintf(stderr, "more than one VCD output was requested\n");
                    return 2;
                }
                vcd_path = path;
            } else {
                if (fst_path) {
                    fprintf(stderr, "more than one FST output was requested\n");
                    return 2;
                }
                fst_path = path;
            }
        }
    }

    sx_runtime_arguments(arguments, argument_count);

    /* A test the filter leaves out, or one --ignored does. */
#define SX_SELECTED(test)                                                    \
    ((!filter || strstr(sx_test_names[test], filter)) &&                     \
     (!ignored || include_ignored || (sx_test_flags[test] & SX_TEST_IGNORE)))
    /* A selected test that is only counted. */
#define SX_SKIPPED(test)                                                     \
    (!ignored && !include_ignored && (sx_test_flags[test] & SX_TEST_IGNORE))

    if (list) {
        for (uint32_t test = 0; test < sx_test_count; ++test)
            if (SX_SELECTED(test)) puts(sx_test_names[test]);
        return 0;
    }

    uint32_t selected = 0;
    uint32_t skipped = 0;
    for (uint32_t test = 0; test < sx_test_count; ++test) {
        if (!SX_SELECTED(test)) continue;
        selected++;
        if (SX_SKIPPED(test)) skipped++;
    }
    int runs = selected != skipped;

    if (runs && vcd_path && !sx_wave_open_vcd(vcd_path)) return 2;
    if (runs && fst_path && !sx_wave_open_fst(fst_path)) {
        sx_wave_close();
        return 2;
    }

    printf("\nrunning %u test%s\n", (unsigned)selected, selected == 1 ? "" : "s");

    uint32_t failed = 0;
    for (uint32_t test = 0; test < sx_test_count; ++test) {
        const char *name = sx_test_names[test];
        if (!SX_SELECTED(test)) continue;
        if (SX_SKIPPED(test)) {
            printf("test %s ... ignored\n", name);
            continue;
        }
        int expected = (sx_test_flags[test] & SX_TEST_SHOULD_FAIL) != 0;
        const char *note = expected ? " - should fail" : "";
        int result = sx_runtime_run_test(test);
        if (expected ? result != 1 : result != 0) {
            const char *error = result ? sx_runtime_error()
                : "the test did not fail, which its #[should_fail] expects";
            printf("test %s%s ... FAILED\n", name, note);
            if (error) printf("    %s\n", error);
            failed++;
        } else {
            printf("test %s%s ... ok\n", name, note);
        }
    }

    printf("\ntest result: %s. %u passed; %u failed; ",
           failed ? "FAILED" : "ok", (unsigned)(selected - skipped - failed),
           (unsigned)failed);
    if (skipped) printf("%u ignored; ", (unsigned)skipped);
    printf("%u filtered out", (unsigned)(sx_test_count - selected));
    uint32_t warnings = sx_runtime_warning_count();
    if (warnings)
        printf("; %u warning%s", (unsigned)warnings, warnings == 1 ? "" : "s");
    putchar('\n');
    sx_wave_close();
    return failed ? 1 : 0;
}
