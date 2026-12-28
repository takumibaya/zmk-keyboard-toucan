/*
 * Touch gestures of the left half for the right half's multi-touch trackpad (TPS43).
 *
 * The trackpad listener uses this node (toucan,input-gestures) as its `device`. Every event of
 * the source device (the right half's split proxy) is handled here on the input thread. Touch
 * state and cursor movement go to the listeners of this node, scroll and the button of a
 * three-finger drag to those of output-device, away from the cursor processors. Every other
 * gesture presses a keymap position after the keys (enum tcn_gesture_slot).
 *
 * The trackpad judges nothing. It reports BTN_TOUCH, the position of every finger (one
 * INPUT_EV_MSC event each, the last one with sync) and, for a single finger, REL_X / REL_Y.
 * Its relative movement is undefined for several fingers.
 *
 * A touch lasts from the first finger down to the last one up. It starts as MODE_CURSOR (or
 * MODE_ZONE in a corner or at an edge) and changes with the number and movement of the fingers.
 * A gesture of several fingers stays until the touch ends, so lifting them one by one or two
 * fingers merging for a moment does nothing else.
 *
 * Tap-drag (`drag`): the button of a tap stays down for drag_ms. A touch that starts meanwhile
 * keeps it down: released as a tap it makes a double click, otherwise it drags until the finger
 * lifts. Movement is held back while that is undecided.
 *
 * Timers only post a marker event of the source device, so all touch state belongs to the
 * input thread. The right half's disconnect does the same: its release never arrives.
 *
 * Parameters: the ones in effect (`live`) and the stored ones (`saved`, settings key tcn/gst)
 * change only under params_mutex, from the Studio RPC thread or the &tgs key.
 *
 * SPDX-License-Identifier: MIT
 */

#define DT_DRV_COMPAT toucan_input_gestures

#include <stdlib.h>
#include <string.h>

#include <zephyr/device.h>
#include <zephyr/dt-bindings/input/input-event-codes.h>
#include <zephyr/input/input.h>
#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>
#include <zephyr/settings/settings.h>
#include <zephyr/spinlock.h>
#include <zephyr/sys/atomic.h>
#include <zephyr/sys/iterable_sections.h>

#include <dt-bindings/toucan/touch_gestures.h>
#include <zmk/event_manager.h>
#include <zmk/events/battery_state_changed.h>
#include <zmk/events/position_state_changed.h>
#include <zmk/keymap.h>
#include <zmk/matrix.h>

#include <toucan/touch_gestures.h>

LOG_MODULE_REGISTER(toucan_gestures, CONFIG_ZMK_LOG_LEVEL);

BUILD_ASSERT(DT_NUM_INST_STATUS_OKAY(DT_DRV_COMPAT) == 1,
             "one toucan,input-gestures node: its parameters are global");
BUILD_ASSERT(ZMK_KEYMAP_LEN > TCN_SLOT_COUNT, "the matrix transform lacks the gesture positions");

#define NODE DT_DRV_INST(0)
#define SELF DEVICE_DT_GET(NODE)
#define SOURCE DEVICE_DT_GET(DT_PHANDLE(NODE, device))
#define OUTPUT DEVICE_DT_GET(DT_PHANDLE(NODE, output_device))
#define PAD_WIDTH DT_PROP(NODE, width)
#define PAD_HEIGHT DT_PROP(NODE, height)
#define CLICK_MS DT_PROP(NODE, click_ms)

/* Finger events of the trackpad driver (TPS43_FINGER_CODE). */
#define FINGER_CODE 0x7F10
#define MAX_FINGERS 5

/* Markers: posted as events of the source device and consumed here. */
#define MARKER_LOST 0x7F01
#define MARKER_LONG_PRESS 0x7F02
#define MARKER_TWO_TAP 0x7F03
#define MARKER_INERTIA 0x7F04

/* 0.1 mm in sensor counts */
#define TENTH_MM(value) ((int32_t)(value) * 476 / 100)

#define DECIDE_MOVE 40     /* two fingers: movement that tells scroll, pinch and rotation apart */
#define DRAG_MOVE 30       /* three-finger drag */
#define ZONE_LEAVE 60      /* away from the edge: cursor movement after all */
#define CORNER_SWIPE 150   /* both axes together, towards the centre */
#define CORNER_LEAVE 300   /* on one axis, without a corner swipe: cursor movement after all */
#define FLICK_MOVE 285     /* 6 mm: a flick covers it within flick_ms */
#define FLICK_SHORT 143    /* shortest flick that ends earlier, at the same speed */
#define REST_MS 150        /* a finger down this long counts as resting for TipTap and slow-down */
#define MULTI_TAP_MS 60    /* several fingers never land and lift at once */
#define INERTIA_MS 10
#define INERTIA_IDLE_MS 40 /* no movement for this long before the lift: no inertia */

static const struct tcn_gesture_params defaults = {
#define FIELD(name, lo, hi, def) .name = def,
    TCN_GESTURE_NUMBERS(FIELD)
#undef FIELD
#define FIELD(name, def) .name = def,
    TCN_GESTURE_FLAGS(FIELD)
#undef FIELD
};

/* Written under params_mutex; the input thread copies `live` in refresh() under the spinlock
 * (it never takes the mutex, which may be held during a flash write). */
static K_MUTEX_DEFINE(params_mutex);
static struct k_spinlock lock;
static struct tcn_gesture_params live;
static struct tcn_gesture_params saved;
static atomic_t generation = ATOMIC_INIT(1);

enum mode {
    MODE_CURSOR,
    MODE_ZONE, /* one finger, started in a corner or at an edge; movement held back */
    MODE_EDGE,
    MODE_LONG_PRESS,
    MODE_TIP, /* a second finger joined a resting one */
    MODE_TWO, /* two fingers, undecided */
    MODE_FLICK, /* two fingers sideways: a flick, or a scroll when too slow */
    MODE_SCROLL,
    MODE_PINCH,
    MODE_ROTATE,
    MODE_THREE, /* three or more fingers */
    MODE_THREE_DRAG,
    MODE_DONE, /* nothing more until the touch ends */
};

