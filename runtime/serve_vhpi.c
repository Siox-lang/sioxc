#define SX_SERVE_VHPI
#include "serve.h"
#include "vhpi.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* The VHDL Procedural Interface to a Siox design, for a tool such as cocotb
 * (`serve.h` has the design). An instance is a component instance, a struct a
 * record, and a name is `memory(3)` or `link.valid`. A value has the nine states
 * of VHDL. All names have the case of the source. */

static const char sx_vhpi_logic[] = "UX01ZWLH-";

typedef enum {
    SX_REGION,
    SX_SCALAR,
    SX_VECTOR,
    SX_ARRAY_OF, /* of anything but a character for each element */
    SX_RECORD,
    SX_OTHER /* what has no parts */
} sx_shape;

/* What a handle points to. Those of the design are made when a tool first asks
 * for them, and stay. */
typedef struct sx_item {
    vhpiClassKindT kind;
    sx_shape shape;
    /* The region of a declaration, what an element or a field is of, or what a
     * type is the type of. */
    struct sx_item *parent, *first, *last, *next;
    /* The scope or the value; none for an array of structs. */
    sx_node *node;
    /* The last part of its name, and all of it in and out of its region. */
    char *simple, *name, *full;
    int32_t label;
    /* As `sx_port_directions`. */
    uint32_t direction;
    int parted;
    /* The types of a value: with its range, and without. */
    struct sx_item *type, *base;
    struct sx_item *range, *unit;
} sx_item;

typedef struct {
    sx_item item;
    size_t count, at;
    sx_item *found[];
} sx_iterator;

typedef struct {
    sx_item item;
    sx_call *call;
    vhpiCbDataT data;
    uint64_t delay;
    /* `kept`: the tool has a handle of it. */
    int again, running, removed, ran, kept;
} sx_callback;

/* Errors and memory. */

static vhpiErrorInfoT sx_vhpi_error;
static char sx_vhpi_message[256];

static void *sx_vhpi_need(size_t size) {
    void *memory = calloc(1, size ? size : 1);
    if (!memory) {
        fprintf(stderr, "%s: no memory\n", sx_outside_name);
        exit(2);
    }
    return memory;
}

static void sx_vhpi_fail(const char *what, const char *why) {
    snprintf(sx_vhpi_message, sizeof sx_vhpi_message, "%s: %s", what, why);
    sx_vhpi_error = (vhpiErrorInfoT){
        .severity = vhpiError, .message = sx_vhpi_message, .str = "", .file = ""};
}

static void sx_vhpi_fail_number(const char *what, int32_t number) {
    char why[64];
    snprintf(why, sizeof why, "%d is not supported here", (int)number);
    sx_vhpi_fail(what, why);
}

/* Each call but `vhpi_check_error` forgets the error of the one before it. */
static void sx_vhpi_enter(void) { sx_vhpi_error.severity = 0; }

int vhpi_check_error(vhpiErrorInfoT *error) {
    if (!sx_vhpi_error.severity) return 0;
    if (error) *error = sx_vhpi_error;
    return sx_vhpi_error.severity;
}

static sx_item *sx_vhpi_item(vhpiHandleT handle) { return (sx_item *)handle; }
static vhpiHandleT sx_vhpi_handle(sx_item *item) { return (vhpiHandleT)item; }

/* The tree. */

static char *sx_vhpi_join(const char *start, const char *middle, const char *end) {
    char *text = sx_vhpi_need(strlen(start) + strlen(middle) + strlen(end) + 1);
    return strcat(strcat(strcpy(text, start), middle), end);
}

static sx_item *sx_vhpi_new(vhpiClassKindT kind, sx_shape shape, sx_item *parent, sx_node *node) {
    sx_item *item = sx_vhpi_need(sizeof *item);
    item->kind = kind;
    item->shape = shape;
    item->parent = parent;
    item->node = node;
    return item;
}

static void sx_vhpi_append(sx_item *parent, sx_item *item) {
    if (parent->last)
        parent->last->next = item;
    else
        parent->first = item;
    parent->last = item;
}

/* `name` as VHDL writes it: `stage(0)` for `stage[0]`. */
static char *sx_vhpi_spelled(const char *name, size_t length) {
    char *own = sx_vhpi_need(length + 1);
    for (size_t at = 0; at < length; ++at)
        own[at] = name[at] == '[' ? '(' : name[at] == ']' ? ')' : name[at];
    return own;
}

/* A declaration of a region, or a field of a record. */
static sx_item *sx_vhpi_named(sx_item *in, sx_shape shape, sx_node *node, const char *name,
                              size_t length) {
    int field = in->shape != SX_REGION;
    sx_item *item = sx_vhpi_new(shape == SX_REGION ? vhpiCompInstStmtK
                                : field            ? vhpiSelectedNameK
                                                   : vhpiSigDeclK,
                                shape, in, node);
    item->simple = sx_vhpi_spelled(name, length);
    item->name = field ? sx_vhpi_join(in->name, ".", item->simple) : item->simple;
    item->full = sx_vhpi_join(in->full, field ? "." : ":", item->simple);
    sx_vhpi_append(in, item);
    return item;
}

static sx_item *sx_vhpi_element(sx_item *of, sx_shape shape, sx_node *node, int32_t label) {
    sx_item *item = sx_vhpi_new(vhpiIndexedNameK, shape, of, node);
    char suffix[16];
    snprintf(suffix, sizeof suffix, "(%d)", (int)label);
    item->label = label;
    item->name = item->simple = sx_vhpi_join(of->name, suffix, "");
    item->full = sx_vhpi_join(of->full, suffix, "");
    sx_vhpi_append(of, item);
    return item;
}

static sx_shape sx_vhpi_shape(const sx_node *node) {
    if (node->kind == SX_SCOPE) return *sx_scope_entities[node->entry] ? SX_REGION : SX_RECORD;
    if (node->kind == SX_ARRAY) return SX_ARRAY_OF;
    return node->kind == SX_OBJECT && sx_object_vectors[node->entry] ? SX_VECTOR : SX_SCALAR;
}

