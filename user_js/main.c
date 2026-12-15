#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "quickjs/quickjs.h"

static double now_ms(void) {
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (double)ts.tv_sec * 1000.0 + (double)ts.tv_nsec / 1e6;
}

int main(void) {
    double t0 = now_ms();

    JSRuntime *rt = JS_NewRuntime();
    JSContext *ctx = JS_NewContext(rt);

    const char *js_code =
        "function parseAndCompute(raw) {\n"
        "  const items = [];\n"
        "  for (let i = 0; i < 2000; i++) {\n"
        "    items.push({ id: i, cnpj: '12.345.678/0001-' + (i % 99), valor: i * 1.5 });\n"
        "  }\n"
        "  const total = items.reduce((acc, x) => acc + x.valor, 0);\n"
        "  return JSON.stringify({ engine: 'QuickJS-ES2023', registros: items.length, soma: total });\n"
        "}\n"
        "parseAndCompute('taoos');\n";

    JSValue val = JS_Eval(ctx, js_code, strlen(js_code), "<taoos>", JS_EVAL_TYPE_GLOBAL);
    if (JS_IsException(val)) {
        printf("[user_js.elf] Erro ao executar JavaScript!\n");
        JS_FreeValue(ctx, val);
        JS_FreeContext(ctx);
        JS_FreeRuntime(rt);
        return 1;
    }

    const char *res_str = JS_ToCString(ctx, val);
    double t1 = now_ms();

    printf("[user_js.elf] Resultado JS : %s\n", res_str);
    printf("[user_js.elf] Tempo JS (Init + Eval 2000 objs + JSON): %.3f ms\n", t1 - t0);

    JS_FreeCString(ctx, res_str);
    JS_FreeValue(ctx, val);
    JS_FreeContext(ctx);
    JS_FreeRuntime(rt);

    return 0;
}
