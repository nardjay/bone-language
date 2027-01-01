/*
 * Bone runtime smoke test.
 *
 * Defines ONLY bone_main_args + bone_main_wants_args = 1 (no
 * bone_main), which also proves the runtime's weak defaults let the
 * linker accept either main variant.
 *
 * Build & run (Linux x86_64):
 *   clang --target=x86_64-unknown-linux-gnu -ffreestanding -nostdlib \
 *         -fno-stack-protector -O2 -fPIE -c bone_runtime.c -o bone_runtime.o
 *   clang --target=x86_64-unknown-linux-gnu -ffreestanding -nostdlib \
 *         -fno-stack-protector -O2 -fPIE -c test_main.c -o test_main.o
 *   ld.lld -pie --no-dynamic-linker -z noexecstack -z relro -z now \
 *         bone_runtime.o test_main.o -o bone_rt_test
 *   printf 'hello line\nrest\n' | BONE_RT_TEST_ENV=hello \
 *       BONE_RT_TEST_STDIN=1 ./bone_rt_test arg1 "arg 2"
 *
 * Exit code is the number of failed checks (0 = all pass).
 */

#include <stdint.h>
#include <stddef.h>

/* Runtime ABI declarations (subset used here). */
int64_t bone_rt_alloc(int64_t size);
int64_t bone_rt_free(int64_t ptr);
int64_t bone_rt_str_from_cstr(const char *s);
int64_t bone_rt_str_len(int64_t s);
int64_t bone_rt_str_data(int64_t s);
int64_t bone_rt_str_concat(int64_t a, int64_t b);
int64_t bone_rt_str_eq(int64_t a, int64_t b);
int64_t bone_rt_str_cmp(int64_t a, int64_t b);
int64_t bone_rt_str_char_at(int64_t s, int64_t idx);
int64_t bone_rt_str_slice(int64_t s, int64_t start, int64_t end);
int64_t bone_rt_str_upper(int64_t s);
int64_t bone_rt_str_lower(int64_t s);
int64_t bone_rt_str_trim(int64_t s);
int64_t bone_rt_str_contains(int64_t s, int64_t sub);
int64_t bone_rt_str_starts_with(int64_t s, int64_t prefix);
int64_t bone_rt_str_ends_with(int64_t s, int64_t suffix);
int64_t bone_rt_str_replace(int64_t s, int64_t from, int64_t to);
int64_t bone_rt_str_split(int64_t s, int64_t sep);
int64_t bone_rt_str_join(int64_t vec, int64_t sep);
int64_t bone_rt_str_repeat(int64_t s, int64_t n);
int64_t bone_rt_str_index_of(int64_t s, int64_t sub);
int64_t bone_rt_int_to_string(int64_t i);
int64_t bone_rt_float_to_string(int64_t bits);
int64_t bone_rt_bool_to_string(int64_t b);
int64_t bone_rt_char_to_string(int64_t cp);
int64_t bone_rt_parse_int(int64_t s, int64_t out_ptr);
int64_t bone_rt_parse_float(int64_t s, int64_t out_bits_ptr);
int64_t bone_rt_print_str(int64_t s);
int64_t bone_rt_println_str(int64_t s);
int64_t bone_rt_read_line(void);
int64_t bone_rt_vec_new(int64_t cap_hint);
int64_t bone_rt_vec_push(int64_t vec, int64_t val);
int64_t bone_rt_vec_pop(int64_t vec);
int64_t bone_rt_vec_len(int64_t vec);
int64_t bone_rt_vec_get(int64_t vec, int64_t idx);
int64_t bone_rt_vec_set(int64_t vec, int64_t idx, int64_t val);
int64_t bone_rt_vec_contains_int(int64_t vec, int64_t val);
int64_t bone_rt_vec_contains_str(int64_t vec, int64_t val);
int64_t bone_rt_vec_index_of_int(int64_t vec, int64_t val);
int64_t bone_rt_vec_reverse(int64_t vec);
int64_t bone_rt_vec_sort_int(int64_t vec);
int64_t bone_rt_vec_sort_float(int64_t vec);
int64_t bone_rt_vec_sort_str(int64_t vec);
int64_t bone_rt_vec_slice(int64_t vec, int64_t start, int64_t end);
int64_t bone_rt_vec_concat(int64_t a, int64_t b);
int64_t bone_rt_vec_clear(int64_t vec);
int64_t bone_rt_vec_remove(int64_t vec, int64_t idx);
int64_t bone_rt_vec_insert(int64_t vec, int64_t idx, int64_t val);
int64_t bone_rt_map_new(int64_t key_kind);
int64_t bone_rt_map_set(int64_t map, int64_t key, int64_t val);
int64_t bone_rt_map_get(int64_t map, int64_t key, int64_t found_ptr);
int64_t bone_rt_map_has(int64_t map, int64_t key);
int64_t bone_rt_map_remove(int64_t map, int64_t key);
int64_t bone_rt_map_len(int64_t map);
int64_t bone_rt_map_keys(int64_t map);
int64_t bone_rt_map_values(int64_t map);
int64_t bone_rt_map_clear(int64_t map);
int64_t bone_rt_file_read(int64_t path, int64_t out_string_ptr);
int64_t bone_rt_file_write(int64_t path, int64_t content);
int64_t bone_rt_file_append(int64_t path, int64_t content);
int64_t bone_rt_file_exists(int64_t path);
int64_t bone_rt_file_delete(int64_t path);
int64_t bone_rt_json_parse(int64_t s, int64_t out_node_ptr);
int64_t bone_rt_json_stringify(int64_t node);
int64_t bone_rt_json_kind(int64_t node);
int64_t bone_rt_json_as_int(int64_t node, int64_t found_ptr);
int64_t bone_rt_json_as_float_bits(int64_t node, int64_t found_ptr);
int64_t bone_rt_json_as_bool(int64_t node, int64_t found_ptr);
int64_t bone_rt_json_as_string(int64_t node, int64_t found_ptr);
int64_t bone_rt_json_get(int64_t node, int64_t key, int64_t found_ptr);
int64_t bone_rt_json_at(int64_t node, int64_t idx, int64_t found_ptr);
int64_t bone_rt_json_len(int64_t node);
int64_t bone_rt_json_null(void);
int64_t bone_rt_json_bool(int64_t b);
int64_t bone_rt_json_int(int64_t i);
int64_t bone_rt_json_float(int64_t bits);
int64_t bone_rt_json_string(int64_t s);
int64_t bone_rt_json_array(int64_t vec_of_nodes);
int64_t bone_rt_json_object(int64_t map);
int64_t bone_rt_time_now_ms(void);
int64_t bone_rt_sleep_ms(int64_t ms);
int64_t bone_rt_time_format(int64_t ms);
int64_t bone_rt_random_seed(int64_t seed);
int64_t bone_rt_random_next(void);
int64_t bone_rt_random_range(int64_t lo, int64_t hi_exclusive);
int64_t bone_rt_math_sqrt(int64_t bits);
int64_t bone_rt_math_pow(int64_t a_bits, int64_t b_bits);
int64_t bone_rt_math_sin(int64_t bits);
int64_t bone_rt_math_cos(int64_t bits);
int64_t bone_rt_math_tan(int64_t bits);
int64_t bone_rt_math_floor(int64_t bits);
int64_t bone_rt_math_ceil(int64_t bits);
int64_t bone_rt_math_round(int64_t bits);
int64_t bone_rt_math_exp(int64_t bits);
int64_t bone_rt_math_log(int64_t bits);
int64_t bone_rt_getenv(int64_t name, int64_t found_ptr);
int64_t bone_rt_net_tcp_connect(int64_t host, int64_t port, int64_t out_ptr);
int64_t bone_rt_net_tcp_listen(int64_t port, int64_t out_ptr);
int64_t bone_rt_net_listener_port(int64_t listener);
int64_t bone_rt_net_tcp_accept(int64_t listener, int64_t out_ptr);
int64_t bone_rt_net_tcp_read(int64_t stream, int64_t max, int64_t out_ptr);
int64_t bone_rt_net_tcp_write(int64_t stream, int64_t data, int64_t out_ptr);
int64_t bone_rt_net_tcp_close(int64_t stream);
int64_t bone_rt_net_listener_close(int64_t listener);
int64_t bone_rt_net_udp_bind(int64_t port, int64_t out_ptr);
int64_t bone_rt_net_udp_port(int64_t socket);
int64_t bone_rt_net_udp_send(int64_t socket, int64_t host, int64_t port,
                             int64_t data, int64_t out_ptr);