/* Put a struct in `in`, that of `buses[1][0]` in the array `buses[1]` of the array
 * `buses`. These have no nodes, but the structs in them follow each other. */
static void sx_vhpi_struct(sx_item *in, sx_node *node) {
    const char *name = node->name, *at = strchr(name, '[');
    if (!at) {
        sx_vhpi_named(in, SX_RECORD, node, name, strlen(name));
        return;
    }
    sx_item *last = in->last;
    size_t length = (size_t)(at - name);
    in = last && last->shape == SX_ARRAY_OF && !last->node && strlen(last->simple) == length &&
                 !memcmp(last->simple, name, length)
             ? last
             : sx_vhpi_named(in, SX_ARRAY_OF, 0, name, length);
    for (;;) {
        in->parted = 1;
        int32_t label = (int32_t)strtol(at + 1, 0, 10);
        at = strchr(at + 1, '[');
        if (!at) {
            sx_vhpi_element(in, SX_RECORD, node, label);
            return;
        }
        in = in->last && in->last->label == label ? in->last
                                                  : sx_vhpi_element(in, SX_ARRAY_OF, 0, label);
    }
}

/* The ports come first, in their order. */
static void sx_vhpi_sort_ports(sx_item *region) {
    sx_item *ports = 0, **end = &ports;
    uint32_t scope = region->node->entry;
    for (uint32_t port = sx_scope_port_offsets[scope]; port < sx_scope_port_offsets[scope + 1]; ++port)
        for (sx_item **link = &region->first, *item; (item = *link); link = &item->next) {
            if (item->shape == SX_REGION || strcmp(item->simple, sx_port_names[port])) continue;
            item->kind = vhpiPortDeclK;
            item->direction = sx_port_directions[port];
            *link = item->next;
            *end = item;
            end = &item->next;
            break;
        }
    *end = region->first;
    region->first = ports;
}

/* The declarations of a region, the fields of a record or the elements of an
 * array, the leftmost first. */
static sx_item *sx_vhpi_parts(sx_item *item) {
    sx_node *node = item->node;
    if (item->parted || item->shape == SX_SCALAR || item->shape == SX_OTHER) return item->first;
    item->parted = 1;
    if (item->shape == SX_VECTOR) {
        int64_t left = sx_object_lefts[node->entry], right = sx_object_rights[node->entry];
        for (uint32_t at = 0; at < sx_object_elements[node->entry]; ++at) {
            int32_t label = (int32_t)(left < right ? left + at : left - at);
            sx_vhpi_element(item, SX_SCALAR, sx_serve_element(node, label), label);
        }
        return item->first;
    }
    for (sx_node *child = node->first; child; child = child->next) {
        sx_shape shape = sx_vhpi_shape(child);
        if (item->shape == SX_ARRAY_OF)
            sx_vhpi_element(item, shape, child, child->label);
        else if (shape == SX_RECORD)
            sx_vhpi_struct(item, child);
        else
            sx_vhpi_named(item, shape, child, child->name, strlen(child->name));
    }
    if (item->shape == SX_REGION) sx_vhpi_sort_ports(item);
    return item->first;
}

static sx_item *sx_vhpi_root(void) {
    static sx_item *root;
    if (!root) {
        root = sx_vhpi_new(vhpiRootInstK, SX_REGION, 0, sx_serve_top);
        root->name = root->simple = (char *)sx_serve_top->name;
        root->full = sx_vhpi_join(":", root->name, "");
    }
    return root;
}

static int sx_vhpi_is_value(const sx_item *item) {
    return item && (item->kind == vhpiPortDeclK || item->kind == vhpiSigDeclK ||
                    item->kind == vhpiIndexedNameK || item->kind == vhpiSelectedNameK);
}

/* One that can be read and written as a whole. */
static int sx_vhpi_is_whole(const sx_item *item) {
    return sx_vhpi_is_value(item) && (item->shape == SX_SCALAR || item->shape == SX_VECTOR);
}

/* The element with a position, from the left. */
static sx_item *sx_vhpi_at(sx_item *item, int32_t position) {
    sx_item *part = item->shape == SX_VECTOR || item->shape == SX_ARRAY_OF ? sx_vhpi_parts(item) : 0;
    while (part && position-- > 0) part = part->next;
    return position < 0 ? part : 0;
}

/* How many elements it has in all, or -1 for one with records. */
static int32_t sx_vhpi_size(sx_item *item) {
    if (item->shape == SX_SCALAR) return 1;
    if (item->shape == SX_VECTOR) return (int32_t)sx_object_elements[item->node->entry];
    if (item->shape != SX_ARRAY_OF) return vhpiUndefined;
    int32_t count = 0;
    for (sx_item *part = sx_vhpi_parts(item); part; part = part->next) ++count;
    int32_t each = count ? sx_vhpi_size(item->first) : 0;
    return each < 0 ? vhpiUndefined : count * each;
}

/* Types. */

static uint32_t sx_vhpi_values(const sx_item *item) { return sx_object_kinds[item->node->entry]; }
static const char *sx_vhpi_symbols(const sx_item *item) {
    return sx_object_symbols[item->node->entry];
}

/* Whether its values are the characters of a logic type, `bit` or `std_ulogic`;
 * else they are those of `boolean`. */
static int sx_vhpi_is_logic(const sx_item *item) {
    return sx_vhpi_values(item) == SX_SYMBOLS && strchr(sx_vhpi_symbols(item), '1');
}

static int sx_vhpi_is_bit(const sx_item *item) { return !strcmp(sx_vhpi_symbols(item), "01"); }

/* The type of the elements of `item`, or of itself if it is a scalar. */
static const char *sx_vhpi_scalar_name(const sx_item *item, int base) {
    switch (sx_vhpi_values(item)) {
    case SX_REAL: return "REAL";
    case SX_ENUM: return sx_object_types[item->node->entry];
    case SX_SYMBOLS: break;
    default: return "INTEGER";
    }
    if (!sx_vhpi_is_logic(item)) return "BOOLEAN";
    return sx_vhpi_is_bit(item) ? "BIT" : base ? "STD_ULOGIC" : "STD_LOGIC";
}

