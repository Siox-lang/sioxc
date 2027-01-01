/* A VPI library that looks at `probe.siox` or `probe.v`, for `tests/vpi.rs`. It
 * says what it finds. The first part is about what both have, and Icarus
 * Verilog says the same; with `siox` in the environment as PROBE the values
 * follow that Verilog has not. */
#define SX_SERVE_VPI
#include "../../runtime/vpi.h"

#include <stdlib.h>
#include <string.h>

static vpiHandle named(const char *name) {
    vpiHandle found = vpi_handle_by_name(name, 0);
    if (!found) vpi_printf("no %s\n", name);
    return found;
}

static const char *bits(const char *name) {
    s_vpi_value value = {.format = vpiBinStrVal};
    vpi_get_value(named(name), &value);
    return value.value.str ? value.value.str : "none";
}

static unsigned long long now(void) {
    s_vpi_time time = {.type = vpiSimTime};
    vpi_get_time(0, &time);
    return (unsigned long long)time.high << 32 | time.low;
}

static void error_of(const char *what) {
    s_vpi_error_info error;
    if (vpi_chk_error(&error)) vpi_printf("%s: error %s\n", what, error.message);
}

static void put(const char *name, const char *text, int flag, uint32_t delay) {
    s_vpi_value value = {.format = vpiBinStrVal, .value.str = (char *)text};
    s_vpi_time time = {.type = vpiSimTime, .low = delay};
    vpi_put_value(named(name), &value, &time, flag);
}

static void put_number(const char *name, int32_t number) {
    s_vpi_value value = {.format = vpiIntVal, .value.integer = number};
    vpi_put_value(named(name), &value, 0, vpiNoDelay);
    error_of(name);
}

static void show(const char *name) {
    vpiHandle object = named(name);
    if (!object) return;
    s_vpi_value value = {.format = vpiBinStrVal};
    vpi_printf("%s %s size %d vector %d signed %d", vpi_get_str(vpiName, object), name,
               (int)vpi_get(vpiSize, object), (int)vpi_get(vpiVector, object),
               (int)vpi_get(vpiSigned, object));
    vpi_get_value(object, &value);
    vpi_printf(" b%s", value.value.str);
    value.format = vpiHexStrVal;
    vpi_get_value(object, &value);
    vpi_printf(" h%s", value.value.str);
    value.format = vpiOctStrVal;
    vpi_get_value(object, &value);
    vpi_printf(" o%s", value.value.str);
    value.format = vpiDecStrVal;
    vpi_get_value(object, &value);
    vpi_printf(" d%s", value.value.str);
    value.format = vpiIntVal;
    vpi_get_value(object, &value);
    vpi_printf(" i%d", (int)value.value.integer);
    value.format = vpiVectorVal;
    vpi_get_value(object, &value);
    for (int word = (vpi_get(vpiSize, object) - 1) / 32; word >= 0; --word)
        vpi_printf(" %x/%x", (unsigned)value.value.vector[word].aval,
                   (unsigned)value.value.vector[word].bval);
    vpi_printf("\n");
}

static void later(int32_t reason, uint32_t delay, int32_t (*run)(s_cb_data *), const char *what) {
    s_vpi_time time = {.type = vpiSimTime, .low = delay};
    s_cb_data data = {.reason = reason, .cb_rtn = run, .time = &time, .user_data = (char *)what};
    if (!vpi_register_cb(&data)) vpi_printf("cannot register %s\n", what);
}

static int32_t stop(s_cb_data *data) {
    (void)data;
    later(cbAfterDelay, 5, stop, "never");
    vpi_control(vpiFinish, 0);
    return 0;
}

static int32_t tell(s_cb_data *data) {
    /* A text is there until the next call. */
    vpi_printf("%llu %s: clk %s", now(), data->user_data, bits("Probe.clk"));
    vpi_printf(" first %s", bits("Probe.first"));
    vpi_printf(" q %s\n", bits("Probe.q"));
    return 0;
}

static int32_t changed(s_cb_data *data) {
    vpi_printf("%llu changed %s to %s\n", (unsigned long long)data->time->low, data->user_data,
               data->value->value.str);
    return 0;
}

static vpiHandle watch(const char *name) {
    static s_vpi_time time = {.type = vpiSimTime};
    static s_vpi_value value = {.format = vpiBinStrVal};
    s_cb_data data = {.reason = cbValueChange, .cb_rtn = changed, .obj = named(name), .time = &time,
                      .value = &value, .user_data = (char *)name};
    return vpi_register_cb(&data);
}

static vpiHandle watched[3];

