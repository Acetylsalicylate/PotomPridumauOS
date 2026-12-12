#include <stdio.h>
#include <string.h>
#include <errno.h>

#include "lauxlib.h"
#include "lualib.h"
#include "platform.h"

static int run(lua_State *state, int status, int results)
{
    if (status == LUA_OK) status = lua_pcall(state, 0, results, 0);
    if (status != LUA_OK) {
        const char *error = lua_tostring(state, -1);
        fprintf(stderr, "lua: %s\n", error ? error : "error object is not a string");
        lua_pop(state, 1);
    }
    return status != LUA_OK;
}

static int repl(lua_State *state)
{
    char line[4096];
    for (;;) {
        fputs("> ", stdout);
        size_t len = 0;
        for (;;) {
            unsigned char ch;
            int64_t count = potom_read(0, &ch, 1);
            if (count == -EAGAIN) { potom_pause_ms(5); continue; }
            if (count <= 0 || ch == 4) { fputs("\n", stdout); return 0; }
            if (ch == '\r' || ch == '\n') { fputs("\n", stdout); break; }
            if (ch == 8 || ch == 127) {
                if (len) { --len; fputs("\b \b", stdout); }
                continue;
            }
            if (len + 1 < sizeof(line)) {
                line[len++] = ch;
                fwrite(&ch, 1, 1, stdout);
            }
        }
        line[len] = 0;
        if (!strcmp(line, "exit")) return 0;
        if (run(state, luaL_loadbuffer(state, line, len, "=stdin"), LUA_MULTRET) == 0
            && lua_gettop(state)) {
            lua_getglobal(state, "print");
            lua_insert(state, 1);
            int status = lua_pcall(state, lua_gettop(state) - 1, 0, 0);
            if (status != LUA_OK) {
                fprintf(stderr, "%s\n", lua_tostring(state, -1));
            }
        }
        lua_settop(state, 0);
    }
}

int main(int argc, char **argv)
{
    if (argc == 2 && !strcmp(argv[1], "-v")) {
        puts(LUA_COPYRIGHT);
        return 0;
    }
    lua_State *state = luaL_newstate();
    if (!state) return 1;
    const luaL_Reg libs[] = {
        {"_G", luaopen_base}, {LUA_COLIBNAME, luaopen_coroutine},
        {LUA_TABLIBNAME, luaopen_table}, {LUA_STRLIBNAME, luaopen_string},
        {LUA_MATHLIBNAME, luaopen_math}, {LUA_UTF8LIBNAME, luaopen_utf8},
        {NULL, NULL}
    };
    for (const luaL_Reg *lib = libs; lib->name; ++lib) {
        luaL_requiref(state, lib->name, lib->func, 1);
        lua_pop(state, 1);
    }
    int status;
    if (argc == 3 && !strcmp(argv[1], "-e")) {
        status = run(state, luaL_loadstring(state, argv[2]), 0);
    } else if (argc >= 2 && argv[1][0] != '-') {
        lua_createtable(state, argc - 2, 2);
        for (int i = 0; i < argc; ++i) {
            lua_pushstring(state, argv[i]);
            lua_rawseti(state, -2, i - 1);
        }
        lua_setglobal(state, "arg");
        status = run(state, luaL_loadfile(state, argv[1]), 0);
    } else if (argc == 1) {
        puts(LUA_COPYRIGHT);
        status = repl(state);
    } else {
        fputs("Usage: lua [-v | -e code | file [args ...]]\n", stderr);
        status = 2;
    }
    lua_close(state);
    return status;
}