enum { ZONE_NONE = -1, ZONE_EDGE = 4 }; /* 0-3 corners, 4-7 edges */

struct point {
    int32_t x, y;
};

/* Input thread only. */
static struct {
    struct tcn_gesture_params cfg; /* snapshot of `live` */
    atomic_val_t generation;

    /* the touch */
    bool touch; /* a forwarded BTN_TOUCH press waits for its release */
    bool tap;   /* may still be a tap */
    bool hold;  /* keeps the button of the previous tap down */
    enum mode mode;
    int zone;
    uint8_t mask; /* fingers of the last report */
    uint8_t max_fingers;
    struct point finger[MAX_FINGERS];
    uint32_t start_ms;
    struct point move; /* single finger since touch-down */
    struct point rel;  /* REL frame being received */

    /* report being received */
    uint8_t next_mask;
    struct point next[MAX_FINGERS];

    /* several fingers */
    struct point travel; /* mean movement in 1/60 counts */
    int32_t radial;      /* change of the distance between two fingers */
    int32_t angle;       /* rotation in 1/1000 rad, clockwise positive */
    int32_t steps;       /* movement not turned into actions yet */
    struct point rest;   /* output remainders */
    uint32_t flick_start_ms;
    uint32_t flick_span; /* until the last report with both fingers */

    /* TipTap */
    uint8_t resting; /* slot of the resting finger */
    bool tip_tap;
    uint32_t tip_ms;
    struct point tip;

    /* inertia: 1/256 counts per INERTIA_MS */
    bool inertia, inertia_scroll;
    struct point velocity;
    uint32_t velocity_ms;

    bool two_tap; /* the first of two two-finger taps waits */
    uint32_t two_tap_ms;
} st;

/* Session number, for markers of a touch that is over. */
static uint16_t session;

/* ---------------------------------------------------------------- actions (system work queue) */

static void press_slot(uint8_t slot, bool pressed) {
    raise_zmk_position_state_changed((struct zmk_position_state_changed){
        .source = ZMK_POSITION_STATE_CHANGE_SOURCE_LOCAL,
        .position = TCN_GESTURE_FIRST_POSITION + slot,
        .state = pressed,
        .timestamp = k_uptime_get(),
    });
}

struct action {
    uint8_t slot;
    bool pressed;
};

K_MSGQ_DEFINE(action_queue, sizeof(struct action), 32, 1);

static void action_cb(struct k_work *work) {
    struct action action;
    while (k_msgq_get(&action_queue, &action, K_NO_WAIT) == 0) {
        press_slot(action.slot, action.pressed);
    }
}

static K_WORK_DEFINE(action_work, action_cb);

static void queue_action(uint8_t slot, bool pressed) {
    const struct action action = {.slot = slot, .pressed = pressed};
    k_msgq_put(&action_queue, &action, K_FOREVER);
    k_work_submit(&action_work);
}

static void fire(uint8_t slot) {
    queue_action(slot, true);
    queue_action(slot, false);
}

/* Taps keep their action pressed for click-ms, or for the drag window. The input thread starts
 * a click (IDLE -> PENDING), holds it for a second touch (PENDING -> PENDING_HELD, DOWN -> HELD)
 * and ends the hold (-> PENDING, -> RELEASING); the work queue does the rest. */
enum {
    CLICK_IDLE,
    CLICK_PENDING,
    CLICK_PENDING_HELD, /* pressed soon, and then HELD */
    CLICK_DOWN,         /* released by click_release_work */
    CLICK_HELD,         /* released when the touch ends */
    CLICK_RELEASING,
};
static atomic_t click_state = ATOMIC_INIT(CLICK_IDLE);
static atomic_t click_again = ATOMIC_INIT(0); /* click once more after the release */
static uint8_t click_slot;                    /* written while IDLE */
static uint16_t click_drag_ms;                /* written while IDLE; 0 = no drag window */

static void click_release_cb(struct k_work *work);

static K_WORK_DELAYABLE_DEFINE(click_release_work, click_release_cb);

static void click_press_cb(struct k_work *work) {
    if (!atomic_cas(&click_state, CLICK_PENDING, CLICK_DOWN) &&
        !atomic_cas(&click_state, CLICK_PENDING_HELD, CLICK_HELD)) {
        return;
    }
    press_slot(click_slot, true);
    if (atomic_get(&click_state) == CLICK_DOWN) {
        k_work_reschedule(&click_release_work, K_MSEC(click_drag_ms ? click_drag_ms : CLICK_MS));
    }
}

static K_WORK_DELAYABLE_DEFINE(click_press_work, click_press_cb);

static void click_release_cb(struct k_work *work) {
    if (!atomic_cas(&click_state, CLICK_DOWN, CLICK_RELEASING) &&
        atomic_get(&click_state) != CLICK_RELEASING) {
        return; /* held by a second touch */
    }
    press_slot(click_slot, false);
    if (atomic_cas(&click_again, 1, 0)) {
        click_drag_ms = 0;
        atomic_set(&click_state, CLICK_PENDING);
        /* Long enough for the host to see the release. */
        k_work_reschedule(&click_press_work, K_MSEC(CLICK_MS));
        return;
    }
    atomic_set(&click_state, CLICK_IDLE);
}

/* A touch starts: keep the button of the tap just before it down. */
static bool hold_click(void) {
    if (atomic_get(&click_state) == CLICK_IDLE || !click_drag_ms) {
        return false;
    }
    return atomic_cas(&click_state, CLICK_DOWN, CLICK_HELD) ||
           atomic_cas(&click_state, CLICK_PENDING, CLICK_PENDING_HELD);
}

/* The touch ended, or turned into another gesture. */
static void end_hold(bool again) {
    st.hold = false;
    if (atomic_cas(&click_state, CLICK_PENDING_HELD, CLICK_PENDING)) {
        return; /* not pressed yet: completes as a plain click */
    }
    atomic_set(&click_again, again);
    if (atomic_cas(&click_state, CLICK_HELD, CLICK_RELEASING)) {
        k_work_reschedule(&click_release_work, K_NO_WAIT);
    } else {
        atomic_set(&click_again, 0);
    }
}

