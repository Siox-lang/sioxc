#ifndef SIOX_VHPI_H
#define SIOX_VHPI_H

#include <stddef.h>
#include <stdint.h>

/* The part of the VHDL Procedural Interface (IEEE 1076-2008, clauses 17 to 23
 * and annex B) that `host_vhpi.c` calls and `serve_vhpi.c` has. Names and
 * numbers are the standard's. */

typedef uint32_t *vhpiHandleT;

typedef struct {
    int32_t high;
    uint32_t low;
} vhpiTimeT;
typedef vhpiTimeT vhpiPhysT;

typedef enum {
    vhpiBinStrVal = 1,
    vhpiOctStrVal = 2,
    vhpiDecStrVal = 3,
    vhpiHexStrVal = 4,
    vhpiEnumVal = 5,
    vhpiIntVal = 6,
    vhpiLogicVal = 7,
    vhpiRealVal = 8,
    vhpiStrVal = 9,
    vhpiCharVal = 10,
    vhpiObjTypeVal = 13,
    vhpiEnumVecVal = 15,
    vhpiIntVecVal = 16,
    vhpiLogicVecVal = 17,
    vhpiRealVecVal = 18,
    vhpiSmallEnumVal = 23,
    vhpiSmallEnumVecVal = 24,
    vhpiLongIntVal = 25,
    vhpiLongIntVecVal = 26
} vhpiFormatT;

typedef struct {
    vhpiFormatT format;
    size_t bufSize; /* bytes of the buffer a vector is written to */
    int32_t numElems;
    vhpiPhysT unit;
    union {
        uint32_t enumv, *enumvs;
        unsigned char smallenumv, *smallenumvs;
        int32_t intg, *intgs;
        int64_t longintg, *longintgs;
        double real, *reals;
        unsigned char ch, *str;
        vhpiPhysT phys;
        void *ptr;
    } value;
} vhpiValueT;

/* What an object is, `vhpiKindP`. */
typedef enum {
    vhpiArchBodyK = 1007,
    vhpiArgvK = 1008,
    vhpiArrayTypeDeclK = 1009,
    vhpiCallbackK = 1019,
    vhpiCompInstStmtK = 1024,
    vhpiEntityDeclK = 1038,
    vhpiEnumLiteralK = 1039,
    vhpiEnumTypeDeclK = 1041,
    vhpiFloatTypeDeclK = 1047,
    vhpiIndexedNameK = 1059,
    vhpiIntRangeK = 1061,
    vhpiIntTypeDeclK = 1062,
    vhpiIteratorK = 1063,
    vhpiPortDeclK = 1079,
    vhpiRecordTypeDeclK = 1087,
    vhpiRootInstK = 1090,
    vhpiSelectedNameK = 1093,
    vhpiSigDeclK = 1094,
    vhpiSubtypeDeclK = 1101,
    vhpiToolK = 1103
} vhpiClassKindT;

typedef enum {
    vhpiBaseType = 1306,
    vhpiDesignUnit = 1321,
    vhpiElemSubtype = 1323,
    vhpiImmRegion = 1333,
    vhpiParent = 1348,
    vhpiPrefix = 1350,
    vhpiPrimaryUnit = 1351,
    vhpiRootInst = 1361,
    vhpiSubtype = 1367,
    vhpiTool = 1371,
    vhpiType = 1372,
    vhpiUpperRegion = 1376,
    vhpiElemType = 1380
} vhpiOneToOneT;

typedef enum {
    vhpiArgvs = 1502,
    vhpiCompInstStmts = 1510,
    vhpiConstraints = 1516,
    vhpiDecls = 1519,
    vhpiEnumLiterals = 1527,
    vhpiIndexedNames = 1532,
    vhpiInternalRegions = 1533,
    vhpiPortDecls = 1539,
    vhpiSelectedNames = 1542,
    vhpiSigDecls = 1546
} vhpiOneToManyT;