static char *sx_vhpi_type_name(const sx_item *item, int base) {
    if (item->shape == SX_SCALAR) return (char *)sx_vhpi_scalar_name(item, base);
    if (item->shape != SX_VECTOR) return 0;
    const char *own = sx_object_types[item->node->entry];
    return *own ? (char *)own : sx_vhpi_join(sx_vhpi_scalar_name(item, base), "_VECTOR", "");
}

static vhpiClassKindT sx_vhpi_type_kind(const sx_item *item) {
    if (item->shape == SX_RECORD) return vhpiRecordTypeDeclK;
    if (item->shape != SX_SCALAR) return vhpiArrayTypeDeclK;
    switch (sx_vhpi_values(item)) {
    case SX_REAL: return vhpiFloatTypeDeclK;
    case SX_SYMBOLS:
    case SX_ENUM: return vhpiEnumTypeDeclK;
    default: return vhpiIntTypeDeclK;
    }
}

static int sx_vhpi_is_type(const sx_item *item) {
    return item->kind == vhpiSubtypeDeclK ||
           (item->parent && item->parent->type && item == item->parent->type->base);
}

/* The type of a value, `base` without what a subtype adds. A type is its own. */
static sx_item *sx_vhpi_type(sx_item *item, int base) {
    if (sx_vhpi_is_type(item)) return base && item->base ? item->base : item;
    if (!sx_vhpi_is_value(item)) return 0;
    if (!item->type) {
        vhpiClassKindT kind = sx_vhpi_type_kind(item);
        sx_item *type = sx_vhpi_new(vhpiSubtypeDeclK, SX_OTHER, item, item->node);
        type->base = sx_vhpi_new(kind, SX_OTHER, item, item->node);
        type->name = sx_vhpi_type_name(item, 0);
        type->base->name = sx_vhpi_type_name(item, 1);
        item->type = type;
    }
    return base ? item->type->base : item->type;
}

static sx_item *sx_vhpi_element_type(sx_item *type) {
    sx_item *first = sx_vhpi_is_type(type) ? sx_vhpi_at(type->parent, 0) : 0;
    return first ? sx_vhpi_type(first, 0) : 0;
}

/* The range of an array or a whole number, or null. */
static sx_item *sx_vhpi_range(sx_item *type) {
    if (!sx_vhpi_is_type(type)) return 0;
    sx_item *of = type->parent;
    if (of->shape == SX_RECORD) return 0;
    if (of->shape == SX_SCALAR && sx_vhpi_type_kind(of) != vhpiIntTypeDeclK) return 0;
    if (!type->range) type->range = sx_vhpi_new(vhpiIntRangeK, SX_OTHER, type, 0);
    return type->range;
}

static int64_t sx_vhpi_bound(const sx_item *range, int right) {
    sx_item *of = range->parent->parent;
    if (of->shape != SX_ARRAY_OF)
        return (right ? sx_object_rights : sx_object_lefts)[of->node->entry];
    const sx_item *first = sx_vhpi_parts(of);
    return !first ? -right : right ? of->last->label : first->label;
}

/* An array type has no range before a subtype gives it one. */
static int sx_vhpi_is_open(const sx_item *range) {
    return range->parent->kind == vhpiArrayTypeDeclK;
}

/* The names of the values of an enum, in their order: those of `std_ulogic` in
 * that of VHDL, others by their number. */
static sx_item *sx_vhpi_literals(sx_item *type) {
    if (type->first || type->kind != vhpiEnumTypeDeclK) return type->first;
    const char *symbols = sx_vhpi_symbols(type);
    int logic = sx_vhpi_is_logic(type), character = sx_vhpi_values(type) == SX_SYMBOLS;
    if (logic && !sx_vhpi_is_bit(type)) symbols = sx_vhpi_logic;
    while (*symbols) {
        sx_item *literal = sx_vhpi_new(vhpiEnumLiteralK, SX_OTHER, type, 0);
        if (character) {
            char quoted[] = {'\'', *symbols, '\'', 0};
            literal->name = logic               ? sx_vhpi_join(quoted, "", "")
                            : *symbols == 'T' ? "TRUE"
                                                : "FALSE";
            ++symbols;
        } else {
            size_t length = strcspn(symbols, "=");
            literal->name = sx_vhpi_spelled(symbols, length);
            literal->label = (int32_t)strtol(symbols + length + 1, 0, 10);
            symbols += strcspn(symbols, " ");
            symbols += *symbols == ' ';
        }
        sx_vhpi_append(type, literal);
    }
    return type->first;
}

static int32_t sx_vhpi_count(const sx_item *item) {
    int32_t count = 0;
    for (; item; item = item->next) ++count;
    return count;
}

/* Handles. */

static sx_item sx_vhpi_tool = {.kind = vhpiToolK, .shape = SX_OTHER, .name = "siox"};

/* The entity of an instance, or its architecture, which Siox has not. */
static sx_item *sx_vhpi_unit(sx_item *of, vhpiClassKindT kind) {
    if (!of->unit) {
        const char *entity = sx_scope_entities[of->node->entry];
        of->unit = sx_vhpi_new(kind, SX_OTHER, of, of->node);
        of->unit->name = (char *)entity;
    }
    return of->unit;
}