static void click(uint8_t slot) {
    if (atomic_get(&click_state) != CLICK_IDLE) {
        fire(slot); /* the previous tap is still being released */
        return;
    }
    click_slot = slot;
    click_drag_ms = slot == TCN_SLOT_TAP1 && st.cfg.drag ? st.cfg.drag_ms : 0;
    atomic_set(&click_state, CLICK_PENDING);
    k_work_reschedule(&click_press_work, K_NO_WAIT);
}

/* ---------------------------------------------------------------- timers */

static void post_marker(uint16_t code, int32_t value) {
    if (input_report(SOURCE, INPUT_EV_MSC, code, value, true, K_NO_WAIT) < 0) {
        LOG_WRN("Input queue full; marker 0x%04x dropped", code);
    }
}

static atomic_t long_press_session;
static atomic_t two_tap_session;

static void long_press_cb(struct k_work *work) {
    post_marker(MARKER_LONG_PRESS, atomic_get(&long_press_session));
}
static void two_tap_cb(struct k_work *work) {
    post_marker(MARKER_TWO_TAP, atomic_get(&two_tap_session));
}
static void inertia_cb(struct k_work *work) { post_marker(MARKER_INERTIA, 0); }

static K_WORK_DELAYABLE_DEFINE(long_press_work, long_press_cb);
static K_WORK_DELAYABLE_DEFINE(two_tap_work, two_tap_cb);
static K_WORK_DELAYABLE_DEFINE(inertia_work, inertia_cb);

/* ---------------------------------------------------------------- output (input thread) */

static void dispatch(const struct device *dev, uint8_t type, uint16_t code, int32_t value,
                     bool sync) {
    STRUCT_SECTION_FOREACH(input_listener, listener) {
        if (listener->dev == dev) {
            struct input_event evt = {
                .dev = dev, .type = type, .code = code, .value = value, .sync = sync};
            listener->callback(&evt);
        }
    }
}

static void move_cursor(int32_t x, int32_t y) {
    if (x || y) {
        dispatch(SELF, INPUT_EV_REL, INPUT_REL_X, x, false);
        dispatch(SELF, INPUT_EV_REL, INPUT_REL_Y, y, true);
    }
}

/* Finger movement; the larger axis scrolls. */
static void scroll(int32_t x, int32_t y) {
    const bool horizontal = abs(x) > abs(y);
    int32_t value = horizontal ? x : -y;
    if (st.cfg.scroll_reverse) {
        value = -value;
    }
    if (value) {
        dispatch(OUTPUT, INPUT_EV_REL, horizontal ? INPUT_REL_HWHEEL : INPUT_REL_WHEEL, value,
                 true);
    }
}

/* Whole units of a remainder kept in 1/scale units. */
static int32_t take(int32_t *rest, int32_t scale) {
    const int32_t whole = *rest / scale;
    *rest -= whole * scale;
    return whole;
}

static void track_velocity(int32_t x, int32_t y, uint32_t now) {
    const uint32_t elapsed = now - st.velocity_ms;
    st.velocity_ms = now;
    if (elapsed > INERTIA_IDLE_MS) {
        st.velocity = (struct point){0};
        return;
    }
    const int32_t ms = MAX(elapsed, 5);
    st.velocity.x = (st.velocity.x + x * 256 * INERTIA_MS / ms) / 2;
    st.velocity.y = (st.velocity.y + y * 256 * INERTIA_MS / ms) / 2;
}

static void start_inertia(bool is_scroll, uint32_t now) {
    const uint16_t strength = is_scroll ? st.cfg.scroll_inertia : st.cfg.cursor_inertia;
    if (!strength || now - st.velocity_ms > INERTIA_IDLE_MS ||
        abs(st.velocity.x) + abs(st.velocity.y) < 4 * 256) {
        return;
    }
    st.inertia = true;
    st.inertia_scroll = is_scroll;
    st.rest = (struct point){0};
    k_work_reschedule(&inertia_work, K_MSEC(INERTIA_MS));
}

static void on_inertia(void) {
    if (!st.inertia) {
        return;
    }
    const uint16_t strength = st.inertia_scroll ? st.cfg.scroll_inertia : st.cfg.cursor_inertia;
    const int32_t decay = 850 + strength * 150 / 100; /* of 1024, per INERTIA_MS */
    st.velocity.x = st.velocity.x * decay / 1024;
    st.velocity.y = st.velocity.y * decay / 1024;
    if (abs(st.velocity.x) + abs(st.velocity.y) < 256 / 2) {
        st.inertia = false;
        return;
    }
    st.rest.x += st.velocity.x;
    st.rest.y += st.velocity.y;
    const int32_t x = take(&st.rest.x, 256);
    const int32_t y = take(&st.rest.y, 256);
    if (st.inertia_scroll) {
        scroll(x, y);
    } else {
        move_cursor(x, y);
    }
    k_work_reschedule(&inertia_work, K_MSEC(INERTIA_MS));
}

/* ---------------------------------------------------------------- one finger */

static int find_zone(struct point p) {
    const struct tcn_gesture_params *cfg = &st.cfg;
    const int32_t margin = TENTH_MM(cfg->right_margin);
    if (cfg->corner_tap || cfg->corner_swipe) {
        const int32_t size = TENTH_MM(cfg->corner_size);
        const bool left = p.x < size, right = p.x >= PAD_WIDTH - margin - size;
        const bool top = p.y < size, bottom = p.y >= PAD_HEIGHT - size;
        if ((left || right) && (top || bottom)) {
            return (bottom ? 2 : 0) + (right ? 1 : 0);
        }
    }
    if (cfg->edge) {
        const int32_t width = TENTH_MM(cfg->edge_width);
        if (p.y < width) {
            return ZONE_EDGE;
        }
        if (p.y >= PAD_HEIGHT - width) {
            return ZONE_EDGE + 1;
        }
        if (p.x < width) {
            return ZONE_EDGE + 2;
        }
        if (p.x >= PAD_WIDTH - margin - width) {
            return ZONE_EDGE + 3;
        }
    }
    return ZONE_NONE;
}

