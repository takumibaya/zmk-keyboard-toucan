/*
 * Touch gestures of the left half (src/touch_gestures.c): parameters and their stored copy,
 * used by the Studio RPC (src/gesture_rpc.c) and the on/off key (&tgs).
 *
 * Parameters may change from any thread; the input thread picks a change up with the next
 * trackpad event.
 *
 * SPDX-License-Identifier: MIT
 */

#pragma once

#include <stdbool.h>
#include <stdint.h>

/* Settings key of the stored parameters (one versioned record). */
#define TOUCAN_SETTINGS_GESTURE "tcn/gst"

/* Numeric parameters: X(name, min, max, default). Lengths: `move` and `step` in sensor counts
 * (about 47 per mm), corner_size / edge_* / right_margin in 0.1 mm. 0 turns the ones that allow
 * it off. Stored in this order: append only.
 * right_margin widens the corner and edge zones of the right side, where the keys next to the pad
 * keep the finger away from its edge. flick_ms is the longest time for 6 mm of a flick. */
#define TCN_GESTURE_NUMBERS(X)                                                                     \
    X(tap_ms, 60, 350, 170)                                                                        \
    X(tap_move, 0, 255, 44)                                                                        \
    X(drag_ms, 100, 500, 200)                                                                      \
    X(swipe_move, 40, 800, 150)                                                                    \
    X(zoom_step, 10, 300, 60)                                                                      \
    X(rotate_step, 5, 90, 20)                                                                      \
    X(long_press_ms, 200, 1500, 500)                                                               \
    X(corner_size, 30, 150, 80)                                                                    \
    X(edge_width, 10, 100, 40)                                                                     \
    X(edge_step, 10, 200, 50)                                                                      \
    X(guard_ms, 0, 1000, 0)                                                                        \
    X(slow_percent, 0, 100, 0)                                                                     \
    X(cursor_inertia, 0, 100, 0)                                                                   \
    X(scroll_inertia, 0, 100, 0)                                                                   \
    X(flick_ms, 20, 200, 60)                                                                       \
    X(right_margin, 0, 120, 50)

/* On/off parameters: X(name, default). three_finger_drag replaces the three-finger swipe.
 * Stored in this order: append only. */
#define TCN_GESTURE_FLAGS(X)                                                                       \
    X(tap, true)                                                                                   \
    X(two_finger_tap, true)                                                                        \
    X(three_finger_tap, true)                                                                      \
    X(two_finger_double_tap, false)                                                                \
    X(long_press, false)                                                                           \
    X(drag, true)                                                                                  \
    X(scroll, true)                                                                                \
    X(scroll_reverse, false)                                                                       \
    X(zoom, true)                                                                                  \
    X(rotate, false)                                                                               \
    X(swipe, false)                                                                                \
    X(three_finger_drag, false)                                                                    \
    X(corner_tap, false)                                                                           \
    X(corner_swipe, false)                                                                         \
    X(edge, false)                                                                                 \
    X(tiptap, false)                                                                               \
    X(flick, false)

/* One complete set of gesture parameters (TouchGestureParams in studio.proto). */
struct tcn_gesture_params {
#define TCN_FIELD(name, lo, hi, def) uint16_t name;
    TCN_GESTURE_NUMBERS(TCN_FIELD)
#undef TCN_FIELD
#define TCN_FIELD(name, def) bool name;
    TCN_GESTURE_FLAGS(TCN_FIELD)
#undef TCN_FIELD
};

/* Actions are bindings of the keymap at positions after the keys, so that every layer can have
 * its own and the keymap editor handles them. Stored by position: append only. */
enum tcn_gesture_slot {
    TCN_SLOT_TAP1,
    TCN_SLOT_TAP2,
    TCN_SLOT_TAP3,
    TCN_SLOT_DOUBLE_TAP2,
    TCN_SLOT_LONG_PRESS,
    TCN_SLOT_SWIPE_LEFT,
    TCN_SLOT_SWIPE_UP,
    TCN_SLOT_SWIPE_DOWN,
    TCN_SLOT_SWIPE_RIGHT,
    TCN_SLOT_PINCH_IN,
    TCN_SLOT_PINCH_OUT,
    TCN_SLOT_ROTATE_CW,
    TCN_SLOT_ROTATE_CCW,
    TCN_SLOT_CORNER_TAP, /* top left, top right, bottom left, bottom right */
    TCN_SLOT_CORNER_SWIPE = TCN_SLOT_CORNER_TAP + 4,
    TCN_SLOT_EDGE = TCN_SLOT_CORNER_SWIPE + 4, /* top l r, bottom l r, left u d, right u d */
    TCN_SLOT_TIPTAP_LEFT = TCN_SLOT_EDGE + 8,
    TCN_SLOT_TIPTAP_RIGHT,
    TCN_SLOT_FLICK_LEFT, /* fingers move left */
    TCN_SLOT_FLICK_RIGHT,
    TCN_SLOT_COUNT,
};

/* Keymap position of the first slot. */
#define TCN_GESTURE_FIRST_POSITION (ZMK_KEYMAP_LEN - TCN_SLOT_COUNT)

bool tcn_gestures_params_equal(const struct tcn_gesture_params *a,
                               const struct tcn_gesture_params *b);

/* The parameters in effect and the stored ones (defaults while nothing is stored). */
void tcn_gestures_get(struct tcn_gesture_params *current, struct tcn_gesture_params *saved);

/* Replace the parameters in effect (RAM only); the caller has validated them. */
void tcn_gestures_set(const struct tcn_gesture_params *params);

/* Store the parameters in effect. */
int tcn_gestures_save(void);

/* Put the stored parameters back in effect. */
void tcn_gestures_discard(void);

/* Defaults in effect and stored (the record is erased). */
int tcn_gestures_restore_defaults(void);

/* On/off key: TGS_ON turns tap and two_finger_tap on, TGS_OFF turns both off, TGS_TOG turns both
 * off when either is on and on otherwise (dt-bindings/toucan/touch_gestures.h). Only these flags
 * change, in effect and stored (written right away); the other parameters and any other unsaved
 * change stay as they are. Returns -EINVAL for an unknown op or the settings error. */
int tcn_gestures_switch(uint32_t op);