vhpiHandleT vhpi_handle(vhpiOneToOneT type, vhpiHandleT reference) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(reference), *found = 0;
    if (type == vhpiRootInst) return sx_vhpi_handle(sx_vhpi_root());
    if (type == vhpiTool) return sx_vhpi_handle(&sx_vhpi_tool);
    if (!item) {
        sx_vhpi_fail("vhpi_handle", "no object is given");
        return 0;
    }
    int value = sx_vhpi_is_value(item), region = item->shape == SX_REGION;
    switch (type) {
    case vhpiType:
    case vhpiSubtype: found = sx_vhpi_type(item, 0); break;
    case vhpiBaseType: found = sx_vhpi_type(item, 1); break;
    case vhpiElemType:
    case vhpiElemSubtype: found = sx_vhpi_element_type(item); break;
    case vhpiPrefix: found = value && item->parent->shape != SX_REGION ? item->parent : 0; break;
    case vhpiParent: found = item->parent; break;
    case vhpiImmRegion:
        for (found = value ? item->parent : 0; found && found->shape != SX_REGION;)
            found = found->parent;
        break;
    case vhpiUpperRegion: found = region ? item->parent : 0; break;
    case vhpiDesignUnit: found = region ? sx_vhpi_unit(item, vhpiArchBodyK) : 0; break;
    case vhpiPrimaryUnit:
        found = item->kind == vhpiArchBodyK ? sx_vhpi_unit(item, vhpiEntityDeclK) : 0;
        break;
    default: break;
    }
    if (!found) sx_vhpi_fail_number("vhpi_handle for relation", type);
    return sx_vhpi_handle(found);
}

/* The letters of Siox names differ in case; VHDL's do not. */
static int sx_vhpi_same(const char *name, const char *other, size_t length, int exact) {
    if (strlen(name) != length) return 0;
    for (size_t at = 0; at < length; ++at) {
        unsigned char one = (unsigned char)name[at], two = (unsigned char)other[at];
        int letter = (one | 32) >= 'a' && (one | 32) <= 'z';
        if (one != two && (exact || !letter || (one ^ two) != 32)) return 0;
    }
    return 1;
}

/* The one part with this name, in its own case or else in any. */
static sx_item *sx_vhpi_part(sx_item *item, const char *name, size_t length) {
    sx_item *found = 0;
    if (item->shape != SX_REGION && item->shape != SX_RECORD) return 0;
    for (int exact = 1; exact >= 0; --exact)
        for (sx_item *part = sx_vhpi_parts(item); part; part = part->next) {
            if (!sx_vhpi_same(part->simple, name, length, exact)) continue;
            if (exact) return part;
            if (found) return 0;
            found = part;
        }
    return found;
}

static sx_item *sx_vhpi_find(sx_item *item, const char *name) {
    size_t length;
    for (; item && *name; name += length) {
        if (*name == '.' || *name == ':') {
            ++name;
            length = strcspn(name, ".:");
            sx_item *whole = sx_vhpi_part(item, name, length);
            if (!whole) {
                length = strcspn(name, ".:(");
                whole = sx_vhpi_part(item, name, length);
            }
            item = whole;
        } else if (*name == '(') {
            char *end;
            long label = strtol(name + 1, &end, 10);
            if (end == name + 1 || *end != ')') return 0;
            length = (size_t)(end + 1 - name);
            sx_item *part = item->shape == SX_REGION || item->shape == SX_RECORD ? 0 : sx_vhpi_parts(item);
            while (part && part->label != label) part = part->next;
            item = part;
        } else {
            return 0;
        }
    }
    return item;
}

vhpiHandleT vhpi_handle_by_name(const char *name, vhpiHandleT scope) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(scope), *found;
    const char *rest = name;
    if (item) {
        char *inner = sx_vhpi_join(":", name, "");
        found = sx_vhpi_find(item, inner);
        free(inner);
    } else {
        item = sx_vhpi_root();
        rest += *rest == ':';
        size_t length = strcspn(rest, ".:");
        found = sx_vhpi_same(item->name, rest, length, 0) ? sx_vhpi_find(item, rest + length) : 0;
    }
    if (!found) sx_vhpi_fail(name, "there is no such object");
    return sx_vhpi_handle(found);
}

vhpiHandleT vhpi_handle_by_index(vhpiOneToManyT type, vhpiHandleT parent, int32_t index) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(parent);
    sx_item *found = item && type == vhpiIndexedNames && index >= 0 ? sx_vhpi_at(item, index) : 0;
    if (!found) sx_vhpi_fail_number("vhpi_handle_by_index", index);
    return sx_vhpi_handle(found);
}

static int sx_vhpi_among(vhpiOneToManyT type, const sx_item *part) {
    switch (type) {
    case vhpiPortDecls: return part->kind == vhpiPortDeclK;
    case vhpiSigDecls: return part->kind == vhpiSigDeclK;
    case vhpiDecls: return part->kind == vhpiPortDeclK || part->kind == vhpiSigDeclK;
    case vhpiInternalRegions:
    case vhpiCompInstStmts: return part->kind == vhpiCompInstStmtK;
    case vhpiSelectedNames: return part->kind == vhpiSelectedNameK;
    case vhpiIndexedNames: return part->kind == vhpiIndexedNameK;
    default: return 1;
    }
}

static sx_item *sx_vhpi_arguments(void) {
    if (!sx_vhpi_tool.first)
        for (int at = 0; at < sx_serve_argc; ++at) {
            sx_item *argument = sx_vhpi_new(vhpiArgvK, SX_OTHER, &sx_vhpi_tool, 0);
            argument->name = sx_serve_argv[at];
            sx_vhpi_append(&sx_vhpi_tool, argument);
        }
    return sx_vhpi_tool.first;
}

vhpiHandleT vhpi_iterator(vhpiOneToManyT type, vhpiHandleT reference) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(reference), *first = 0;
    if (!item) {
        sx_vhpi_fail("vhpi_iterator", "no object is given");
        return 0;
    }
    if (type == vhpiConstraints) first = sx_vhpi_range(item);
    else if (type == vhpiEnumLiterals) first = sx_vhpi_literals(item);
    else if (type == vhpiArgvs && item == &sx_vhpi_tool) first = sx_vhpi_arguments();
    else if (item->shape == SX_REGION || sx_vhpi_is_value(item)) first = sx_vhpi_parts(item);
    size_t count = 0;
    for (sx_item *part = first; part; part = part->next) count += sx_vhpi_among(type, part) != 0;
    if (!count) return 0;
    sx_iterator *all = sx_vhpi_need(sizeof *all + count * sizeof *all->found);
    all->item.kind = vhpiIteratorK;
    all->item.shape = SX_OTHER;
    for (sx_item *part = first; part; part = part->next)
        if (sx_vhpi_among(type, part)) all->found[all->count++] = part;
    return sx_vhpi_handle(&all->item);
}