static void slide_edge(int32_t along) {
    const int edge = st.zone - ZONE_EDGE;
    const int32_t step = TENTH_MM(st.cfg.edge_step);
    st.steps += along;
    for (int32_t n = take(&st.steps, step); n; n += n < 0 ? 1 : -1) {
        fire(TCN_SLOT_EDGE + 2 * edge + (n > 0));
    }
}

/* Decides what a touch that started in a zone is. */
static void move_in_zone(void) {
    if (st.zone < ZONE_EDGE) {
        const int32_t x = st.zone & 1 ? -st.move.x : st.move.x; /* towards the centre */
        const int32_t y = st.zone & 2 ? -st.move.y : st.move.y;
        if (!st.cfg.corner_swipe) {
            if (!st.tap) {
                st.mode = MODE_CURSOR;
            }
        } else if (x + y >= CORNER_SWIPE && 4 * MIN(x, y) >= MAX(x, y)) {
            /* 14 to 76 degrees: a finger reaching for a far corner rarely moves at 45. */
            fire(TCN_SLOT_CORNER_SWIPE + st.zone);
            st.mode = MODE_DONE;
        } else if (MAX(abs(x), abs(y)) >= CORNER_LEAVE || MIN(x, y) <= -ZONE_LEAVE) {
            st.mode = MODE_CURSOR;
        }
        return;
    }
    const bool horizontal = st.zone < ZONE_EDGE + 2;
    const int32_t along = horizontal ? st.move.x : st.move.y;
    const int32_t across = horizontal ? st.move.y : st.move.x;
    if (abs(across) >= ZONE_LEAVE && 2 * abs(across) > abs(along)) {
        st.mode = MODE_CURSOR;
    } else if (abs(along) >= MAX(TENTH_MM(st.cfg.edge_step), st.cfg.tap_move + 1) &&
               abs(along) > 2 * abs(across)) {
        st.mode = MODE_EDGE;
        st.steps = 0;
        slide_edge(along);
    }
}

static void on_single_move(int32_t x, int32_t y, uint32_t now) {
    st.move.x += x;
    st.move.y += y;
    if (abs(st.move.x) + abs(st.move.y) > st.cfg.tap_move) {
        st.tap = false;
    }
    switch (st.mode) {
    case MODE_ZONE:
        move_in_zone();
        return;
    case MODE_EDGE:
        slide_edge(st.zone < ZONE_EDGE + 2 ? x : y);
        return;
    case MODE_CURSOR:
        if (st.hold && st.tap) {
            if (now - st.start_ms <= st.cfg.tap_ms) {
                return; /* a double click must not turn into a tiny drag */
            }
            st.tap = false;
        }
        track_velocity(x, y, now);
        move_cursor(x, y);
        return;
    case MODE_LONG_PRESS:
        move_cursor(x, y);
        return;
    default:
        return; /* the finger left over from a gesture */
    }
}

static void on_long_press(void) {
    if (!st.touch || !st.tap || st.hold || st.max_fingers > 1 ||
        (st.mode != MODE_CURSOR && st.mode != MODE_ZONE)) {
        return;
    }
    st.tap = false;
    st.mode = MODE_LONG_PRESS;
    queue_action(TCN_SLOT_LONG_PRESS, true);
}

/* ---------------------------------------------------------------- several fingers */

static int32_t root(uint32_t value) {
    uint32_t result = 0;
    for (uint32_t bit = BIT(30); bit; bit >>= 2) {
        if (value >= result + bit) {
            value -= result + bit;
            result = (result >> 1) + bit;
        } else {
            result >>= 1;
        }
    }
    return result;
}

static void reset_multi(void) {
    st.travel = st.rest = (struct point){0};
    st.radial = st.angle = st.steps = 0;
}

/* Movement of the finger pair since the last report, into radial and angle. */
static void measure_pair(void) {
    const int a = find_lsb_set(st.mask) - 1;
    const int b = find_msb_set(st.mask) - 1;
    const struct point u = {st.finger[b].x - st.finger[a].x, st.finger[b].y - st.finger[a].y};
    const struct point v = {st.next[b].x - st.next[a].x, st.next[b].y - st.next[a].y};
    const int32_t before = root(u.x * u.x + u.y * u.y);
    const int32_t after = root(v.x * v.x + v.y * v.y);
    st.radial += after - before;
    if (before && after) {
        st.angle += (int64_t)(u.x * v.y - u.y * v.x) * 1000 / ((int64_t)before * after);
    }
}

static void decide_two(uint32_t now) {
    const int32_t move = MAX(abs(st.travel.x), abs(st.travel.y)) / 60;
    const int a = find_lsb_set(st.mask) - 1;
    const int b = find_msb_set(st.mask) - 1;
    const int32_t x = st.next[b].x - st.next[a].x, y = st.next[b].y - st.next[a].y;
    const int32_t turn = (int64_t)abs(st.angle) * root(x * x + y * y) / 1000;
    const int32_t pinch = abs(st.radial);
    const int32_t most = MAX(MAX(move, pinch), turn);
    if (most <= st.cfg.tap_move) {
        return;
    }
    st.tap = false;
    if (most < DECIDE_MOVE) {
        return;
    }
    if (st.cfg.zoom && pinch == most) {
        st.mode = MODE_PINCH;
        st.steps = st.radial;
    } else if (st.cfg.rotate && turn == most) {
        st.mode = MODE_ROTATE;
        st.steps = st.angle;
    } else if (st.cfg.flick && move == most && abs(st.travel.x) > 2 * abs(st.travel.y)) {
        st.mode = MODE_FLICK;
        st.flick_start_ms = now;
        st.flick_span = 0;
    } else if (st.cfg.scroll && move == most) {
        st.mode = MODE_SCROLL;
        st.travel = (struct point){0};
    } else {
        return;
    }
    st.radial = st.angle = 0;
}