int64_t bone_rt_net_udp_recv(int64_t socket, int64_t max, int64_t out_ptr);
int64_t bone_rt_net_udp_close(int64_t socket);
int64_t bone_rt_net_resolve(int64_t host, int64_t out_ptr);
int64_t bone_rt_net_http_get(int64_t url, int64_t out_ptr);
int64_t bone_rt_thread_spawn(int64_t closure);
int64_t bone_rt_thread_join(int64_t thread);
int64_t bone_rt_channel_new(void);
int64_t bone_rt_channel_send(int64_t channel, int64_t value);
int64_t bone_rt_channel_recv(int64_t channel);
int64_t bone_rt_channel_try_recv(int64_t channel, int64_t found_ptr);
int64_t bone_rt_channel_close(int64_t channel);
int64_t bone_rt_mutex_new(void);
int64_t bone_rt_mutex_lock(int64_t mutex);
int64_t bone_rt_mutex_unlock(int64_t mutex);
int64_t bone_rt_atomic_new(int64_t value);
int64_t bone_rt_atomic_load(int64_t atomic);
int64_t bone_rt_atomic_add(int64_t atomic, int64_t delta);
int64_t bone_rt_atomic_cas(int64_t atomic, int64_t expected, int64_t value);

static int64_t S(const char *cstr) { return bone_rt_str_from_cstr(cstr); }
static int64_t bits_of(double d) {
    union { int64_t i; double d; } u;
    u.d = d;
    return u.i;
}
static double double_of(int64_t bits) {
    union { int64_t i; double d; } u;
    u.i = bits;
    return u.d;
}
static int approx(double a, double b) {
    double d = a - b;
    if (d < 0) d = -d;
    double scale = b < 0 ? -b : b;
    if (scale < 1.0) scale = 1.0;
    return d <= 1e-12 * scale;
}
static int str_is(int64_t s, const char *expected) {
    return bone_rt_str_eq(s, S(expected)) == 1;
}

static int g_checks;
static int g_failures;
static void check(int cond, const char *name) {
    g_checks++;
    if (!cond) {
        g_failures++;
        bone_rt_print_str(S("FAIL: "));
        bone_rt_println_str(S(name));
    }
}
static void show(const char *label, int64_t s) {
    bone_rt_print_str(S(label));
    bone_rt_println_str(s);
}

