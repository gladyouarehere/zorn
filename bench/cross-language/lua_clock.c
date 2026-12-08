/* Monotonic nanosecond clock C module for PUC-Rio Lua cross-language benchmarks. */
#define _XOPEN_SOURCE 700
#include <lauxlib.h>
#include <lua.h>
#include <time.h>

static int zorn_monotonic_ns(lua_State *L)
{
    struct timespec ts;
    if (clock_gettime(CLOCK_MONOTONIC, &ts) != 0) {
        return luaL_error(L, "clock_gettime(CLOCK_MONOTONIC) failed");
    }
    lua_Integer ns = (lua_Integer)ts.tv_sec * (lua_Integer)1000000000LL + (lua_Integer)ts.tv_nsec;
    lua_pushinteger(L, ns);
    return 1;
}

int luaopen_zorn_lua_clock(lua_State *L)
{
    lua_pushcfunction(L, zorn_monotonic_ns);
    return 1;
}