/* Fires when the fingers have covered `least` sideways fast enough. */
static bool try_flick(int32_t least) {
    const int32_t x = st.travel.x / 60, y = st.travel.y / 60;
    if (abs(x) < least || abs(x) <= 2 * abs(y) ||
        st.flick_span * FLICK_MOVE > (uint32_t)st.cfg.flick_ms * abs(x)) {
        return false;
    }
    fire(x < 0 ? TCN_SLOT_FLICK_LEFT : TCN_SLOT_FLICK_RIGHT);
    st.mode = MODE_DONE;
    return true;
}

static void move_flick(uint32_t now) {
    st.flick_span = now - st.flick_start_ms;
    if (!try_flick(FLICK_MOVE) &&
        (st.flick_span > st.cfg.flick_ms || abs(st.travel.x) <= 2 * abs(st.travel.y))) {
        /* The movement held back so far is dropped: it would arrive as one jump. */
        st.mode = st.cfg.scroll ? MODE_SCROLL : MODE_DONE;
        st.travel = (struct point){0};
    }
}

/* A finger lifted before the full distance. */
static void end_flick(void) {
    if (!try_flick(FLICK_SHORT)) {
        st.mode = MODE_DONE;
    }
}

static void fire_steps(int32_t step, uint8_t positive, uint8_t negative) {
    for (int32_t n = take(&st.steps, step); n; n += n < 0 ? 1 : -1) {
        fire(n > 0 ? positive : negative);
    }
}

static void move_three(void) {
    const struct point move = {st.travel.x / 60, st.travel.y / 60};
    const int32_t distance = MAX(abs(move.x), abs(move.y));
    if (distance > st.cfg.tap_move) {
        st.tap = false;
    }
    if (st.cfg.three_finger_drag) {
        if (distance >= DRAG_MOVE) {
            st.tap = false;
            st.mode = MODE_THREE_DRAG;
            dispatch(OUTPUT, INPUT_EV_KEY, INPUT_BTN_0, 1, true);
        }
    } else if (st.cfg.swipe && distance >= st.cfg.swipe_move) {
        st.tap = false;
        st.mode = MODE_DONE;
        fire(abs(move.y) >= abs(move.x)
                 ? (move.y < 0 ? TCN_SLOT_SWIPE_UP : TCN_SLOT_SWIPE_DOWN)
                 : (move.x < 0 ? TCN_SLOT_SWIPE_LEFT : TCN_SLOT_SWIPE_RIGHT));
    }
}

/* The resting finger goes on moving the cursor while the other one taps or slows it down. */
static void move_tip(uint8_t mask, uint32_t now) {
    const uint8_t tip = mask & ~BIT(st.resting);
    if (!(mask & BIT(st.resting))) {
        st.mode = MODE_DONE;
        return;
    }
    if (!tip) {
        if (st.tip_tap && now - st.tip_ms <= st.cfg.tap_ms) {
            fire(st.tip.x < st.finger[st.resting].x ? TCN_SLOT_TIPTAP_LEFT
                                                    : TCN_SLOT_TIPTAP_RIGHT);
        }
        st.mode = MODE_CURSOR;
        st.max_fingers = 1; /* the next finger may tap again */
        return;
    }
    const struct point *at = &st.next[find_lsb_set(tip) - 1];
    if (abs(at->x - st.tip.x) + abs(at->y - st.tip.y) > st.cfg.tap_move ||
        now - st.tip_ms > st.cfg.tap_ms) {
        st.tip_tap = false;
        if (!st.cfg.slow_percent) {
            st.mode = MODE_TWO;
            reset_multi();
            return;
        }
    }
    const int32_t percent = st.cfg.slow_percent ? st.cfg.slow_percent : 100;
    if (st.mask & BIT(st.resting)) {
        st.rest.x += (st.next[st.resting].x - st.finger[st.resting].x) * percent;
        st.rest.y += (st.next[st.resting].y - st.finger[st.resting].y) * percent;
        const int32_t x = take(&st.rest.x, 100);
        const int32_t y = take(&st.rest.y, 100);
        move_cursor(x, y);
    }
}

/* More fingers than before in this touch. */
static void add_fingers(uint8_t mask, uint8_t count, uint32_t now) {
    const bool resting = st.max_fingers == 1 && st.mask && now - st.start_ms >= REST_MS;
    st.max_fingers = count;
    if (st.hold) {
        end_hold(false);
    }
    if (count >= 3) {
        if (st.mode <= MODE_ZONE || st.mode == MODE_TIP || st.mode == MODE_TWO ||
            st.mode == MODE_FLICK) {
            st.mode = MODE_THREE;
            reset_multi();
        }
        return;
    }
    if (st.mode > MODE_ZONE) {
        return;
    }
    reset_multi();
    if (resting && (st.cfg.tiptap || st.cfg.slow_percent)) {
        const int tip = find_lsb_set(mask & ~st.mask) - 1;
        st.mode = MODE_TIP;
        st.tap = false;
        st.resting = find_lsb_set(st.mask) - 1;
        st.tip_tap = st.cfg.tiptap;
        st.tip_ms = now;
        st.tip = st.next[tip];
    } else {
        st.mode = MODE_TWO;
    }
}