vhpiHandleT vhpi_scan(vhpiHandleT iterator) {
    sx_vhpi_enter();
    sx_iterator *all = (sx_iterator *)iterator;
    if (!all || all->item.kind != vhpiIteratorK) {
        sx_vhpi_fail("vhpi_scan", "not an iterator");
        return 0;
    }
    if (all->at < all->count) return sx_vhpi_handle(all->found[all->at++]);
    free(all);
    return 0;
}

int vhpi_compare_handles(vhpiHandleT one, vhpiHandleT other) {
    sx_vhpi_enter();
    return one == other;
}

/* One that ran and that no tool has a handle of is of no use. */
static void sx_vhpi_drop(sx_callback *callback) {
    if ((callback->ran || callback->removed) && !callback->running && !callback->kept) free(callback);
}

int vhpi_release_handle(vhpiHandleT object) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(object);
    if (!item) return 1;
    if (item->kind == vhpiIteratorK) free(item);
    else if (item->kind == vhpiCallbackK) {
        ((sx_callback *)item)->kept = 0;
        sx_vhpi_drop((sx_callback *)item);
    }
    return 0;
}

/* Properties. */

static int32_t sx_vhpi_clipped(int64_t number) {
    return number < INT32_MIN ? INT32_MIN : number > INT32_MAX ? INT32_MAX : (int32_t)number;
}

/* Whether `item` has the property, which is then in `*found`. */
static int sx_vhpi_property(vhpiIntPropertyT property, sx_item *item, int32_t *found) {
    int type = sx_vhpi_is_type(item), value = sx_vhpi_is_value(item);
    sx_item *of = type ? item->parent : item;
    int range = item->kind == vhpiIntRangeK, literal = item->kind == vhpiEnumLiteralK;
    int64_t left = range ? sx_vhpi_bound(item, 0) : 0, right = range ? sx_vhpi_bound(item, 1) : 0;
    /* The only empty array is one of no elements, `0 to -1`. */
    int empty = range && item->parent->parent->shape == SX_ARRAY_OF && !item->parent->parent->first;
    switch (property) {
    case vhpiKindP: *found = item->kind; return 1;
    case vhpiSizeP:
        *found = range ? sx_vhpi_clipped(empty ? 0 : llabs(right - left) + 1) : sx_vhpi_size(of);
        return range || type || value;
    case vhpiIsScalarP: *found = of->shape == SX_SCALAR; return type || value;
    case vhpiIsCompositeP: *found = of->shape != SX_SCALAR; return type || value;
    case vhpiIsUnconstrainedP:
        *found = range ? sx_vhpi_is_open(item) : item->kind == vhpiArrayTypeDeclK;
        return range || type;
    case vhpiLeftBoundP: *found = sx_vhpi_clipped(left); return range && !sx_vhpi_is_open(item);
    case vhpiRightBoundP: *found = sx_vhpi_clipped(right); return range && !sx_vhpi_is_open(item);
    case vhpiIsUpP: *found = empty || left <= right; return range && !sx_vhpi_is_open(item);
    case vhpiIsNullP: *found = empty; return range;
    case vhpiIsDiscreteP: *found = 1; return range;
    case vhpiNumDimensionsP: *found = 1; return item->kind == vhpiArrayTypeDeclK;
    case vhpiNumFieldsP:
        *found = item->kind == vhpiRecordTypeDeclK ? sx_vhpi_count(sx_vhpi_parts(of)) : 0;
        return item->kind == vhpiRecordTypeDeclK;
    case vhpiNumLiteralsP:
        *found = sx_vhpi_count(sx_vhpi_literals(item));
        return item->kind == vhpiEnumTypeDeclK;
    case vhpiPositionP:
        *found = 0;
        for (sx_item *at = literal ? item->parent->first : item; at != item; at = at->next) ++*found;
        return literal;
    case vhpiModeP:
        *found = vhpiInMode + (int32_t)item->direction - 1;
        return item->kind == vhpiPortDeclK && item->direction;
    case vhpiBaseIndexP:
        *found = 0;
        if (item->kind != vhpiIndexedNameK) return 0;
        for (sx_item *at = item->parent->first; at != item; at = at->next) ++*found;
        return 1;
    case vhpiArgcP: *found = sx_serve_argc; return item == &sx_vhpi_tool;
    }
    return 0;
}

int32_t vhpi_get(vhpiIntPropertyT property, vhpiHandleT object) {
    sx_vhpi_enter();
    int32_t found;
    if (object && sx_vhpi_property(property, sx_vhpi_item(object), &found)) return found;
    sx_vhpi_fail_number("vhpi_get of property", property);
    return vhpiUndefined;
}

static const char *sx_vhpi_kind_name(vhpiClassKindT kind) {
    switch (kind) {
    case vhpiArchBodyK: return "vhpiArchBodyK";
    case vhpiArgvK: return "vhpiArgvK";
    case vhpiArrayTypeDeclK: return "vhpiArrayTypeDeclK";
    case vhpiCallbackK: return "vhpiCallbackK";
    case vhpiCompInstStmtK: return "vhpiCompInstStmtK";
    case vhpiEntityDeclK: return "vhpiEntityDeclK";
    case vhpiEnumLiteralK: return "vhpiEnumLiteralK";
    case vhpiEnumTypeDeclK: return "vhpiEnumTypeDeclK";
    case vhpiFloatTypeDeclK: return "vhpiFloatTypeDeclK";
    case vhpiIndexedNameK: return "vhpiIndexedNameK";
    case vhpiIntRangeK: return "vhpiIntRangeK";
    case vhpiIntTypeDeclK: return "vhpiIntTypeDeclK";
    case vhpiIteratorK: return "vhpiIteratorK";
    case vhpiPortDeclK: return "vhpiPortDeclK";
    case vhpiRecordTypeDeclK: return "vhpiRecordTypeDeclK";
    case vhpiRootInstK: return "vhpiRootInstK";
    case vhpiSelectedNameK: return "vhpiSelectedNameK";
    case vhpiSigDeclK: return "vhpiSigDeclK";
    case vhpiSubtypeDeclK: return "vhpiSubtypeDeclK";
    case vhpiToolK: return "vhpiToolK";
    }
    return 0;
}