static int32_t clock(s_cb_data *data) {
    int at = atoi(data->user_data);
    static const char *const next[] = {"1", "2", "3", "4", "5", "6", "7", "8"};
    put("Probe.clk", at % 2 ? "0" : "1", vpiInertialDelay, 0);
    if (at < 7) later(cbAfterDelay, 5, clock, next[at]);
    later(cbReadWriteSynch, 0, tell, "settled");
    later(cbReadOnlySynch, 0, tell, "read only");
    later(cbNextSimTime, 0, tell, "next time");
    return 0;
}

static int32_t watch_all(s_cb_data *data) {
    (void)data;
    watched[0] = watch("Probe.d");
    watched[1] = watch("Probe.up");
    watched[2] = watch("Probe.q");
    return 0;
}

static int32_t values(s_cb_data *data) {
    (void)data;
    static const char wide[] = "11010000000000000000000000000000000100000000000000000000000000000000z1";
    show("Probe.wide_next");
    put("Probe.wide", wide, vpiNoDelay, 0);
    show("Probe.wide");
    put_number("Probe.wide", -77);
    show("Probe.wide");
    put("Probe.d", "z0x1", vpiNoDelay, 0);
    show("Probe.d");
    put("Probe.d", "x1", vpiNoDelay, 0);
    show("Probe.d");
    put_number("Probe.d", 300);
    show("Probe.d");
    put("Probe.up", "01xz", vpiNoDelay, 0);
    show("Probe.up");
    later(cbReadOnlySynch, 0, watch_all, "watch");
    return 0;
}

static int32_t delays(s_cb_data *data) {
    (void)data;
    show("Probe.wide_next");
    put("Probe.d", "11", vpiPureTransportDelay, 3);
    put("Probe.d", "111", vpiPureTransportDelay, 5);
    put("Probe.d", "1", vpiPureTransportDelay, 4);
    return 0;
}

static int32_t force(s_cb_data *data) {
    (void)data;
    put("Probe.first", "10101010", vpiForceFlag, 0);
    return 0;
}

static int32_t release(s_cb_data *data) {
    (void)data;
    s_vpi_value value = {.format = vpiBinStrVal};
    vpi_put_value(named("Probe.first"), &value, 0, vpiReleaseFlag);
    vpi_remove_cb(watched[2]);
    return 0;
}

static void tree(vpiHandle scope, int depth) {
    static const int32_t kinds[] = {vpiReg, vpiRegArray, vpiVariables, vpiInternalScope};
    for (unsigned kind = 0; kind < sizeof kinds / sizeof *kinds; ++kind) {
        vpiHandle all = vpi_iterate(kinds[kind], scope), one;
        while (all && (one = vpi_scan(all))) {
            vpi_printf("%*s%s ", 2 * depth, "", vpi_get_str(vpiName, one));
            vpi_printf("%s ", vpi_get_str(vpiFullName, one));
            vpi_printf("%s %d", vpi_get_str(vpiType, one), (int)vpi_get(vpiSize, one));
            vpiHandle ranges = vpi_iterate(vpiRange, one);
            if (ranges) {
                vpiHandle range = vpi_scan(ranges);
                s_vpi_value left = {.format = vpiIntVal}, right = left;
                vpi_get_value(vpi_handle(vpiLeftRange, range), &left);
                vpi_get_value(vpi_handle(vpiRightRange, range), &right);
                vpi_free_object(ranges);
                vpi_printf(" [%d:%d]", (int)left.value.integer, (int)right.value.integer);
            }
            if (vpi_get(vpiType, one) == vpiModule) vpi_printf(" of %s", vpi_get_str(vpiDefName, one));
            vpi_printf("\n");
            if (kinds[kind] == vpiInternalScope || kinds[kind] == vpiRegArray) tree(one, depth + 1);
        }
    }
}

/* What only a Siox design has. */
static void said(const char *name, int32_t format) {
    s_vpi_value value = {.format = format};
    vpi_get_value(named(name), &value);
    error_of(name);
    if (format == vpiRealVal) vpi_printf("%s %g\n", name, value.value.real);
    if (format == vpiIntVal) vpi_printf("%s %d\n", name, (int)value.value.integer);
    if (format == vpiStringVal || format == vpiBinStrVal)
        vpi_printf("%s %s\n", name, value.value.str ? value.value.str : "none");
}