static void on_fingers(uint32_t now) {
    const uint8_t mask = st.next_mask;
    const uint8_t kept = mask & st.mask;
    const uint8_t count = __builtin_popcount(mask);
    st.next_mask = 0;

    if (!st.mask && count == 1 && st.max_fingers == 0) {
        st.zone = find_zone(st.next[find_lsb_set(mask) - 1]);
        if (st.zone != ZONE_NONE && !st.hold) {
            st.mode = MODE_ZONE;
        }
    }
    if (count > st.max_fingers) {
        if (count > 1) {
            add_fingers(mask, count, now);
        } else {
            st.max_fingers = count;
        }
    } else if (kept) {
        /* Fingers keep their slot, so this is right for any part of them. */
        const int32_t weight = 60 / __builtin_popcount(kept);
        struct point move = {0};
        for (int i = 0; i < MAX_FINGERS; i++) {
            if (kept & BIT(i)) {
                move.x += (st.next[i].x - st.finger[i].x) * weight;
                move.y += (st.next[i].y - st.finger[i].y) * weight;
            }
        }
        st.travel.x += move.x;
        st.travel.y += move.y;
        const bool pair = count == 2 && kept == mask;
        if (pair && st.mode >= MODE_TWO && st.mode <= MODE_ROTATE) {
            measure_pair();
        }
        switch (st.mode) {
        case MODE_TIP:
            move_tip(mask, now);
            break;
        case MODE_TWO:
            if (pair) {
                decide_two(now);
            }
            break;
        case MODE_FLICK:
            if (pair) {
                move_flick(now);
            } else if (count < 2) {
                end_flick();
            }
            break;
        case MODE_SCROLL:
            if (pair) {
                const int32_t x = take(&st.travel.x, 60);
                const int32_t y = take(&st.travel.y, 60);
                track_velocity(x, y, now);
                scroll(x, y);
            }
            break;
        case MODE_PINCH:
            st.steps += st.radial;
            st.radial = 0;
            fire_steps(st.cfg.zoom_step, TCN_SLOT_PINCH_OUT, TCN_SLOT_PINCH_IN);
            break;
        case MODE_ROTATE:
            st.steps += st.angle;
            st.angle = 0;
            fire_steps(st.cfg.rotate_step * 1745 / 100, TCN_SLOT_ROTATE_CW, TCN_SLOT_ROTATE_CCW);
            break;
        case MODE_THREE:
            move_three();
            break;
        case MODE_THREE_DRAG: {
            const int32_t x = take(&st.travel.x, 60);
            const int32_t y = take(&st.travel.y, 60);
            move_cursor(x, y);
            break;
        }
        default:
            break;
        }
    }
    st.mask = mask;
    memcpy(st.finger, st.next, sizeof(st.finger));
}

/* ---------------------------------------------------------------- the touch */

static uint32_t last_key_ms; /* written by the event manager; a torn guard is harmless */
static bool key_seen;

static void refresh(void) {
    const atomic_val_t gen = atomic_get(&generation);
    if (gen == st.generation) {
        return;
    }
    k_spinlock_key_t key = k_spin_lock(&lock);
    st.cfg = live;
    k_spin_unlock(&lock, key);
    st.generation = gen;
}

/* Returns false when the touch is ignored. */
static bool touch_pressed(uint32_t now) {
    st.inertia = false;
    if (st.cfg.guard_ms && key_seen && now - last_key_ms < st.cfg.guard_ms) {
        return false;
    }
    session++;
    st.touch = true;
    st.tap = true;
    st.mode = MODE_CURSOR;
    st.zone = ZONE_NONE;
    st.mask = st.next_mask = st.max_fingers = 0;
    st.start_ms = now;
    st.move = st.rel = st.velocity = (struct point){0};
    st.velocity_ms = now;
    reset_multi();
    st.hold = hold_click();
    if (st.cfg.long_press && !st.hold) {
        atomic_set(&long_press_session, session);
        k_work_reschedule(&long_press_work, K_MSEC(st.cfg.long_press_ms));
    }
    return true;
}

static void two_finger_tap(uint32_t now) {
    if (!st.cfg.two_finger_double_tap) {
        if (st.cfg.two_finger_tap) {
            click(TCN_SLOT_TAP2);
        }
        return;
    }
    const uint32_t wait = st.cfg.drag_ms + st.cfg.tap_ms;
    if (st.two_tap && now - st.two_tap_ms <= wait) {
        st.two_tap = false;
        click(TCN_SLOT_DOUBLE_TAP2);
        return;
    }
    st.two_tap = true;
    st.two_tap_ms = now;
    atomic_set(&two_tap_session, session);
    k_work_reschedule(&two_tap_work, K_MSEC(wait));
}

static void on_two_tap_timeout(uint16_t of_session) {
    if (st.two_tap && of_session == (uint16_t)atomic_get(&two_tap_session)) {
        st.two_tap = false;
        if (st.cfg.two_finger_tap) {
            click(TCN_SLOT_TAP2);
        }
    }
}

/* Ends whatever the touch holds down. */
static void end_touch(void) {
    st.touch = false;
    k_work_cancel_delayable(&long_press_work);
    if (st.mode == MODE_THREE_DRAG) {
        dispatch(OUTPUT, INPUT_EV_KEY, INPUT_BTN_0, 0, true);
    } else if (st.mode == MODE_LONG_PRESS) {
        queue_action(TCN_SLOT_LONG_PRESS, false);
    }
}

static void touch_released(uint32_t now) {
    end_touch();
    if (st.mode == MODE_FLICK) {
        end_flick();
    }
    const uint32_t limit = st.cfg.tap_ms + (st.max_fingers > 1 ? MULTI_TAP_MS : 0);
    const bool tap = st.tap && now - st.start_ms <= limit;
    if (st.hold) {
        end_hold(tap);
        return;
    }
    if (!tap) {
        if (st.mode == MODE_CURSOR || st.mode == MODE_SCROLL) {
            start_inertia(st.mode == MODE_SCROLL, now);
        }
        return;
    }
    switch (st.max_fingers) {
    case 0:
    case 1:
        if (st.mode == MODE_ZONE && st.zone < ZONE_EDGE && st.cfg.corner_tap) {
            fire(TCN_SLOT_CORNER_TAP + st.zone);
        } else if (st.cfg.tap) {
            click(TCN_SLOT_TAP1);
        }
        break;
    case 2:
        two_finger_tap(now);
        break;
    case 3:
        if (st.cfg.three_finger_tap) {
            click(TCN_SLOT_TAP3);
        }
        break;
    default:
        break;
    }
}

static void source_lost(void) {
    st.inertia = false;
    if (st.touch) {
        LOG_WRN("Right half disconnected during a touch; releasing it");
        end_touch();
        if (st.hold) {
            end_hold(false);
        }
        dispatch(SELF, INPUT_EV_KEY, INPUT_BTN_TOUCH, 0, true);
    }
}