const unsigned char *vhpi_get_str(vhpiStrPropertyT property, vhpiHandleT object) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(object);
    const char *found = 0;
    if (item) switch (property) {
        case vhpiKindStrP: found = sx_vhpi_kind_name(item->kind); break;
        case vhpiNameP:
        case vhpiCaseNameP: found = item->name; break;
        case vhpiFullNameP:
        case vhpiFullCaseNameP: found = item->full; break;
        case vhpiDefNameP:
            found = item->shape == SX_REGION ? sx_scope_entities[item->node->entry] : 0;
            break;
        case vhpiStrValP:
            found = item->kind == vhpiEnumLiteralK || item->kind == vhpiArgvK ? item->name : 0;
            break;
        case vhpiToolVersionP: found = item == &sx_vhpi_tool ? sx_compiler_version : 0; break;
        case vhpiFileNameP:
        case vhpiUnitNameP: break;
        }
    if (!found) sx_vhpi_fail_number("vhpi_get_str of property", property);
    return (const unsigned char *)found;
}

vhpiPhysT vhpi_get_phys(vhpiPhysPropertyT property, vhpiHandleT object) {
    (void)object;
    sx_vhpi_enter();
    /* A femtosecond, which is VHDL's too. */
    if (property != vhpiResolutionLimitP) sx_vhpi_fail_number("vhpi_get_phys of property", property);
    return (vhpiPhysT){.low = property == vhpiResolutionLimitP};
}

/* Values. */

/* The number of the state a character stands for, as VHDL has them. */
static uint32_t sx_vhpi_state(const sx_item *item, char symbol) {
    const char *states = strlen(sx_vhpi_symbols(item)) > 2 ? sx_vhpi_logic : sx_vhpi_symbols(item);
    return (uint32_t)(strchr(states, symbol) - states);
}

/* 0 where the type has no such value. A tool may give a `bit` the numbers that
 * '0' and '1' have in `std_ulogic`, as cocotb does. */
static char sx_vhpi_symbol(const sx_item *item, uint32_t state) {
    const char *states = sx_vhpi_symbols(item);
    if (strlen(states) > 2) states = sx_vhpi_logic;
    else if (sx_vhpi_is_bit(item) && state > 1) state -= 2;
    return state < strlen(states) ? states[state] : 0;
}

/* The characters of all elements, the leftmost first. */
static char *sx_vhpi_characters(const sx_item *item) {
    static char *text;
    static size_t room;
    size_t length = sx_serve_length(item->node);
    if (length >= room) {
        free(text);
        text = sx_vhpi_need(room = length + 1);
    }
    sx_serve_get(item->node, text);
    text[length] = 0;
    return text;
}

static vhpiFormatT sx_vhpi_format(const sx_item *item) {
    int vector = item->shape == SX_VECTOR;
    switch (sx_vhpi_values(item)) {
    case SX_REAL: return vhpiRealVal;
    case SX_ENUM:
        return sx_vhpi_count(sx_vhpi_literals(sx_vhpi_type((sx_item *)item, 1))) > 256
                   ? vhpiEnumVal
                   : vhpiSmallEnumVal;
    case SX_SYMBOLS: break;
    default: return vhpiIntVal;
    }
    if (sx_vhpi_is_logic(item)) return vector ? vhpiLogicVecVal : vhpiLogicVal;
    return vector ? vhpiSmallEnumVecVal : vhpiSmallEnumVal;
}

/* The literal an enum has now: its position is the value. */
static const sx_item *sx_vhpi_variant(sx_item *item, int64_t *position) {
    uint64_t code = sx_serve_get_word(item->node);
    *position = 0;
    const sx_item *literal = sx_vhpi_literals(sx_vhpi_type(item, 1));
    for (; literal && (uint64_t)literal->label != code; literal = literal->next) ++*position;
    return literal;
}

/* Text for the buffer of a tool. 0, or the size it has to have. */
static int sx_vhpi_tell(vhpiValueT *value, const char *text) {
    size_t length = strlen(text) + 1;
    if (value->bufSize < length) return (int)length;
    memcpy(value->value.str, text, length);
    value->numElems = (int32_t)length - 1;
    return 0;
}

static int sx_vhpi_wrong_format(const sx_item *item, vhpiFormatT format) {
    char why[64];
    snprintf(why, sizeof why, "its value has no format %d", (int)format);
    sx_vhpi_fail(item->full, why);
    return -1;
}

static int sx_vhpi_get_vector(const sx_item *item, vhpiValueT *value) {
    const char *text = sx_vhpi_characters(item);
    size_t count = strlen(text), each = value->format == vhpiSmallEnumVecVal ? 1 : sizeof(uint32_t);
    if (value->format != vhpiLogicVecVal && value->format != vhpiEnumVecVal && each > 1)
        return sx_vhpi_wrong_format(item, value->format);
    value->numElems = (int32_t)count;
    if (value->bufSize < count * each) return (int)(count * each);
    for (size_t at = 0; at < count; ++at) {
        uint32_t state = sx_vhpi_state(item, text[at]);
        if (each == 1) value->value.smallenumvs[at] = (unsigned char)state;
        else value->value.enumvs[at] = state;
    }
    return 0;
}

