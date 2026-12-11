/* Private transport between the desktop imports (client.inc, on the cell stack)
 * and the desktop provider process, which owns the authenticated connection to
 * a compositor or mock anchor. DESIGN §10.6.23 (A112).
 *
 * Every packet is one SOCK_SEQPACKET message. The provider pushes a HELLO with
 * the current release epoch when a session opens and one BATCH per available
 * world-event batch; it never waits for the cell. SUBMIT is fire-and-forget:
 * the host refuses an oversize proposal or a stale epoch before sending, and a
 * provider-side refusal arrives as a later STATUS packet that `events` returns.
 * No packet contains a pointer, descriptor or compositor object. */
#ifndef ZORN_DESKTOP_H
#define ZORN_DESKTOP_H

#include <errno.h>
#include <stdint.h>

/* A private protocol change increments this; a peer of another version is
 * refused with EPROTO, never served with a reinterpreted packet. */
#define ZORN_DESKTOP_PROTOCOL UINT32_C(1)
/* Defaults of ZORN_DESKTOP_BATCH_BUDGET (host, bytes per read) and
 * ZORN_DESKTOP_SUBMIT_BUDGET (host, bytes per proposal). Both are capped, so no
 * length arithmetic below can overflow a `Bytes` length. */
#define ZORN_DESKTOP_BATCH_BUDGET_DEFAULT (UINT64_C(64) << 10)
#define ZORN_DESKTOP_SUBMIT_BUDGET_DEFAULT (UINT64_C(256) << 10)
#define ZORN_DESKTOP_BUDGET_MAX (UINT64_C(1) << 20)
/* Provider-to-host packets; host-to-provider packets carry SUBMIT or CLOSE. */
enum {
    ZORN_DESKTOP_HELLO = 1,  /* {protocol, epoch} */
    ZORN_DESKTOP_BATCH = 2,  /* {protocol, epoch, len} + len bytes */
    ZORN_DESKTOP_STATUS = 3, /* {status} */
    ZORN_DESKTOP_SUBMIT = 4, /* {protocol, epoch, len} + len bytes */
    ZORN_DESKTOP_CLOSE = 5
};

/* One fixed header on every packet. `status` is zero in requests and the
 * provider's refusal (a negative Linux errno) in STATUS replies. `len` is the
 * payload length, exactly, so a truncated or padded packet is EPROTO. HELLO
 * sets `limit` to the largest proposal the anchor accepts (0 = unannounced);
 * the host refuses a larger proposal before it reaches the wire. */
typedef struct {
    uint32_t type;
    int32_t status;
    uint32_t len;
    uint32_t protocol;
    uint64_t epoch;
    uint64_t limit;
} zorn_desktop_msg_t;

_Static_assert(sizeof(zorn_desktop_msg_t) == 32, "desktop message layout");
_Static_assert(ZORN_DESKTOP_BATCH_BUDGET_DEFAULT <= ZORN_DESKTOP_BUDGET_MAX, "batch budget cap");
_Static_assert(ZORN_DESKTOP_SUBMIT_BUDGET_DEFAULT <= ZORN_DESKTOP_BUDGET_MAX, "submit budget cap");

#endif