static void on_marker(uint16_t code, int32_t value) {
    switch (code) {
    case MARKER_LOST:
        source_lost();
        break;
    case MARKER_LONG_PRESS:
        if ((uint16_t)value == session) {
            on_long_press();
        }
        break;
    case MARKER_TWO_TAP:
        on_two_tap_timeout(value);
        break;
    case MARKER_INERTIA:
        on_inertia();
        break;
    default:
        break;
    }
}

static void source_event(struct input_event *evt) {
    const uint32_t now = k_uptime_get_32();
    refresh();
    switch (evt->type) {
    case INPUT_EV_KEY:
        if (evt->code != INPUT_BTN_TOUCH) {
            return;
        }
        if (evt->value) {
            if (touch_pressed(now)) {
                dispatch(SELF, evt->type, evt->code, 1, true);
            }
        } else if (st.touch) {
            touch_released(now);
            dispatch(SELF, evt->type, evt->code, 0, true);
        }
        return;
    case INPUT_EV_MSC:
        if (evt->code < FINGER_CODE || evt->code >= FINGER_CODE + MAX_FINGERS) {
            on_marker(evt->code, evt->value);
            return;
        }
        if (st.touch) {
            const int slot = evt->code - FINGER_CODE;
            st.next[slot] = (struct point){(uint32_t)evt->value >> 16, evt->value & 0xFFFF};
            st.next_mask |= BIT(slot);
            if (evt->sync) {
                on_fingers(now);
            }
        }
        return;
    case INPUT_EV_REL:
        if (!st.touch) {
            return;
        }
        if (evt->code == INPUT_REL_X) {
            st.rel.x += evt->value;
        } else if (evt->code == INPUT_REL_Y) {
            st.rel.y += evt->value;
        }
        if (evt->sync) {
            const struct point rel = st.rel;
            st.rel = (struct point){0};
            on_single_move(rel.x, rel.y, now);
        }
        return;
    default:
        return;
    }
}

/* Source callback registration. */
INPUT_CALLBACK_DEFINE(SOURCE, source_event);

/* ---------------------------------------------------------------- keyboard events */

static int gesture_event_listener(const zmk_event_t *eh) {
    const struct zmk_position_state_changed *key = as_zmk_position_state_changed(eh);
    if (key) {
        if (key->state && key->position < TCN_GESTURE_FIRST_POSITION) {
            last_key_ms = k_uptime_get_32();
            key_seen = true;
        }
        return ZMK_EV_EVENT_BUBBLE;
    }
#if IS_ENABLED(CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_FETCHING)
    /* The central reports level 0 for a peripheral that disconnects. */
    const struct zmk_peripheral_battery_state_changed *battery =
        as_zmk_peripheral_battery_state_changed(eh);
    if (battery && battery->state_of_charge == 0) {
        post_marker(MARKER_LOST, 0);
    }
#endif
    return ZMK_EV_EVENT_BUBBLE;
}

ZMK_LISTENER(toucan_gestures, gesture_event_listener);
ZMK_SUBSCRIPTION(toucan_gestures, zmk_position_state_changed);
#if IS_ENABLED(CONFIG_ZMK_SPLIT_BLE_CENTRAL_BATTERY_LEVEL_FETCHING)
ZMK_SUBSCRIPTION(toucan_gestures, zmk_peripheral_battery_state_changed);
#endif

/* ---------------------------------------------------------------- parameters (params_mutex) */

#define GESTURE_RECORD_VERSION 7

struct gesture_record {
    uint16_t version;
    struct tcn_gesture_params params;
};

/* Version 6: the first numbers and flags of the lists. */
struct gesture_record_v6 {
    uint16_t version;
    uint16_t numbers[14];
    bool flags[16];
};

/* Versions 3 to 5: each one is a prefix of the next. Their swipe_move and zoom_step measured
 * something else and are not taken over. */
struct gesture_record_v5 {
    uint16_t version;
    uint16_t tap_ms, tap_move;
    bool tap, two_finger_tap, scroll, scroll_reverse, zoom, swipe;
    bool drag;
    uint16_t drag_ms, swipe_move, zoom_step;
};
#define GESTURE_RECORD_V3_SIZE offsetof(struct gesture_record_v5, drag)
#define GESTURE_RECORD_V4_SIZE offsetof(struct gesture_record_v5, drag_ms)

BUILD_ASSERT(sizeof(struct gesture_record_v5) == 20 && GESTURE_RECORD_V3_SIZE == 12 &&
                 GESTURE_RECORD_V4_SIZE == 14,
             "old gesture record layout changed");
BUILD_ASSERT(offsetof(struct tcn_gesture_params, flick_ms) ==
                     sizeof(((struct gesture_record_v6 *)0)->numbers) &&
                 offsetof(struct tcn_gesture_params, flick) -
                         offsetof(struct tcn_gesture_params, tap) ==
                     sizeof(((struct gesture_record_v6 *)0)->flags),
             "new gesture parameters go to the end of their list");
BUILD_ASSERT(sizeof(struct gesture_record) > sizeof(struct gesture_record_v6) &&
                 sizeof(struct gesture_record_v6) > sizeof(struct gesture_record_v5),
             "records are told apart by size");

bool tcn_gestures_params_equal(const struct tcn_gesture_params *a,
                               const struct tcn_gesture_params *b) {
#define COMPARE(name, ...)                                                                         \
    if (a->name != b->name) {                                                                      \
        return false;                                                                              \
    }
    TCN_GESTURE_NUMBERS(COMPARE)
    TCN_GESTURE_FLAGS(COMPARE)
#undef COMPARE
    return true;
}

static void set_live(const struct tcn_gesture_params *params) {
    k_spinlock_key_t key = k_spin_lock(&lock);
    live = *params;
    k_spin_unlock(&lock, key);
    atomic_inc(&generation);
}

static struct tcn_gesture_params get_live(void) {
    k_spinlock_key_t key = k_spin_lock(&lock);
    const struct tcn_gesture_params params = live;
    k_spin_unlock(&lock, key);
    return params;
}