int vhpi_get_value(vhpiHandleT object, vhpiValueT *value) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(object);
    if (!sx_vhpi_is_whole(item)) {
        sx_vhpi_fail(item && item->full ? item->full : "vhpi_get_value", "it has no value as a whole");
        return -1;
    }
    uint32_t values = sx_vhpi_values(item);
    if (value->format == vhpiObjTypeVal) value->format = sx_vhpi_format(item);
    if (value->format == vhpiBinStrVal && values == SX_SYMBOLS && sx_vhpi_is_logic(item))
        return sx_vhpi_tell(value, sx_vhpi_characters(item));
    int64_t number = 0;
    const char *name = 0;
    if (values == SX_REAL) {
        if (value->format != vhpiRealVal) return sx_vhpi_wrong_format(item, value->format);
        uint64_t word = sx_serve_get_word(item->node);
        memcpy(&value->value.real, &word, sizeof word);
        return 0;
    }
    if (values == SX_ENUM) {
        const sx_item *literal = sx_vhpi_variant(item, &number);
        name = literal ? literal->name : "";
    } else if (values == SX_SYMBOLS) {
        name = sx_vhpi_characters(item);
        if (item->shape == SX_SCALAR) {
            number = sx_vhpi_state(item, *name);
            if (!sx_vhpi_is_logic(item)) name = number ? "TRUE" : "FALSE";
        }
        if (value->format != vhpiStrVal && item->shape == SX_VECTOR)
            return sx_vhpi_get_vector(item, value);
    } else {
        number = (int64_t)sx_serve_get_word(item->node);
    }
    if (value->format == vhpiStrVal && name) return sx_vhpi_tell(value, name);
    switch (value->format) {
    case vhpiLogicVal:
    case vhpiEnumVal:
        if (!name) break;
        value->value.enumv = (uint32_t)number;
        return 0;
    case vhpiSmallEnumVal:
        if (!name || number > 255) break;
        value->value.smallenumv = (unsigned char)number;
        return 0;
    case vhpiIntVal:
        if (number != (int32_t)number) {
            sx_vhpi_fail(item->full, "its value does not fit in 32 bits; read it as vhpiLongIntVal");
            return -1;
        }
        value->value.intg = (int32_t)number;
        return 0;
    case vhpiLongIntVal: value->value.longintg = number; return 0;
    default: break;
    }
    return sx_vhpi_wrong_format(item, value->format);
}

static const char sx_vhpi_no_format[] = "its type has no value of this format";
static const char sx_vhpi_no_value[] = "its type has no such value";

/* Put the states or characters of all elements. */
static const char *sx_vhpi_put_symbols(sx_item *item, const vhpiValueT *value, sx_put_how how) {
    size_t length = sx_serve_length(item->node), count = value->bufSize;
    int text = value->format == vhpiBinStrVal || value->format == vhpiStrVal;
    if (text) count = count ? count - 1 : 0;
    else if (value->format == vhpiLogicVecVal || value->format == vhpiEnumVecVal)
        count /= sizeof *value->value.enumvs;
    else if (value->format != vhpiSmallEnumVecVal)
        return sx_vhpi_no_format;
    if (count != length) return "the value has another number of elements";
    char *symbols = sx_vhpi_need(length + 1);
    const char *error = 0;
    for (size_t at = 0; at < length && !error; ++at) {
        symbols[at] = text ? (char)value->value.str[at]
                           : sx_vhpi_symbol(item, value->format == vhpiSmallEnumVecVal
                                                      ? value->value.smallenumvs[at]
                                                      : value->value.enumvs[at]);
        if (!symbols[at]) error = sx_vhpi_no_value;
    }
    if (!error) error = sx_serve_put(item->node, symbols, how);
    free(symbols);
    return error;
}

static const char *sx_vhpi_put(sx_item *item, const vhpiValueT *value, sx_put_how how) {
    uint32_t values = sx_vhpi_values(item);
    if (how == SX_PUT_RELEASE)
        return values == SX_SYMBOLS
                   ? sx_serve_put(item->node, sx_vhpi_characters(item), how)
                   : sx_serve_put_word(item->node, sx_serve_get_word(item->node), how);
    if (!value) return "no value is given";
    if (values == SX_REAL) {
        uint64_t word;
        if (value->format != vhpiRealVal) return sx_vhpi_no_format;
        memcpy(&word, &value->value.real, sizeof word);
        return sx_serve_put_word(item->node, word, how);
    }
    int64_t number;
    int named = values == SX_SYMBOLS || values == SX_ENUM;
    switch (value->format) {
    case vhpiLogicVal:
    case vhpiEnumVal: number = value->value.enumv; break;
    case vhpiSmallEnumVal: number = value->value.smallenumv; break;
    case vhpiIntVal: number = value->value.intg; break;
    case vhpiLongIntVal: number = value->value.longintg; break;
    default: return values == SX_SYMBOLS ? sx_vhpi_put_symbols(item, value, how) : sx_vhpi_no_format;
    }
    if (item->shape == SX_VECTOR || (!named && value->format != vhpiIntVal &&
                                     value->format != vhpiLongIntVal))
        return sx_vhpi_no_format;
    if (!named) return sx_serve_put_word(item->node, (uint64_t)number, how);
    if (number < 0 || number > UINT32_MAX) return sx_vhpi_no_value;
    if (values == SX_SYMBOLS) {
        char symbol[] = {sx_vhpi_symbol(item, (uint32_t)number), 0};
        return *symbol ? sx_serve_put(item->node, symbol, how) : sx_vhpi_no_value;
    }
    const sx_item *literal = sx_vhpi_literals(sx_vhpi_type(item, 1));
    while (literal && number-- > 0) literal = literal->next;
    return literal ? sx_serve_put_word(item->node, (uint64_t)literal->label, how) : sx_vhpi_no_value;
}