/* Linux-only: current RSS in KiB from /proc/self/status, or -1 when
 * unavailable (e.g. Windows), in which case the caller skips the
 * OS-return check instead of failing it. */
static int64_t rss_kb(void) {
    int64_t content = 0;
    if (bone_rt_file_read(S("/proc/self/status"),
                          (int64_t)(intptr_t)&content) != 0)
        return -1;
    const char *text = (const char *)(intptr_t)bone_rt_str_data(content);
    const char *label = "VmRSS:";
    for (int64_t i = 0; text[i]; i++) {
        int64_t j = 0;
        while (label[j] && text[i + j] == label[j]) j++;
        if (label[j] != '\0') continue;
        const char *p = text + i + j;
        while (*p == ' ' || *p == '\t') p++;
        int64_t value = 0;
        int digits = 0;
        while (*p >= '0' && *p <= '9') {
            value = value * 10 + (*p - '0');
            p++;
            digits++;
        }
        return digits ? value : -1;
    }
    return -1;
}

/* Fake Bone closures for spawn: env = { fn_ptr, capture0, ... }. */
static int64_t test_send_closure(int64_t env) {
    int64_t *slots = (int64_t *)(intptr_t)env;
    bone_rt_channel_send(slots[1], slots[2]);
    return 0;
}
static int64_t test_echo_closure(int64_t env) {
    int64_t *slots = (int64_t *)(intptr_t)env;
    int64_t conn = 0, data = 0, written = 0;
    if (bone_rt_net_tcp_accept(slots[1],
                               (int64_t)(intptr_t)&conn) != 0)
        return 0;
    if (bone_rt_net_tcp_read(conn, 1024, (int64_t)(intptr_t)&data) == 0)
        bone_rt_net_tcp_write(conn, bone_rt_str_concat(S("echo:"), data),
                              (int64_t)(intptr_t)&written);
    bone_rt_net_tcp_close(conn);
    return 0;
}
static int64_t make_closure(int64_t fn, int64_t capture0, int64_t capture1) {
    int64_t env = bone_rt_alloc(24);
    int64_t *slots = (int64_t *)(intptr_t)env;
    slots[0] = fn;
    slots[1] = capture0;
    slots[2] = capture1;
    return env;
}

int64_t bone_main_wants_args = 1;

