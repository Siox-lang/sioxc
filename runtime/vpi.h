#ifndef SIOX_VPI_H
#define SIOX_VPI_H

#include <stdarg.h>
#include <stdint.h>

/* The part of the Verilog Procedural Interface (IEEE 1364-2005, clauses 26 and
 * 27 and annex G) that `host_vpi.c` calls and `serve_vpi.c` has. Names and
 * numbers are the standard's. */

typedef uint32_t *vpiHandle;

enum {
    /* Objects, and what one is asked for. */
    vpiSysTask = 1,
    vpiConstant = 7,
    vpiIntegerVar = 25,
    vpiIterator = 27,
    vpiMemory = 29,
    vpiMemoryWord = 30,
    vpiModule = 32,
    vpiRealVar = 47,
    vpiReg = 48,
    vpiRegBit = 49,
    vpiSchedEvent = 53,
    vpiLeftRange = 79,
    vpiParent = 81,
    vpiRightRange = 83,
    vpiScope = 84,
    vpiSysTfCall = 85,
    vpiArgument = 89,
    vpiBit = 90,
    vpiInternalScope = 92,
    vpiVariables = 100,
    vpiCallback = 107,
    vpiRange = 115,
    vpiRegArray = 116,
    vpiGenScope = 134,
    /* Of SystemVerilog (IEEE 1800). */
    vpiEnumVar = 617,
    vpiInstance = 745,
    vpiPacked = 630,
    /* Properties. */
    vpiUndefined = -1,
    vpiType = 1,
    vpiName = 2,
    vpiFullName = 3,
    vpiSize = 4,
    vpiTopModule = 7,
    vpiDefName = 9,
    vpiTimeUnit = 11,
    vpiTimePrecision = 12,
    vpiScalar = 17,
    vpiVector = 18,
    vpiArray = 28,
    vpiConstType = 40,
    vpiDecConst = 1,
    vpiSigned = 65,
    /* Operations of vpi_control. */
    vpiStop = 66,
    vpiFinish = 67,
    /* How a value is written. */
    vpiNoDelay = 1,
    vpiInertialDelay = 2,
    vpiTransportDelay = 3,
    vpiPureTransportDelay = 4,
    vpiForceFlag = 5,
    vpiReleaseFlag = 6,
    vpiReturnEvent = 0x1000,
    /* The forms of a value. */
    vpiBinStrVal = 1,
    vpiOctStrVal = 2,
    vpiDecStrVal = 3,
    vpiHexStrVal = 4,
    vpiScalarVal = 5,
    vpiIntVal = 6,
    vpiRealVal = 7,
    vpiStringVal = 8,
    vpiVectorVal = 9,
    vpiTimeVal = 11,
    vpiObjTypeVal = 12,
    vpiSuppressVal = 13,
    vpi0 = 0,
    vpi1 = 1,
    vpiZ = 2,
    vpiX = 3,
    vpiH = 4,
    vpiL = 5,
    vpiDontCare = 6,
    vpiScaledRealTime = 1,
    vpiSimTime = 2,
    vpiSuppressTime = 3,
    /* When a callback runs. */
    cbValueChange = 1,
    cbReadWriteSynch = 6,
    cbReadOnlySynch = 7,
    cbNextSimTime = 8,
    cbAfterDelay = 9,
    cbEndOfCompile = 10,
    cbStartOfSimulation = 11,
    cbEndOfSimulation = 12,
    /* What an error is. */
    vpiRun = 3,
    vpiError = 3
};

typedef struct {
    int32_t type;
    uint32_t high, low;
    double real;
} s_vpi_time;

/* 32 elements: 0 is 00, 1 is 10, z is 01 and x is 11. */
typedef struct {
    uint32_t aval, bval;
} s_vpi_vecval;

typedef struct {
    int32_t format;
    union {
        char *str;
        int32_t scalar;
        int32_t integer;
        double real;
        s_vpi_time *time;
        s_vpi_vecval *vector;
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

typedef struct {
    int32_t argc;
    char **argv;
    const char *product;
    const char *version;
} s_vpi_vlog_info;

typedef struct {
    int32_t state;
    int32_t level;
    const char *message;
    const char *product;
    const char *code;
    const char *file;
    int32_t line;
} s_vpi_error_info;

/* Weak for a block in another simulator, as one of VHDL that loads the same
 * library has none of these. */
#ifdef SX_SERVE_VPI
#define SX_WEAK extern
#else
#define SX_WEAK extern __attribute__((weak))
#endif
SX_WEAK vpiHandle vpi_register_systf(const s_vpi_systf_data *task);
SX_WEAK vpiHandle vpi_register_cb(s_cb_data *data);
SX_WEAK vpiHandle vpi_handle(int32_t type, vpiHandle reference);
SX_WEAK int32_t vpi_put_userdata(vpiHandle call, void *data);
SX_WEAK void *vpi_get_userdata(vpiHandle call);
SX_WEAK char *vpi_get_str(int32_t property, vpiHandle object);
SX_WEAK vpiHandle vpi_iterate(int32_t type, vpiHandle reference);
SX_WEAK vpiHandle vpi_scan(vpiHandle iterator);
SX_WEAK int32_t vpi_get(int32_t property, vpiHandle object);
SX_WEAK void vpi_get_value(vpiHandle object, s_vpi_value *value);
SX_WEAK vpiHandle vpi_put_value(vpiHandle object, s_vpi_value *value, s_vpi_time *time,
                                int32_t flags);
SX_WEAK void vpi_get_time(vpiHandle object, s_vpi_time *time);
SX_WEAK int32_t vpi_printf(const char *format, ...);
SX_WEAK int32_t vpi_control(int32_t operation, ...);
/* What only a simulator has. */
#ifdef SX_SERVE_VPI
extern vpiHandle vpi_handle_by_name(const char *name, vpiHandle scope);
extern vpiHandle vpi_handle_by_index(vpiHandle object, int32_t index);
extern int32_t vpi_get_vlog_info(s_vpi_vlog_info *info);
extern int32_t vpi_chk_error(s_vpi_error_info *info);
extern int32_t vpi_remove_cb(vpiHandle callback);
extern int32_t vpi_free_object(vpiHandle object);
extern int32_t vpi_release_handle(vpiHandle object);
extern int32_t vpi_compare_objects(vpiHandle one, vpiHandle other);
extern int32_t vpi_vprintf(const char *format, va_list arguments);
extern int32_t vpi_flush(void);
#endif
/* Of Icarus Verilog: what `vvp` exits with. The standard has no way to say. */
SX_WEAK void vpip_set_return_value(int value);
#undef SX_WEAK

#endif