int vhpi_put_value(vhpiHandleT object, vhpiValueT *value, vhpiPutValueModeT mode) {
    sx_vhpi_enter();
    sx_item *item = sx_vhpi_item(object);
    const char *name = item && item->full ? item->full : "vhpi_put_value", *error;
    if (!sx_vhpi_is_whole(item)) {
        sx_vhpi_fail(name, "it has no value as a whole");
        return 1;
    }
    switch (mode) {
    case vhpiDepositPropagate: error = sx_vhpi_put(item, value, SX_PUT_DEPOSIT); break;
    case vhpiForcePropagate: error = sx_vhpi_put(item, value, SX_PUT_FORCE); break;
    case vhpiRelease: error = sx_vhpi_put(item, value, SX_PUT_RELEASE); break;
    default: error = "a value that does not propagate is not supported for a signal";
    }
    if (!error) return 0;
    sx_vhpi_fail(name, error);
    sx_serve_refuse(name, error);
    return 1;
}

/* Time and control. */

static vhpiTimeT sx_vhpi_time(uint64_t time) {
    return (vhpiTimeT){.high = (int32_t)(time >> 32), .low = (uint32_t)time};
}

void vhpi_get_time(vhpiTimeT *time, long *cycles) {
    sx_vhpi_enter();
    if (time) *time = sx_vhpi_time(sx_serve_now());
    if (cycles) *cycles = (long)sx_serve_cycle();
}

int vhpi_control(vhpiSimControlT command, ...) {
    sx_vhpi_enter();
    /* There is nobody to go on after a stop. */
    if (command == vhpiFinish || command == vhpiStop) {
        sx_serve_stop();
        return 0;
    }
    sx_vhpi_fail_number("vhpi_control", command);
    return 1;
}

int vhpi_printf(const char *format, ...) {
    va_list arguments;
    va_start(arguments, format);
    int length = vprintf(format, arguments);
    va_end(arguments);
    return length;
}

int vhpi_assert(vhpiSeverityT severity, const char *format, ...) {
    char message[256];
    va_list arguments;
    sx_vhpi_enter();
    va_start(arguments, format);
    vsnprintf(message, sizeof message, format, arguments);
    va_end(arguments);
    /* A failure ends a simulation of VHDL. */
    if (severity > vhpiError) sx_serve_fail(message);
    else
        fprintf(stderr, "%s: %s: %s\n", sx_outside_name,
                severity == vhpiError     ? "error"
                : severity == vhpiWarning ? "warning"
                                          : "note",
                message);
    return 0;
}

/* Callbacks. */

static void sx_vhpi_run(sx_call *call) {
    sx_callback *callback = call->own;
    vhpiCbDataT data = callback->data;
    vhpiTimeT time = sx_vhpi_time(sx_serve_now());
    if (data.time) data.time = &time;
    callback->running = 1;
    data.cb_rtn(&data);
    callback->running = 0;
    if (callback->again && !callback->removed) {
        call->again = 1;
        if (call->when == SX_WHEN_DUE) call->time = sx_serve_now() + callback->delay;
        return;
    }
    callback->ran = callback->ran || call->when != SX_WHEN_CHANGED;
    sx_vhpi_drop(callback);
}

vhpiHandleT vhpi_register_cb(vhpiCbDataT *data, int32_t flags) {
    sx_vhpi_enter();
    sx_when when;
    sx_item *item = 0;
    uint64_t delay = 0;
    int again = 0;
    switch (data->reason) {
    case vhpiCbValueChange:
        when = SX_WHEN_CHANGED;
        item = sx_vhpi_item(data->obj);
        if (sx_vhpi_is_whole(item)) break;
        sx_vhpi_fail("vhpi_register_cb", "only a value as a whole can change");
        return 0;
    case vhpiCbRepAfterDelay: again = 1; /* fall through */
    case vhpiCbAfterDelay:
        when = SX_WHEN_DUE;
        if (data->time) delay = (uint64_t)(uint32_t)data->time->high << 32 | data->time->low;
        if (data->time && (delay || !again)) break;
        sx_vhpi_fail("vhpi_register_cb", "no delay is given");
        return 0;
    case vhpiCbRepNextTimeStep: again = 1; /* fall through */
    case vhpiCbNextTimeStep: when = SX_WHEN_NEXT_TIME; break;
    case vhpiCbRepEndOfProcesses: again = 1; /* fall through */
    case vhpiCbEndOfProcesses: when = SX_WHEN_PROCESSED; break;
    case vhpiCbRepLastKnownDeltaCycle: again = 1; /* fall through */
    case vhpiCbLastKnownDeltaCycle: when = SX_WHEN_SETTLED; break;
    case vhpiCbRepEndOfTimeStep: again = 1; /* fall through */
    case vhpiCbEndOfTimeStep: when = SX_WHEN_READ_ONLY; break;
    case vhpiCbStartOfSimulation: when = SX_WHEN_STARTED; break;
    case vhpiCbEndOfSimulation: when = SX_WHEN_ENDED; break;
    default:
        sx_vhpi_fail_number("vhpi_register_cb for reason", data->reason);
        return 0;
    }
    sx_callback *callback = sx_vhpi_need(sizeof *callback);
    callback->item.kind = vhpiCallbackK;
    callback->item.shape = SX_OTHER;
    callback->data = *data;
    callback->delay = delay;
    callback->again = again;
    callback->kept = flags & vhpiReturnCb;
    callback->call = sx_serve_call(when, item ? item->node : 0,
                                   when == SX_WHEN_DUE ? sx_serve_now() + delay : 0, sx_vhpi_run,
                                   callback);
    return callback->kept ? sx_vhpi_handle(&callback->item) : 0;
}

/* The handle goes with it. */
int vhpi_remove_cb(vhpiHandleT handle) {
    sx_vhpi_enter();
    sx_callback *callback = (sx_callback *)handle;
    if (!callback || callback->item.kind != vhpiCallbackK) {
        sx_vhpi_fail("vhpi_remove_cb", "not a callback");
        return 1;
    }
    if (!callback->ran && !callback->removed) sx_serve_remove(callback->call);
    callback->removed = 1;
    callback->kept = 0;
    sx_vhpi_drop(callback);
    return 0;
}