static int32_t own_read(s_cb_data *data) {
    (void)data;
    static const char *const both[] = {"Probe.table[1][0]", "Probe.buses[1].data", "Probe.memory[3]",
                                       "Probe.buses[1].data[3]", "Probe.bus.data", "Probe.any"};
    for (unsigned at = 0; at < sizeof both / sizeof *both; ++at) said(both[at], vpiBinStrVal);
    said("Probe.level", vpiRealVal);
    said("Probe.digit", vpiIntVal);
    said("Probe.count", vpiBinStrVal);
    said("Probe.on", vpiIntVal);
    said("Probe.mode", vpiStringVal);
    said("Probe.mode", vpiIntVal);
    said("Probe.modes[0]", vpiIntVal);
    said("Probe.modes[0]", vpiStringVal);
    put_number("Probe.digit", 3);
    later(cbAfterDelay, 5, stop, "stop");
    return 0;
}

static int32_t own_clock(s_cb_data *data) {
    (void)data;
    put("Probe.clk", "1", vpiNoDelay, 0);
    /* Icarus does not take back what comes later. */
    watch("Probe.d");
    watch("Probe.up");
    put("Probe.d", "11", vpiInertialDelay, 3);
    put("Probe.d", "111", vpiInertialDelay, 4);
    put("Probe.up", "0001", vpiTransportDelay, 2);
    put("Probe.up", "0011", vpiTransportDelay, 4);
    put("Probe.up", "0111", vpiTransportDelay, 3);
    later(cbReadOnlySynch, 0, own_read, "own values");
    return 0;
}

static int32_t own(s_cb_data *data) {
    (void)data;
    s_vpi_value value = {.format = vpiRealVal, .value.real = -2.5};
    tree(named("Probe"), 0);
    vpi_put_value(named("Probe.level"), &value, 0, vpiNoDelay);
    put_number("Probe.digit", -7);
    put("Probe.count", "1000000000000000000000000000000000000000001", vpiNoDelay, 0);
    put("Probe.on", "1", vpiNoDelay, 0);
    put("Probe.bus.valid", "H", vpiNoDelay, 0);
    put("Probe.bus.data", "UWL-", vpiNoDelay, 0);
    put_number("Probe.mode", 6);
    put_number("Probe.d", 7);
    put("Probe.d[3]", "1", vpiNoDelay, 0);
    put("Probe.d[2]", "0", vpiNoDelay, 0);
    put("Probe.nothing", "1", vpiNoDelay, 0);
    error_of("nothing");
    put("Probe.clk", "0", vpiNoDelay, 0);
    later(cbAfterDelay, 1, own_clock, "own clock");
    return 0;
}

/* What cannot be written, by PROBE: the run ends there, and fails. */
static int32_t refused(s_cb_data *data) {
    (void)data;
    vpi_printf("%llu writes\n", now());
    const char *which = getenv("PROBE");
    if (!strcmp(which, "range")) put_number("Probe.digit", 30);
    if (!strcmp(which, "enum")) put_number("Probe.mode", 1);
    if (!strcmp(which, "force")) put("Probe.q", "1", vpiForceFlag, 0);
    if (!strcmp(which, "later")) {
        s_vpi_value value = {.format = vpiIntVal, .value.integer = -30};
        s_vpi_time time = {.type = vpiSimTime, .low = 1};
        vpi_put_value(named("Probe.digit"), &value, &time, vpiInertialDelay);
    }
    if (now() < 5) later(cbAfterDelay, 2, refused, "went on");
    return 0;
}

static int32_t end(s_cb_data *data) {
    (void)data;
    vpi_printf("%llu ended\n", now());
    return 0;
}

static int32_t start(s_cb_data *data) {
    (void)data;
    const char *which = getenv("PROBE");
    vpi_printf("precision %d\n", (int)vpi_get(vpiTimePrecision, 0));
    vpiHandle scope = named("Probe.u0");
    vpi_printf("%s ", vpi_get_str(vpiName, scope));
    vpi_printf("%s ", vpi_get_str(vpiDefName, scope));
    vpi_printf("%s\n", vpi_get_str(vpiFullName, vpi_handle_by_name("held", scope)));
    vpi_printf("nothing %d\n", vpi_handle_by_name("Probe.u0.nothing", 0) != 0);
    if (which && !strcmp(which, "siox")) {
        later(cbAfterDelay, 1, own, "own");
        return 0;
    }
    if (which) {
        later(cbAfterDelay, 1, refused, "refused");
        return 0;
    }
    put("Probe.clk", "0", vpiNoDelay, 0);
    later(cbAfterDelay, 1, values, "values");
    later(cbAfterDelay, 2, delays, "delays");
    later(cbAfterDelay, 10, clock, "0");
    later(cbAfterDelay, 22, force, "force");
    later(cbAfterDelay, 41, release, "release");
    later(cbAfterDelay, 60, stop, "stop");
    return 0;
}

static void enter(void) {
    later(cbStartOfSimulation, 0, start, "start");
    later(cbEndOfSimulation, 0, end, "end");
}

void (*vlog_startup_routines[])(void) = {enter, 0};