typedef enum {
    vhpiArgcP = 1002,
    vhpiBaseIndexP = 1004,
    vhpiIsCompositeP = 1014,
    vhpiIsDiscreteP = 1017,
    vhpiIsNullP = 1025,
    vhpiIsScalarP = 1033,
    vhpiIsUnconstrainedP = 1038,
    vhpiIsUpP = 1040,
    vhpiKindP = 1043,
    vhpiLeftBoundP = 1044,
    vhpiModeP = 1049,
    vhpiNumDimensionsP = 1050,
    vhpiNumFieldsP = 1051,
    vhpiNumLiteralsP = 1053,
    vhpiPositionP = 1059,
    vhpiRightBoundP = 1063,
    vhpiSizeP = 1065
} vhpiIntPropertyT;

typedef enum {
    vhpiCaseNameP = 1301,
    vhpiDefNameP = 1303,
    vhpiFileNameP = 1304,
    vhpiFullCaseNameP = 1305,
    vhpiFullNameP = 1306,
    vhpiKindStrP = 1307,
    vhpiNameP = 1313,
    vhpiStrValP = 1315,
    vhpiToolVersionP = 1316,
    vhpiUnitNameP = 1317
} vhpiStrPropertyT;

typedef enum { vhpiResolutionLimitP = 1657 } vhpiPhysPropertyT;
typedef enum {
    vhpiDeposit = 0,
    vhpiDepositPropagate = 1,
    vhpiForce = 2,
    vhpiForcePropagate = 3,
    vhpiRelease = 4
} vhpiPutValueModeT;
typedef enum { vhpiNote = 1, vhpiWarning = 2, vhpiError = 3, vhpiFailure = 6 } vhpiSeverityT;
typedef enum { vhpiStop = 0, vhpiFinish = 1 } vhpiSimControlT;

/* What is not known, or not there. */
enum { vhpiUndefined = -1 };
/* The values of `vhpiModeP`. */
enum { vhpiInMode = 1001, vhpiOutMode = 1002, vhpiInoutMode = 1003 };

/* A reason with `Rep` in its name calls until it is removed. */
enum {
    vhpiCbValueChange = 1001,
    vhpiCbAfterDelay = 1010,
    vhpiCbRepAfterDelay = 1011,
    vhpiCbNextTimeStep = 1012,
    vhpiCbRepNextTimeStep = 1013,
    vhpiCbEndOfProcesses = 1018,
    vhpiCbRepEndOfProcesses = 1019,
    vhpiCbLastKnownDeltaCycle = 1020,
    vhpiCbRepLastKnownDeltaCycle = 1021,
    vhpiCbEndOfTimeStep = 1024,
    vhpiCbRepEndOfTimeStep = 1025,
    vhpiCbStartOfSimulation = 1034,
    vhpiCbEndOfSimulation = 1035
};

typedef struct {
    vhpiSeverityT severity;
    char *message;
    char *str;
    char *file;
    int32_t line;
} vhpiErrorInfoT;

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

/* Weak, as a Verilog simulator that loads the same library has none of these.
 * The server has them itself. */
#ifdef SX_SERVE_VHPI
#define SX_WEAK extern
#else
#define SX_WEAK extern __attribute__((weak))
#endif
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
SX_WEAK vhpiHandleT vhpi_handle_by_index(vhpiOneToManyT type, vhpiHandleT parent, int32_t index);
SX_WEAK int vhpi_remove_cb(vhpiHandleT callback);
SX_WEAK int vhpi_control(vhpiSimControlT command, ...);
SX_WEAK int vhpi_check_error(vhpiErrorInfoT *error);
SX_WEAK int vhpi_compare_handles(vhpiHandleT one, vhpiHandleT other);
SX_WEAK int vhpi_release_handle(vhpiHandleT object);
SX_WEAK int vhpi_printf(const char *format, ...);
#undef SX_WEAK

#endif