static int store(const struct tcn_gesture_params *params) {
#if IS_ENABLED(CONFIG_SETTINGS)
    const struct gesture_record record = {.version = GESTURE_RECORD_VERSION, .params = *params};
    int err = settings_save_one(TOUCAN_SETTINGS_GESTURE, &record, sizeof(record));
    if (err) {
        return err;
    }
#endif
    saved = *params;
    return 0;
}

void tcn_gestures_get(struct tcn_gesture_params *current, struct tcn_gesture_params *stored) {
    k_mutex_lock(&params_mutex, K_FOREVER);
    *current = get_live();
    *stored = saved;
    k_mutex_unlock(&params_mutex);
}

void tcn_gestures_set(const struct tcn_gesture_params *params) {
    k_mutex_lock(&params_mutex, K_FOREVER);
    set_live(params);
    k_mutex_unlock(&params_mutex);
}

int tcn_gestures_save(void) {
    k_mutex_lock(&params_mutex, K_FOREVER);
    const struct tcn_gesture_params current = get_live();
    int err = tcn_gestures_params_equal(&current, &saved) ? 0 : store(&current);
    k_mutex_unlock(&params_mutex);
    return err;
}

void tcn_gestures_discard(void) {
    k_mutex_lock(&params_mutex, K_FOREVER);
    set_live(&saved);
    k_mutex_unlock(&params_mutex);
}

int tcn_gestures_restore_defaults(void) {
    int err = 0;
    k_mutex_lock(&params_mutex, K_FOREVER);
#if IS_ENABLED(CONFIG_SETTINGS)
    err = settings_delete(TOUCAN_SETTINGS_GESTURE);
#endif
    if (!err) {
        saved = defaults;
        set_live(&defaults);
    }
    k_mutex_unlock(&params_mutex);
    return err;
}

int tcn_gestures_switch(uint32_t op) {
    k_mutex_lock(&params_mutex, K_FOREVER);
    struct tcn_gesture_params current = get_live();
    bool on;
    switch (op) {
    case TGS_TOG:
        on = !(current.tap || current.two_finger_tap);
        break;
    case TGS_ON:
        on = true;
        break;
    case TGS_OFF:
        on = false;
        break;
    default:
        k_mutex_unlock(&params_mutex);
        return -EINVAL;
    }
    struct tcn_gesture_params stored = saved;
    current.tap = current.two_finger_tap = on;
    stored.tap = stored.two_finger_tap = on;
    set_live(&current);
    int err = tcn_gestures_params_equal(&stored, &saved) ? 0 : store(&stored);
    k_mutex_unlock(&params_mutex);
    LOG_INF("Taps %s by key", on ? "on" : "off");
    if (err) {
        LOG_ERR("Storing the gesture settings failed: %d", err);
    }
    return err;
}

#if IS_ENABLED(CONFIG_SETTINGS)
static bool in_range(uint32_t value, uint32_t min, uint32_t max) {
    return value >= min && value <= max;
}

static int load_params(const char *name, size_t len, settings_read_cb read_cb, void *cb_arg) {
    if (name && *name) {
        return -ENOENT;
    }
    union {
        uint16_t version;
        struct gesture_record now;
        struct gesture_record_v6 v6;
        struct gesture_record_v5 old;
    } record = {0};
    const uint16_t version = len == sizeof(record.now)       ? GESTURE_RECORD_VERSION
                             : len == sizeof(record.v6)      ? 6
                             : len == sizeof(record.old)     ? 5
                             : len == GESTURE_RECORD_V4_SIZE ? 4
                             : len == GESTURE_RECORD_V3_SIZE ? 3
                                                             : 0;
    if (!version || read_cb(cb_arg, &record, len) != len || record.version != version) {
        LOG_WRN("Ignoring unknown gesture settings record");
        return 0;
    }
    struct tcn_gesture_params params = defaults;
    if (version == GESTURE_RECORD_VERSION) {
        params = record.now.params;
    } else if (version == 6) {
        memcpy(&params, record.v6.numbers, sizeof(record.v6.numbers));
        memcpy((uint8_t *)&params + offsetof(struct tcn_gesture_params, tap), record.v6.flags,
               sizeof(record.v6.flags));
    } else {
        params.tap_ms = record.old.tap_ms;
        params.tap_move = record.old.tap_move;
        params.tap = record.old.tap;
        params.two_finger_tap = record.old.two_finger_tap;
        params.scroll = record.old.scroll;
        params.scroll_reverse = record.old.scroll_reverse;
        params.zoom = record.old.zoom;
        params.swipe = record.old.swipe;
        if (version >= 4) {
            params.drag = record.old.drag;
        }
        if (version >= 5) {
            params.drag_ms = record.old.drag_ms;
        }
    }
#define CHECK(name, lo, hi, def)                                                                   \
    if (!in_range(params.name, lo, hi)) {                                                          \
        LOG_WRN("Ignoring gesture settings: invalid " #name);                                      \
        return 0;                                                                                  \
    }
    TCN_GESTURE_NUMBERS(CHECK)
#undef CHECK
    k_mutex_lock(&params_mutex, K_FOREVER);
    saved = params;
    set_live(&params);
    k_mutex_unlock(&params_mutex);
    return 0;
}

SETTINGS_STATIC_HANDLER_DEFINE(tcn_gst, TOUCAN_SETTINGS_GESTURE, NULL, load_params, NULL, NULL);
#endif

static int gestures_init(const struct device *dev) {
    saved = defaults;
    set_live(&defaults);
    return 0;
}

DEVICE_DT_INST_DEFINE(0, gestures_init, NULL, NULL, NULL, POST_KERNEL,
                      CONFIG_TOUCAN_TOUCH_GESTURES_INIT_PRIORITY, NULL);

DEVICE_DT_DEFINE(DT_PHANDLE(NODE, output_device), NULL, NULL, NULL, NULL, POST_KERNEL,
                 CONFIG_TOUCAN_TOUCH_GESTURES_INIT_PRIORITY, NULL);
