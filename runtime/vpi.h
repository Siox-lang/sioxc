#ifndef SIOX_VPI_H
#define SIOX_VPI_H

#include <stdint.h>

/* The part of the Verilog Procedural Interface (IEEE 1364-2005, clauses 26 and
 * 27 and annex G) that `host_vpi.c` calls. Names and numbers are the
 * standard's. Weak, as a VHDL simulator that loads the same library has none
 * of these. */

typedef uint32_t *vpiHandle;

enum {
    vpiFinish = 67,
    vpiSysTask = 1,
    vpiSysTfCall = 85,
    vpiArgument = 89,
    vpiSize = 4,
    vpiTimePrecision = 12,
    vpiNoDelay = 1,
    vpiBinStrVal = 1,
    vpiRealVal = 7,
    vpiSimTime = 2,
    cbEndOfSimulation = 12
};

typedef struct {
    int32_t type;
    uint32_t high, low;
    double real;
} s_vpi_time;

typedef struct {
    int32_t format;
    union {
        char *str;
        int32_t integer;
        double real;
        void *other;
    } value;
} s_vpi_value;

typedef struct t_cb_data {
    int32_t reason;
    int32_t (*cb_rtn)(struct t_cb_data *);
    vpiHandle obj;
    s_vpi_time *time;
    s_vpi_value *value;
    int32_t index;
    char *user_data;
} s_cb_data;

typedef struct {
    int32_t type;
    int32_t sysfunctype;
    const char *tfname;
    int32_t (*calltf)(char *);
    int32_t (*compiletf)(char *);
    int32_t (*sizetf)(char *);
    char *user_data;
} s_vpi_systf_data;

#define SX_WEAK extern __attribute__((weak))
SX_WEAK vpiHandle vpi_register_systf(const s_vpi_systf_data *task);
SX_WEAK vpiHandle vpi_register_cb(s_cb_data *data);
SX_WEAK vpiHandle vpi_handle(int32_t type, vpiHandle reference);
SX_WEAK vpiHandle vpi_iterate(int32_t type, vpiHandle reference);
SX_WEAK vpiHandle vpi_scan(vpiHandle iterator);
SX_WEAK int32_t vpi_get(int32_t property, vpiHandle object);
SX_WEAK void vpi_get_value(vpiHandle object, s_vpi_value *value);
SX_WEAK vpiHandle vpi_put_value(vpiHandle object, s_vpi_value *value, s_vpi_time *time,
                                int32_t flags);
SX_WEAK void vpi_get_time(vpiHandle object, s_vpi_time *time);
SX_WEAK int32_t vpi_printf(const char *format, ...);
SX_WEAK int32_t vpi_control(int32_t operation, ...);
/* Of Icarus Verilog: what `vvp` exits with. The standard has no way to say. */
SX_WEAK void vpip_set_return_value(int value);
#undef SX_WEAK

#endif
