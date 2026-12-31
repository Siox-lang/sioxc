#ifndef SIOX_VHPI_H
#define SIOX_VHPI_H

#include <stddef.h>
#include <stdint.h>

/* The part of the VHDL Procedural Interface (IEEE 1076-2008, clauses 17 to 23
 * and annex B) that `host_vhpi.c` calls. Names and numbers are the standard's. */

typedef uint32_t *vhpiHandleT;

typedef struct {
    int32_t high;
    uint32_t low;
} vhpiTimeT;
typedef vhpiTimeT vhpiPhysT;

typedef enum {
    vhpiEnumVal = 5,
    vhpiIntVal = 6,
    vhpiLogicVal = 7,
    vhpiRealVal = 8,
    vhpiLogicVecVal = 17
} vhpiFormatT;

typedef struct {
    vhpiFormatT format;
    size_t bufSize; /* bytes of the buffer a vector is written to */
    int32_t numElems;
    vhpiPhysT unit;
    union {
        uint32_t enumv, *enumvs;
        int32_t intg;
        double real;
        vhpiPhysT phys;
        void *ptr;
    } value;
} vhpiValueT;

typedef enum { vhpiRootInst = 1361, vhpiDesignUnit = 1321, vhpiPrimaryUnit = 1351 } vhpiOneToOneT;
typedef enum { vhpiInternalRegions = 1533 } vhpiOneToManyT;
typedef enum { vhpiSizeP = 1065 } vhpiIntPropertyT;
typedef enum { vhpiFullNameP = 1306, vhpiNameP = 1313, vhpiDefNameP = 1303 } vhpiStrPropertyT;
typedef enum { vhpiResolutionLimitP = 1657 } vhpiPhysPropertyT;
typedef enum { vhpiDeposit = 0, vhpiDepositPropagate = 1 } vhpiPutValueModeT;
typedef enum { vhpiNote = 1, vhpiWarning = 2, vhpiError = 3, vhpiFailure = 6 } vhpiSeverityT;

enum {
    vhpiCbValueChange = 1001,
    vhpiCbEndOfProcesses = 1018,
    vhpiCbStartOfSimulation = 1034,
    vhpiCbEndOfSimulation = 1035
};

/* Give the callback's handle, and with that say why there is none. */
enum { vhpiReturnCb = 1 };

typedef struct vhpiCbDataS {
    int32_t reason;
    void (*cb_rtn)(const struct vhpiCbDataS *);
    vhpiHandleT obj;
    vhpiTimeT *time;
    vhpiValueT *value;
    void *user_data;
} vhpiCbDataT;

/* Weak, as a Verilog simulator that loads the same library has none of these. */
#define SX_WEAK extern __attribute__((weak))
SX_WEAK int vhpi_assert(vhpiSeverityT severity, const char *format, ...);
SX_WEAK vhpiHandleT vhpi_register_cb(vhpiCbDataT *data, int32_t flags);
SX_WEAK vhpiHandleT vhpi_handle_by_name(const char *name, vhpiHandleT scope);
SX_WEAK vhpiHandleT vhpi_handle(vhpiOneToOneT type, vhpiHandleT reference);
SX_WEAK vhpiHandleT vhpi_iterator(vhpiOneToManyT type, vhpiHandleT reference);
SX_WEAK vhpiHandleT vhpi_scan(vhpiHandleT iterator);
SX_WEAK int32_t vhpi_get(vhpiIntPropertyT property, vhpiHandleT object);
SX_WEAK const unsigned char *vhpi_get_str(vhpiStrPropertyT property, vhpiHandleT object);
SX_WEAK vhpiPhysT vhpi_get_phys(vhpiPhysPropertyT property, vhpiHandleT object);
SX_WEAK int vhpi_get_value(vhpiHandleT object, vhpiValueT *value);
SX_WEAK int vhpi_put_value(vhpiHandleT object, vhpiValueT *value, vhpiPutValueModeT mode);
SX_WEAK void vhpi_get_time(vhpiTimeT *time, long *cycles);
#undef SX_WEAK

#endif