int64_t bone_main_args(int64_t args) {
    /* ---- args ---- */
    check(bone_rt_vec_len(args) >= 1, "args has program name");
    show("args: ", bone_rt_str_join(args, S(" | ")));

    /* ---- allocator ---- */
    int64_t p = bone_rt_alloc(100);
    check(p != 0 && (p & 15) == 0, "alloc 16-byte aligned");
    int zeroed = 1;
    for (int i = 0; i < 100; i++)
        if (((char *)(intptr_t)p)[i] != 0) zeroed = 0;
    check(zeroed, "alloc zeroed");
    bone_rt_free(p);
    int64_t big = bone_rt_alloc(20 * 1024 * 1024); /* > one chunk */
    check(big != 0, "alloc larger than chunk");
    bone_rt_free(big);

    /* ---- allocator: large blocks return to the OS ---- */
    /* A small arena neighbour must survive large alloc/free cycles
     * untouched (freeing a direct block must not unmap the arena). */
    int64_t neighbour = bone_rt_alloc(64);
    for (int i = 0; i < 64; i++) ((char *)(intptr_t)neighbour)[i] = 'n';
    for (int round = 0; round < 3; round++) {
        int64_t size = 8 * 1024 * 1024;
        int64_t lp = bone_rt_alloc(size);
        char *bytes = (char *)(intptr_t)lp;
        check(lp != 0 && (lp & 15) == 0, "large alloc 16-byte aligned");
        int large_zeroed = bytes[0] == 0 && bytes[size / 2] == 0 &&
                           bytes[size - 1] == 0;
        for (int64_t i = 0; i < size; i += 4096)
            if (bytes[i] != 0) large_zeroed = 0;
        check(large_zeroed, "large alloc zeroed");
        for (int64_t i = 0; i < size; i += 4096)
            bytes[i] = (char)(round + 1);
        bytes[size - 1] = 'z';
        int intact = bytes[size - 1] == 'z';
        for (int64_t i = 0; i < size; i += 4096)
            if (bytes[i] != (char)(round + 1)) intact = 0;
        check(intact, "large alloc contents intact");
        bone_rt_free(lp);
    }
    int neighbour_ok = 1;
    for (int i = 0; i < 64; i++)
        if (((char *)(intptr_t)neighbour)[i] != 'n') neighbour_ok = 0;
    check(neighbour_ok, "arena neighbour survives large free");
    bone_rt_free(neighbour);

    /* Sizes either side of the 256 KiB direct-mapping threshold. */
    int64_t below = bone_rt_alloc(200 * 1024);
    int64_t above = bone_rt_alloc(256 * 1024);
    ((char *)(intptr_t)below)[200 * 1024 - 1] = 'b';
    ((char *)(intptr_t)above)[256 * 1024 - 1] = 'a';
    check(((char *)(intptr_t)below)[200 * 1024 - 1] == 'b' &&
              ((char *)(intptr_t)above)[256 * 1024 - 1] == 'a',
          "threshold boundary allocs intact");
    bone_rt_free(below);
    bone_rt_free(above);
    int64_t again = bone_rt_alloc(256 * 1024);
    check(again != 0 && ((char *)(intptr_t)again)[0] == 0,
          "large realloc after free zeroed");
    bone_rt_free(again);

    /* RSS must actually drop when a large block is freed (Linux;
     * skipped where /proc is unavailable). Conservative bound:
     * at least half of the 64 MiB block. */
    if (rss_kb() >= 0) {
        int64_t size = 64 * 1024 * 1024;
        int64_t lp = bone_rt_alloc(size);
        char *bytes = (char *)(intptr_t)lp;
        for (int64_t i = 0; i < size; i += 4096) bytes[i] = 1;
        int64_t rss_before = rss_kb();
        bone_rt_free(lp);
        int64_t rss_after = rss_kb();
        bone_rt_print_str(S("rss KiB before/after large free: "));
        bone_rt_print_str(bone_rt_int_to_string(rss_before));
        bone_rt_print_str(S(" / "));
        bone_rt_println_str(bone_rt_int_to_string(rss_after));
        check(rss_before - rss_after >= 32 * 1024,
              "large free returns memory to OS (RSS drops)");
    }

    /* Growth paths crossing the threshold: Vec items go direct at
     * cap 32768 (256 KiB) and each growth frees the old array;
     * a >1 MiB repeated string is one direct allocation. */
    int64_t grown = bone_rt_vec_new(0);
    for (int64_t i = 0; i < 100000; i++) bone_rt_vec_push(grown, i);
    check(bone_rt_vec_len(grown) == 100000 &&
              bone_rt_vec_get(grown, 0) == 0 &&
              bone_rt_vec_get(grown, 99999) == 99999,
          "vec growth across large threshold");
    int64_t long_str = bone_rt_str_repeat(S("abcd"), 300000);
    check(bone_rt_str_len(long_str) == 1200000 &&
              ((const char *)(intptr_t)bone_rt_str_data(long_str))
                      [1199999] == 'd',
          "large string repeat intact");

    /* ---- strings ---- */
    check(str_is(bone_rt_str_concat(S("bone"), S("lang")), "bonelang"),
          "str_concat");
    check(bone_rt_str_len(S("hello")) == 5, "str_len");
    check(bone_rt_str_cmp(S("abc"), S("abd")) == -1, "str_cmp lt");
    check(bone_rt_str_cmp(S("abc"), S("abc")) == 0, "str_cmp eq");
    check(bone_rt_str_cmp(S("abd"), S("abc")) == 1, "str_cmp gt");
    check(str_is(bone_rt_str_upper(S("Bone42")), "BONE42"), "str_upper");
    check(str_is(bone_rt_str_lower(S("Bone42")), "bone42"), "str_lower");
    check(str_is(bone_rt_str_trim(S("  hi\t\n")), "hi"), "str_trim");
    check(bone_rt_str_contains(S("bonelang"), S("nela")) == 1, "contains");
    check(bone_rt_str_contains(S("bonelang"), S("xyz")) == 0, "!contains");
    check(bone_rt_str_starts_with(S("bonelang"), S("bone")) == 1,
          "starts_with");
    check(bone_rt_str_ends_with(S("bonelang"), S("lang")) == 1,
          "ends_with");
    check(bone_rt_str_index_of(S("bonelang"), S("lang")) == 4, "index_of");
    check(bone_rt_str_index_of(S("bonelang"), S("zz")) == -1, "index_of -1");
    check(str_is(bone_rt_str_replace(S("a-b-a"), S("a"), S("xy")),
                 "xy-b-xy"),
          "str_replace");
    check(str_is(bone_rt_str_repeat(S("ab"), 3), "ababab"), "str_repeat");
    check(str_is(bone_rt_str_slice(S("bonelang"), 4, 8), "lang"),
          "str_slice");
    int64_t parts = bone_rt_str_split(S("a,,b,"), S(","));
    check(bone_rt_vec_len(parts) == 4, "split count");
    check(str_is(bone_rt_vec_get(parts, 1), ""), "split empty part");
    check(str_is(bone_rt_str_join(parts, S("+")), "a++b+"), "str_join");
    int64_t chars = bone_rt_str_split(S("a\xc3\xa9" "b"), S(""));
    check(bone_rt_vec_len(chars) == 3, "split empty sep = codepoints");
    /* "a" + U+00E9 + U+1F600 + "b" : 8 bytes, 4 codepoints */
    int64_t uni = S("a\xc3\xa9\xf0\x9f\x98\x80" "b");
    check(bone_rt_str_len(uni) == 8, "str_len is bytes");
    check(bone_rt_str_char_at(uni, 0) == 'a', "char_at 0");
    check(bone_rt_str_char_at(uni, 1) == 0xE9, "char_at e-acute");
    check(bone_rt_str_char_at(uni, 2) == 0x1F600, "char_at emoji");
    check(bone_rt_str_char_at(uni, 3) == 'b', "char_at last");

    /* ---- conversions ---- */
    check(str_is(bone_rt_int_to_string(0), "0"), "int_to_string 0");
    check(str_is(bone_rt_int_to_string(-42), "-42"), "int_to_string -42");
    check(str_is(bone_rt_int_to_string(INT64_MIN),
                 "-9223372036854775808"),
          "int_to_string INT64_MIN");
    check(str_is(bone_rt_bool_to_string(1), "true"), "bool_to_string");
    check(str_is(bone_rt_char_to_string(0x1F600),
                 "\xf0\x9f\x98\x80"),
          "char_to_string emoji");

    check(str_is(bone_rt_float_to_string(bits_of(0.0)), "0"), "f2s 0");
    check(str_is(bone_rt_float_to_string(bits_of(-0.0)), "-0"), "f2s -0");
    check(str_is(bone_rt_float_to_string(bits_of(3.0)), "3"), "f2s 3");
    check(str_is(bone_rt_float_to_string(bits_of(0.1)), "0.1"), "f2s 0.1");
    check(str_is(bone_rt_float_to_string(bits_of(1.0 / 3.0)),
                 "0.3333333333333333"),
          "f2s 1/3");
    check(str_is(bone_rt_float_to_string(bits_of(100000.0)), "100000"),
          "f2s 100000");
    check(str_is(bone_rt_float_to_string(bits_of(1e16)), "1e+16"),
          "f2s 1e16");
    check(str_is(bone_rt_float_to_string(bits_of(0.00001)), "1e-05"),
          "f2s 1e-5");
    check(str_is(bone_rt_float_to_string(bits_of(123456.789)),
                 "123456.789"),
          "f2s 123456.789");
    show("f2s pi: ", bone_rt_float_to_string(bits_of(3.141592653589793)));
    show("f2s max: ",
         bone_rt_float_to_string(bits_of(1.7976931348623157e308)));
    show("f2s min-subnormal: ",
         bone_rt_float_to_string(bits_of(5e-324)));
    /* Round-trip: parse(float_to_string(x)) == x for a spread. */
    {
        double vals[] = {0.1, 1.0 / 3.0, 3.141592653589793, 1e16,
                         1e-5, 123456.789, 2.5, -98765.4321, 1e100,
                         1e-100, 9007199254740992.0, 0.5, 6.02e23};
        int rt_ok = 1;
        for (unsigned i = 0; i < sizeof(vals) / sizeof(vals[0]); i++) {
            int64_t text = bone_rt_float_to_string(bits_of(vals[i]));
            int64_t parsed = 0;
            if (bone_rt_parse_float(text,
                                    (int64_t)(intptr_t)&parsed) != 0 ||
                parsed != bits_of(vals[i]))
                rt_ok = 0;
        }
        check(rt_ok, "float string round-trip");
    }

    int64_t iv = 0;
    check(bone_rt_parse_int(S("-123"), (int64_t)(intptr_t)&iv) == 0 &&
              iv == -123,
          "parse_int ok");
    check(bone_rt_parse_int(S("9223372036854775807"),
                            (int64_t)(intptr_t)&iv) == 0 &&
              iv == INT64_MAX,
          "parse_int max");
    check(bone_rt_parse_int(S("9223372036854775808"),
                            (int64_t)(intptr_t)&iv) == 1,
          "parse_int overflow err");
    check(bone_rt_parse_int(S("12x"), (int64_t)(intptr_t)&iv) == 1,
          "parse_int junk err");
    check(bone_rt_parse_int(S(" 12"), (int64_t)(intptr_t)&iv) == 1,
          "parse_int space err");
    check(bone_rt_parse_int(S(""), (int64_t)(intptr_t)&iv) == 1,
          "parse_int empty err");

    int64_t fb = 0;
    check(bone_rt_parse_float(S("-1.5e3"), (int64_t)(intptr_t)&fb) == 0 &&
              double_of(fb) == -1500.0,
          "parse_float ok");
    check(bone_rt_parse_float(S(".25"), (int64_t)(intptr_t)&fb) == 0 &&
              double_of(fb) == 0.25,
          "parse_float .25");
    check(bone_rt_parse_float(S("1e999"), (int64_t)(intptr_t)&fb) == 1,
          "parse_float overflow err");
    check(bone_rt_parse_float(S("1.2.3"), (int64_t)(intptr_t)&fb) == 1,
          "parse_float junk err");
    check(bone_rt_parse_float(S("inf"), (int64_t)(intptr_t)&fb) == 0 &&
              double_of(fb) > 1e308,
          "parse_float inf");

    /* ---- vec ---- */
    int64_t v = bone_rt_vec_new(0);
    bone_rt_vec_push(v, 5);
    bone_rt_vec_push(v, 3);
    bone_rt_vec_push(v, 9);
    bone_rt_vec_push(v, 3);
    check(bone_rt_vec_len(v) == 4, "vec_len");
    check(bone_rt_vec_get(v, 2) == 9, "vec_get");
    bone_rt_vec_set(v, 2, 7);
    check(bone_rt_vec_contains_int(v, 7) == 1, "vec_contains_int");
    check(bone_rt_vec_index_of_int(v, 3) == 1, "vec_index_of_int");
    bone_rt_vec_sort_int(v);
    check(bone_rt_vec_get(v, 0) == 3 && bone_rt_vec_get(v, 3) == 7,
          "vec_sort_int");
    bone_rt_vec_reverse(v);
    check(bone_rt_vec_get(v, 0) == 7, "vec_reverse");
    check(bone_rt_vec_pop(v) == 3, "vec_pop");
    bone_rt_vec_insert(v, 1, 100);
    check(bone_rt_vec_get(v, 1) == 100, "vec_insert");
    check(bone_rt_vec_remove(v, 1) == 100, "vec_remove");
    int64_t v2 = bone_rt_vec_slice(v, 0, 2);
    check(bone_rt_vec_len(v2) == 2, "vec_slice");
    int64_t v3 = bone_rt_vec_concat(v, v2);
    check(bone_rt_vec_len(v3) == bone_rt_vec_len(v) + 2, "vec_concat");
    bone_rt_vec_clear(v3);
    check(bone_rt_vec_len(v3) == 0, "vec_clear");

    int64_t vf = bone_rt_vec_new(0);
    bone_rt_vec_push(vf, bits_of(2.5));
    bone_rt_vec_push(vf, bits_of(-1.0));
    bone_rt_vec_push(vf, bits_of(0.0));
    bone_rt_vec_sort_float(vf);
    check(double_of(bone_rt_vec_get(vf, 0)) == -1.0 &&
              double_of(bone_rt_vec_get(vf, 2)) == 2.5,
          "vec_sort_float");

    int64_t vs = bone_rt_vec_new(0);
    bone_rt_vec_push(vs, S("pear"));
    bone_rt_vec_push(vs, S("apple"));
    bone_rt_vec_push(vs, S("fig"));
    bone_rt_vec_sort_str(vs);
    check(str_is(bone_rt_vec_get(vs, 0), "apple"), "vec_sort_str");
    check(bone_rt_vec_contains_str(vs, S("fig")) == 1,
          "vec_contains_str");

    /* ---- map ---- */
    int64_t m = bone_rt_map_new(0);
    bone_rt_map_set(m, 10, 100);
    bone_rt_map_set(m, 20, 200);
    bone_rt_map_set(m, 10, 111); /* overwrite */
    int64_t found = 0;
    check(bone_rt_map_len(m) == 2, "map_len");
    check(bone_rt_map_get(m, 10, (int64_t)(intptr_t)&found) == 111 &&
              found == 1,
          "map_get overwrite");
    check(bone_rt_map_get(m, 99, (int64_t)(intptr_t)&found) == 0 &&
              found == 0,
          "map_get missing");
    check(bone_rt_map_has(m, 20) == 1, "map_has");
    check(bone_rt_map_remove(m, 20) == 1, "map_remove");
    check(bone_rt_map_remove(m, 20) == 0, "map_remove again");
    check(bone_rt_vec_len(bone_rt_map_keys(m)) == 1, "map_keys");
    check(bone_rt_vec_len(bone_rt_map_values(m)) == 1, "map_values");
    bone_rt_map_clear(m);
    check(bone_rt_map_len(m) == 0, "map_clear");

    int64_t ms = bone_rt_map_new(1);
    bone_rt_map_set(ms, S("hp"), 100);
    bone_rt_map_set(ms, S("mp"), 50);
    /* Different String object, same content: must hit. */
    check(bone_rt_map_get(ms, S("hp"), (int64_t)(intptr_t)&found) == 100 &&
              found == 1,
          "map string key by content");

    /* Tombstone stress: churn far more keys than the table holds. */
    int64_t churn = bone_rt_map_new(0);
    for (int64_t i = 0; i < 20000; i++) {
        bone_rt_map_set(churn, i, i * 2);
        if (i >= 10) bone_rt_map_remove(churn, i - 10);
    }
    check(bone_rt_map_len(churn) == 10, "map churn len");
    check(bone_rt_map_get(churn, 19999, (int64_t)(intptr_t)&found) ==
                  39998 &&
              found == 1,
          "map churn value");

    /* ---- JSON ---- */
    int64_t node = 0;
    int64_t doc = S("{\"name\":\"bone\",\"hp\":100,\"ratio\":1.5,"
                    "\"alive\":true,\"tags\":[\"a\",\"b\"],"
                    "\"nested\":{\"x\":null},\"big\":9223372036854775807}");
    check(bone_rt_json_parse(doc, (int64_t)(intptr_t)&node) == 0,
          "json_parse ok");
    check(bone_rt_json_kind(node) == 6, "json kind object");
    check(bone_rt_json_len(node) == 7, "json_len object");
    int64_t hp = bone_rt_json_get(node, S("hp"),
                                  (int64_t)(intptr_t)&found);
    check(found == 1 && bone_rt_json_as_int(hp, 0) == 100, "json get int");
    int64_t name = bone_rt_json_get(node, S("name"),
                                    (int64_t)(intptr_t)&found);
    check(found == 1 && str_is(bone_rt_json_as_string(name, 0), "bone"),
          "json get string");
    int64_t tags = bone_rt_json_get(node, S("tags"),
                                    (int64_t)(intptr_t)&found);
    check(found == 1 && bone_rt_json_len(tags) == 2, "json array len");
    int64_t tag1 = bone_rt_json_at(tags, 1, (int64_t)(intptr_t)&found);
    check(found == 1 && str_is(bone_rt_json_as_string(tag1, 0), "b"),
          "json at");
    int64_t ratio = bone_rt_json_get(node, S("ratio"),
                                     (int64_t)(intptr_t)&found);
    check(approx(double_of(bone_rt_json_as_float_bits(ratio, 0)), 1.5),
          "json as float");
    int64_t alive = bone_rt_json_get(node, S("alive"),
                                     (int64_t)(intptr_t)&found);
    check(bone_rt_json_as_bool(alive, 0) == 1, "json as bool");
    bone_rt_json_get(node, S("missing"), (int64_t)(intptr_t)&found);
    check(found == 0, "json get missing");
    show("json stringify: ", bone_rt_json_stringify(node));

    int64_t esc = 0;
    check(bone_rt_json_parse(S("\"a\\n\\u00e9\\ud83d\\ude00\""),
                             (int64_t)(intptr_t)&esc) == 0 &&
              str_is(bone_rt_json_as_string(esc, 0),
                     "a\n\xc3\xa9\xf0\x9f\x98\x80"),
          "json escapes + surrogate pair");
    check(bone_rt_json_parse(S("[1,2,]"), (int64_t)(intptr_t)&esc) == 1,
          "json trailing comma err");
    check(bone_rt_json_parse(S("{\"a\":}"), (int64_t)(intptr_t)&esc) == 1,
          "json missing value err");
    check(bone_rt_json_parse(S("01"), (int64_t)(intptr_t)&esc) == 1,
          "json leading zero err");

    int64_t built_vec = bone_rt_vec_new(0);
    bone_rt_vec_push(built_vec, bone_rt_json_int(1));
    bone_rt_vec_push(built_vec, bone_rt_json_string(S("two")));
    bone_rt_vec_push(built_vec, bone_rt_json_bool(0));
    bone_rt_vec_push(built_vec, bone_rt_json_null());
    bone_rt_vec_push(built_vec, bone_rt_json_float(bits_of(2.5)));
    check(str_is(bone_rt_json_stringify(bone_rt_json_array(built_vec)),
                 "[1,\"two\",false,null,2.5]"),
          "json constructors + stringify");
    int64_t built_map = bone_rt_map_new(1);
    bone_rt_map_set(built_map, S("k"), bone_rt_json_int(9));
    check(str_is(bone_rt_json_stringify(bone_rt_json_object(built_map)),
                 "{\"k\":9}"),
          "json object constructor");

    /* ---- files ---- */
    int64_t path = S("bone_rt_test_data.txt");
    check(bone_rt_file_write(path, S("hello file")) == 0, "file_write");
    check(bone_rt_file_exists(path) == 1, "file_exists");
    check(bone_rt_file_append(path, S("!")) == 0, "file_append");
    int64_t content = 0;
    check(bone_rt_file_read(path, (int64_t)(intptr_t)&content) == 0 &&
              str_is(content, "hello file!"),
          "file_read");
    check(bone_rt_file_delete(path) == 0, "file_delete");
    check(bone_rt_file_exists(path) == 0, "file gone");
    check(bone_rt_file_read(path, (int64_t)(intptr_t)&content) == 1,
          "file_read missing err");

    /* ---- time ---- */
    check(bone_rt_time_now_ms() > 1700000000000LL, "time_now_ms sane");
    check(str_is(bone_rt_time_format(0), "1970-01-01 00:00:00"),
          "time_format epoch");
    check(str_is(bone_rt_time_format(1700000000000LL),
                 "2023-11-14 22:13:20"),
          "time_format known");
    check(str_is(bone_rt_time_format(-1), "1969-12-31 23:59:59"),
          "time_format negative");
    bone_rt_sleep_ms(5);

    /* ---- random ---- */
    bone_rt_random_seed(42);
    int64_t r1 = bone_rt_random_next();
    int64_t r2 = bone_rt_random_next();
    bone_rt_random_seed(42);
    check(bone_rt_random_next() == r1 && bone_rt_random_next() == r2,
          "random deterministic with seed");
    bone_rt_print_str(S("random seed42 first: "));
    bone_rt_println_str(bone_rt_int_to_string(r1));
    bone_rt_random_seed(7);
    int range_ok = 1;
    for (int i = 0; i < 1000; i++) {
        int64_t x = bone_rt_random_range(-5, 5);
        if (x < -5 || x >= 5) range_ok = 0;
    }
    check(range_ok, "random_range bounds");
    bone_rt_random_seed(0); /* back to system seed */
    (void)bone_rt_random_next();

    /* ---- math ---- */
    check(approx(double_of(bone_rt_math_sqrt(bits_of(2.0))),
                 1.4142135623730951),
          "sqrt2");
    check(double_of(bone_rt_math_sqrt(bits_of(9.0))) == 3.0, "sqrt9 exact");
    check(approx(double_of(bone_rt_math_pow(bits_of(2.0), bits_of(10.0))),
                 1024.0),
          "pow 2^10");
    check(approx(double_of(bone_rt_math_pow(bits_of(9.0), bits_of(0.5))),
                 3.0),
          "pow 9^0.5");
    check(approx(double_of(bone_rt_math_pow(bits_of(-2.0), bits_of(3.0))),
                 -8.0),
          "pow (-2)^3");
    check(approx(double_of(bone_rt_math_sin(bits_of(1.5707963267948966))),
                 1.0),
          "sin pi/2");
    check(approx(double_of(bone_rt_math_cos(bits_of(0.0))), 1.0), "cos 0");
    check(approx(double_of(bone_rt_math_tan(bits_of(0.7853981633974483))),
                 1.0),
          "tan pi/4");
    check(approx(double_of(bone_rt_math_sin(bits_of(100.0))),
                 -0.5063656411097588),
          "sin 100");
    check(approx(double_of(bone_rt_math_exp(bits_of(1.0))),
                 2.718281828459045),
          "exp 1");
    check(approx(double_of(bone_rt_math_log(bits_of(2.718281828459045))),
                 1.0),
          "log e");
    check(double_of(bone_rt_math_floor(bits_of(-1.5))) == -2.0, "floor");
    check(double_of(bone_rt_math_ceil(bits_of(-1.5))) == -1.0, "ceil");
    check(double_of(bone_rt_math_round(bits_of(2.5))) == 3.0, "round up");
    check(double_of(bone_rt_math_round(bits_of(-2.5))) == -3.0,
          "round half away");

    /* ---- getenv / stdin (driven by the test harness env) ---- */
    int64_t env_found = 0;
    int64_t env_val = bone_rt_getenv(S("BONE_RT_TEST_ENV"),
                                     (int64_t)(intptr_t)&env_found);
    if (env_found) {
        check(str_is(env_val, "hello"), "getenv value");
    } else {
        bone_rt_println_str(S("(BONE_RT_TEST_ENV not set, getenv "
                              "value check skipped)"));
    }
    int64_t stdin_flag = bone_rt_getenv(S("BONE_RT_TEST_STDIN"),
                                        (int64_t)(intptr_t)&env_found);
    if (env_found && str_is(stdin_flag, "1")) {
        int64_t line = bone_rt_read_line();
        show("read_line: ", line);
        check(str_is(line, "hello line"), "read_line");
    }

    /* ---- threads: atomic / mutex / channel / spawn ---- */
    int64_t atomic = bone_rt_atomic_new(10);
    check(bone_rt_atomic_add(atomic, 5) == 15, "atomic_add returns new");
    check(bone_rt_atomic_cas(atomic, 15, 99) == 1, "atomic_cas success");
    check(bone_rt_atomic_cas(atomic, 15, 1) == 0, "atomic_cas failure");
    check(bone_rt_atomic_load(atomic) == 99, "atomic_load");
    int64_t mutex = bone_rt_mutex_new();
    bone_rt_mutex_lock(mutex);
    bone_rt_mutex_unlock(mutex);
    check(1, "mutex lock/unlock");
    int64_t channel = bone_rt_channel_new();
    found = -1;
    check(bone_rt_channel_try_recv(channel,
                                   (int64_t)(intptr_t)&found) == 0 &&
              found == 0,
          "channel try_recv empty");
    int64_t worker = bone_rt_thread_spawn(make_closure(
        (int64_t)(intptr_t)&test_send_closure, channel, 42));
    check(bone_rt_channel_recv(channel) == 42, "spawn closure channel");
    bone_rt_thread_join(worker);
    bone_rt_thread_join(worker); /* joining twice is a no-op */
    check(1, "thread join twice");
    bone_rt_channel_close(channel);
    check(bone_rt_channel_try_recv(channel,
                                   (int64_t)(intptr_t)&found) == 0 &&
              found == 0,
          "channel try_recv closed");

    /* ---- net: resolve / https / tcp echo / udp / refused ---- */
    int64_t out = 0;
    check(bone_rt_net_resolve(S("localhost"),
                              (int64_t)(intptr_t)&out) == 0 &&
              str_is(out, "127.0.0.1"),
          "resolve localhost");
    check(bone_rt_net_http_get(S("https://example.com/"),
                               (int64_t)(intptr_t)&out) == 1 &&
              str_is(out, "https not supported yet (no TLS)"),
          "https is Err");
    int64_t listener = 0;
    check(bone_rt_net_tcp_listen(0, (int64_t)(intptr_t)&listener) == 0,
          "tcp_listen ephemeral");
    int64_t port = bone_rt_net_listener_port(listener);
    check(port > 0, "listener_port");
    int64_t echo = bone_rt_thread_spawn(make_closure(
        (int64_t)(intptr_t)&test_echo_closure, listener, 0));
    int64_t conn = 0;
    check(bone_rt_net_tcp_connect(S("127.0.0.1"), port,
                                  (int64_t)(intptr_t)&conn) == 0,
          "tcp_connect loopback");
    check(bone_rt_net_tcp_write(conn, S("hello"),
                                (int64_t)(intptr_t)&out) == 0 && out == 5,
          "tcp_write");
    check(bone_rt_net_tcp_read(conn, 1024,
                               (int64_t)(intptr_t)&out) == 0 &&
              str_is(out, "echo:hello"),
          "tcp_read echo");
    bone_rt_net_tcp_close(conn);
    bone_rt_thread_join(echo);
    bone_rt_net_listener_close(listener);
    check(bone_rt_net_tcp_connect(S("127.0.0.1"), port,
                                  (int64_t)(intptr_t)&out) == 1,
          "connect refused is Err");
    int64_t udp = 0;
    check(bone_rt_net_udp_bind(0, (int64_t)(intptr_t)&udp) == 0,
          "udp_bind ephemeral");
    check(bone_rt_net_udp_send(udp, S("127.0.0.1"),
                               bone_rt_net_udp_port(udp), S("ping"),
                               (int64_t)(intptr_t)&out) == 0 && out == 4,
          "udp_send loopback");
    check(bone_rt_net_udp_recv(udp, 1024,
                               (int64_t)(intptr_t)&out) == 0 &&
              str_is(out, "ping"),
          "udp_recv loopback");
    bone_rt_net_udp_close(udp);

    bone_rt_print_str(S("checks: "));
    bone_rt_print_str(bone_rt_int_to_string(g_checks));
    bone_rt_print_str(S(", failures: "));
    bone_rt_println_str(bone_rt_int_to_string(g_failures));
    if (g_failures == 0) bone_rt_println_str(S("ALL PASS"));
    return g_failures;
}
