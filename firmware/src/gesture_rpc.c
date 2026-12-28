/*
 * Touch gesture settings over toucan__studio (TouchGesture* in proto/toucan/studio.proto).
 * The parameters and their stored copy live in src/touch_gestures.c (the &tgs key changes them
 * too); this file validates requests and converts between the module and the protocol.
 *
 * SPDX-License-Identifier: MIT
 */

#include <errno.h>

#include <zephyr/logging/log.h>
#include <zephyr/sys/util.h>
#include <zmk/behavior.h>
#include <zmk/matrix.h>

#include <toucan/studio_rpc.h>
#include <toucan/touch_gestures.h>

LOG_MODULE_DECLARE(toucan_studio, CONFIG_ZMK_LOG_LEVEL);

/* The flags of TCN_GESTURE_FLAGS that TouchGestureParams carries as bool fields (protocol 4). */
#define TCN_GESTURE_NAMED_FLAGS(X)                                                                 \
    X(tap)                                                                                         \
    X(two_finger_tap)                                                                              \
    X(scroll)                                                                                      \
    X(scroll_reverse)                                                                              \
    X(zoom)                                                                                        \
    X(swipe)                                                                                       \
    X(drag)

/* The other flags ride in TouchGestureParams.extra, one bit each in TCN_GESTURE_FLAGS order. */
#define TCN_GESTURE_EXTRA_FLAGS(X)                                                                 \
    X(three_finger_tap)                                                                            \
    X(two_finger_double_tap)                                                                       \
    X(long_press)                                                                                  \
    X(rotate)                                                                                      \
    X(three_finger_drag)                                                                           \
    X(corner_tap)                                                                                  \
    X(corner_swipe)                                                                                \
    X(edge)                                                                                        \
    X(tiptap)                                                                                      \
    X(flick)

enum tcn_extra_bit {
#define X(name) TCN_EXTRA_##name,
    TCN_GESTURE_EXTRA_FLAGS(X)
#undef X
    TCN_EXTRA_COUNT,
};

#define TCN_EXTRA_MASK ((1u << TCN_EXTRA_COUNT) - 1)

enum tcn_flag_count {
#define X(name, def) TCN_FLAG_##name,
    TCN_GESTURE_FLAGS(X)
#undef X
    TCN_FLAG_COUNT,
};

BUILD_ASSERT(TCN_FLAG_COUNT == 17, "a new gesture flag needs a proto field");
BUILD_ASSERT(TCN_EXTRA_COUNT == 10, "TouchGestureParams.extra has one bit per extra flag");

static bool in_range(uint32_t value, uint32_t min, uint32_t max) {
    return value >= min && value <= max;
}

/* 0, or the TouchGestureParams field number of the first value that is rejected with *code. */
static uint8_t validate(const toucan_studio_TouchGestureParams *p, toucan_studio_ErrorCode *code) {
    *code = toucan_studio_ErrorCode_ERROR_CODE_OUT_OF_RANGE;
#define CHECK(field, lo, hi, def)                                                                  \
    if (!in_range(p->field, lo, hi)) {                                                             \
        return toucan_studio_TouchGestureParams_##field##_tag;                                     \
    }
    TCN_GESTURE_NUMBERS(CHECK)
#undef CHECK
    if (p->extra & ~TCN_EXTRA_MASK) {
        return toucan_studio_TouchGestureParams_extra_tag;
    }
    if (p->rim) {
        *code = toucan_studio_ErrorCode_ERROR_CODE_NOT_SUPPORTED;
        return toucan_studio_TouchGestureParams_rim_tag;
    }
    return 0;
}

static toucan_studio_TouchGestureParams to_proto(const struct tcn_gesture_params *p) {
    toucan_studio_TouchGestureParams out = {0};
#define X(name) out.name = p->name;
    TCN_GESTURE_NAMED_FLAGS(X)
#undef X
#define X(name, lo, hi, def) out.name = p->name;
    TCN_GESTURE_NUMBERS(X)
#undef X
#define X(name) out.extra |= p->name ? BIT(TCN_EXTRA_##name) : 0;
    TCN_GESTURE_EXTRA_FLAGS(X)
#undef X
    return out;
}

void tcn_gesture_info(toucan_studio_Response *resp) {
    resp->which_result = toucan_studio_Response_touch_gesture_info_tag;
    toucan_studio_TouchGestureInfo *info = &resp->result.touch_gesture_info;
    *info = (toucan_studio_TouchGestureInfo)toucan_studio_TouchGestureInfo_init_zero;
#define RANGE(field, lo, hi, def)                                                                  \
    info->has_##field = true;                                                                      \
    info->field = (toucan_studio_Range){.min = lo, .max = hi};
    TCN_GESTURE_NUMBERS(RANGE)
#undef RANGE
    info->tap = true;
    info->multi_touch = true;
    info->drag = true;
    info->first_position = TCN_GESTURE_FIRST_POSITION;
    info->slots = TCN_SLOT_COUNT;
    info->extra = TCN_EXTRA_MASK;
    info->switch_behavior_id =
        zmk_behavior_get_local_id(DEVICE_DT_GET(DT_INST(0, toucan_behavior_gesture_switch))->name);
}

void tcn_gesture_get(toucan_studio_Response *resp) {
    struct tcn_gesture_params current, saved;
    tcn_gestures_get(&current, &saved);
    resp->which_result = toucan_studio_Response_touch_gesture_settings_tag;
    resp->result.touch_gesture_settings = (toucan_studio_TouchGestures){
        .has_current = true,
        .current = to_proto(&current),
        .has_saved = true,
        .saved = to_proto(&saved),
        .unsaved = !tcn_gestures_params_equal(&current, &saved),
    };
}

void tcn_gesture_set(const toucan_studio_SetTouchGestureRequest *req,
                     toucan_studio_Response *resp) {
    if (!req->has_params) {
        tcn_rpc_error(resp, tcn_rpc_errno_to_code(-EINVAL), 0, 0);
        return;
    }
    toucan_studio_ErrorCode code;
    uint8_t field = validate(&req->params, &code);
    if (field) {
        tcn_rpc_error(resp, code, field, 0);
        return;
    }
    struct tcn_gesture_params params = {0};
#define X(name) params.name = req->params.name;
    TCN_GESTURE_NAMED_FLAGS(X)
#undef X
#define X(name, lo, hi, def) params.name = req->params.name;
    TCN_GESTURE_NUMBERS(X)
#undef X
#define X(name) params.name = (req->params.extra & BIT(TCN_EXTRA_##name)) != 0;
    TCN_GESTURE_EXTRA_FLAGS(X)
#undef X
    tcn_gestures_set(&params);
    tcn_gesture_get(resp);
}

bool tcn_gesture_unsaved(void) {
    struct tcn_gesture_params current, saved;
    tcn_gestures_get(&current, &saved);
    return !tcn_gestures_params_equal(&current, &saved);
}

int tcn_gesture_save(void) { return tcn_gestures_save(); }

int tcn_gesture_discard(void) {
    tcn_gestures_discard();
    return 0;
}

int tcn_gesture_restore_defaults(void) { return tcn_gestures_restore_defaults(); }
