/*
 * Bone language native runtime (v0.2.0-alpha)
 * ====================================
 *
 * Freestanding C, no libc. Compiled once per target and linked directly
 * into every Bone executable:
 *
 *   clang --target=x86_64-unknown-linux-gnu  -ffreestanding -nostdlib \
 *         -fno-stack-protector -O2 -c bone_runtime.c
 *   clang --target=aarch64-unknown-linux-gnu -ffreestanding -nostdlib \
 *         -fno-stack-protector -O2 -c bone_runtime.c
 *   clang --target=x86_64-pc-windows-msvc    -ffreestanding -nostdlib \
 *         -fno-stack-protector -O2 -c bone_runtime.c
 *
 * ABI (see README.md for the full contract):
 *   - Every Bone value travels in an int64_t slot. Float is the IEEE-754
 *     double bit pattern, Bool is 0/1, Char is a Unicode codepoint, and
 *     String/Vec/Map/struct/enum/tuple/closure/JSON values are pointers
 *     carried in an int64_t.
 *   - Heap layouts the compiler depends on:
 *       String: { int64_t len; char data[]; }   data[len] == '\0'
 *       Vec:    { int64_t len; int64_t cap; int64_t *items; }
 *       Map:    { int64_t len; int64_t cap; int64_t *keys;
 *                 int64_t *vals; int64_t key_kind; ...runtime-private... }
 *       JSON:   { int64_t kind; int64_t i; double f; void *p; }
 *   - The compiler emits both bone_main and bone_main_args (the real
 *     entry shim plus a return-0 stub) plus the data symbol
 *     bone_main_wants_args (0 or 1); the runtime calls only the
 *     selected one. Weak defaults cover all three symbols.
 *
 * OS interface:
 *   - Linux: raw syscalls via inline asm (x86_64 `syscall`, aarch64
 *     `svc 0`). No libc, no dynamic loader requirement (static link).
 *   - Windows: kernel32 only, declared by hand below (no windows.h).
 *
 * Threading (std.thread): real OS threads (Linux clone+futex,
 * Windows CreateThread). The allocator, printing, stdin and the RNG
 * are internally locked; channels/mutexes/atomics are the safe
 * sharing paths. Mutating a shared Vec/Map/String from two threads
 * is a data race (no borrow checker yet) and is undefined.
 * Networking (std.net): IPv4 TCP/UDP + HTTP/HTTPS. Linux uses
 * socket syscalls and a minimal built-in DNS resolver; Windows
 * loads ws2_32 dynamically at first use (see the dynamic-resolution
 * section: the import library only contains kernel32 basics).
 * HTTPS on Linux is provided by the system OpenSSL command
 * (`openssl s_client`, see the TLS transport below for why a
 * subprocess is used instead of dlopen); on Windows https is an
 * honest Err until a verified SChannel/WinHTTP backend exists.
 */

#include <stdint.h>
#include <stddef.h>

/* ------------------------------------------------------------------ */
/* Platform selection                                                  */
/* ------------------------------------------------------------------ */

#if defined(_WIN32)
#  define BONE_WINDOWS 1
#  if !defined(__x86_64__)
#    error "Bone runtime: Windows target is x86_64 only in v0.1.0-alpha"
#  endif
#elif defined(__linux__)
#  define BONE_LINUX 1
#  if !defined(__x86_64__) && !defined(__aarch64__)
#    error "Bone runtime: Linux targets are x86_64 and aarch64 in v0.1.0-alpha"
#  endif
#else
#  error "Bone runtime: unsupported platform (need Linux or Windows)"
#endif

#define BONE_NORETURN __attribute__((noreturn))
#define BONE_WEAK     __attribute__((weak))

/* ------------------------------------------------------------------ */
/* Heap layouts (compiler-visible; offsets are part of the ABI)        */
/* ------------------------------------------------------------------ */

typedef struct BoneString {
    int64_t len;          /* byte length, not counting the NUL */
    char    data[];       /* len bytes, then a NUL terminator  */
} BoneString;

typedef struct BoneVec {
    int64_t  len;
    int64_t  cap;
    int64_t *items;
} BoneVec;

typedef struct BoneMap {
    int64_t       len;
    int64_t       cap;       /* capacity of keys/vals/state arrays */
    int64_t      *keys;
    int64_t      *vals;
    int64_t       key_kind;  /* 0 = Int/Bool/Char, 1 = String      */
    /* Runtime-private trailing field (offset 40). The compiler must not
     * read, write, or copy a Map header by value; maps are always passed
     * by pointer. state[i]: 0 = empty, 1 = occupied, 2 = tombstone. */
    unsigned char *state;
    int64_t        used;  /* occupied + tombstone slots (private) */
    uint64_t      *hashes; /* cached key hash per slot (private);
                            * only meaningful where state[i] == 1.
                            * Allocated for String keys only (int
                            * keys compare and re-hash cheaply, so
                            * the cache would be pure traffic).
                            * Lets probing skip key compares on a
                            * hash mismatch and rehashing skip
                            * re-hashing every key. */
} BoneMap;

/* JSON node kinds */
enum {
    BONE_JSON_NULL   = 0,
    BONE_JSON_BOOL   = 1,  /* i: 0/1                    */
    BONE_JSON_INT    = 2,  /* i: value                  */
    BONE_JSON_FLOAT  = 3,  /* f: value                  */
    BONE_JSON_STRING = 4,  /* p: BoneString*            */
    BONE_JSON_ARRAY  = 5,  /* p: BoneVec* of node ptrs  */
    BONE_JSON_OBJECT = 6   /* p: BoneMap* String -> node*/
};

typedef struct BoneJson {
    int64_t kind;
    int64_t i;
    double  f;
    void   *p;
} BoneJson;

/* ------------------------------------------------------------------ */
/* User program entry points (emitted by the Bone compiler)            */
/* ------------------------------------------------------------------ */

/* Exactly one of these is emitted by the compiler. Weak defaults below
 * let the linker accept either one (ELF and COFF/lld both honour a
 * strong definition over these weak ones). */
BONE_WEAK int64_t bone_main(void)                { return 0; }
BONE_WEAK int64_t bone_main_args(int64_t args)   { (void)args; return 0; }
BONE_WEAK int64_t bone_main_wants_args = 0;

/* ------------------------------------------------------------------ */
/* Forward declarations of the runtime ABI                             */
/* ------------------------------------------------------------------ */

void     bone_rt_init(void);
int64_t  bone_rt_main(int64_t argc, char **argv);
int64_t  bone_rt_alloc(int64_t size);
int64_t  bone_rt_free(int64_t ptr);
BONE_NORETURN void bone_rt_exit(int64_t code);
BONE_NORETURN void bone_rt_panic(int64_t msg, int64_t file, int64_t line, int64_t col);
BONE_NORETURN void bone_rt_panic_cstr(const char *msg);

int64_t  bone_rt_str_from_cstr(const char *s);
int64_t  bone_rt_str_from_bytes(int64_t ptr, int64_t len);
int64_t  bone_rt_str_len(int64_t s);
int64_t  bone_rt_str_concat(int64_t a, int64_t b);
int64_t  bone_rt_str_concat3(int64_t a, int64_t b, int64_t c);
int64_t  bone_rt_str_eq(int64_t a, int64_t b);
int64_t  bone_rt_str_cmp(int64_t a, int64_t b);
int64_t  bone_rt_str_data(int64_t s);
int64_t  bone_rt_str_char_at(int64_t s, int64_t idx);
int64_t  bone_rt_str_char_at_loc(int64_t s, int64_t idx, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_str_slice_loc(int64_t s, int64_t start, int64_t end, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_str_slice(int64_t s, int64_t start, int64_t end);
int64_t  bone_rt_str_upper(int64_t s);
int64_t  bone_rt_str_lower(int64_t s);
int64_t  bone_rt_str_trim(int64_t s);
int64_t  bone_rt_str_contains(int64_t s, int64_t sub);
int64_t  bone_rt_str_starts_with(int64_t s, int64_t prefix);
int64_t  bone_rt_str_ends_with(int64_t s, int64_t suffix);
int64_t  bone_rt_str_replace(int64_t s, int64_t from, int64_t to);
int64_t  bone_rt_str_split(int64_t s, int64_t sep);
int64_t  bone_rt_str_join(int64_t vec, int64_t sep);
int64_t  bone_rt_str_repeat(int64_t s, int64_t n);
int64_t  bone_rt_str_index_of(int64_t s, int64_t sub);

int64_t  bone_rt_int_to_string(int64_t i);
int64_t  bone_rt_float_to_string(int64_t bits);
int64_t  bone_rt_bool_to_string(int64_t b);
int64_t  bone_rt_char_to_string(int64_t cp);
int64_t  bone_rt_parse_int(int64_t s, int64_t out_ptr);
int64_t  bone_rt_parse_float(int64_t s, int64_t out_bits_ptr);

int64_t  bone_rt_print_str(int64_t s);
int64_t  bone_rt_println_str(int64_t s);
int64_t  bone_rt_eprint_str(int64_t s);
int64_t  bone_rt_read_line(void);
int64_t  bone_rt_read_all_stdin(void);

int64_t  bone_rt_vec_new(int64_t cap_hint);
int64_t  bone_rt_vec_with_capacity(int64_t capacity);
int64_t  bone_rt_vec_reserve(int64_t vec, int64_t capacity);
int64_t  bone_rt_vec_capacity(int64_t vec);
int64_t  bone_rt_vec_push(int64_t vec, int64_t val);
int64_t  bone_rt_vec_pop(int64_t vec);
int64_t  bone_rt_vec_len(int64_t vec);
int64_t  bone_rt_vec_get(int64_t vec, int64_t idx);
int64_t  bone_rt_vec_get_loc(int64_t vec, int64_t idx, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_vec_set_loc(int64_t vec, int64_t idx, int64_t val, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_vec_slice_loc(int64_t vec, int64_t start, int64_t end, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_vec_remove_loc(int64_t vec, int64_t idx, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_vec_insert_loc(int64_t vec, int64_t idx, int64_t val, int64_t file, int64_t line, int64_t col);
int64_t  bone_rt_vec_set(int64_t vec, int64_t idx, int64_t val);
int64_t  bone_rt_vec_contains_int(int64_t vec, int64_t val);
int64_t  bone_rt_vec_contains_str(int64_t vec, int64_t val);
int64_t  bone_rt_vec_index_of_int(int64_t vec, int64_t val);
int64_t  bone_rt_vec_reverse(int64_t vec);
int64_t  bone_rt_vec_sort_int(int64_t vec);
int64_t  bone_rt_vec_sort_float(int64_t vec);
int64_t  bone_rt_vec_sort_str(int64_t vec);
int64_t  bone_rt_vec_slice(int64_t vec, int64_t start, int64_t end);
int64_t  bone_rt_vec_concat(int64_t a, int64_t b);
int64_t  bone_rt_vec_clear(int64_t vec);
int64_t  bone_rt_vec_remove(int64_t vec, int64_t idx);
int64_t  bone_rt_vec_insert(int64_t vec, int64_t idx, int64_t val);

int64_t  bone_rt_map_new(int64_t key_kind);
int64_t  bone_rt_map_with_capacity(int64_t key_kind, int64_t capacity);
int64_t  bone_rt_map_reserve(int64_t map, int64_t capacity);
int64_t  bone_rt_map_capacity(int64_t map);
int64_t  bone_rt_map_set(int64_t map, int64_t key, int64_t val);
int64_t  bone_rt_map_get(int64_t map, int64_t key, int64_t found_ptr);
int64_t  bone_rt_map_has(int64_t map, int64_t key);
int64_t  bone_rt_map_remove(int64_t map, int64_t key);
int64_t  bone_rt_map_len(int64_t map);
int64_t  bone_rt_map_keys(int64_t map);
int64_t  bone_rt_map_values(int64_t map);
int64_t  bone_rt_map_clear(int64_t map);

int64_t  bone_rt_file_read(int64_t path, int64_t out_string_ptr);
int64_t  bone_rt_file_write(int64_t path, int64_t content);
int64_t  bone_rt_file_append(int64_t path, int64_t content);
int64_t  bone_rt_file_exists(int64_t path);
int64_t  bone_rt_file_delete(int64_t path);

int64_t  bone_rt_json_parse(int64_t s, int64_t out_node_ptr);
int64_t  bone_rt_json_stringify(int64_t node);
int64_t  bone_rt_json_kind(int64_t node);
int64_t  bone_rt_json_as_int(int64_t node, int64_t found_ptr);
int64_t  bone_rt_json_as_float_bits(int64_t node, int64_t found_ptr);
int64_t  bone_rt_json_as_bool(int64_t node, int64_t found_ptr);
int64_t  bone_rt_json_as_string(int64_t node, int64_t found_ptr);
int64_t  bone_rt_json_get(int64_t node, int64_t key, int64_t found_ptr);
int64_t  bone_rt_json_at(int64_t node, int64_t idx, int64_t found_ptr);
int64_t  bone_rt_json_len(int64_t node);
int64_t  bone_rt_json_null(void);
int64_t  bone_rt_json_bool(int64_t b);
int64_t  bone_rt_json_int(int64_t i);
int64_t  bone_rt_json_float(int64_t bits);
int64_t  bone_rt_json_string(int64_t s);
int64_t  bone_rt_json_array(int64_t vec_of_nodes);
int64_t  bone_rt_json_object(int64_t map);

int64_t  bone_rt_time_now_ms(void);
int64_t  bone_rt_sleep_ms(int64_t ms);
int64_t  bone_rt_time_format(int64_t ms);
int64_t  bone_rt_random_seed(int64_t seed);
int64_t  bone_rt_random_next(void);
int64_t  bone_rt_random_range(int64_t lo, int64_t hi_exclusive);

int64_t  bone_rt_math_sqrt(int64_t bits);
int64_t  bone_rt_math_pow(int64_t a_bits, int64_t b_bits);
int64_t  bone_rt_math_sin(int64_t bits);
int64_t  bone_rt_math_cos(int64_t bits);
int64_t  bone_rt_math_tan(int64_t bits);
int64_t  bone_rt_math_floor(int64_t bits);
int64_t  bone_rt_math_ceil(int64_t bits);
int64_t  bone_rt_math_round(int64_t bits);
int64_t  bone_rt_math_exp(int64_t bits);
int64_t  bone_rt_math_log(int64_t bits);

int64_t  bone_rt_getenv(int64_t name, int64_t found_ptr);

/* Call-depth guard: per-thread counter (see codegen depth_enter). */
int64_t  bone_rt_depth_enter(void);
int64_t  bone_rt_depth_exit(void);

/* std.net. Result ABI: return 0 ok / 1 err; *out_ptr receives the Ok
 * payload on success and an error String on failure. Handles are
 * opaque heap pointers (TcpStream/TcpListener/UdpSocket). */
int64_t  bone_rt_net_tcp_connect(int64_t host, int64_t port, int64_t out_ptr);
int64_t  bone_rt_net_tcp_listen(int64_t port, int64_t out_ptr);
int64_t  bone_rt_net_listener_port(int64_t listener);
int64_t  bone_rt_net_tcp_accept(int64_t listener, int64_t out_ptr);
int64_t  bone_rt_net_tcp_read(int64_t stream, int64_t max, int64_t out_ptr);
int64_t  bone_rt_net_tcp_write(int64_t stream, int64_t data, int64_t out_ptr);
int64_t  bone_rt_net_tcp_close(int64_t stream);
int64_t  bone_rt_net_listener_close(int64_t listener);
int64_t  bone_rt_net_tcp_set_timeout(int64_t stream, int64_t ms, int64_t out_ptr);
int64_t  bone_rt_net_udp_bind(int64_t port, int64_t out_ptr);
int64_t  bone_rt_net_udp_port(int64_t socket);
int64_t  bone_rt_net_udp_send(int64_t socket, int64_t host, int64_t port,
                              int64_t data, int64_t out_ptr);
int64_t  bone_rt_net_udp_recv(int64_t socket, int64_t max, int64_t out_ptr);
int64_t  bone_rt_net_udp_close(int64_t socket);
int64_t  bone_rt_net_resolve(int64_t host, int64_t out_ptr);
int64_t  bone_rt_net_http_get(int64_t url, int64_t out_ptr);
int64_t  bone_rt_net_http_post(int64_t url, int64_t body,
                               int64_t content_type, int64_t out_ptr);

/* std.thread. Handles are opaque heap pointers. A closure value is
 * { fn_ptr, captures... }; spawn calls fn_ptr(closure). */
int64_t  bone_rt_thread_spawn(int64_t closure);
int64_t  bone_rt_thread_join(int64_t thread);
int64_t  bone_rt_thread_yield(void);
int64_t  bone_rt_channel_new(void);
int64_t  bone_rt_channel_send(int64_t channel, int64_t value);
int64_t  bone_rt_channel_recv(int64_t channel);
int64_t  bone_rt_channel_try_recv(int64_t channel, int64_t found_ptr);
int64_t  bone_rt_channel_close(int64_t channel);
int64_t  bone_rt_mutex_new(void);
int64_t  bone_rt_mutex_lock(int64_t mutex);
int64_t  bone_rt_mutex_unlock(int64_t mutex);
int64_t  bone_rt_atomic_new(int64_t value);
int64_t  bone_rt_atomic_load(int64_t atomic);
int64_t  bone_rt_atomic_store(int64_t atomic, int64_t value);
int64_t  bone_rt_atomic_add(int64_t atomic, int64_t delta);
int64_t  bone_rt_atomic_cas(int64_t atomic, int64_t expected, int64_t value);

/* Standard memory functions, provided under their exact names so that
 * compiler-generated calls (struct copies, zeroing, etc.) resolve
 * without libc. */
void    *memcpy(void *dst, const void *src, size_t n);
void    *memmove(void *dst, const void *src, size_t n);
void    *memset(void *dst, int c, size_t n);
int      memcmp(const void *a, const void *b, size_t n);
size_t   strlen(const char *s);

/* ------------------------------------------------------------------ */
/* Small internal helpers                                              */
/* ------------------------------------------------------------------ */

static int64_t rt_min_i64(int64_t a, int64_t b) { return a < b ? a : b; }

static double rt_bits_to_double(int64_t bits) {
    union { int64_t i; double d; } u;
    u.i = bits;
    return u.d;
}
static int64_t rt_double_to_bits(double d) {
    union { int64_t i; double d; } u;
    u.d = d;
    return u.i;
}
static int rt_is_nan(double d) { return d != d; }
static int rt_is_inf(double d) {
    uint64_t b = (uint64_t)rt_double_to_bits(d);
    return (b & 0x7fffffffffffffffull) == 0x7ff0000000000000ull;
}

/* ------------------------------------------------------------------ */
/* OS layer                                                            */
/* ------------------------------------------------------------------ */

#if defined(BONE_WINDOWS)

/* kernel32 only. Declared by hand; no windows.h. */
typedef unsigned int       rt_dword;
typedef int                rt_bool;
typedef void              *rt_handle;

#define RT_DLLIMPORT __declspec(dllimport)

RT_DLLIMPORT rt_handle __stdcall GetStdHandle(rt_dword which);
RT_DLLIMPORT rt_bool   __stdcall WriteFile(rt_handle h, const void *buf,
                                           rt_dword len, rt_dword *written,
                                           void *overlapped);
RT_DLLIMPORT rt_bool   __stdcall ReadFile(rt_handle h, void *buf,
                                          rt_dword len, rt_dword *read_out,
                                          void *overlapped);
RT_DLLIMPORT BONE_NORETURN void __stdcall ExitProcess(rt_dword code);
RT_DLLIMPORT void     *__stdcall VirtualAlloc(void *addr, size_t size,
                                              rt_dword type, rt_dword protect);
RT_DLLIMPORT rt_bool   __stdcall VirtualFree(void *addr, size_t size,
                                             rt_dword type);
RT_DLLIMPORT rt_handle __stdcall CreateFileA(const char *name,
                                             rt_dword access, rt_dword share,
                                             void *security,
                                             rt_dword disposition,
                                             rt_dword flags, rt_handle tmpl);
RT_DLLIMPORT rt_bool   __stdcall CloseHandle(rt_handle h);
RT_DLLIMPORT rt_bool   __stdcall DeleteFileA(const char *name);
RT_DLLIMPORT rt_dword  __stdcall GetFileAttributesA(const char *name);
RT_DLLIMPORT char     *__stdcall GetCommandLineA(void);
RT_DLLIMPORT rt_dword  __stdcall GetEnvironmentVariableA(const char *name,
                                                         char *buf,
                                                         rt_dword size);
RT_DLLIMPORT void      __stdcall Sleep(rt_dword ms);
RT_DLLIMPORT void      __stdcall GetSystemTimeAsFileTime(uint64_t *filetime);
RT_DLLIMPORT rt_dword  __stdcall GetCurrentProcessId(void);

#define RT_STD_INPUT_HANDLE  ((rt_dword)-10)
#define RT_STD_OUTPUT_HANDLE ((rt_dword)-11)
#define RT_STD_ERROR_HANDLE  ((rt_dword)-12)
#define RT_INVALID_HANDLE    ((rt_handle)(intptr_t)-1)

static rt_handle g_std_in;
static rt_handle g_std_out;
static rt_handle g_std_err;
static int       g_handles_ready;

static void rt_init_handles(void) {
    if (g_handles_ready) return;
    g_std_in  = GetStdHandle(RT_STD_INPUT_HANDLE);
    g_std_out = GetStdHandle(RT_STD_OUTPUT_HANDLE);
    g_std_err = GetStdHandle(RT_STD_ERROR_HANDLE);
    g_handles_ready = 1;
}
static rt_handle rt_handle_for(int which) { /* 0 in, 1 out, 2 err */
    rt_init_handles();
    return which == 0 ? g_std_in : (which == 1 ? g_std_out : g_std_err);
}

#endif /* BONE_WINDOWS */

#if defined(BONE_LINUX)

/* Syscall numbers */
#if defined(__x86_64__)
#  define SYS_read          0
#  define SYS_write         1
#  define SYS_open          2
#  define SYS_close         3
#  define SYS_mmap          9
#  define SYS_munmap        11
#  define SYS_nanosleep     35
#  define SYS_getpid        39
#  define SYS_exit          60
#  define SYS_unlink        87
#  define SYS_clock_gettime 228
#  define SYS_getrandom     318
#  define SYS_poll          7
#  define SYS_fcntl         72
#  define SYS_clone         56
#  define SYS_futex         202
#  define SYS_sched_yield   24
#  define SYS_exit_group    231
#  define SYS_gettid        186
#  define SYS_socket        41
#  define SYS_connect       42
#  define SYS_accept        43
#  define SYS_sendto        44
#  define SYS_recvfrom      45
#  define SYS_shutdown      48
#  define SYS_bind          49
#  define SYS_listen        50
#  define SYS_getsockname   51
#  define SYS_setsockopt    54
#  define SYS_getsockopt    55
#  define SYS_rt_sigaction  13
#  define SYS_access        21
#  define SYS_dup2          33
#  define SYS_fork          57
#  define SYS_execve        59
#  define SYS_wait4         61
#  define SYS_kill          62
#  define SYS_pipe2         293
#  define SYS_close_range   436
#elif defined(__aarch64__)
#  define SYS_read          63
#  define SYS_write         64
#  define SYS_openat        56
#  define SYS_close         57
#  define SYS_mmap          222
#  define SYS_munmap        215
#  define SYS_nanosleep     101
#  define SYS_getpid        172
#  define SYS_exit          93
#  define SYS_unlinkat      35
#  define SYS_clock_gettime 113
#  define SYS_getrandom     278
#  define SYS_ppoll         73
#  define SYS_fcntl         25
#  define SYS_clone         220
#  define SYS_futex         98
#  define SYS_sched_yield   124
#  define SYS_exit_group    94
#  define SYS_gettid        178
#  define SYS_socket        198
#  define SYS_bind          200
#  define SYS_listen        201
#  define SYS_accept        202
#  define SYS_connect       203
#  define SYS_getsockname   204
#  define SYS_sendto        206
#  define SYS_recvfrom      207
#  define SYS_setsockopt    208
#  define SYS_getsockopt    209
#  define SYS_shutdown      210
#  define SYS_dup3          24
#  define SYS_faccessat     48
#  define SYS_pipe2         59
#  define SYS_rt_sigaction  134
#  define SYS_kill          129
#  define SYS_execve        221
#  define SYS_wait4         260
#  define SYS_close_range   436
#endif

#define RT_AT_FDCWD (-100)

static int64_t rt_syscall6(int64_t n, int64_t a1, int64_t a2, int64_t a3,
                           int64_t a4, int64_t a5, int64_t a6) {
#if defined(__x86_64__)
    int64_t ret;
    register int64_t r10 __asm__("r10") = a4;
    register int64_t r8  __asm__("r8")  = a5;
    register int64_t r9  __asm__("r9")  = a6;
    __asm__ volatile("syscall"
                     : "=a"(ret)
                     : "a"(n), "D"(a1), "S"(a2), "d"(a3),
                       "r"(r10), "r"(r8), "r"(r9)
                     : "rcx", "r11", "memory");
    return ret;
#elif defined(__aarch64__)
    register int64_t x8 __asm__("x8") = n;
    register int64_t x0 __asm__("x0") = a1;
    register int64_t x1 __asm__("x1") = a2;
    register int64_t x2 __asm__("x2") = a3;
    register int64_t x3 __asm__("x3") = a4;
    register int64_t x4 __asm__("x4") = a5;
    register int64_t x5 __asm__("x5") = a6;
    __asm__ volatile("svc 0"
                     : "+r"(x0)
                     : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5)
                     : "memory");
    return x0;
#endif
}
static int64_t rt_syscall3(int64_t n, int64_t a1, int64_t a2, int64_t a3) {
    return rt_syscall6(n, a1, a2, a3, 0, 0, 0);
}
static int64_t rt_syscall1(int64_t n, int64_t a1) {
    return rt_syscall6(n, a1, 0, 0, 0, 0, 0);
}

/* Environment pointer captured from the initial stack by _start. */
static char **g_envp;

#endif /* BONE_LINUX */

/* Raw write to fd 1/2 (Linux) or the std handle (Windows).
 * Returns bytes written, or -1 on error. May write partially. */
static int64_t rt_os_write(int which, const void *buf, int64_t len) {
    if (len <= 0) return 0;
#if defined(BONE_LINUX)
    return rt_syscall3(SYS_write, which, (int64_t)(intptr_t)buf, len);
#else
    rt_handle h = rt_handle_for(which);
    if (!h || h == RT_INVALID_HANDLE) return -1;
    rt_dword want = len > 0x40000000 ? 0x40000000u : (rt_dword)len;
    rt_dword done = 0;
    if (!WriteFile(h, buf, want, &done, 0)) return -1;
    return (int64_t)done;
#endif
}

/* Write everything, retrying short writes. Errors are swallowed:
 * printing is best-effort (e.g. a closed pipe must not crash the
 * program mid-run; this is documented behaviour). */
static void rt_write_all(int which, const void *buf, int64_t len) {
    const char *p = (const char *)buf;
    while (len > 0) {
        int64_t n = rt_os_write(which, p, len);
        if (n <= 0) return;
        p += n;
        len -= n;
    }
}
static void rt_write_cstr(int which, const char *s) {
    int64_t n = 0;
    while (s[n]) n++;
    rt_write_all(which, s, n);
}

/* Raw read from stdin. Returns bytes read, 0 at EOF, -1 on error.
 * On Windows a broken pipe at EOF makes ReadFile fail; without
 * GetLastError (not in the allowed import list) that is treated as
 * EOF here, which is the only sensible reading for stdin. */
static int64_t rt_os_read_stdin(void *buf, int64_t len) {
#if defined(BONE_LINUX)
    return rt_syscall3(SYS_read, 0, (int64_t)(intptr_t)buf, len);
#else
    rt_handle h = rt_handle_for(0);
    if (!h || h == RT_INVALID_HANDLE) return 0;
    rt_dword want = len > 0x40000000 ? 0x40000000u : (rt_dword)len;
    rt_dword done = 0;
    if (!ReadFile(h, buf, want, &done, 0)) return 0; /* EOF / broken pipe */
    return (int64_t)done;
#endif
}

BONE_NORETURN static void rt_os_exit(int64_t code) {
#if defined(BONE_LINUX)
    /* exit_group, not exit: a panic/exit in any thread stops the
     * whole process, it does not leave sibling threads running. */
    rt_syscall1(SYS_exit_group, code);
    __builtin_unreachable();
#else
    ExitProcess((rt_dword)code);
    __builtin_unreachable();
#endif
}

/* Reserve+commit `size` bytes of fresh zeroed memory, or NULL. */
static void *rt_os_alloc_chunk(int64_t size) {
#if defined(BONE_LINUX)
    /* mmap(NULL, size, PROT_READ|PROT_WRITE,
     *      MAP_PRIVATE|MAP_ANONYMOUS, -1, 0) */
    int64_t r = rt_syscall6(SYS_mmap, 0, size, 3, 0x22, -1, 0);
    if (r < 0 && r >= -4095) return 0;
    return (void *)(intptr_t)r;
#else
    /* VirtualAlloc(NULL, size, MEM_RESERVE|MEM_COMMIT, PAGE_READWRITE) */
    return VirtualAlloc(0, (size_t)size, 0x3000u, 0x04u);
#endif
}

/* Return a whole chunk/mapping obtained from rt_os_alloc_chunk to the
 * OS. `size` is the exact byte length that was requested (already
 * page-rounded by the caller). Failure is ignored by callers: the
 * memory simply stays mapped (a leak), which is safe, whereas putting
 * an unmapped block on the free list would not be. */
static void rt_os_free_chunk(void *base, int64_t size) {
#if defined(BONE_LINUX)
    (void)rt_syscall3(SYS_munmap, (int64_t)(intptr_t)base, size, 0);
#else
    /* VirtualFree(base, 0, MEM_RELEASE): size must be 0 with
     * MEM_RELEASE and base must be the VirtualAlloc return value. */
    (void)size;
    (void)VirtualFree(base, 0, 0x8000u);
#endif
}


/* ------------------------------------------------------------------ */
/* Locks, thread identity, call-depth guard                            */
/* ------------------------------------------------------------------ */
/*
 * One small lock type backs every internal lock (allocator, print,
 * stdin, RNG) and the user Mutex. Linux: a futex mutex with the
 * classic 0/1/2 states (unlocked / locked / locked-with-waiters).
 * Windows: an atomic spinlock with Sleep backoff -- Sleep is already
 * in the kernel32 import list, so internal locks never depend on
 * the dynamic API resolution below (only std.thread/std.net do).
 * Locks are NOT recursive; internal callers are structured so no
 * path re-enters a lock it already holds.
 */

typedef struct RtLock {
    volatile int32_t state;
} RtLock;

static RtLock g_alloc_lock;
static RtLock g_print_lock;
static RtLock g_stdin_lock;
static RtLock g_rng_lock;

static int rt_lock_try(RtLock *lock) {
    int32_t expected = 0;
    return __atomic_compare_exchange_n(&lock->state, &expected, 1, 0,
                                       __ATOMIC_ACQUIRE, __ATOMIC_RELAXED);
}

#if defined(BONE_LINUX)
static void rt_futex_wait(volatile int32_t *addr, int32_t value) {
    /* FUTEX_WAIT = 0. Spurious wakeups and EAGAIN are fine: callers
     * always re-check their condition in a loop. */
    rt_syscall6(SYS_futex, (int64_t)(intptr_t)addr, 0, value, 0, 0, 0);
}
static void rt_futex_wake(volatile int32_t *addr, int64_t count) {
    /* FUTEX_WAKE = 1. */
    rt_syscall6(SYS_futex, (int64_t)(intptr_t)addr, 1, count, 0, 0, 0);
}
#endif

static void rt_lock(RtLock *lock) {
#if defined(BONE_LINUX)
    int32_t c = 0;
    if (__atomic_compare_exchange_n(&lock->state, &c, 1, 0,
                                    __ATOMIC_ACQUIRE, __ATOMIC_RELAXED))
        return;
    for (;;) {
        /* Mark "waiters present" (2) unless already marked, then
         * sleep while the state is still 2. */
        if (__atomic_exchange_n(&lock->state, 2, __ATOMIC_ACQUIRE) == 0)
            return; /* was unlocked: we hold it, state stays 2 */
        rt_futex_wait(&lock->state, 2);
    }
#else
    int spins = 0;
    while (!rt_lock_try(lock)) {
        spins++;
        if (spins < 64) {
            /* brief spin: the holder is usually about to release */
        } else if (spins < 128) {
            Sleep(0); /* yield the rest of the timeslice */
        } else {
            Sleep(1);
        }
    }
#endif
}

static void rt_unlock(RtLock *lock) {
#if defined(BONE_LINUX)
    if (__atomic_exchange_n(&lock->state, 0, __ATOMIC_RELEASE) == 2)
        rt_futex_wake(&lock->state, 1);
#else
    __atomic_store_n(&lock->state, 0, __ATOMIC_RELEASE);
#endif
}

/* Identity of the calling thread for owner/self checks: the kernel
 * tid on Linux, the TEB pointer on Windows. Never 0. */
static int64_t rt_current_thread_key(void) {
#if defined(BONE_LINUX)
    return rt_syscall1(SYS_gettid, 0);
#else
    int64_t teb;
    __asm__ volatile("mov %%gs:0x30, %0" : "=r"(teb));
    return teb;
#endif
}

/*
 * Call-depth guard, per thread.
 *
 * Codegen calls bone_rt_depth_enter/exit around every counted
 * function/closure. Before the first spawn only the main thread
 * exists, so a plain counter is used (zero synchronisation cost for
 * single-threaded programs). Spawning registers the new thread in
 * the table below and seeds the main slot from the plain counter;
 * from then on each thread has its own slot, found by stack range
 * (Linux: the spawn stack is a known mmap range) or TEB pointer
 * (Windows). Slots are reused after join. At most
 * RT_MAX_THREADS-1 spawned threads may be alive at once; spawning
 * beyond that panics like an allocation failure.
 */
#define RT_MAX_THREADS 512

typedef struct RtDepthSlot {
    volatile int64_t lo;    /* Linux stack range [lo, hi) */
    volatile int64_t hi;
    volatile int64_t key;   /* Windows TEB pointer        */
    volatile int64_t depth;
    volatile int32_t state; /* 0 empty, 1 active, 2 free  */
} RtDepthSlot;

static RtDepthSlot   g_depth_slots[RT_MAX_THREADS]; /* slot 0 = main */
static volatile int32_t g_depth_slots_used = 1; /* high-water mark */
static volatile int32_t g_threads_started;
static int64_t       g_depth_plain; /* main depth before any spawn */
static RtLock        g_thread_reg_lock;

static RtDepthSlot *rt_depth_slot_for_current(void) {
#if defined(BONE_LINUX)
    char marker;
    int64_t sp = (int64_t)(intptr_t)&marker;
    int used = __atomic_load_n(&g_depth_slots_used, __ATOMIC_ACQUIRE);
    for (int i = 1; i < used; i++) {
        RtDepthSlot *s = &g_depth_slots[i];
        if (__atomic_load_n(&s->state, __ATOMIC_ACQUIRE) == 1 &&
            sp >= s->lo && sp < s->hi)
            return s;
    }
#else
    int64_t teb = rt_current_thread_key();
    int used = __atomic_load_n(&g_depth_slots_used, __ATOMIC_ACQUIRE);
    for (int i = 1; i < used; i++) {
        RtDepthSlot *s = &g_depth_slots[i];
        if (__atomic_load_n(&s->state, __ATOMIC_ACQUIRE) == 1 &&
            s->key == teb)
            return s;
    }
#endif
    return &g_depth_slots[0];
}

int64_t bone_rt_depth_enter(void) {
    if (!__atomic_load_n(&g_threads_started, __ATOMIC_ACQUIRE))
        return ++g_depth_plain;
    RtDepthSlot *s = rt_depth_slot_for_current();
    return __atomic_add_fetch(&s->depth, 1, __ATOMIC_RELAXED);
}

int64_t bone_rt_depth_exit(void) {
    if (!__atomic_load_n(&g_threads_started, __ATOMIC_ACQUIRE)) {
        g_depth_plain--;
        return 0;
    }
    RtDepthSlot *s = rt_depth_slot_for_current();
    __atomic_sub_fetch(&s->depth, 1, __ATOMIC_RELAXED);
    return 0;
}

/* Register a spawned thread before it runs user code. Returns the
 * slot index, or -1 when the table is full. On Linux lo/hi is the
 * thread stack range; on Windows the trampoline fills in key (TEB)
 * via rt_thread_register_key before calling the closure. */
static int rt_thread_register(int64_t lo, int64_t hi) {
    rt_lock(&g_thread_reg_lock);
    if (!g_threads_started) {
        /* Seed the main slot so frames entered before the spawn
         * (counted in g_depth_plain) exit against the same total. */
        g_depth_slots[0].depth = g_depth_plain;
        g_depth_slots[0].state = 1;
        __atomic_store_n(&g_threads_started, 1, __ATOMIC_RELEASE);
    }
    int idx = -1;
    for (int i = 1; i < RT_MAX_THREADS; i++) {
        if (g_depth_slots[i].state != 1) {
            idx = i;
            break;
        }
    }
    if (idx >= 0) {
        g_depth_slots[idx].lo = lo;
        g_depth_slots[idx].hi = hi;
        g_depth_slots[idx].key = 0;
        g_depth_slots[idx].depth = 0;
        __atomic_store_n(&g_depth_slots[idx].state, 1, __ATOMIC_RELEASE);
        if (idx + 1 > g_depth_slots_used)
            __atomic_store_n(&g_depth_slots_used, idx + 1,
                             __ATOMIC_RELEASE);
    }
    rt_unlock(&g_thread_reg_lock);
    return idx;
}

#if defined(BONE_WINDOWS)
static void rt_thread_register_key(int idx, int64_t key) {
    if (idx > 0 && idx < RT_MAX_THREADS)
        __atomic_store_n(&g_depth_slots[idx].key, key, __ATOMIC_RELEASE);
}
#endif

/* After join: the thread is finished, its depth must be back to 0
 * (a panic would have exited the whole process). */
static void rt_thread_unregister(int idx) {
    if (idx <= 0 || idx >= RT_MAX_THREADS) return;
    rt_lock(&g_thread_reg_lock);
    g_depth_slots[idx].depth = 0;
    g_depth_slots[idx].lo = 0;
    g_depth_slots[idx].hi = 0;
    g_depth_slots[idx].key = 0;
    __atomic_store_n(&g_depth_slots[idx].state, 2, __ATOMIC_RELEASE);
    rt_unlock(&g_thread_reg_lock);
}

/* ------------------------------------------------------------------ */
/* Panic                                                               */
/* ------------------------------------------------------------------ */

/* Panic paths never allocate: they write straight to stderr so they
 * also work when the allocator itself is what failed. */

static void rt_write_i64_stderr(int64_t v) {
    char buf[24];
    int pos = 24;
    uint64_t mag = v < 0 ? (uint64_t)(-(v + 1)) + 1 : (uint64_t)v;
    if (mag == 0) buf[--pos] = '0';
    while (mag) {
        buf[--pos] = (char)('0' + (mag % 10));
        mag /= 10;
    }
    if (v < 0) buf[--pos] = '-';
    rt_write_all(2, buf + pos, 24 - pos);
}

BONE_NORETURN void bone_rt_panic_cstr(const char *msg) {
    /* Best effort: keep the message whole against concurrent prints.
     * Try-lock only -- the panicking thread may itself hold the lock
     * (or another thread may be mid-print and never release). */
    (void)rt_lock_try(&g_print_lock);
    rt_write_cstr(2, "panic: ");
    rt_write_cstr(2, msg ? msg : "(null)");
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN void bone_rt_panic(int64_t msg, int64_t file, int64_t line, int64_t col) {
    (void)rt_lock_try(&g_print_lock);
    BoneString *m = (BoneString *)(intptr_t)msg;
    BoneString *f = (BoneString *)(intptr_t)file;
    rt_write_cstr(2, "panic: ");
    if (m) rt_write_all(2, m->data, m->len);
    else   rt_write_cstr(2, "(null)");
    rt_write_cstr(2, " at ");
    if (f) rt_write_all(2, f->data, f->len);
    else   rt_write_cstr(2, "(unknown)");
    rt_write_cstr(2, ":");
    rt_write_i64_stderr(line);
    rt_write_cstr(2, ":");
    rt_write_i64_stderr(col);
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN static void rt_panic_index_loc(int64_t idx, int64_t len,
                                             int64_t file, int64_t line,
                                             int64_t col) {
    (void)rt_lock_try(&g_print_lock);
    rt_write_cstr(2, "panic: index out of bounds: index ");
    rt_write_i64_stderr(idx);
    rt_write_cstr(2, ", length ");
    rt_write_i64_stderr(len);
    if (file) {
        BoneString *f = (BoneString *)(intptr_t)file;
        rt_write_cstr(2, " at ");
        rt_write_all(2, f->data, f->len);
        rt_write_cstr(2, ":");
        rt_write_i64_stderr(line);
        rt_write_cstr(2, ":");
        rt_write_i64_stderr(col);
    }
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN static void rt_panic_index(int64_t idx, int64_t len) {
    (void)rt_lock_try(&g_print_lock);
    rt_write_cstr(2, "panic: index out of bounds: index ");
    rt_write_i64_stderr(idx);
    rt_write_cstr(2, ", length ");
    rt_write_i64_stderr(len);
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN void bone_rt_exit(int64_t code) {
    /* No buffered stdout exists in this runtime (writes go straight to
     * the OS), so there is nothing to flush. */
    rt_os_exit(code);
}

/* ------------------------------------------------------------------ */
/* Allocator: bump allocation over OS chunks + a simple free list      */
/* ------------------------------------------------------------------ */
/*
 * Every block carries a 16-byte header: { total_size, aux }.
 * Payloads are 16-byte aligned and returned zeroed. total_size is a
 * multiple of 16, so its low bit is free and is used as a flag:
 *
 *   bit 0 clear  arena block: carved from a 16 MiB OS chunk.
 *   bit 0 set    direct block: the block IS a whole OS mapping
 *                (mmap / VirtualAlloc), the header sits at the
 *                mapping base, and total_size & ~1 is the exact
 *                page-rounded mapping length.
 *
 * Small allocations (< RT_LARGE_THRESHOLD including the header) use
 * the arena: bone_rt_free puts the block on a singly linked free list
 * (aux = next; aux is 0 while a block is allocated), allocation is
 * first-fit over that list (splitting when the remainder is usable),
 * otherwise bump-allocates from the current chunk, growing by a fresh
 * 16 MiB chunk when needed. Arena chunks are never returned to the
 * OS: that memory is reused until exit. No coalescing, so heavy
 * small free/alloc churn can fragment; accepted v0.1.0-alpha trade-off.
 *
 * Large allocations (>= RT_LARGE_THRESHOLD) bypass the arena and the
 * free list entirely: each gets its own OS mapping, and
 * bone_rt_free returns it to the OS immediately (munmap /
 * VirtualFree MEM_RELEASE). This is where the memory that matters
 * lives (big Vec items arrays, string buffers, file contents), and
 * there is no realloc in this runtime -- growth paths (Vec items,
 * RtStrBuf, Map arrays) allocate a new block, copy, and free the old
 * one -- so a block crossing the threshold in either direction is
 * handled by the same alloc/free pair with no special cases.
 *
 * Double-free / freeing a foreign pointer is undefined behaviour
 * (for a direct block that means unmapping whatever the forged
 * header describes, so do not do it).
 */

#define RT_CHUNK_SIZE      (16 * 1024 * 1024)
#define RT_HDR_SIZE        16
#define RT_MIN_BLOCK       32   /* header + 16 payload */
#define RT_LARGE_THRESHOLD (256 * 1024) /* incl. header */
#define RT_LARGE_FLAG      ((int64_t)1)

typedef struct RtChunk {
    struct RtChunk *next;
    int64_t         size;    /* total chunk bytes          */
    int64_t         used;    /* bump offset from chunk base */
} RtChunk;

static RtChunk *g_chunks;    /* newest first */
static void    *g_free_list; /* block headers, aux = next */

static int64_t rt_align16(int64_t n) { return (n + 15) & ~(int64_t)15; }

/* zero != 0: payload returned zeroed (the public bone_rt_alloc
 * contract). zero == 0: payload contents are unspecified; only for
 * runtime-internal buffers that are fully written before any read
 * (string data, Vec items past len, Map key/val/hash slots guarded
 * by the state array, RtStrBuf storage). Skipping the memset halves
 * the memory traffic of string/vec/map construction. */
static int64_t rt_alloc_inner(int64_t size, int zero) {
    if (size < 0) bone_rt_panic_cstr("allocation size is negative");
    if (size > (int64_t)1 << 62) bone_rt_panic_cstr("allocation too large");
    int64_t need = rt_align16(size + RT_HDR_SIZE);
    if (need < RT_MIN_BLOCK) need = RT_MIN_BLOCK;

    /* Large: dedicated OS mapping, returned to the OS on free.
     * The header occupies the first 16 bytes of the mapping, so the
     * payload stays 16-byte aligned (mapping bases are page-aligned
     * on Linux and 64 KiB-aligned on Windows). */
    if (need >= RT_LARGE_THRESHOLD) {
        int64_t map_size = (need + 4095) & ~(int64_t)4095;
        void *mem = rt_os_alloc_chunk(map_size);
        if (!mem) {
            rt_write_cstr(2, "panic: out of memory\n");
            rt_os_exit(101);
        }
        int64_t *hdr = (int64_t *)mem;
        hdr[0] = map_size | RT_LARGE_FLAG;
        hdr[1] = 0;
        char *payload = (char *)mem + RT_HDR_SIZE;
        if (zero) memset(payload, 0, (size_t)size);
        return (int64_t)(intptr_t)payload;
    }

    /* First fit in the free list. (Arena blocks only: direct blocks
     * are never put on this list, so every total here is < the large
     * threshold and has the flag bit clear.) */
    void **link = &g_free_list;
    while (*link) {
        int64_t *hdr = (int64_t *)*link;
        int64_t total = hdr[0];
        if (total >= need) {
            if (total - need >= RT_MIN_BLOCK) {
                /* Split: tail stays on the free list. */
                int64_t *tail = (int64_t *)((char *)hdr + need);
                tail[0] = total - need;
                tail[1] = hdr[1];
                *link = tail;
                hdr[0] = need;
            } else {
                *link = (void *)(intptr_t)hdr[1];
            }
            hdr[1] = 0; /* aux is only meaningful on the free list */
            char *payload = (char *)hdr + RT_HDR_SIZE;
            if (zero) memset(payload, 0, (size_t)size);
            return (int64_t)(intptr_t)payload;
        }
        link = (void **)&hdr[1];
    }

    /* Bump from the current chunk, growing if necessary. Chunk
     * bookkeeping lives in the first 32 bytes of each chunk. */
    RtChunk *c = g_chunks;
    if (!c || c->size - c->used < need) {
        /* need < RT_LARGE_THRESHOLD << RT_CHUNK_SIZE here, so a
         * standard chunk always fits the request. */
        int64_t chunk_size = RT_CHUNK_SIZE;
        void *mem = rt_os_alloc_chunk(chunk_size);
        if (!mem) {
            rt_write_cstr(2, "panic: out of memory\n");
            rt_os_exit(101);
        }
        c = (RtChunk *)mem;
        c->next = g_chunks;
        c->size = chunk_size;
        c->used = 32; /* header, keeps payloads 16-byte aligned */
        g_chunks = c;
    }
    int64_t *hdr = (int64_t *)((char *)c + c->used);
    c->used += need;
    hdr[0] = need;
    hdr[1] = 0;
    char *payload = (char *)hdr + RT_HDR_SIZE;
    /* Fresh chunk memory is already zero from the OS; the memset
     * above (zero path only) is cheap insurance for reused space. */
    if (zero) memset(payload, 0, (size_t)size);
    return (int64_t)(intptr_t)payload;
}

static int64_t rt_free_inner(int64_t ptr) {
    if (!ptr) return 0;
    int64_t *hdr = (int64_t *)(intptr_t)(ptr - RT_HDR_SIZE);
    if (hdr[0] & RT_LARGE_FLAG) {
        /* Direct block: header is at the mapping base and the masked
         * total is the exact mapping length. Read both before
         * unmapping; never touch hdr afterwards. */
        int64_t map_size = hdr[0] & ~RT_LARGE_FLAG;
        rt_os_free_chunk(hdr, map_size);
        return 0;
    }
    hdr[1] = (int64_t)(intptr_t)g_free_list;
    g_free_list = hdr;
    return 0;
}

/* The allocator is thread-safe: one lock around the arena/free
 * list. Large-block OS mapping also happens under the lock; that
 * serialises big allocations but keeps the bookkeeping simple and
 * correct (documented trade-off). */
int64_t bone_rt_alloc(int64_t size) {
    rt_lock(&g_alloc_lock);
    int64_t out = rt_alloc_inner(size, 1);
    rt_unlock(&g_alloc_lock);
    return out;
}
/* Internal unzeroed allocation; see rt_alloc_inner. Never exposed
 * to Bone code: every caller writes the whole buffer (or guards
 * reads with a length/state array) before reading it. */
static int64_t rt_alloc_raw(int64_t size) {
    rt_lock(&g_alloc_lock);
    int64_t out = rt_alloc_inner(size, 0);
    rt_unlock(&g_alloc_lock);
    return out;
}
int64_t bone_rt_free(int64_t ptr) {
    if (!ptr) return 0;
    rt_lock(&g_alloc_lock);
    int64_t out = rt_free_inner(ptr);
    rt_unlock(&g_alloc_lock);
    return out;
}

/* Allocate `count` int64 slots, UNINITIALISED (raw). Callers must
 * write every slot before reading it, or guard reads with a
 * length/state array (Vec len, Map state). */
static int64_t *rt_alloc_slots_raw(int64_t count) {
    if (count < 0 || count > ((int64_t)1 << 59))
        bone_rt_panic_cstr("allocation too large");
    return (int64_t *)(intptr_t)rt_alloc_raw(count * 8);
}

/* ------------------------------------------------------------------ */
/* Memory functions (exact libc names, no libc)                        */
/* ------------------------------------------------------------------ */
/* Word-at-a-time implementations. All three targets (x86_64 and
 * aarch64, Linux and Windows) are little-endian and tolerate
 * unaligned loads/stores to normal memory; the aligned(1) may_alias
 * typedefs tell the compiler exactly that, so no alignment is
 * assumed and no strict-aliasing rule is broken. The loops are over
 * 8/16-byte words, which the compiler does not idiom-recognise into
 * calls to these very functions (verified in the disassembly).
 * Small copies use the overlapping head/tail trick: load the first
 * and last word(s) first, then store both, so every byte is covered
 * with no byte loop and no read/write outside [0, n). */

typedef uint64_t __attribute__((aligned(1), may_alias)) RtU64;
typedef uint32_t __attribute__((aligned(1), may_alias)) RtU32;
typedef uint16_t __attribute__((aligned(1), may_alias)) RtU16;

static uint64_t rt_load64(const void *p) { return *(const RtU64 *)p; }
static void rt_store64(void *p, uint64_t v) { *(RtU64 *)p = v; }

void *memcpy(void *dst, const void *src, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    const unsigned char *s = (const unsigned char *)src;
    if (n >= 16) {
        size_t i = 0;
        if (n >= 32) {
            size_t end = n - 32;
            while (i <= end) {
                uint64_t a = rt_load64(s + i), b = rt_load64(s + i + 8);
                uint64_t c = rt_load64(s + i + 16),
                         e = rt_load64(s + i + 24);
                rt_store64(d + i, a);
                rt_store64(d + i + 8, b);
                rt_store64(d + i + 16, c);
                rt_store64(d + i + 24, e);
                i += 32;
            }
        }
        if (i == 0) { /* n in [16, 32): head + overlapping tail */
            uint64_t h0 = rt_load64(s), h1 = rt_load64(s + 8);
            uint64_t a = rt_load64(s + n - 16), b = rt_load64(s + n - 8);
            rt_store64(d, h0);
            rt_store64(d + 8, h1);
            rt_store64(d + n - 16, a);
            rt_store64(d + n - 8, b);
        } else {
            /* Last 32 bytes: the loop covered [0, i) with
             * i > n - 32, so this overlapping tail closes the gap.
             * Same source bytes where it overlaps: harmless. */
            uint64_t a = rt_load64(s + n - 32), b = rt_load64(s + n - 24);
            uint64_t c = rt_load64(s + n - 16), e = rt_load64(s + n - 8);
            rt_store64(d + n - 32, a);
            rt_store64(d + n - 24, b);
            rt_store64(d + n - 16, c);
            rt_store64(d + n - 8, e);
        }
    } else if (n >= 8) {
        uint64_t a = rt_load64(s), b = rt_load64(s + n - 8);
        rt_store64(d, a);
        rt_store64(d + n - 8, b);
    } else if (n >= 4) {
        uint32_t a = *(const RtU32 *)s, b = *(const RtU32 *)(s + n - 4);
        *(RtU32 *)d = a;
        *(RtU32 *)(d + n - 4) = b;
    } else if (n >= 2) {
        uint16_t a = *(const RtU16 *)s, b = *(const RtU16 *)(s + n - 2);
        *(RtU16 *)d = a;
        *(RtU16 *)(d + n - 2) = b;
        if (n == 3) d[2] = s[2];
    } else if (n == 1) {
        d[0] = s[0];
    }
    return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    const unsigned char *s = (const unsigned char *)src;
    if (d == s || n == 0) return dst;
    if (d >= s + n || s >= d + n) return memcpy(dst, src, n);
    if (d < s) {
        /* Overlapping, dst below src: copy forwards in 16-byte
         * chunks, each fully loaded before it is stored. (memcpy's
         * overlapping head/tail trick is NOT safe here: the head
         * store would clobber source bytes the tail load needs.)
         * Stores stay strictly behind the load frontier because
         * d < s: chunk i is stored to [d+i, d+i+16), which ends
         * before the next chunk's source starts at s+i+16.
         * The <16-byte remainder is copied byte-wise forwards. */
        size_t i = 0;
        while (i + 16 <= n) {
            uint64_t a = rt_load64(s + i), b = rt_load64(s + i + 8);
            rt_store64(d + i, a);
            rt_store64(d + i + 8, b);
            i += 16;
        }
        for (; i < n; i++) d[i] = s[i];
        return dst;
    }
    /* Overlapping, dst above src: copy backwards in 16-byte chunks.
     * Each chunk is fully loaded before it is stored, and chunks go
     * high-to-low, so no source byte is overwritten before it is
     * read. The <16-byte head remainder is copied last, byte-wise
     * backwards for the same reason. */
    size_t i = n;
    while (i >= 16) {
        i -= 16;
        uint64_t a = rt_load64(s + i), b = rt_load64(s + i + 8);
        rt_store64(d + i, a);
        rt_store64(d + i + 8, b);
    }
    while (i > 0) {
        i--;
        d[i] = s[i];
    }
    return dst;
}

void *memset(void *dst, int c, size_t n) {
    unsigned char *d = (unsigned char *)dst;
    uint64_t w = (uint64_t)(unsigned char)c;
    w |= w << 8;
    w |= w << 16;
    w |= w << 32;
    if (n >= 16) {
        size_t i = 0;
        if (n >= 32) {
            size_t end = n - 32;
            while (i <= end) {
                rt_store64(d + i, w);
                rt_store64(d + i + 8, w);
                rt_store64(d + i + 16, w);
                rt_store64(d + i + 24, w);
                i += 32;
            }
        }
        if (i == 0) { /* n in [16, 32) */
            rt_store64(d, w);
            rt_store64(d + 8, w);
            rt_store64(d + n - 16, w);
            rt_store64(d + n - 8, w);
        } else { /* overlapping last-32 tail, as in memcpy */
            rt_store64(d + n - 32, w);
            rt_store64(d + n - 24, w);
            rt_store64(d + n - 16, w);
            rt_store64(d + n - 8, w);
        }
    } else if (n >= 8) {
        rt_store64(d, w);
        rt_store64(d + n - 8, w);
    } else {
        for (size_t i = 0; i < n; i++) d[i] = (unsigned char)c;
    }
    return dst;
}

int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *x = (const unsigned char *)a;
    const unsigned char *y = (const unsigned char *)b;
    size_t i = 0;
    while (i + 8 <= n) {
        if (rt_load64(x + i) != rt_load64(y + i)) {
            /* First differing byte is inside this word. */
            for (size_t j = i; j < i + 8; j++)
                if (x[j] != y[j]) return x[j] < y[j] ? -1 : 1;
        }
        i += 8;
    }
    for (; i < n; i++)
        if (x[i] != y[i]) return x[i] < y[i] ? -1 : 1;
    return 0;
}

size_t strlen(const char *s) {
    const unsigned char *p = (const unsigned char *)s;
    /* Byte-scan to an 8-byte boundary first: aligned word loads
     * never cross a page, so the SWAR scan below cannot fault on a
     * string that ends at a page edge. */
    while (((uintptr_t)p & 7) != 0) {
        if (*p == 0) return (size_t)(p - (const unsigned char *)s);
        p++;
    }
    for (;;) {
        uint64_t w = rt_load64(p);
        /* Classic zero-byte detection. */
        if (((w - 0x0101010101010101ull) & ~w &
             0x8080808080808080ull) != 0) {
            while (*p) p++;
            return (size_t)(p - (const unsigned char *)s);
        }
        p += 8;
    }
}

/* ------------------------------------------------------------------ */
/* Strings                                                             */
/* ------------------------------------------------------------------ */
/* len is always a BYTE length. Strings are UTF-8 by convention but
 * may contain arbitrary bytes (including NUL) except where a function
 * documents otherwise. data[len] is always '\0'. */

static BoneString *rt_str_new(int64_t len) {
    if (len < 0 || len > ((int64_t)1 << 62))
        bone_rt_panic_cstr("string too large");
    /* Raw: len, the caller's data bytes and the NUL cover the whole
     * allocation; every rt_str_new caller writes all len bytes. */
    BoneString *s = (BoneString *)(intptr_t)rt_alloc_raw(8 + len + 1);
    s->len = len;
    s->data[len] = '\0';
    return s;
}
static BoneString *rt_as_str(int64_t v) {
    return (BoneString *)(intptr_t)v;
}
static int64_t rt_str_slot(BoneString *s) { return (int64_t)(intptr_t)s; }

int64_t bone_rt_str_from_bytes(int64_t ptr, int64_t len) {
    if (len < 0) bone_rt_panic_cstr("string length is negative");
    if (len > 0 && !ptr)
        bone_rt_panic_cstr("string data pointer is null");
    BoneString *s = rt_str_new(len);
    if (len > 0)
        memcpy(s->data, (const void *)(intptr_t)ptr, (size_t)len);
    return rt_str_slot(s);
}

int64_t bone_rt_str_from_cstr(const char *cstr) {
    if (!cstr) cstr = "";
    return bone_rt_str_from_bytes((int64_t)(intptr_t)cstr,
                                  (int64_t)strlen(cstr));
}

int64_t bone_rt_str_len(int64_t s) {
    return s ? rt_as_str(s)->len : 0;
}

int64_t bone_rt_str_data(int64_t s) {
    if (!s) return (int64_t)(intptr_t)"";
    return (int64_t)(intptr_t)rt_as_str(s)->data;
}

/* Single-allocation concatenation: exactly one rt_str_new, each
 * part memcpy'd once, no intermediate strings. The result is a
 * fresh heap string (freeable with bone_rt_free) even when a part
 * is empty -- no aliasing of the inputs, whose ownership the
 * caller keeps. */
int64_t bone_rt_str_concat(int64_t a, int64_t b) {
    BoneString *x = rt_as_str(a), *y = rt_as_str(b);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0;
    if (xl > ((int64_t)1 << 62) - yl)
        bone_rt_panic_cstr("string too large");
    BoneString *s = rt_str_new(xl + yl);
    if (xl) memcpy(s->data, x->data, (size_t)xl);
    if (yl) memcpy(s->data + xl, y->data, (size_t)yl);
    return rt_str_slot(s);
}

/* Three-part concatenation in one allocation. String interpolation
 * of the common shape "text{expr}text" lowers to concat chains in
 * codegen today (two allocations + an intermediate copy); codegen
 * can emit this instead for three pieces. Same ownership contract
 * as bone_rt_str_concat. */
int64_t bone_rt_str_concat3(int64_t a, int64_t b, int64_t c) {
    BoneString *x = rt_as_str(a), *y = rt_as_str(b), *z = rt_as_str(c);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0,
            zl = z ? z->len : 0;
    if (xl > ((int64_t)1 << 62) - yl || xl + yl > ((int64_t)1 << 62) - zl)
        bone_rt_panic_cstr("string too large");
    BoneString *s = rt_str_new(xl + yl + zl);
    char *w = s->data;
    if (xl) { memcpy(w, x->data, (size_t)xl); w += xl; }
    if (yl) { memcpy(w, y->data, (size_t)yl); w += yl; }
    if (zl) memcpy(w, z->data, (size_t)zl);
    return rt_str_slot(s);
}

int64_t bone_rt_str_eq(int64_t a, int64_t b) {
    if (a == b) return 1;
    BoneString *x = rt_as_str(a), *y = rt_as_str(b);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0;
    if (xl != yl) return 0;
    if (xl == 0) return 1;
    return memcmp(x->data, y->data, (size_t)xl) == 0 ? 1 : 0;
}

int64_t bone_rt_str_cmp(int64_t a, int64_t b) {
    BoneString *x = rt_as_str(a), *y = rt_as_str(b);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0;
    int64_t n = rt_min_i64(xl, yl);
    int c = n ? memcmp(x->data, y->data, (size_t)n) : 0;
    if (c != 0) return c;
    if (xl < yl) return -1;
    if (xl > yl) return 1;
    return 0;
}

/* Decode one UTF-8 codepoint at byte offset `pos` (pos < len).
 * Returns the codepoint and stores bytes consumed in *advance.
 * Invalid sequences yield U+FFFD and advance 1 byte. Overlong forms,
 * surrogates, and values above U+10FFFF are invalid. */
static int64_t rt_utf8_decode(const char *data, int64_t len, int64_t pos,
                              int64_t *advance) {
    unsigned char c = (unsigned char)data[pos];
    if (c < 0x80) { *advance = 1; return c; }
    int need;
    uint32_t cp, min_cp;
    if ((c & 0xE0) == 0xC0)      { need = 2; cp = c & 0x1F; min_cp = 0x80; }
    else if ((c & 0xF0) == 0xE0) { need = 3; cp = c & 0x0F; min_cp = 0x800; }
    else if ((c & 0xF8) == 0xF0) { need = 4; cp = c & 0x07; min_cp = 0x10000; }
    else { *advance = 1; return 0xFFFD; }
    if (pos + need > len) { *advance = 1; return 0xFFFD; }
    for (int i = 1; i < need; i++) {
        unsigned char cc = (unsigned char)data[pos + i];
        if ((cc & 0xC0) != 0x80) { *advance = 1; return 0xFFFD; }
        cp = (cp << 6) | (cc & 0x3F);
    }
    if (cp < min_cp || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF)) {
        *advance = 1;
        return 0xFFFD;
    }
    *advance = need;
    return (int64_t)cp;
}

/* Encode cp as UTF-8 into out[4]; returns byte count.
 * Invalid codepoints become U+FFFD. */
static int rt_utf8_encode(int64_t cp, char out[4]) {
    if (cp < 0 || cp > 0x10FFFF || (cp >= 0xD800 && cp <= 0xDFFF))
        cp = 0xFFFD;
    if (cp < 0x80) {
        out[0] = (char)cp;
        return 1;
    }
    if (cp < 0x800) {
        out[0] = (char)(0xC0 | (cp >> 6));
        out[1] = (char)(0x80 | (cp & 0x3F));
        return 2;
    }
    if (cp < 0x10000) {
        out[0] = (char)(0xE0 | (cp >> 12));
        out[1] = (char)(0x80 | ((cp >> 6) & 0x3F));
        out[2] = (char)(0x80 | (cp & 0x3F));
        return 3;
    }
    out[0] = (char)(0xF0 | (cp >> 18));
    out[1] = (char)(0x80 | ((cp >> 12) & 0x3F));
    out[2] = (char)(0x80 | ((cp >> 6) & 0x3F));
    out[3] = (char)(0x80 | (cp & 0x3F));
    return 4;
}

/* idx is a CODEPOINT index (0-based), not a byte offset. Walking is
 * O(idx). Out of range panics. Invalid UTF-8 bytes count as one
 * U+FFFD each. (Slicing, by contrast, uses byte indices.) */
int64_t bone_rt_str_char_at(int64_t s, int64_t idx) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (idx < 0) rt_panic_index(idx, len);
    int64_t pos = 0, i = 0;
    while (pos < len) {
        int64_t adv;
        int64_t cp = rt_utf8_decode(str->data, len, pos, &adv);
        if (i == idx) return cp;
        pos += adv;
        i++;
    }
    /* Report the codepoint count as the length in the message. */
    rt_panic_index(idx, i);
}

int64_t bone_rt_str_char_at_loc(int64_t s, int64_t idx, int64_t file,
                                int64_t line, int64_t col) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (idx < 0) rt_panic_index_loc(idx, len, file, line, col);
    int64_t pos = 0, i = 0;
    while (pos < len) {
        int64_t adv;
        int64_t cp = rt_utf8_decode(str->data, len, pos, &adv);
        if (i == idx) return cp;
        pos += adv;
        i++;
    }
    rt_panic_index_loc(idx, i, file, line, col);
}

int64_t bone_rt_str_slice_loc(int64_t s, int64_t start, int64_t end,
                              int64_t file, int64_t line, int64_t col) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (start < 0 || start > len) rt_panic_index_loc(start, len, file, line, col);
    if (end < start || end > len) rt_panic_index_loc(end, len, file, line, col);
    return bone_rt_str_from_bytes(
        (int64_t)(intptr_t)(str ? str->data + start : ""), end - start);
}

/* Byte-index slice [start, end). Bounds-checked: any out-of-range
 * index or start > end panics (no silent clamping). May split a
 * UTF-8 sequence; that is the caller's responsibility. */
int64_t bone_rt_str_slice(int64_t s, int64_t start, int64_t end) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (start < 0 || start > len) rt_panic_index(start, len);
    if (end < start || end > len) rt_panic_index(end, len);
    return bone_rt_str_from_bytes(
        (int64_t)(intptr_t)(str ? str->data + start : ""), end - start);
}

/* ASCII-only case mapping; non-ASCII bytes pass through unchanged. */
static int64_t rt_str_case(int64_t s, int upper) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    BoneString *out = rt_str_new(len);
    char lo = upper ? 'a' : 'A';
    int delta = upper ? ('A' - 'a') : ('a' - 'A');
    for (int64_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)str->data[i];
        /* Branchless ASCII range test (wraps for bytes below lo). */
        int in_range = (unsigned)(c - (unsigned char)lo) < 26u;
        out->data[i] = (char)(c + (in_range ? delta : 0));
    }
    return rt_str_slot(out);
}
int64_t bone_rt_str_upper(int64_t s) { return rt_str_case(s, 1); }
int64_t bone_rt_str_lower(int64_t s) { return rt_str_case(s, 0); }

static int rt_is_space(char c) {
    return c == ' ' || c == '\t' || c == '\n' || c == '\r' ||
           c == '\f' || c == '\v';
}

int64_t bone_rt_str_trim(int64_t s) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    int64_t a = 0, b = len;
    while (a < b && rt_is_space(str->data[a])) a++;
    while (b > a && rt_is_space(str->data[b - 1])) b--;
    return bone_rt_str_slice(s, a, b);
}

/* Naive substring search; returns byte index or -1.
 * Empty needle matches at 0. O(n*m) worst case, fine for v0.1.0-alpha. */
static int64_t rt_str_find(BoneString *hay, BoneString *needle,
                           int64_t from) {
    int64_t hl = hay ? hay->len : 0;
    int64_t nl = needle ? needle->len : 0;
    if (nl == 0) return from <= hl ? from : -1;
    for (int64_t i = from; i + nl <= hl; i++) {
        if (hay->data[i] == needle->data[0] &&
            memcmp(hay->data + i, needle->data, (size_t)nl) == 0)
            return i;
    }
    return -1;
}

int64_t bone_rt_str_index_of(int64_t s, int64_t sub) {
    return rt_str_find(rt_as_str(s), rt_as_str(sub), 0);
}
int64_t bone_rt_str_contains(int64_t s, int64_t sub) {
    return bone_rt_str_index_of(s, sub) >= 0 ? 1 : 0;
}
int64_t bone_rt_str_starts_with(int64_t s, int64_t prefix) {
    BoneString *x = rt_as_str(s), *p = rt_as_str(prefix);
    int64_t xl = x ? x->len : 0, pl = p ? p->len : 0;
    if (pl > xl) return 0;
    return pl == 0 || memcmp(x->data, p->data, (size_t)pl) == 0;
}
int64_t bone_rt_str_ends_with(int64_t s, int64_t suffix) {
    BoneString *x = rt_as_str(s), *p = rt_as_str(suffix);
    int64_t xl = x ? x->len : 0, pl = p ? p->len : 0;
    if (pl > xl) return 0;
    return pl == 0 ||
           memcmp(x->data + (xl - pl), p->data, (size_t)pl) == 0;
}

/* Growable byte buffer used to build strings of unknown final size.
 *
 * Layout trick: the allocation is cap + 9 bytes; `buf` points 8
 * bytes in, leaving room for a BoneString length header in front of
 * the data. rt_sb_finish therefore ADOPTS the buffer as the result
 * string (writes the length, appends the NUL) instead of allocating
 * a second string and copying -- one allocation total for the
 * common no-growth case, and the result is an ordinary heap string
 * freeable with bone_rt_free. Consequences every user must respect:
 *   - never bone_rt_free(sb.buf) directly; call rt_sb_dispose(&sb)
 *     (it frees buf - 8, the real allocation base);
 *   - buf[0..len) is the data, cap is the usable data capacity
 *     (the allocation has one spare byte past cap for the NUL). */
typedef struct RtStrBuf {
    char   *buf; /* data area; allocation base is buf - 8 */
    int64_t len;
    int64_t cap;
} RtStrBuf;

static void rt_sb_dispose(RtStrBuf *sb) {
    if (sb->buf) bone_rt_free((int64_t)(intptr_t)(sb->buf - 8));
    sb->buf = 0;
    sb->len = sb->cap = 0;
}

static void rt_sb_reserve(RtStrBuf *sb, int64_t extra) {
    if (extra < 0 || sb->len > ((int64_t)1 << 62) - extra)
        bone_rt_panic_cstr("string too large");
    if (sb->len + extra <= sb->cap) return;
    int64_t need = sb->len + extra;
    int64_t cap = sb->cap ? sb->cap : 64;
    while (cap < need) {
        if (cap > ((int64_t)1 << 61))
            bone_rt_panic_cstr("string too large");
        cap *= 2;
    }
    /* Raw: only [0, len) is ever read, and it is written first. */
    char *base = (char *)(intptr_t)rt_alloc_raw(cap + 9);
    char *nb = base + 8;
    if (sb->len) memcpy(nb, sb->buf, (size_t)sb->len);
    rt_sb_dispose(sb);
    sb->buf = nb;
    sb->cap = cap;
    /* len was reset by dispose; restore it (reserve never drops
     * the bytes already buffered). */
    sb->len = need - extra;
}
static void rt_sb_putn(RtStrBuf *sb, const char *data, int64_t n) {
    if (n <= 0) return;
    rt_sb_reserve(sb, n);
    memcpy(sb->buf + sb->len, data, (size_t)n);
    sb->len += n;
}
static void rt_sb_putc(RtStrBuf *sb, char c) { rt_sb_putn(sb, &c, 1); }
static void rt_sb_put_cstr(RtStrBuf *sb, const char *s) {
    rt_sb_putn(sb, s, (int64_t)strlen(s));
}
static void rt_sb_put_str(RtStrBuf *sb, BoneString *s) {
    if (s) rt_sb_putn(sb, s->data, s->len);
}
/* Adopt the buffer as a BoneString: no copy, no second allocation.
 * The spare byte past cap guarantees room for the NUL even when
 * len == cap. */
static int64_t rt_sb_finish(RtStrBuf *sb) {
    if (!sb->buf) return bone_rt_str_from_cstr("");
    BoneString *s = (BoneString *)(intptr_t)(sb->buf - 8);
    s->len = sb->len;
    s->data[sb->len] = '\0';
    sb->buf = 0;
    sb->len = sb->cap = 0;
    return rt_str_slot(s);
}

/* Non-overlapping, left-to-right replacement. An empty `from`
 * returns a copy of s unchanged. Two passes (count, then fill) so
 * the result is a single exact-size allocation with no growth
 * copies; the search itself is the same naive scan as before. */
int64_t bone_rt_str_replace(int64_t s, int64_t from, int64_t to) {
    BoneString *str = rt_as_str(s);
    BoneString *f = rt_as_str(from);
    BoneString *t = rt_as_str(to);
    int64_t len = str ? str->len : 0;
    int64_t fl = f ? f->len : 0;
    int64_t tl = t ? t->len : 0;
    if (fl == 0)
        return bone_rt_str_from_bytes(
            (int64_t)(intptr_t)(str ? str->data : ""), len);
    int64_t count = 0, pos = 0;
    for (;;) {
        int64_t hit = rt_str_find(str, f, pos);
        if (hit < 0) break;
        count++;
        pos = hit + fl;
    }
    if (count == 0)
        return bone_rt_str_from_bytes(
            (int64_t)(intptr_t)(str ? str->data : ""), len);
    /* total = len + count * (tl - fl), overflow-checked. */
    int64_t total;
    if (tl > fl) {
        int64_t grow = tl - fl;
        if (count > (((int64_t)1 << 62) - len) / grow)
            bone_rt_panic_cstr("string too large");
        total = len + count * grow;
    } else {
        total = len - count * (fl - tl);
    }
    BoneString *out = rt_str_new(total);
    char *w = out->data;
    pos = 0;
    for (;;) {
        int64_t hit = rt_str_find(str, f, pos);
        if (hit < 0) break;
        if (hit > pos) {
            memcpy(w, str->data + pos, (size_t)(hit - pos));
            w += hit - pos;
        }
        if (tl) {
            memcpy(w, t->data, (size_t)tl);
            w += tl;
        }
        pos = hit + fl;
    }
    if (pos < len) memcpy(w, str->data + pos, (size_t)(len - pos));
    return rt_str_slot(out);
}

int64_t bone_rt_str_repeat(int64_t s, int64_t n) {
    if (n < 0) bone_rt_panic_cstr("repeat count is negative");
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (len == 0 || n == 0) return bone_rt_str_from_cstr("");
    if (n > ((int64_t)1 << 62) / len)
        bone_rt_panic_cstr("string too large");
    BoneString *out = rt_str_new(len * n);
    memcpy(out->data, str->data, (size_t)len);
    /* Exponential doubling: each memcpy copies everything written
     * so far, so a short pattern repeated many times costs
     * O(log n) memcpy calls instead of n. */
    int64_t filled = len, total = len * n;
    while (filled < total) {
        int64_t chunk = filled < total - filled ? filled
                                                 : total - filled;
        memcpy(out->data + filled, out->data, (size_t)chunk);
        filled += chunk;
    }
    return rt_str_slot(out);
}

/* ------------------------------------------------------------------ */
/* Vec                                                                 */
/* ------------------------------------------------------------------ */
/* The header object is stable: push/insert may reallocate `items`
 * but never move the header, so a Vec slot stays valid. */

static BoneVec *rt_as_vec(int64_t v) { return (BoneVec *)(intptr_t)v; }

/* Growth slow path, kept out of line so the push/insert fast paths
 * stay a single compare-and-store. Doubling from 8: amortised O(1)
 * push, at most ~2x capacity slack. The new items array is raw
 * (uninitialised past len; every read is bounded by len). */
__attribute__((noinline, cold))
static void rt_vec_grow(BoneVec *vec, int64_t need_cap) {
    int64_t cap = vec->cap ? vec->cap : 8;
    while (cap < need_cap) {
        if (cap > ((int64_t)1 << 58))
            bone_rt_panic_cstr("vec too large");
        cap *= 2;
    }
    int64_t *items = rt_alloc_slots_raw(cap);
    if (vec->len) memcpy(items, vec->items, (size_t)vec->len * 8);
    if (vec->items) bone_rt_free((int64_t)(intptr_t)vec->items);
    vec->items = items;
    vec->cap = cap;
}
static void rt_vec_reserve(BoneVec *vec, int64_t need_cap) {
    if (need_cap > vec->cap) rt_vec_grow(vec, need_cap);
}

int64_t bone_rt_vec_new(int64_t cap_hint) {
    BoneVec *vec = (BoneVec *)(intptr_t)bone_rt_alloc(sizeof(BoneVec));
    vec->len = 0;
    vec->cap = 0;
    vec->items = 0;
    if (cap_hint > 0) rt_vec_reserve(vec, cap_hint);
    return (int64_t)(intptr_t)vec;
}

/* Vec with room for at least `capacity` elements before the first
 * reallocation (capacity is rounded up to the growth sequence
 * 8, 16, 32, ...; capacity <= 0 gives an empty vec with no items
 * allocation, exactly like bone_rt_vec_new(0)). Length is 0.
 * Signature for codegen/stdlib wiring:
 *   int64_t bone_rt_vec_with_capacity(int64_t capacity); */
int64_t bone_rt_vec_with_capacity(int64_t capacity) {
    return bone_rt_vec_new(capacity);
}

/* Ensure room for at least `capacity` elements TOTAL (not
 * additional): a no-op when capacity <= current capacity, never
 * shrinks. Returns the vec. Length and contents are preserved.
 *   int64_t bone_rt_vec_reserve(int64_t vec, int64_t capacity); */
int64_t bone_rt_vec_reserve(int64_t vec, int64_t capacity) {
    rt_vec_reserve(rt_as_vec(vec), capacity);
    return vec;
}

/* Current element capacity (0 for a null vec). */
int64_t bone_rt_vec_capacity(int64_t vec) {
    return vec ? rt_as_vec(vec)->cap : 0;
}

int64_t bone_rt_vec_len(int64_t vec) {
    return vec ? rt_as_vec(vec)->len : 0;
}

int64_t bone_rt_vec_push(int64_t vec, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len < v->cap) { /* fast path: no call, one store */
        v->items[v->len++] = val;
        return vec;
    }
    rt_vec_grow(v, v->len + 1);
    v->items[v->len++] = val;
    return vec;
}

/* Assumes non-empty (the compiler/std layer checks for Option first);
 * popping an empty vec panics rather than returning garbage. */
int64_t bone_rt_vec_pop(int64_t vec) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len <= 0) bone_rt_panic_cstr("pop from empty vec");
    return v->items[--v->len];
}

int64_t bone_rt_vec_get(int64_t vec, int64_t idx) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index(idx, v->len);
    return v->items[idx];
}

int64_t bone_rt_vec_set(int64_t vec, int64_t idx, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index(idx, v->len);
    v->items[idx] = val;
    return vec;
}

int64_t bone_rt_vec_get_loc(int64_t vec, int64_t idx, int64_t file,
                            int64_t line, int64_t col) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index_loc(idx, v->len, file, line, col);
    return v->items[idx];
}

int64_t bone_rt_vec_set_loc(int64_t vec, int64_t idx, int64_t val,
                            int64_t file, int64_t line, int64_t col) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index_loc(idx, v->len, file, line, col);
    v->items[idx] = val;
    return vec;
}

int64_t bone_rt_vec_index_of_int(int64_t vec, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    for (int64_t i = 0; i < v->len; i++)
        if (v->items[i] == val) return i;
    return -1;
}
int64_t bone_rt_vec_contains_int(int64_t vec, int64_t val) {
    return bone_rt_vec_index_of_int(vec, val) >= 0 ? 1 : 0;
}
int64_t bone_rt_vec_contains_str(int64_t vec, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    for (int64_t i = 0; i < v->len; i++)
        if (bone_rt_str_eq(v->items[i], val)) return 1;
    return 0;
}

int64_t bone_rt_vec_reverse(int64_t vec) {
    BoneVec *v = rt_as_vec(vec);
    for (int64_t i = 0, j = v->len - 1; i < j; i++, j--) {
        int64_t t = v->items[i];
        v->items[i] = v->items[j];
        v->items[j] = t;
    }
    return vec;
}

int64_t bone_rt_vec_clear(int64_t vec) {
    rt_as_vec(vec)->len = 0;
    return vec;
}

/* [start, end), bounds-checked like string slice. */
int64_t bone_rt_vec_slice(int64_t vec, int64_t start, int64_t end) {
    BoneVec *v = rt_as_vec(vec);
    if (start < 0 || start > v->len) rt_panic_index(start, v->len);
    if (end < start || end > v->len) rt_panic_index(end, v->len);
    int64_t out = bone_rt_vec_new(end - start);
    BoneVec *o = rt_as_vec(out);
    o->len = end - start;
    if (o->len) memcpy(o->items, v->items + start, (size_t)o->len * 8);
    return out;
}

int64_t bone_rt_vec_slice_loc(int64_t vec, int64_t start, int64_t end,
                              int64_t file, int64_t line, int64_t col) {
    BoneVec *v = rt_as_vec(vec);
    if (start < 0 || start > v->len) rt_panic_index_loc(start, v->len, file, line, col);
    if (end < start || end > v->len) rt_panic_index_loc(end, v->len, file, line, col);
    int64_t out = bone_rt_vec_new(end - start);
    BoneVec *o = rt_as_vec(out);
    o->len = end - start;
    if (o->len) memcpy(o->items, v->items + start, (size_t)o->len * 8);
    return out;
}

int64_t bone_rt_vec_concat(int64_t a, int64_t b) {
    BoneVec *x = rt_as_vec(a), *y = rt_as_vec(b);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0;
    if (xl > ((int64_t)1 << 58) - yl)
        bone_rt_panic_cstr("vec too large");
    int64_t out = bone_rt_vec_new(xl + yl);
    BoneVec *o = rt_as_vec(out);
    o->len = xl + yl;
    if (xl) memcpy(o->items, x->items, (size_t)xl * 8);
    if (yl) memcpy(o->items + xl, y->items, (size_t)yl * 8);
    return out;
}

int64_t bone_rt_vec_remove(int64_t vec, int64_t idx) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index(idx, v->len);
    int64_t val = v->items[idx];
    if (idx + 1 < v->len)
        memmove(v->items + idx, v->items + idx + 1,
                (size_t)(v->len - idx - 1) * 8);
    v->len--;
    return val;
}

/* idx may equal len (append). Returns the vec. */
int64_t bone_rt_vec_insert(int64_t vec, int64_t idx, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx > v->len) rt_panic_index(idx, v->len);
    rt_vec_reserve(v, v->len + 1);
    if (idx < v->len)
        memmove(v->items + idx + 1, v->items + idx,
                (size_t)(v->len - idx) * 8);
    v->items[idx] = val;
    v->len++;
    return vec;
}

int64_t bone_rt_vec_remove_loc(int64_t vec, int64_t idx, int64_t file,
                               int64_t line, int64_t col) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index_loc(idx, v->len, file, line, col);
    int64_t val = v->items[idx];
    if (idx + 1 < v->len)
        memmove(v->items + idx, v->items + idx + 1,
                (size_t)(v->len - idx - 1) * 8);
    v->len--;
    return val;
}

int64_t bone_rt_vec_insert_loc(int64_t vec, int64_t idx, int64_t val,
                               int64_t file, int64_t line, int64_t col) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx > v->len) rt_panic_index_loc(idx, v->len, file, line, col);
    rt_vec_reserve(v, v->len + 1);
    if (idx < v->len)
        memmove(v->items + idx + 1, v->items + idx,
                (size_t)(v->len - idx) * 8);
    v->items[idx] = val;
    v->len++;
    return vec;
}

/* ------------------------------------------------------------------ */
/* Sort: introsort with pdqsort-style ingredients                      */
/* ------------------------------------------------------------------ */
/* General-purpose sort, no input special-casing:
 *   - insertion sort for runs of <= 24 (also the finishing pass for
 *     every small partition, which is where most partitions end up);
 *   - 3-way (Dutch flag) partition, so duplicate-heavy and all-equal
 *     inputs collapse in one pass instead of degrading;
 *   - median-of-three pivot, ninther (median of three medians) for
 *     runs >= 128, which defeats sorted/reverse/organ-pipe patterns;
 *   - pattern-breaking swaps after a badly unbalanced partition
 *     (pdqsort's defence against killer sequences), plus an
 *     introsort depth budget of 2*floor(log2 n) partitions after
 *     which the remaining run is heapsorted -- worst case O(n log n)
 *     time and O(log n) stack (recurse into the smaller side only);
 *   - the comparison is inlined per element kind via the macro
 *     below: the int path is two compares in the partition loop,
 *     with no function call and no kind branch per element.
 * Not stable. Float: NaN sorts last, -0/+0 compare equal. */

static int rt_cmp_i64(int64_t a, int64_t b) {
    return (a > b) - (a < b);
}
static int rt_cmp_f64bits(int64_t a, int64_t b) {
    double x = rt_bits_to_double(a), y = rt_bits_to_double(b);
    int xn = rt_is_nan(x), yn = rt_is_nan(y);
    if (xn && yn) return 0;
    if (xn) return 1;   /* NaN sorts last */
    if (yn) return -1;
    return (x > y) - (x < y);
}
static int rt_cmp_str(int64_t a, int64_t b) {
    return (int)bone_rt_str_cmp(a, b);
}
static uint64_t rt_splitmix64(uint64_t x) {
    x += 0x9e3779b97f4a7c15ull;
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ull;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebull;
    return x ^ (x >> 31);
}

#define RT_SORT_INSERTION_MAX 24

#define RT_DEFINE_SORT(NAME, CMP)                                          \
static void NAME##_insertion(int64_t *items, int64_t lo, int64_t hi) {     \
    for (int64_t i = lo + 1; i < hi; i++) {                               \
        int64_t val = items[i];                                            \
        int64_t j = i;                                                     \
        while (j > lo && CMP(items[j - 1], val) > 0) {                     \
            items[j] = items[j - 1];                                       \
            j--;                                                           \
        }                                                                  \
        items[j] = val;                                                    \
    }                                                                      \
}                                                                          \
static void NAME##_sift(int64_t *items, int64_t lo, int64_t root,          \
                        int64_t n) {                                       \
    for (;;) {                                                             \
        int64_t child = root * 2 + 1;                                      \
        if (child >= n) return;                                            \
        if (child + 1 < n &&                                               \
            CMP(items[lo + child], items[lo + child + 1]) < 0)             \
            child++;                                                       \
        if (CMP(items[lo + root], items[lo + child]) >= 0) return;         \
        int64_t t = items[lo + root];                                      \
        items[lo + root] = items[lo + child];                              \
        items[lo + child] = t;                                             \
        root = child;                                                      \
    }                                                                      \
}                                                                          \
static void NAME##_heapsort(int64_t *items, int64_t lo, int64_t hi) {      \
    int64_t n = hi - lo;                                                   \
    for (int64_t i = n / 2; i-- > 0;) NAME##_sift(items, lo, i, n);        \
    for (int64_t end = n; end-- > 1;) {                                    \
        int64_t t = items[lo];                                             \
        items[lo] = items[lo + end];                                       \
        items[lo + end] = t;                                               \
        NAME##_sift(items, lo, 0, end);                                    \
    }                                                                      \
}                                                                          \
static int64_t NAME##_median3(int64_t a, int64_t b, int64_t c) {           \
    if (CMP(a, b) < 0)                                                     \
        return CMP(b, c) < 0 ? b : (CMP(a, c) < 0 ? c : a);                \
    return CMP(a, c) < 0 ? a : (CMP(b, c) < 0 ? c : b);                    \
}                                                                          \
static int64_t NAME##_pivot(int64_t *items, int64_t lo, int64_t hi) {      \
    int64_t len = hi - lo;                                                 \
    int64_t mid = lo + len / 2;                                            \
    if (len >= 128) { /* ninther: median of three medians */               \
        int64_t step = len / 8;                                            \
        int64_t m1 = NAME##_median3(items[lo], items[lo + step],           \
                                    items[lo + 2 * step]);                 \
        int64_t m2 = NAME##_median3(items[mid - step], items[mid],         \
                                    items[mid + step]);                    \
        int64_t m3 = NAME##_median3(items[hi - 1 - 2 * step],              \
                                    items[hi - 1 - step], items[hi - 1]);  \
        return NAME##_median3(m1, m2, m3);                                 \
    }                                                                      \
    return NAME##_median3(items[lo], items[mid], items[hi - 1]);           \
}                                                                          \
static void NAME##_pattern_break(int64_t *items, int64_t lo, int64_t hi,   \
                                 uint64_t seed) {                          \
    /* Swap a few elements near the middle with pseudo-random ones:       \
     * destroys the structure a killer sequence relies on. The seed       \
     * is derived from the range, so sorting stays deterministic. */      \
    int64_t len = hi - lo;                                                 \
    if (len < 8) return;                                                   \
    uint64_t r = rt_splitmix64(seed ^ (uint64_t)len);                      \
    for (int k = 0; k < 3; k++) {                                          \
        int64_t a = lo + len / 2 - 1 + k;                                  \
        int64_t b = lo + (int64_t)(r % (uint64_t)len);                     \
        r = rt_splitmix64(r);                                              \
        int64_t t = items[a];                                              \
        items[a] = items[b];                                               \
        items[b] = t;                                                      \
    }                                                                      \
}                                                                          \
static void NAME##_range(int64_t *items, int64_t lo, int64_t hi,           \
                         int depth) {                                      \
    while (hi - lo > RT_SORT_INSERTION_MAX) {                              \
        if (depth <= 0) { /* introsort budget spent */                     \
            NAME##_heapsort(items, lo, hi);                                \
            return;                                                        \
        }                                                                  \
        depth--;                                                           \
        int64_t len = hi - lo;                                             \
        int64_t pivot = NAME##_pivot(items, lo, hi);                       \
        int64_t lt = lo, i = lo, gt = hi;                                  \
        while (i < gt) {                                                   \
            int cmp = CMP(items[i], pivot);                                \
            if (cmp < 0) {                                                 \
                if (lt != i) {                                             \
                    int64_t t = items[lt];                                 \
                    items[lt] = items[i];                                  \
                    items[i] = t;                                          \
                }                                                          \
                lt++;                                                      \
                i++;                                                       \
            } else if (cmp > 0) {                                          \
                gt--;                                                      \
                int64_t t = items[i];                                      \
                items[i] = items[gt];                                      \
                items[gt] = t;                                             \
            } else {                                                       \
                i++;                                                       \
            }                                                              \
        }                                                                  \
        int64_t left = lt - lo, right = hi - gt;                           \
        int64_t larger = left > right ? left : right;                      \
        /* Badly unbalanced (and not just a big equal block, which        \
         * makes `larger` small): spend extra depth budget and break      \
         * the pattern in the side we continue with. */                    \
        int bad = larger > len - (len >> 3);                               \
        if (left < right) {                                                \
            NAME##_range(items, lo, lt, depth);                            \
            lo = gt;                                                       \
        } else {                                                           \
            NAME##_range(items, gt, hi, depth);                            \
            hi = lt;                                                       \
        }                                                                  \
        if (bad) {                                                         \
            depth--;                                                       \
            NAME##_pattern_break(items, lo, hi,                            \
                                 (uint64_t)lo * 0x9e3779b97f4a7c15ull ^    \
                                     (uint64_t)hi ^ (uint64_t)depth);      \
        }                                                                  \
    }                                                                      \
    NAME##_insertion(items, lo, hi);                                       \
}                                                                          \
static void NAME##_sort(int64_t *items, int64_t n) {                       \
    if (n <= RT_SORT_INSERTION_MAX) {                                      \
        if (n > 1) NAME##_insertion(items, 0, n);                          \
        return;                                                            \
    }                                                                      \
    int bits = 0;                                                          \
    uint64_t m = (uint64_t)n;                                              \
    while (m >>= 1) bits++;                                                \
    NAME##_range(items, 0, n, 2 * bits);                                   \
}

RT_DEFINE_SORT(rt_sort_int, rt_cmp_i64)
RT_DEFINE_SORT(rt_sort_float, rt_cmp_f64bits)
RT_DEFINE_SORT(rt_sort_str, rt_cmp_str)

int64_t bone_rt_vec_sort_int(int64_t vec) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len > 1) rt_sort_int_sort(v->items, v->len);
    return vec;
}
int64_t bone_rt_vec_sort_float(int64_t vec) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len > 1) rt_sort_float_sort(v->items, v->len);
    return vec;
}
int64_t bone_rt_vec_sort_str(int64_t vec) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len > 1) rt_sort_str_sort(v->items, v->len);
    return vec;
}

/* ------------------------------------------------------------------ */
/* String split / join (need Vec)                                      */
/* ------------------------------------------------------------------ */

/* Split on every non-overlapping occurrence of sep.
 * "a,,b" -> ["a","","b"], "a," -> ["a",""], "" -> [""].
 * An empty sep splits into one string per Unicode codepoint
 * ("" -> []). */
int64_t bone_rt_str_split(int64_t s, int64_t sep) {
    BoneString *str = rt_as_str(s);
    BoneString *sp = rt_as_str(sep);
    int64_t len = str ? str->len : 0;
    int64_t sl = sp ? sp->len : 0;
    /* Size the result vec from an upper-bound estimate (capped, so
     * a rare separator in a huge string does not over-allocate);
     * push growth handles the rest. */
    int64_t est;
    if (sl == 0) {
        est = len < 256 ? len : 256;
    } else {
        est = len / (sl + 1) + 1;
        if (est > 1024) est = 1024;
    }
    int64_t out = bone_rt_vec_new(est);
    if (sl == 0) {
        int64_t pos = 0;
        while (pos < len) {
            int64_t adv;
            (void)rt_utf8_decode(str->data, len, pos, &adv);
            bone_rt_vec_push(out, bone_rt_str_from_bytes(
                (int64_t)(intptr_t)(str->data + pos), adv));
            pos += adv;
        }
        return out;
    }
    int64_t pos = 0;
    for (;;) {
        int64_t hit = rt_str_find(str, sp, pos);
        if (hit < 0) break;
        bone_rt_vec_push(out, bone_rt_str_from_bytes(
            (int64_t)(intptr_t)(str->data + pos), hit - pos));
        pos = hit + sl;
    }
    bone_rt_vec_push(out, bone_rt_str_from_bytes(
        (int64_t)(intptr_t)(len ? str->data + pos : ""), len - pos));
    return out;
}

/* Join a Vec<String> with sep between elements. Single allocation:
 * the total length is precomputed (overflow-checked), then every
 * part and separator is memcpy'd exactly once into the result.
 * Null vec/sep/elements count as empty. */
int64_t bone_rt_str_join(int64_t vec, int64_t sep) {
    BoneVec *v = rt_as_vec(vec);
    BoneString *sp = rt_as_str(sep);
    int64_t n = v ? v->len : 0;
    int64_t sl = sp ? sp->len : 0;
    int64_t total = 0;
    for (int64_t i = 0; i < n; i++) {
        BoneString *part = rt_as_str(v->items[i]);
        int64_t pl = part ? part->len : 0;
        int64_t add = pl + (i > 0 ? sl : 0);
        if (total > ((int64_t)1 << 62) - add)
            bone_rt_panic_cstr("string too large");
        total += add;
    }
    BoneString *out = rt_str_new(total);
    char *w = out->data;
    for (int64_t i = 0; i < n; i++) {
        if (i > 0 && sl) {
            memcpy(w, sp->data, (size_t)sl);
            w += sl;
        }
        BoneString *part = rt_as_str(v->items[i]);
        int64_t pl = part ? part->len : 0;
        if (pl) {
            memcpy(w, part->data, (size_t)pl);
            w += pl;
        }
    }
    return rt_str_slot(out);
}

/* ------------------------------------------------------------------ */
/* Map: open addressing, linear probing                                */
/* ------------------------------------------------------------------ */
/* key_kind 0: keys compared as int64 (Int/Bool/Char).
 * key_kind 1: keys are String pointers, compared by content and
 *             hashed by content; the map keeps the first-inserted
 *             key pointer. Iteration order (keys/values) is hash
 *             order: unspecified, do not rely on it.
 *
 * Hashing: wyhash-style word-at-a-time for strings (8-byte chunks,
 * 128-bit multiply-xor mixing; short keys -- the common case -- take
 * one or two unaligned reads), splitmix64 finaliser for int keys.
 * The seed is a fixed constant, so an attacker who knows the
 * algorithm can craft colliding keys (hash flooding) and degrade a
 * map to linear scans; the previous FNV-1a had the same property.
 * Do not use Bone maps with adversarial keys until a per-process
 * random seed lands (documented limitation, README). Cached per-
 * slot hashes (BoneMap.hashes) mean probing usually compares only
 * the hash, and rehashing never re-hashes a key. */

static BoneMap *rt_as_map(int64_t v) { return (BoneMap *)(intptr_t)v; }

static uint64_t rt_hash_i64(int64_t key) {
    return rt_splitmix64((uint64_t)key);
}

/* wyhash-style mixing: fold the two halves of a 128-bit product.
 * __uint128_t multiplication is a single instruction sequence on
 * both x86_64 (mul) and aarch64 (mul+umulh) with clang; no libcall
 * (verified: no undefined symbols in the runtime object). */
static uint64_t rt_wymix(uint64_t a, uint64_t b) {
    __uint128_t r = (__uint128_t)a * (__uint128_t)b;
    return (uint64_t)r ^ (uint64_t)(r >> 64);
}
static uint32_t rt_load32(const void *p) { return *(const RtU32 *)p; }

static uint64_t rt_hash_str(BoneString *s) {
    static const uint64_t secret0 = 0xa0761d6478bd642full;
    static const uint64_t secret1 = 0xe7037ed1a0b428dbull;
    static const uint64_t secret2 = 0x8ebc6af09c88c6e3ull;
    const unsigned char *p =
        (const unsigned char *)(s ? s->data : "");
    uint64_t len = (uint64_t)(s ? s->len : 0);
    uint64_t seed = secret0 ^ (len * 0x9e3779b97f4a7c15ull);
    if (len <= 16) {
        uint64_t a, b;
        if (len >= 4) {
            /* First/last 4 bytes, plus a shifted pair so every byte
             * of a 4..16-byte key influences the hash. All reads
             * stay inside [0, len). */
            uint64_t shift = (len >> 3) << 2;
            a = ((uint64_t)rt_load32(p) << 32) |
                rt_load32(p + shift);
            b = ((uint64_t)rt_load32(p + len - 4) << 32) |
                rt_load32(p + len - 4 - shift);
        } else if (len > 0) {
            a = ((uint64_t)p[0] << 16) |
                ((uint64_t)p[len >> 1] << 8) | p[len - 1];
            b = 0;
        } else {
            a = b = 0;
        }
        return rt_wymix(a ^ secret1, b ^ seed);
    }
    uint64_t h = seed;
    uint64_t rem = len;
    const unsigned char *q = p;
    while (rem > 16) {
        h = rt_wymix(rt_load64(q) ^ secret1, rt_load64(q + 8) ^ h);
        q += 16;
        rem -= 16;
    }
    /* Overlapping tail: last 16 bytes (rem <= 16 here, len > 16,
     * so both reads are in bounds). */
    uint64_t a = rt_load64(p + len - 16);
    uint64_t b = rt_load64(p + len - 8);
    return rt_wymix(a ^ secret2, b ^ h);
}
static uint64_t rt_map_hash(BoneMap *m, int64_t key) {
    return m->key_kind == 1 ? rt_hash_str(rt_as_str(key))
                            : rt_hash_i64(key);
}
static int rt_map_key_eq(BoneMap *m, int64_t a, int64_t b) {
    if (m->key_kind == 1) return (int)bone_rt_str_eq(a, b);
    return a == b;
}

/* Find the slot for `key` (hash precomputed by the caller, once).
 * Returns the occupied slot if present, else the slot where it
 * would be inserted (first tombstone or empty). Sets *found.
 * Caller must guarantee cap > 0 and a free slot exists. The cached
 * hash is compared before the key itself, so probing past a
 * collision almost never touches the key bytes. */
static int64_t rt_map_slot(BoneMap *m, int64_t key, uint64_t hash,
                           int *found) {
    uint64_t mask = (uint64_t)m->cap - 1; /* cap is a power of two */
    uint64_t i = hash & mask;
    int64_t first_tombstone = -1;
    for (;;) {
        unsigned char st = m->state[i];
        if (st == 0) {
            *found = 0;
            return first_tombstone >= 0 ? first_tombstone : (int64_t)i;
        }
        if (st == 2) {
            if (first_tombstone < 0) first_tombstone = (int64_t)i;
        } else if ((!m->hashes || m->hashes[i] == hash) &&
                   rt_map_key_eq(m, m->keys[i], key)) {
            *found = 1;
            return (int64_t)i;
        }
        i = (i + 1) & mask;
    }
}

/* Entries a table with `cap` slots can hold before the next insert
 * triggers a rehash (growth fires at 70% slot pressure). */
static int64_t rt_map_usable(int64_t cap) {
    return cap > 0 ? (cap * 7 - 1) / 10 : 0;
}
/* Smallest slot count (power of two, at least 16) whose usable
 * capacity covers `capacity` entries; 0 for capacity <= 0. */
static int64_t rt_map_slots_for(int64_t capacity) {
    if (capacity <= 0) return 0;
    if (capacity > ((int64_t)1 << 57))
        bone_rt_panic_cstr("map too large");
    int64_t cap = 16;
    while (rt_map_usable(cap) < capacity) cap *= 2;
    return cap;
}

static void rt_map_rehash(BoneMap *m, int64_t new_cap) {
    int64_t *old_keys = m->keys, *old_vals = m->vals;
    uint64_t *old_hashes = m->hashes;
    unsigned char *old_state = m->state;
    int64_t old_cap = m->cap;
    /* keys/vals/hashes are raw: reads are guarded by state.
     * state itself must start zeroed. */
    m->keys = rt_alloc_slots_raw(new_cap);
    m->vals = rt_alloc_slots_raw(new_cap);
    m->hashes = m->key_kind == 1
                    ? (uint64_t *)rt_alloc_slots_raw(new_cap)
                    : 0;
    m->state = (unsigned char *)(intptr_t)bone_rt_alloc(new_cap);
    m->cap = new_cap;
    m->used = m->len; /* tombstones dropped */
    uint64_t mask = (uint64_t)new_cap - 1;
    for (int64_t i = 0; i < old_cap; i++) {
        if (old_state[i] != 1) continue;
        /* String keys: cached hash, no re-hashing. Int keys:
         * splitmix is two multiplies, cheaper than the cache. */
        uint64_t hash = old_hashes ? old_hashes[i]
                                   : rt_hash_i64(old_keys[i]);
        uint64_t slot = hash & mask;
        while (m->state[slot] == 1) slot = (slot + 1) & mask;
        m->state[slot] = 1;
        m->keys[slot] = old_keys[i];
        m->vals[slot] = old_vals[i];
        if (m->hashes) m->hashes[slot] = hash;
    }
    if (old_keys) bone_rt_free((int64_t)(intptr_t)old_keys);
    if (old_vals) bone_rt_free((int64_t)(intptr_t)old_vals);
    if (old_hashes) bone_rt_free((int64_t)(intptr_t)old_hashes);
    if (old_state) bone_rt_free((int64_t)(intptr_t)old_state);
}

static BoneMap *rt_map_alloc(int64_t key_kind) {
    BoneMap *m = (BoneMap *)(intptr_t)bone_rt_alloc(sizeof(BoneMap));
    m->len = 0;
    m->cap = 0;
    m->keys = 0;
    m->vals = 0;
    m->key_kind = key_kind;
    m->state = 0;
    m->used = 0;
    m->hashes = 0;
    return m;
}

int64_t bone_rt_map_new(int64_t key_kind) {
    return (int64_t)(intptr_t)rt_map_alloc(key_kind);
}

/* Map pre-sized to hold at least `capacity` entries without
 * rehashing (slot count is the smallest power of two, at least 16,
 * whose 70%-pressure usable capacity covers `capacity`;
 * capacity <= 0 gives an ordinary empty map with no table yet).
 * key_kind is as in bone_rt_map_new: 0 int-like, 1 String.
 * Signature for codegen/stdlib wiring:
 *   int64_t bone_rt_map_with_capacity(int64_t key_kind,
 *                                     int64_t capacity); */
int64_t bone_rt_map_with_capacity(int64_t key_kind, int64_t capacity) {
    BoneMap *m = rt_map_alloc(key_kind);
    int64_t slots = rt_map_slots_for(capacity);
    if (slots > 0) rt_map_rehash(m, slots);
    return (int64_t)(intptr_t)m;
}

/* Ensure the table can hold at least `capacity` entries TOTAL
 * (not additional) without rehashing. Never shrinks; also drops
 * tombstones when they alone would force the next rehash.
 * Contents are preserved. Returns the map.
 *   int64_t bone_rt_map_reserve(int64_t map, int64_t capacity); */
int64_t bone_rt_map_reserve(int64_t map, int64_t capacity) {
    BoneMap *m = rt_as_map(map);
    int64_t slots = rt_map_slots_for(capacity);
    if (slots > m->cap) {
        rt_map_rehash(m, slots);
    } else if (m->cap > 0 && m->used > rt_map_usable(m->cap)) {
        rt_map_rehash(m, m->cap); /* tombstone cleanup */
    }
    return map;
}

/* Entries the current table can hold before rehashing (the usable
 * capacity at 70% slot pressure; 0 for a null or table-less map).
 * This is the number bone_rt_map_with_capacity/reserve guarantee. */
int64_t bone_rt_map_capacity(int64_t map) {
    return map ? rt_map_usable(rt_as_map(map)->cap) : 0;
}

int64_t bone_rt_map_len(int64_t map) {
    return map ? rt_as_map(map)->len : 0;
}

int64_t bone_rt_map_set(int64_t map, int64_t key, int64_t val) {
    BoneMap *m = rt_as_map(map);
    uint64_t hash = rt_map_hash(m, key); /* hashed once, cached */
    if (m->cap == 0) rt_map_rehash(m, 16);
    int found;
    int64_t slot = rt_map_slot(m, key, hash, &found);
    if (found) {
        m->vals[slot] = val;
        return map;
    }
    /* Rehash at 70% slot pressure. Tombstones count: without this a
     * table full of tombstones would make probing loop forever.
     * Same-size rehash when live entries are few, else double. */
    if ((m->used + 1) * 10 >= m->cap * 7) {
        int64_t new_cap = (m->len + 1) * 10 >= m->cap * 7 ? m->cap * 2
                                                           : m->cap;
        rt_map_rehash(m, new_cap);
        slot = rt_map_slot(m, key, hash, &found);
    }
    if (m->state[slot] == 0) m->used++;
    m->state[slot] = 1;
    m->keys[slot] = key;
    m->vals[slot] = val;
    if (m->hashes) m->hashes[slot] = hash;
    m->len++;
    return map;
}

int64_t bone_rt_map_get(int64_t map, int64_t key, int64_t found_ptr) {
    BoneMap *m = rt_as_map(map);
    int found = 0;
    int64_t val = 0;
    if (m->cap > 0) {
        int64_t slot = rt_map_slot(m, key, rt_map_hash(m, key), &found);
        if (found) val = m->vals[slot];
    }
    if (found_ptr) *(int64_t *)(intptr_t)found_ptr = found;
    return val;
}

int64_t bone_rt_map_has(int64_t map, int64_t key) {
    int64_t found = 0;
    bone_rt_map_get(map, key, (int64_t)(intptr_t)&found);
    return found;
}

int64_t bone_rt_map_remove(int64_t map, int64_t key) {
    BoneMap *m = rt_as_map(map);
    if (m->cap == 0) return 0;
    int found;
    int64_t slot = rt_map_slot(m, key, rt_map_hash(m, key), &found);
    if (!found) return 0;
    m->state[slot] = 2; /* tombstone; cached hash now ignored */
    m->keys[slot] = 0;
    m->vals[slot] = 0;
    m->len--;
    return 1;
}

int64_t bone_rt_map_keys(int64_t map) {
    BoneMap *m = rt_as_map(map);
    int64_t out = bone_rt_vec_new(m->len);
    BoneVec *o = rt_as_vec(out);
    o->len = m->len; /* exact capacity: fill directly, no pushes */
    int64_t w = 0;
    for (int64_t i = 0; i < m->cap; i++)
        if (m->state[i] == 1) o->items[w++] = m->keys[i];
    return out;
}
int64_t bone_rt_map_values(int64_t map) {
    BoneMap *m = rt_as_map(map);
    int64_t out = bone_rt_vec_new(m->len);
    BoneVec *o = rt_as_vec(out);
    o->len = m->len;
    int64_t w = 0;
    for (int64_t i = 0; i < m->cap; i++)
        if (m->state[i] == 1) o->items[w++] = m->vals[i];
    return out;
}

int64_t bone_rt_map_clear(int64_t map) {
    BoneMap *m = rt_as_map(map);
    if (m->state) memset(m->state, 0, (size_t)m->cap);
    m->len = 0;
    m->used = 0;
    return map;
}

/* Defined in the math section below; needed by float formatting. */
static double rt_d_floor(double x);

/* ------------------------------------------------------------------ */
/* Conversions                                                         */
/* ------------------------------------------------------------------ */

int64_t bone_rt_int_to_string(int64_t v) {
    char buf[24];
    int pos = 24;
    uint64_t mag = v < 0 ? (uint64_t)(-(v + 1)) + 1 : (uint64_t)v;
    if (mag == 0) buf[--pos] = '0';
    while (mag) {
        buf[--pos] = (char)('0' + (mag % 10));
        mag /= 10;
    }
    if (v < 0) buf[--pos] = '-';
    return bone_rt_str_from_bytes((int64_t)(intptr_t)(buf + pos),
                                  24 - pos);
}

int64_t bone_rt_bool_to_string(int64_t b) {
    return bone_rt_str_from_cstr(b ? "true" : "false");
}

int64_t bone_rt_char_to_string(int64_t cp) {
    char buf[4];
    int n = rt_utf8_encode(cp, buf);
    return bone_rt_str_from_bytes((int64_t)(intptr_t)buf, n);
}

/* Powers of ten. 1e0..1e22 are exact; the larger table entries are the
 * nearest doubles, good to ~1 ulp each. */
static double rt_pow10_pos(int e) { /* e >= 0 */
    static const double table[] = {
        1e1, 1e2, 1e4, 1e8, 1e16, 1e32, 1e64, 1e128, 1e256
    };
    double result = 1.0;
    int bit = 0;
    while (e > 0) {
        if (e & 1) result *= table[bit];
        e >>= 1;
        bit++;
    }
    return result;
}
/* ------------------------------------------------------------------ */
/* Exact decimal <-> binary conversion (big integers, base 1e9)       */
/* ------------------------------------------------------------------ */
/* float_to_string and parse_float must round-trip exactly, which
 * scaling by powers of ten in double arithmetic cannot guarantee.
 * So both directions go through exact big-integer arithmetic.
 * Numbers here are small (a few hundred limbs at most); clarity
 * beats speed. */

#define RT_BIG_LIMBS 512
typedef struct RtBig {
    uint32_t limb[RT_BIG_LIMBS]; /* little-endian, base 1e9 */
    int      len;                /* >= 1; top limb non-zero unless zero */
} RtBig;

static void rt_big_trim(RtBig *b) {
    while (b->len > 1 && b->limb[b->len - 1] == 0) b->len--;
}
static int rt_big_is_zero(const RtBig *b) {
    return b->len == 1 && b->limb[0] == 0;
}
static void rt_big_from_u64(RtBig *b, uint64_t v) {
    b->len = 0;
    if (v == 0) {
        b->limb[0] = 0;
        b->len = 1;
        return;
    }
    while (v) {
        b->limb[b->len++] = (uint32_t)(v % 1000000000ull);
        v /= 1000000000ull;
    }
}
static void rt_big_mul_small(RtBig *b, uint32_t m) {
    if (m == 1 || rt_big_is_zero(b)) return;
    uint64_t carry = 0;
    for (int i = 0; i < b->len; i++) {
        uint64_t cur = (uint64_t)b->limb[i] * m + carry;
        b->limb[i] = (uint32_t)(cur % 1000000000ull);
        carry = cur / 1000000000ull;
    }
    while (carry) {
        if (b->len >= RT_BIG_LIMBS)
            bone_rt_panic_cstr("internal: big integer overflow");
        b->limb[b->len++] = (uint32_t)(carry % 1000000000ull);
        carry /= 1000000000ull;
    }
}
static void rt_big_add_small(RtBig *b, uint32_t a) {
    uint64_t carry = a;
    int i = 0;
    while (carry) {
        if (i >= b->len) {
            if (b->len >= RT_BIG_LIMBS)
                bone_rt_panic_cstr("internal: big integer overflow");
            b->limb[b->len++] = 0;
        }
        uint64_t cur = (uint64_t)b->limb[i] + carry;
        b->limb[i] = (uint32_t)(cur % 1000000000ull);
        carry = cur / 1000000000ull;
        i++;
    }
}
/* Divide in place by a small int; returns the remainder. */
static uint32_t rt_big_divmod_small(RtBig *b, uint32_t d) {
    uint64_t rem = 0;
    for (int i = b->len - 1; i >= 0; i--) {
        uint64_t cur = rem * 1000000000ull + b->limb[i];
        b->limb[i] = (uint32_t)(cur / d);
        rem = cur % d;
    }
    rt_big_trim(b);
    return (uint32_t)rem;
}
/* Exact decimal digits of b (no leading zeros unless b == 0).
 * out must hold at least 9*RT_BIG_LIMBS bytes. Returns digit count. */
static int rt_big_to_digits(const RtBig *b, char *out) {
    int pos = 0;
    /* Most significant limb, unpadded. */
    uint32_t top = b->limb[b->len - 1];
    char rev[10];
    int rn = 0;
    if (top == 0) rev[rn++] = '0';
    while (top) {
        rev[rn++] = (char)('0' + top % 10);
        top /= 10;
    }
    while (rn) out[pos++] = rev[--rn];
    for (int i = b->len - 2; i >= 0; i--) {
        uint32_t limb = b->limb[i];
        for (int j = 8; j >= 0; j--) {
            out[pos + j] = (char)('0' + limb % 10);
            limb /= 10;
        }
        pos += 9;
    }
    out[pos] = '\0';
    return pos;
}

/* Convert D * 10^q (D given as nd significant decimal digits, first
 * non-zero; sticky means the true value is slightly larger than the
 * truncated digits) to the nearest double, ties to even.
 * Returns magnitude bits; sets *overflow if the value rounds past
 * the largest finite double. Caller handles sign and range checks
 * that need no arithmetic (decimal exponent far out of range). */
static uint64_t rt_decimal_to_double_mag(const char *digits, int nd,
                                         int64_t q, int sticky,
                                         int *overflow) {
    *overflow = 0;
    int64_t e10 = (int64_t)nd - 1 + q; /* value in [10^e10, 10^(e10+1)) */

    /* Fast path: short mantissa and small exponent are exact in
     * double arithmetic (D < 1e15 < 2^53, 10^|q| exact for |q|<=22),
     * so one IEEE multiply/divide is correctly rounded. */
    if (!sticky && nd <= 15 && q >= -22 && q <= 22) {
        uint64_t d = 0;
        for (int i = 0; i < nd; i++) d = d * 10 + (uint64_t)(digits[i] - '0');
        double v = (double)d;
        if (q > 0) v *= rt_pow10_pos((int)q);
        else if (q < 0) v /= rt_pow10_pos((int)-q);
        return (uint64_t)rt_double_to_bits(v);
    }

    /* Build D as a big integer, 9 digits at a time. */
    RtBig t;
    t.len = 1;
    t.limb[0] = 0;
    int i = 0;
    while (i < nd) {
        int chunk = nd - i > 9 ? 9 : nd - i;
        uint32_t val = 0, scale = 1;
        for (int j = 0; j < chunk; j++) {
            val = val * 10 + (uint32_t)(digits[i + j] - '0');
            scale *= 10;
        }
        rt_big_mul_small(&t, scale);
        rt_big_add_small(&t, val);
        i += chunk;
    }

    /* Scale so Q = floor(value * 2^s) has about 60-65 bits: enough
     * for a 53-bit significand plus guard and sticky bits. */
    int approx_e2 = (int)rt_d_floor((double)e10 * 3.321928094887362);
    int64_t s = 60 - (int64_t)approx_e2;

    if (q > 0) {
        int64_t e = q;
        while (e >= 9) { rt_big_mul_small(&t, 1000000000u); e -= 9; }
        if (e > 0) {
            uint32_t m = 1;
            while (e-- > 0) m *= 10;
            rt_big_mul_small(&t, m);
        }
    }
    if (s > 0) {
        int64_t e = s;
        while (e >= 29) { rt_big_mul_small(&t, 1u << 29); e -= 29; }
        if (e > 0) rt_big_mul_small(&t, 1u << (unsigned)e);
    } else if (s < 0) {
        int64_t e = -s;
        while (e >= 29) {
            if (rt_big_divmod_small(&t, 1u << 29)) sticky = 1;
            e -= 29;
        }
        if (e > 0 && rt_big_divmod_small(&t, 1u << (unsigned)e))
            sticky = 1;
    }
    if (q < 0) {
        /* Divide by 10^(-q): the part below 1e9 is a small division,
         * whole limbs just drop off the bottom (base is 1e9). */
        int64_t k = -q;
        int rem9 = (int)(k % 9);
        if (rem9) {
            uint32_t d = 1;
            while (rem9-- > 0) d *= 10;
            if (rt_big_divmod_small(&t, d)) sticky = 1;
        }
        int64_t drop = k / 9;
        if (drop >= t.len) {
            /* Value scaled to below 1: only sticky information is
             * left. Cannot happen given the s estimate, but stay
             * safe rather than reading out of bounds. */
            t.len = 1;
            t.limb[0] = 0;
            sticky = 1;
        } else if (drop > 0) {
            for (int64_t j = 0; j < drop; j++)
                if (t.limb[j]) sticky = 1;
            for (int j = 0; j + drop < t.len; j++)
                t.limb[j] = t.limb[j + (int)drop];
            t.len -= (int)drop;
            rt_big_trim(&t);
        }
    }

    /* Extract the bits of Q, least significant first. */
    unsigned char bits[128];
    int nbits = 0;
    while (!rt_big_is_zero(&t) && nbits < 128) {
        bits[nbits++] = (unsigned char)rt_big_divmod_small(&t, 2);
    }
    if (nbits == 0) return 0; /* rounds to zero */
    int64_t e = (int64_t)nbits - 1 - s; /* binary exponent of value */

    int normal = e >= -1022;
    int64_t shift = normal ? (int64_t)nbits - 53 : s - 1074;
    uint64_t mantissa = 0;
    for (int64_t b = nbits - 1; b >= shift && b >= 0; b--)
        mantissa = (mantissa << 1) | bits[b];
    if (shift < 0) mantissa <<= (unsigned)(-shift);
    int guard = (shift - 1 >= 0 && shift - 1 < nbits)
                    ? bits[shift - 1] : 0;
    int low_sticky = sticky;
    for (int64_t b = 0; b < shift - 1 && b < nbits; b++)
        if (bits[b]) low_sticky = 1;
    if (guard && (low_sticky || (mantissa & 1))) mantissa++;

    if (normal) {
        if (mantissa >= (1ull << 53)) {
            mantissa >>= 1;
            e++;
        }
        if (e > 1023) {
            *overflow = 1;
            return 0x7ff0000000000000ull;
        }
        return ((uint64_t)(e + 1023) << 52) |
               (mantissa - (1ull << 52));
    }
    /* Subnormal (or zero, or rounds up to the smallest normal). */
    if (mantissa >= (1ull << 52)) return 1ull << 52;
    return mantissa;
}

/* Strict integer parse: optional +/-, one or more ASCII digits,
 * nothing else (no whitespace, no underscores, no trailing junk).
 * Overflow is an error. Returns 0 ok / 1 err; on error *out is 0.
 * out_ptr may be 0 to only validate. */
int64_t bone_rt_parse_int(int64_t s, int64_t out_ptr) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    int64_t i = 0;
    int neg = 0;
    if (out_ptr) *(int64_t *)(intptr_t)out_ptr = 0;
    if (len == 0) return 1;
    if (str->data[i] == '+' || str->data[i] == '-') {
        neg = str->data[i] == '-';
        i++;
    }
    if (i >= len) return 1;
    uint64_t limit = neg ? (uint64_t)INT64_MAX + 1 : (uint64_t)INT64_MAX;
    uint64_t value = 0;
    for (; i < len; i++) {
        char c = str->data[i];
        if (c < '0' || c > '9') return 1;
        uint64_t digit = (uint64_t)(c - '0');
        if (value > (limit - digit) / 10) return 1; /* overflow */
        value = value * 10 + digit;
    }
    int64_t result = neg ? (value == (uint64_t)INT64_MAX + 1
                                ? INT64_MIN
                                : -(int64_t)value)
                         : (int64_t)value;
    if (out_ptr) *(int64_t *)(intptr_t)out_ptr = result;
    return 0;
}

static int rt_ascii_lower(char c) {
    return (c >= 'A' && c <= 'Z') ? c - 'A' + 'a' : c;
}
/* Case-insensitive exact match of str[pos..len) against word. */
static int rt_match_word(BoneString *str, int64_t pos, const char *word) {
    int64_t i = pos;
    while (*word) {
        if (i >= str->len) return 0;
        if (rt_ascii_lower(str->data[i]) != *word) return 0;
        i++;
        word++;
    }
    return i == str->len;
}

/* Strict float parse:
 *   [+-]? ( digits [.digits?] | .digits ) ([eE][+-]?digits)?
 *   [+-]? ("inf" | "infinity" | "nan")        (case-insensitive)
 * No whitespace, no hex, no underscores, no trailing junk.
 * Overflow of a finite literal is an error; underflow rounds to
 * zero/subnormal and is ok. Conversion is correctly rounded
 * (nearest, ties to even) via exact big-integer arithmetic.
 * Returns 0 ok / 1 err; on error *out_bits is 0.
 * out_bits_ptr may be 0 to only validate. */
int64_t bone_rt_parse_float(int64_t s, int64_t out_bits_ptr) {
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    int64_t i = 0;
    int neg = 0;
    if (out_bits_ptr) *(int64_t *)(intptr_t)out_bits_ptr = 0;
    if (len == 0) return 1;
    if (str->data[i] == '+' || str->data[i] == '-') {
        neg = str->data[i] == '-';
        i++;
        if (i >= len) return 1;
    }
    if (rt_match_word(str, i, "inf") || rt_match_word(str, i, "infinity")) {
        int64_t bits = (int64_t)0x7ff0000000000000ull;
        if (neg) bits |= (int64_t)0x8000000000000000ull;
        if (out_bits_ptr) *(int64_t *)(intptr_t)out_bits_ptr = bits;
        return 0;
    }
    if (rt_match_word(str, i, "nan")) {
        int64_t bits = (int64_t)0x7ff8000000000000ull;
        if (neg) bits |= (int64_t)0x8000000000000000ull;
        if (out_bits_ptr) *(int64_t *)(intptr_t)out_bits_ptr = bits;
        return 0;
    }

    /* Collect significant digits. Keep at most 1200 (far more than
     * the ~767 digits that can affect double rounding); anything
     * beyond only contributes a sticky bit. The value is
     * D * 10^q where D is the stored digit integer. */
    char digits[1200];
    int nd_stored = 0;
    int64_t nd_total = 0;
    int64_t frac_digits = 0;
    int seen_digit = 0;
    int seen_nonzero = 0;
    int sticky = 0;

    while (i < len && str->data[i] >= '0' && str->data[i] <= '9') {
        int digit = str->data[i] - '0';
        seen_digit = 1;
        if (digit != 0 || seen_nonzero) {
            seen_nonzero = 1;
            nd_total++;
            if (nd_stored < 1200) digits[nd_stored++] = (char)('0' + digit);
            else if (digit != 0) sticky = 1;
        }
        i++;
    }
    if (i < len && str->data[i] == '.') {
        i++;
        while (i < len && str->data[i] >= '0' && str->data[i] <= '9') {
            int digit = str->data[i] - '0';
            seen_digit = 1;
            frac_digits++;
            if (digit != 0 || seen_nonzero) {
                seen_nonzero = 1;
                nd_total++;
                if (nd_stored < 1200)
                    digits[nd_stored++] = (char)('0' + digit);
                else if (digit != 0) sticky = 1;
            }
            i++;
        }
    }
    if (!seen_digit) return 1;

    int64_t exp_part = 0;
    if (i < len && (str->data[i] == 'e' || str->data[i] == 'E')) {
        i++;
        int exp_neg = 0;
        if (i < len && (str->data[i] == '+' || str->data[i] == '-')) {
            exp_neg = str->data[i] == '-';
            i++;
        }
        if (i >= len || str->data[i] < '0' || str->data[i] > '9')
            return 1;
        int64_t e = 0;
        while (i < len && str->data[i] >= '0' && str->data[i] <= '9') {
            if (e < 1000000) e = e * 10 + (str->data[i] - '0');
            i++;
        }
        exp_part = exp_neg ? -e : e;
    }
    if (i != len) return 1; /* trailing junk */

    if (!seen_nonzero) {
        /* Zero, with sign. */
        if (out_bits_ptr)
            *(int64_t *)(intptr_t)out_bits_ptr =
                neg ? (int64_t)0x8000000000000000ull : 0;
        return 0;
    }

    int64_t q = exp_part - frac_digits + (nd_total - nd_stored);
    int64_t e10 = nd_total - 1 + (exp_part - frac_digits);
    if (e10 >= 309) return 1;      /* definitely overflows */
    if (e10 <= -325) {
        /* Below half the smallest subnormal: rounds to zero. */
        if (out_bits_ptr)
            *(int64_t *)(intptr_t)out_bits_ptr =
                neg ? (int64_t)0x8000000000000000ull : 0;
        return 0;
    }
    int overflow = 0;
    uint64_t mag = rt_decimal_to_double_mag(digits, nd_stored, q,
                                            sticky, &overflow);
    if (overflow) return 1;
    if (neg) mag |= 0x8000000000000000ull;
    if (out_bits_ptr) *(int64_t *)(intptr_t)out_bits_ptr = (int64_t)mag;
    return 0;
}

/* Format `digits` (p significant digits, first non-zero) with decimal
 * exponent E (value = d.ddd * 10^E) into buf. Fixed notation for
 * -4 <= E <= 15, scientific otherwise (like %g, but the threshold is
 * fixed so 100000 prints as "100000", and integer-valued floats print
 * without a decimal point: "3", not "3.0"). Returns length. */
static int rt_format_digits(char *buf, int neg, const char *digits,
                            int p, int exp10) {
    int pos = 0;
    if (neg) buf[pos++] = '-';
    if (exp10 >= -4 && exp10 <= 15) {
        int point = exp10 + 1; /* digits before the decimal point */
        if (point >= p) {
            for (int i = 0; i < p; i++) buf[pos++] = digits[i];
            for (int i = p; i < point; i++) buf[pos++] = '0';
        } else if (point > 0) {
            for (int i = 0; i < point; i++) buf[pos++] = digits[i];
            buf[pos++] = '.';
            for (int i = point; i < p; i++) buf[pos++] = digits[i];
        } else {
            buf[pos++] = '0';
            buf[pos++] = '.';
            for (int i = 0; i < -point; i++) buf[pos++] = '0';
            for (int i = 0; i < p; i++) buf[pos++] = digits[i];
        }
    } else {
        buf[pos++] = digits[0];
        if (p > 1) {
            buf[pos++] = '.';
            for (int i = 1; i < p; i++) buf[pos++] = digits[i];
        }
        buf[pos++] = 'e';
        buf[pos++] = exp10 < 0 ? '-' : '+';
        int e = exp10 < 0 ? -exp10 : exp10;
        char ebuf[8];
        int epos = 8;
        if (e == 0) ebuf[--epos] = '0';
        while (e) {
            ebuf[--epos] = (char)('0' + e % 10);
            e /= 10;
        }
        while (8 - epos < 2) ebuf[--epos] = '0'; /* at least 2 digits */
        for (int i = epos; i < 8; i++) buf[pos++] = ebuf[i];
    }
    buf[pos] = '\0';
    return pos;
}

/* Shortest round-trip float formatting, no printf: take the exact
 * decimal digits (big-integer expansion), then try precisions
 * 1..17 and keep the first whose text parses back (with our own
 * correctly-rounded parser) to the exact same bits. 17 digits
 * always round-trips, so the search always succeeds.
 * Special values: "inf", "-inf", "NaN", "0", "-0". */
int64_t bone_rt_float_to_string(int64_t bits) {
    double x = rt_bits_to_double(bits);
    if (rt_is_nan(x)) return bone_rt_str_from_cstr("NaN");
    int neg = bits < 0;
    if (rt_is_inf(x))
        return bone_rt_str_from_cstr(neg ? "-inf" : "inf");
    if (x == 0.0) return bone_rt_str_from_cstr(neg ? "-0" : "0");
    /* Exact decimal digits via big integers:
     * value = M * 2^E. For E >= 0 that is the integer M << E.
     * For E < 0, value = (M * 5^-E) * 10^E, so the digits of
     * M * 5^-E with a shifted decimal exponent are exact. */
    uint64_t raw = (uint64_t)bits & 0x7fffffffffffffffull;
    int exp_field = (int)(raw >> 52);
    uint64_t mantissa = raw & 0xfffffffffffffull;
    int e2;
    if (exp_field == 0) {
        e2 = -1074; /* subnormal */
    } else {
        mantissa |= 1ull << 52;
        e2 = exp_field - 1023 - 52;
    }
    RtBig big;
    rt_big_from_u64(&big, mantissa);
    int exp10;
    if (e2 >= 0) {
        int e = e2;
        while (e >= 29) { rt_big_mul_small(&big, 1u << 29); e -= 29; }
        if (e > 0) rt_big_mul_small(&big, 1u << (unsigned)e);
        exp10 = 0; /* set from digit count below */
    } else {
        int e = -e2;
        while (e >= 13) { rt_big_mul_small(&big, 1220703125u); e -= 13; }
        if (e > 0) {
            uint32_t m = 1;
            while (e-- > 0) m *= 5;
            rt_big_mul_small(&big, m);
        }
        exp10 = e2; /* plus digit count - 1 below */
    }
    char digits[900];
    int ndigits = rt_big_to_digits(&big, digits);
    /* value = digits[0].digits[1..] * 10^exp10, exactly. */
    exp10 += ndigits - 1;

    char buf[64];
    for (int p = 1; p <= 17; p++) {
        /* Round a copy of the digits to p places. */
        char rd[18];
        int rexp = exp10;
        for (int i = 0; i < p; i++)
            rd[i] = i < ndigits ? digits[i] : '0';
        int next_digit = p < ndigits ? digits[p] - '0' : 0;
        int sticky = 0;
        for (int i = p + 1; i < ndigits; i++)
            if (digits[i] != '0') { sticky = 1; break; }
        if (next_digit > 5 ||
            (next_digit == 5 && (sticky || ((rd[p - 1] - '0') & 1)))) {
            int i = p - 1;
            while (i >= 0 && rd[i] == '9') rd[i--] = '0';
            if (i < 0) {
                rd[0] = '1';
                for (int j = 1; j < p; j++) rd[j] = '0';
                rexp++;
            } else {
                rd[i]++;
            }
        }
        /* Trim trailing zeros (keep at least one digit). */
        int tp = p;
        while (tp > 1 && rd[tp - 1] == '0') tp--;
        int n = rt_format_digits(buf, 0, rd, tp, rexp);
        if (p == 17) {
            /* Final fallback: emit with sign, no round-trip check. */
            char out[64];
            int m = rt_format_digits(out, neg, rd, tp, rexp);
            return bone_rt_str_from_bytes((int64_t)(intptr_t)out, m);
        }
        int64_t cand = bone_rt_str_from_bytes((int64_t)(intptr_t)buf, n);
        int64_t parsed = 0;
        int64_t err = bone_rt_parse_float(
            cand, (int64_t)(intptr_t)&parsed);
        bone_rt_free(cand);
        if (err == 0 && parsed == (int64_t)raw) {
            char out[64];
            int m = rt_format_digits(out, neg, rd, tp, rexp);
            return bone_rt_str_from_bytes((int64_t)(intptr_t)out, m);
        }
    }
    return bone_rt_str_from_cstr("0"); /* unreachable */
}

/* ------------------------------------------------------------------ */
/* Standard IO                                                         */
/* ------------------------------------------------------------------ */
/* Output is unbuffered: every print is a write syscall/WriteFile.
 * Write errors (closed pipe, full disk) are ignored; see README.
 * Input goes through one shared buffer so read_line and
 * read_all_stdin compose correctly. */

/* Printing is locked so one print/println/eprintln call is never
 * interleaved byte-wise with another thread's output. */
int64_t bone_rt_print_str(int64_t s) {
    BoneString *str = rt_as_str(s);
    rt_lock(&g_print_lock);
    if (str) rt_write_all(1, str->data, str->len);
    rt_unlock(&g_print_lock);
    return 0;
}
int64_t bone_rt_println_str(int64_t s) {
    BoneString *str = rt_as_str(s);
    rt_lock(&g_print_lock);
    if (str) rt_write_all(1, str->data, str->len);
    rt_write_all(1, "\n", 1);
    rt_unlock(&g_print_lock);
    return 0;
}
int64_t bone_rt_eprint_str(int64_t s) {
    BoneString *str = rt_as_str(s);
    rt_lock(&g_print_lock);
    if (str) rt_write_all(2, str->data, str->len);
    rt_unlock(&g_print_lock);
    return 0;
}

#define RT_STDIN_BUF_SIZE 8192
static char    g_stdin_buf[RT_STDIN_BUF_SIZE];
static int64_t g_stdin_pos;
static int64_t g_stdin_len;
static int     g_stdin_eof;

/* Next stdin byte, or -1 at EOF. */
static int rt_stdin_getc(void) {
    if (g_stdin_pos >= g_stdin_len) {
        if (g_stdin_eof) return -1;
        int64_t n = rt_os_read_stdin(g_stdin_buf, RT_STDIN_BUF_SIZE);
        if (n <= 0) {
            g_stdin_eof = 1;
            return -1;
        }
        g_stdin_pos = 0;
        g_stdin_len = n;
    }
    return (unsigned char)g_stdin_buf[g_stdin_pos++];
}

/* One line from stdin without the trailing newline ("\r\n" is also
 * stripped). A final line with no newline is returned as-is.
 * At EOF with nothing read, returns "" — callers cannot distinguish
 * EOF from an empty line through this function alone (documented). */
static int64_t rt_read_line_inner(void) {
    RtStrBuf sb = {0, 0, 0};
    int c;
    while ((c = rt_stdin_getc()) >= 0) {
        if (c == '\n') break;
        rt_sb_putc(&sb, (char)c);
    }
    if (sb.len > 0 && sb.buf[sb.len - 1] == '\r') sb.len--;
    return rt_sb_finish(&sb);
}

/* Everything left on stdin, including anything already buffered. */
static int64_t rt_read_all_stdin_inner(void) {
    RtStrBuf sb = {0, 0, 0};
    if (g_stdin_pos < g_stdin_len) {
        rt_sb_putn(&sb, g_stdin_buf + g_stdin_pos,
                   g_stdin_len - g_stdin_pos);
        g_stdin_pos = g_stdin_len;
    }
    while (!g_stdin_eof) {
        rt_sb_reserve(&sb, RT_STDIN_BUF_SIZE);
        int64_t n = rt_os_read_stdin(sb.buf + sb.len, RT_STDIN_BUF_SIZE);
        if (n <= 0) {
            g_stdin_eof = 1;
            break;
        }
        sb.len += n;
    }
    return rt_sb_finish(&sb);
}

/* One shared stdin buffer: a whole line (or read-all) is atomic
 * against other threads reading stdin. */
int64_t bone_rt_read_line(void) {
    rt_lock(&g_stdin_lock);
    int64_t out = rt_read_line_inner();
    rt_unlock(&g_stdin_lock);
    return out;
}
int64_t bone_rt_read_all_stdin(void) {
    rt_lock(&g_stdin_lock);
    int64_t out = rt_read_all_stdin_inner();
    rt_unlock(&g_stdin_lock);
    return out;
}

/* ------------------------------------------------------------------ */
/* Files                                                               */
/* ------------------------------------------------------------------ */
/* All return 0 ok / 1 err. Paths are Bone strings used as C strings:
 * a path containing an embedded NUL byte is an error, as is an empty
 * path. Content may contain any bytes. */

static const char *rt_path_cstr(int64_t path) {
    BoneString *p = rt_as_str(path);
    if (!p || p->len == 0) return 0;
    if ((int64_t)strlen(p->data) != p->len) return 0; /* embedded NUL */
    return p->data;
}

#if defined(BONE_LINUX)
/* open flags, identical on x86_64 and aarch64 Linux */
#define RT_O_RDONLY 0
#define RT_O_WRONLY 1
#define RT_O_CREAT  0100
#define RT_O_TRUNC  01000
#define RT_O_APPEND 02000

static int64_t rt_os_open(const char *path, int64_t flags) {
#if defined(__x86_64__)
    return rt_syscall3(SYS_open, (int64_t)(intptr_t)path, flags, 0644);
#else
    return rt_syscall6(SYS_openat, RT_AT_FDCWD, (int64_t)(intptr_t)path,
                       flags, 0644, 0, 0);
#endif
}
static int64_t rt_os_close(int64_t fd) {
    return rt_syscall1(SYS_close, fd);
}
static int64_t rt_os_read_fd(int64_t fd, void *buf, int64_t len) {
    return rt_syscall3(SYS_read, fd, (int64_t)(intptr_t)buf, len);
}
static int64_t rt_os_write_fd(int64_t fd, const void *buf, int64_t len) {
    return rt_syscall3(SYS_write, fd, (int64_t)(intptr_t)buf, len);
}
#endif /* BONE_LINUX */

#if defined(BONE_WINDOWS)
#define RT_GENERIC_READ        0x80000000u
#define RT_GENERIC_WRITE       0x40000000u
#define RT_FILE_APPEND_DATA    0x00000004u
#define RT_FILE_SHARE_READ     0x00000001u
#define RT_FILE_SHARE_WRITE    0x00000002u
#define RT_CREATE_ALWAYS       2
#define RT_OPEN_EXISTING       3
#define RT_OPEN_ALWAYS         4
#define RT_FILE_ATTRIBUTE_NORMAL 0x80u
#define RT_INVALID_FILE_ATTRIBUTES 0xffffffffu
#endif

/* Read a whole file into a String. On error returns 1 and sets
 * *out_string_ptr to an empty string (when non-null). */
int64_t bone_rt_file_read(int64_t path, int64_t out_string_ptr) {
    if (out_string_ptr)
        *(int64_t *)(intptr_t)out_string_ptr = bone_rt_str_from_cstr("");
    const char *cpath = rt_path_cstr(path);
    if (!cpath) return 1;
    RtStrBuf sb = {0, 0, 0};
#if defined(BONE_LINUX)
    int64_t fd = rt_os_open(cpath, RT_O_RDONLY);
    if (fd < 0) return 1;
    for (;;) {
        rt_sb_reserve(&sb, 8192);
        int64_t n = rt_os_read_fd(fd, sb.buf + sb.len, 8192);
        if (n < 0) {
            if (n == -4) continue; /* EINTR */
            rt_os_close(fd);
            if (sb.buf) rt_sb_dispose(&sb);
            return 1;
        }
        if (n == 0) break;
        sb.len += n;
    }
    rt_os_close(fd);
#else
    rt_handle h = CreateFileA(cpath, RT_GENERIC_READ, RT_FILE_SHARE_READ,
                              0, RT_OPEN_EXISTING,
                              RT_FILE_ATTRIBUTE_NORMAL, 0);
    if (h == RT_INVALID_HANDLE) return 1;
    for (;;) {
        rt_sb_reserve(&sb, 8192);
        rt_dword done = 0;
        if (!ReadFile(h, sb.buf + sb.len, 8192, &done, 0)) {
            CloseHandle(h);
            if (sb.buf) rt_sb_dispose(&sb);
            return 1;
        }
        if (done == 0) break;
        sb.len += (int64_t)done;
    }
    CloseHandle(h);
#endif
    int64_t result = rt_sb_finish(&sb);
    if (out_string_ptr) *(int64_t *)(intptr_t)out_string_ptr = result;
    return 0;
}

/* Shared write/append implementation. */
static int64_t rt_file_write_mode(int64_t path, int64_t content,
                                  int append) {
    const char *cpath = rt_path_cstr(path);
    if (!cpath) return 1;
    BoneString *c = rt_as_str(content);
    const char *data = c ? c->data : "";
    int64_t len = c ? c->len : 0;
#if defined(BONE_LINUX)
    int64_t flags = RT_O_WRONLY | RT_O_CREAT |
                    (append ? RT_O_APPEND : RT_O_TRUNC);
    int64_t fd = rt_os_open(cpath, flags);
    if (fd < 0) return 1;
    int64_t pos = 0;
    while (pos < len) {
        int64_t n = rt_os_write_fd(fd, data + pos, len - pos);
        if (n == -4) continue; /* EINTR */
        if (n <= 0) {
            rt_os_close(fd);
            return 1;
        }
        pos += n;
    }
    return rt_os_close(fd) < 0 ? 1 : 0;
#else
    /* FILE_APPEND_DATA makes every write land at the current end of
     * file, which is how append works without SetFilePointer (not in
     * the allowed kernel32 import list). */
    rt_dword access = append ? RT_FILE_APPEND_DATA : RT_GENERIC_WRITE;
    rt_dword disposition = append ? RT_OPEN_ALWAYS : RT_CREATE_ALWAYS;
    rt_handle h = CreateFileA(cpath, access, RT_FILE_SHARE_READ, 0,
                              disposition, RT_FILE_ATTRIBUTE_NORMAL, 0);
    if (h == RT_INVALID_HANDLE) return 1;
    int64_t pos = 0;
    while (pos < len) {
        rt_dword want = (len - pos) > 0x40000000
                            ? 0x40000000u
                            : (rt_dword)(len - pos);
        rt_dword done = 0;
        if (!WriteFile(h, data + pos, want, &done, 0) || done == 0) {
            CloseHandle(h);
            return 1;
        }
        pos += (int64_t)done;
    }
    return CloseHandle(h) ? 0 : 1;
#endif
}

int64_t bone_rt_file_write(int64_t path, int64_t content) {
    return rt_file_write_mode(path, content, 0);
}
int64_t bone_rt_file_append(int64_t path, int64_t content) {
    return rt_file_write_mode(path, content, 1);
}

int64_t bone_rt_file_exists(int64_t path) {
    const char *cpath = rt_path_cstr(path);
    if (!cpath) return 0;
#if defined(BONE_LINUX)
    int64_t fd = rt_os_open(cpath, RT_O_RDONLY);
    if (fd < 0) return 0;
    rt_os_close(fd);
    return 1;
#else
    return GetFileAttributesA(cpath) != RT_INVALID_FILE_ATTRIBUTES
               ? 1 : 0;
#endif
}

int64_t bone_rt_file_delete(int64_t path) {
    const char *cpath = rt_path_cstr(path);
    if (!cpath) return 1;
#if defined(BONE_LINUX)
#if defined(__x86_64__)
    return rt_syscall1(SYS_unlink, (int64_t)(intptr_t)cpath) < 0 ? 1 : 0;
#else
    return rt_syscall3(SYS_unlinkat, RT_AT_FDCWD,
                       (int64_t)(intptr_t)cpath, 0) < 0 ? 1 : 0;
#endif
#else
    return DeleteFileA(cpath) ? 0 : 1;
#endif
}


/* ------------------------------------------------------------------ */
/* Windows dynamic API resolution                                      */
/* ------------------------------------------------------------------ */
/*
 * The Windows link only provides a small kernel32 import library
 * (file/console/memory basics; see the linker setup in the
 * compiler). std.thread and std.net need more: CreateThread,
 * semaphores, and all of ws2_32. Rather than grow the import list,
 * the runtime resolves those APIs at first use:
 *
 *   1. Walk the PEB loader list to find kernel32.dll's base.
 *   2. Parse its PE export table for LoadLibraryA/GetProcAddress,
 *      following forwarded exports (e.g. into kernelbase.dll, found
 *      in the same loader list) by hand.
 *   3. Use GetProcAddress for the remaining kernel32 functions and
 *      LoadLibraryA("ws2_32.dll") + GetProcAddress for Winsock.
 *
 * Internal locks/allocator/printing never touch this: only
 * thread.spawn/join/yield, channels (semaphore), and net calls do.
 * Failure is reported as an Err (net) or a panic with the reason
 * (thread), never a crash through a null pointer.
 */
#if defined(BONE_WINDOWS)

typedef void *(*RtLoadLibraryA)(const char *name);
typedef void *(*RtGetProcAddress)(void *module, const char *name);
typedef rt_handle (__stdcall *RtCreateThread)(void *security, size_t stack_size,
                                              void *start, void *param,
                                              rt_dword flags, rt_dword *tid);
typedef rt_dword (__stdcall *RtWaitForSingleObject)(rt_handle h, rt_dword ms);
typedef rt_handle (__stdcall *RtCreateSemaphoreA)(void *security, int32_t initial,
                                                  int32_t max, const char *name);
typedef rt_bool (__stdcall *RtReleaseSemaphore)(rt_handle h, int32_t count,
                                                int32_t *previous);
typedef rt_bool (__stdcall *RtSwitchToThread)(void);

static RtLoadLibraryA      p_LoadLibraryA;
static RtGetProcAddress    p_GetProcAddress;
static RtCreateThread      p_CreateThread;
static RtWaitForSingleObject p_WaitForSingleObject;
static RtCreateSemaphoreA  p_CreateSemaphoreA;
static RtReleaseSemaphore  p_ReleaseSemaphore;
static RtSwitchToThread    p_SwitchToThread;

static volatile int32_t g_win_state; /* 0 new, 1 resolving, 2 ready, 3 failed */
static const char      *g_win_err;

static int rt_ascii_ieq(const char *a, const char *b) {
    while (*a && *b) {
        char ca = *a, cb = *b;
        if (ca >= 'A' && ca <= 'Z') ca = (char)(ca + 32);
        if (cb >= 'A' && cb <= 'Z') cb = (char)(cb + 32);
        if (ca != cb) return 0;
        a++;
        b++;
    }
    return *a == *b;
}

/* Find a loaded module by base name (e.g. "kernel32.dll") in the PEB
 * loader list. Returns its base address or NULL. */
static void *rt_find_module(const char *want) {
    int64_t peb;
    __asm__ volatile("mov %%gs:0x60, %0" : "=r"(peb));
    if (!peb) return 0;
    /* PEB.Ldr at +0x18; LDR.InMemoryOrderModuleList at +0x20. */
    char *ldr = *(char **)(intptr_t)(peb + 0x18);
    if (!ldr) return 0;
    char *head = ldr + 0x20;
    char *link = *(char **)head;
    for (int guard = 0; link && link != head && guard < 1024; guard++) {
        /* link is InMemoryOrderLinks; the entry starts 0x10 earlier.
         * DllBase at entry+0x30, BaseDllName (UNICODE_STRING) at
         * entry+0x58: u16 length in bytes, buffer at +0x60. */
        char *entry = link - 0x10;
        void *base = *(void **)(entry + 0x30);
        uint16_t name_len = *(uint16_t *)(entry + 0x58);
        uint16_t *name_buf = *(uint16_t **)(entry + 0x60);
        if (base && name_buf && name_len > 0) {
            char name[128];
            int64_t n = name_len / 2;
            if (n > 120) n = 120;
            for (int64_t i = 0; i < n; i++)
                name[i] = name_buf[i] < 128 ? (char)name_buf[i] : '?';
            name[n] = '\0';
            if (rt_ascii_ieq(name, want)) return base;
        }
        link = *(char **)link;
    }
    return 0;
}

/* Resolve one export by name from a module base, following forwarded
 * exports ("KERNELBASE.CreateThread") through the loader list (or
 * LoadLibraryA once that itself is resolved). */
static void *rt_export(void *base, const char *name, int depth) {
    if (!base || depth > 4) return 0;
    char *b = (char *)base;
    if (b[0] != 'M' || b[1] != 'Z') return 0;
    int32_t lfanew = *(int32_t *)(b + 0x3c);
    char *nt = b + lfanew;
    if (nt[0] != 'P' || nt[1] != 'E' || nt[2] != 0 || nt[3] != 0) return 0;
    /* Optional header (PE32+) starts at nt+24; DataDirectory at +112;
     * entry 0 is the export directory { RVA, size }. */
    uint32_t export_rva = *(uint32_t *)(nt + 24 + 112);
    uint32_t export_size = *(uint32_t *)(nt + 24 + 116);
    if (!export_rva) return 0;
    char *dir = b + export_rva;
    uint32_t n_names = *(uint32_t *)(dir + 24);
    uint32_t *functions = (uint32_t *)(intptr_t)(b + *(uint32_t *)(dir + 28));
    uint32_t *names = (uint32_t *)(intptr_t)(b + *(uint32_t *)(dir + 32));
    uint16_t *ordinals = (uint16_t *)(intptr_t)(b + *(uint32_t *)(dir + 36));
    for (uint32_t i = 0; i < n_names; i++) {
        const char *candidate = b + names[i];
        int64_t j = 0;
        while (candidate[j] && name[j] && candidate[j] == name[j]) j++;
        if (candidate[j] != '\0' || name[j] != '\0') continue;
        uint32_t rva = functions[ordinals[i]];
        if (rva >= export_rva && rva < export_rva + export_size) {
            /* Forwarded export: "MODULE.Function" (or "MODULE.#n",
             * which we do not support). */
            const char *fwd = b + rva;
            char module[128];
            int64_t k = 0;
            while (fwd[k] && fwd[k] != '.' && k < 110) {
                module[k] = fwd[k];
                k++;
            }
            if (fwd[k] != '.' || fwd[k + 1] == '#' || fwd[k + 1] == '\0')
                return 0;
            const char *target = fwd + k + 1;
            /* Append .dll if the forwarder module has no extension. */
            int has_dot = 0;
            for (int64_t m = 0; m < k; m++)
                if (module[m] == '.') has_dot = 1;
            if (!has_dot) {
                module[k++] = '.';
                module[k++] = 'd';
                module[k++] = 'l';
                module[k++] = 'l';
            }
            module[k] = '\0';
            void *mod_base = rt_find_module(module);
            if (!mod_base && p_LoadLibraryA)
                mod_base = p_LoadLibraryA(module);
            if (!mod_base) return 0;
            if (p_GetProcAddress)
                return p_GetProcAddress(mod_base, target);
            return rt_export(mod_base, target, depth + 1);
        }
        return b + rva;
    }
    return 0;
}

/* Resolve the kernel32 thread/semaphore APIs. Returns 0 on success
 * or a static error message. Safe to call from any thread. */
static const char *rt_win_ensure(void) {
    int32_t state = __atomic_load_n(&g_win_state, __ATOMIC_ACQUIRE);
    if (state == 2) return 0;
    if (state == 3) return g_win_err;
    int32_t expected = 0;
    if (!__atomic_compare_exchange_n(&g_win_state, &expected, 1, 0,
                                     __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
        while ((state = __atomic_load_n(&g_win_state, __ATOMIC_ACQUIRE)) == 1)
            Sleep(1);
        return state == 2 ? 0 : g_win_err;
    }
    const char *err = 0;
    void *kernel32 = rt_find_module("kernel32.dll");
    if (!kernel32) {
        err = "kernel32.dll not found in the loader list";
    } else {
        p_LoadLibraryA = (RtLoadLibraryA)rt_export(kernel32, "LoadLibraryA", 0);
        p_GetProcAddress =
            (RtGetProcAddress)rt_export(kernel32, "GetProcAddress", 0);
        if (!p_LoadLibraryA || !p_GetProcAddress) {
            err = "LoadLibraryA/GetProcAddress could not be resolved";
        } else {
            p_CreateThread =
                (RtCreateThread)p_GetProcAddress(kernel32, "CreateThread");
            p_WaitForSingleObject = (RtWaitForSingleObject)p_GetProcAddress(
                kernel32, "WaitForSingleObject");
            p_CreateSemaphoreA = (RtCreateSemaphoreA)p_GetProcAddress(
                kernel32, "CreateSemaphoreA");
            p_ReleaseSemaphore = (RtReleaseSemaphore)p_GetProcAddress(
                kernel32, "ReleaseSemaphore");
            p_SwitchToThread =
                (RtSwitchToThread)p_GetProcAddress(kernel32, "SwitchToThread");
            if (!p_CreateThread || !p_WaitForSingleObject ||
                !p_CreateSemaphoreA || !p_ReleaseSemaphore)
                err = "kernel32 thread APIs could not be resolved";
        }
    }
    g_win_err = err;
    __atomic_store_n(&g_win_state, err ? 3 : 2, __ATOMIC_RELEASE);
    return err;
}

#endif /* BONE_WINDOWS */


/* ------------------------------------------------------------------ */
/* std.thread: spawn/join, channels, mutexes, atomics                  */
/* ------------------------------------------------------------------ */
/*
 * Semantics (also in LANGUAGE.md):
 * - spawn(f) runs the closure f (captures by value, as everywhere in
 *   Bone) on a new OS thread and returns a Thread handle. join(t)
 *   blocks until it finishes; joining twice is a no-op; a thread
 *   joining itself panics. Threads that are never joined keep
 *   running until the process exits (main returning, exit(), or a
 *   panic in any thread exits the whole process).
 * - A panic in any thread prints and exits the process with code
 *   101, exactly like a panic on the main thread.
 * - channel() is unbounded. send copies the value slot (pointers are
 *   shared: sending a Vec shares the Vec). recv blocks; recv on a
 *   closed, drained channel panics; try_recv returns None when the
 *   channel is empty or closed-and-drained; send on a closed channel
 *   panics; channel_close is idempotent and wakes all receivers.
 * - Mutex is not recursive: locking twice from one thread panics
 *   instead of deadlocking, as does unlocking a mutex the caller
 *   does not hold.
 * - Atomic is a sequentially-consistent Int cell.
 * - Handles are never freed (join/close are idempotent); the small
 *   handle allocation is kept until exit, like arena memory.
 * - At most 511 spawned threads may be alive at once.
 * - Sharing: channels/mutexes/atomics are safe. Mutating a shared
 *   Vec/Map/String from two threads is a data race (undefined);
 *   the allocator/printing/stdin/RNG are internally locked.
 */

#define RT_KIND_THREAD  0xB07E1001LL
#define RT_KIND_CHANNEL 0xB07E1002LL
#define RT_KIND_MUTEX   0xB07E1003LL
#define RT_KIND_ATOMIC  0xB07E1004LL

typedef struct RtThread {
    int64_t kind;
    int64_t closure;
    volatile int32_t cleartid; /* Linux: kernel clears + futex-wakes */
    int32_t joined;
    int     depth_idx;
    int64_t tid_key;           /* Linux tid; Windows: TEB pointer    */
    void   *stack_base;        /* Linux spawn stack mapping          */
    int64_t stack_size;
    void   *win_handle;        /* Windows thread HANDLE              */
} RtThread;

static int64_t rt_thread_trampoline(int64_t thread_ptr) {
    RtThread *t = (RtThread *)(intptr_t)thread_ptr;
#if defined(BONE_WINDOWS)
    t->tid_key = rt_current_thread_key();
    rt_thread_register_key(t->depth_idx, t->tid_key);
#endif
    int64_t closure = t->closure;
    int64_t fn_ptr = *(int64_t *)(intptr_t)closure;
    typedef int64_t (*RtClosureFn)(int64_t env);
    return ((RtClosureFn)(intptr_t)fn_ptr)(closure);
}

#if defined(BONE_LINUX)
/* clone(2) child entry. The parent stores fn/arg at the top of the
 * child stack; the child pops them and calls fn(arg), then exits
 * just itself (SYS_exit, not exit_group). Returns the tid in the
 * parent or a negative errno. See the syscall argument-order notes:
 * x86_64 clone(flags, stack, parent_tid, child_tid, tls);
 * aarch64 clone(flags, stack, parent_tid, tls, child_tid). */
int64_t bone_rt_clone_thread(int64_t flags, int64_t stack, int64_t ctid,
                             int64_t fn, int64_t arg);
#if defined(__x86_64__)
__asm__(
    ".text\n"
    ".globl bone_rt_clone_thread\n"
    ".type bone_rt_clone_thread,@function\n"
    "bone_rt_clone_thread:\n"
    "    mov %rcx, -16(%rsi)\n"   /* fn  */
    "    mov %r8, -8(%rsi)\n"     /* arg */
    "    lea -16(%rsi), %rsi\n"  /* child stack */
    "    mov %rdx, %r10\n"        /* child_tidptr */
    "    xor %edx, %edx\n"        /* parent_tidptr = NULL */
    "    xor %r8, %r8\n"          /* tls = NULL */
    "    mov $56, %eax\n"         /* SYS_clone */
    "    syscall\n"
    "    test %rax, %rax\n"
    "    jnz 1f\n"                /* parent */
    "    pop %rax\n"              /* fn */
    "    pop %rdi\n"              /* arg */
    "    call *%rax\n"
    "    mov $60, %eax\n"         /* SYS_exit (this thread only) */
    "    xor %edi, %edi\n"
    "    syscall\n"
    "    hlt\n"
    "1:\n"
    "    ret\n"
    ".size bone_rt_clone_thread, .-bone_rt_clone_thread\n"
);
#elif defined(__aarch64__)
__asm__(
    ".text\n"
    ".globl bone_rt_clone_thread\n"
    ".type bone_rt_clone_thread,%function\n"
    "bone_rt_clone_thread:\n"
    "    stp x3, x4, [x1, #-16]!\n" /* fn, arg; x1 = child stack */
    "    mov x4, x2\n"              /* child_tidptr */
    "    mov x2, #0\n"              /* parent_tidptr = NULL */
    "    mov x3, #0\n"              /* tls = NULL */
    "    mov x8, #220\n"            /* SYS_clone */
    "    svc 0\n"
    "    cbnz x0, 1f\n"             /* parent */
    "    ldp x9, x0, [sp], #16\n"  /* fn, arg */
    "    blr x9\n"
    "    mov x8, #93\n"             /* SYS_exit (this thread only) */
    "    mov x0, #0\n"
    "    svc 0\n"
    "    brk #0\n"
    "1:\n"
    "    ret\n"
    ".size bone_rt_clone_thread, .-bone_rt_clone_thread\n"
);
#endif

#define SYS_mprotect_x64 10
#define SYS_mprotect_arm 226
#endif /* BONE_LINUX */

int64_t bone_rt_thread_spawn(int64_t closure) {
    if (!closure || !*(int64_t *)(intptr_t)closure)
        bone_rt_panic_cstr("thread.spawn needs a function");
    RtThread *t = (RtThread *)(intptr_t)bone_rt_alloc(sizeof(RtThread));
    t->kind = RT_KIND_THREAD;
    t->closure = closure;
    t->depth_idx = -1;
#if defined(BONE_LINUX)
    /* 8 MiB stack + one guard page at the bottom (PROT_NONE), so a
     * native overflow faults instead of corrupting the heap; the
     * depth guard normally panics long before that. */
    int64_t stack_size = 8 * 1024 * 1024 + 4096;
    int64_t base = rt_syscall6(SYS_mmap, 0, stack_size, 0 /* PROT_NONE */,
                               0x22 /* MAP_PRIVATE|MAP_ANONYMOUS */, -1, 0);
    if (base < 0 && base >= -4095)
        bone_rt_panic_cstr("thread.spawn: cannot allocate thread stack");
    int64_t mprotect_nr =
#if defined(__x86_64__)
        SYS_mprotect_x64;
#else
        SYS_mprotect_arm;
#endif
    if (rt_syscall3(mprotect_nr, base + 4096, stack_size - 4096,
                    3 /* PROT_READ|PROT_WRITE */) != 0)
        bone_rt_panic_cstr("thread.spawn: cannot allocate thread stack");
    t->stack_base = (void *)(intptr_t)base;
    t->stack_size = stack_size;
    /* -1 until the kernel writes the tid (CLONE_CHILD_SETTID); it
     * writes 0 on exit (CLONE_CHILD_CLEARTID). Starting at 0 would
     * let a fast join() mistake 'not started yet' for 'finished'. */
    t->cleartid = -1;
    t->depth_idx = rt_thread_register(base + 4096, base + stack_size);
    if (t->depth_idx < 0) {
        rt_syscall3(SYS_munmap, base, stack_size, 0);
        bone_rt_panic_cstr("thread.spawn: too many live threads (max 511)");
    }
    int64_t flags = 0x100 /* CLONE_VM */ | 0x200 /* CLONE_FS */ |
                    0x400 /* CLONE_FILES */ | 0x800 /* CLONE_SIGHAND */ |
                    0x10000 /* CLONE_THREAD */ | 0x40000 /* CLONE_SYSVSEM */ |
                    0x01000000 /* CLONE_CHILD_SETTID */ |
                    0x00200000 /* CLONE_CHILD_CLEARTID */;
    int64_t tid = bone_rt_clone_thread(
        flags, base + stack_size,
        (int64_t)(intptr_t)&t->cleartid,
        (int64_t)(intptr_t)&rt_thread_trampoline, (int64_t)(intptr_t)t);
    if (tid < 0) {
        rt_thread_unregister(t->depth_idx);
        rt_syscall3(SYS_munmap, base, stack_size, 0);
        bone_rt_panic_cstr("thread.spawn failed (clone error)");
    }
    t->tid_key = tid;
#else
    const char *err = rt_win_ensure();
    if (err) {
        RtStrBuf sb = {0, 0, 0};
        rt_sb_put_cstr(&sb, "thread.spawn unavailable: ");
        rt_sb_put_cstr(&sb, err);
        int64_t msg = rt_sb_finish(&sb);
        bone_rt_panic(msg, bone_rt_str_from_cstr("std.thread"), 0, 0);
    }
    t->depth_idx = rt_thread_register(0, 0);
    if (t->depth_idx < 0)
        bone_rt_panic_cstr("thread.spawn: too many live threads (max 511)");
    /* 8 MiB reserved stack, like the Linux spawn stack.
     * STACK_SIZE_PARAM_IS_A_RESERVATION = 0x10000. */
    rt_handle h = p_CreateThread(0, 8 * 1024 * 1024,
                                 (void *)(intptr_t)&rt_thread_trampoline,
                                 t, 0x10000, 0);
    if (!h) {
        rt_thread_unregister(t->depth_idx);
        bone_rt_panic_cstr("thread.spawn failed (CreateThread error)");
    }
    t->win_handle = h;
#endif
    return (int64_t)(intptr_t)t;
}

int64_t bone_rt_thread_join(int64_t thread) {
    RtThread *t = (RtThread *)(intptr_t)thread;
    if (!t || t->kind != RT_KIND_THREAD)
        bone_rt_panic_cstr("thread.join needs a Thread from thread.spawn");
    if (t->joined) return 0;
    if (t->tid_key != 0 && t->tid_key == rt_current_thread_key())
        bone_rt_panic_cstr("a thread cannot join itself");
#if defined(BONE_LINUX)
    for (;;) {
        int32_t v = __atomic_load_n(&t->cleartid, __ATOMIC_ACQUIRE);
        if (v == 0) break;
        rt_futex_wait(&t->cleartid, v);
    }
    if (t->stack_base) {
        rt_syscall3(SYS_munmap, (int64_t)(intptr_t)t->stack_base,
                    t->stack_size, 0);
        t->stack_base = 0;
    }
#else
    const char *err = rt_win_ensure();
    if (err) bone_rt_panic_cstr("thread.join unavailable on this system");
    p_WaitForSingleObject(t->win_handle, 0xffffffffu /* INFINITE */);
    CloseHandle(t->win_handle);
    t->win_handle = 0;
#endif
    rt_thread_unregister(t->depth_idx);
    t->depth_idx = -1;
    t->joined = 1;
    return 0;
}

int64_t bone_rt_thread_yield(void) {
#if defined(BONE_LINUX)
    rt_syscall1(SYS_sched_yield, 0);
#else
    if (rt_win_ensure() == 0 && p_SwitchToThread)
        p_SwitchToThread();
    else
        Sleep(0);
#endif
    return 0;
}

/* ---- channels ---- */

typedef struct RtChannel {
    int64_t kind;
    RtLock  lock;
    int64_t *items;      /* ring buffer */
    int64_t head;
    int64_t len;
    int64_t cap;
    int32_t closed;
    volatile int32_t seq; /* Linux futex word: bumped on send/close */
    int64_t waiters;
    void   *win_sem;      /* Windows wakeup semaphore (lazy) */
} RtChannel;

static RtChannel *rt_as_channel(int64_t v, const char *what) {
    RtChannel *ch = (RtChannel *)(intptr_t)v;
    if (!ch || ch->kind != RT_KIND_CHANNEL) {
        RtStrBuf sb = {0, 0, 0};
        rt_sb_put_cstr(&sb, what);
        rt_sb_put_cstr(&sb, " needs a Channel from thread.channel");
        int64_t msg = rt_sb_finish(&sb);
        bone_rt_panic(msg, bone_rt_str_from_cstr("std.thread"), 0, 0);
    }
    return ch;
}

int64_t bone_rt_channel_new(void) {
    RtChannel *ch = (RtChannel *)(intptr_t)bone_rt_alloc(sizeof(RtChannel));
    ch->kind = RT_KIND_CHANNEL;
    return (int64_t)(intptr_t)ch;
}

#if defined(BONE_WINDOWS)
/* Create the wakeup semaphore on first blocking use. Caller holds
 * the channel lock. Panics (with the reason) if unavailable. */
static void rt_channel_ensure_sem(RtChannel *ch) {
    if (ch->win_sem) return;
    const char *err = rt_win_ensure();
    if (err) {
        RtStrBuf sb = {0, 0, 0};
        rt_sb_put_cstr(&sb, "channel unavailable: ");
        rt_sb_put_cstr(&sb, err);
        int64_t msg = rt_sb_finish(&sb);
        bone_rt_panic(msg, bone_rt_str_from_cstr("std.thread"), 0, 0);
    }
    ch->win_sem = p_CreateSemaphoreA(0, 0, 0x7fffffff, 0);
    if (!ch->win_sem)
        bone_rt_panic_cstr("channel unavailable: CreateSemaphore failed");
}
#endif

static void rt_channel_wake(RtChannel *ch, int64_t waiters, int all) {
    if (waiters <= 0) return;
#if defined(BONE_LINUX)
    rt_futex_wake(&ch->seq, all ? 0x7fffffff : 1);
#else
    if (ch->win_sem)
        p_ReleaseSemaphore(ch->win_sem,
                           (int32_t)(all ? waiters : 1), 0);
#endif
}

int64_t bone_rt_channel_send(int64_t channel, int64_t value) {
    RtChannel *ch = rt_as_channel(channel, "thread.send");
    rt_lock(&ch->lock);
    if (ch->closed) {
        rt_unlock(&ch->lock);
        bone_rt_panic_cstr("send on closed channel");
    }
    if (ch->len == ch->cap) {
        int64_t new_cap = ch->cap ? ch->cap * 2 : 16;
        int64_t *items =
            (int64_t *)(intptr_t)bone_rt_alloc(new_cap * 8);
        for (int64_t i = 0; i < ch->len; i++)
            items[i] = ch->items[(ch->head + i) % ch->cap];
        if (ch->items) bone_rt_free((int64_t)(intptr_t)ch->items);
        ch->items = items;
        ch->head = 0;
        ch->cap = new_cap;
    }
    ch->items[(ch->head + ch->len) % ch->cap] = value;
    ch->len++;
    __atomic_add_fetch(&ch->seq, 1, __ATOMIC_RELEASE);
    int64_t waiters = ch->waiters;
#if defined(BONE_WINDOWS)
    if (waiters > 0) rt_channel_ensure_sem(ch);
#endif
    rt_unlock(&ch->lock);
    rt_channel_wake(ch, waiters, 0);
    return 0;
}

static int rt_channel_pop_locked(RtChannel *ch, int64_t *out) {
    if (ch->len == 0) return 0;
    *out = ch->items[ch->head];
    ch->head = (ch->head + 1) % ch->cap;
    ch->len--;
    if (ch->len == 0) ch->head = 0;
    return 1;
}

int64_t bone_rt_channel_recv(int64_t channel) {
    RtChannel *ch = rt_as_channel(channel, "thread.recv");
    for (;;) {
        rt_lock(&ch->lock);
        int64_t value;
        if (rt_channel_pop_locked(ch, &value)) {
            rt_unlock(&ch->lock);
            return value;
        }
        if (ch->closed) {
            rt_unlock(&ch->lock);
            bone_rt_panic_cstr("recv on closed channel (closed and drained)");
        }
        ch->waiters++;
        int32_t seq = __atomic_load_n(&ch->seq, __ATOMIC_ACQUIRE);
        (void)seq; /* Windows waits on the semaphore instead */
#if defined(BONE_WINDOWS)
        rt_channel_ensure_sem(ch);
        void *sem = ch->win_sem;
#endif
        rt_unlock(&ch->lock);
#if defined(BONE_LINUX)
        rt_futex_wait(&ch->seq, seq);
#else
        p_WaitForSingleObject(sem, 0xffffffffu /* INFINITE */);
#endif
        rt_lock(&ch->lock);
        ch->waiters--;
        rt_unlock(&ch->lock);
    }
}

int64_t bone_rt_channel_try_recv(int64_t channel, int64_t found_ptr) {
    RtChannel *ch = rt_as_channel(channel, "thread.try_recv");
    rt_lock(&ch->lock);
    int64_t value = 0;
    int found = rt_channel_pop_locked(ch, &value);
    rt_unlock(&ch->lock);
    if (found_ptr) *(int64_t *)(intptr_t)found_ptr = found ? 1 : 0;
    return value;
}

int64_t bone_rt_channel_close(int64_t channel) {
    RtChannel *ch = rt_as_channel(channel, "thread.channel_close");
    rt_lock(&ch->lock);
    if (ch->closed) {
        rt_unlock(&ch->lock);
        return 0;
    }
    ch->closed = 1;
    __atomic_add_fetch(&ch->seq, 1, __ATOMIC_RELEASE);
    int64_t waiters = ch->waiters;
#if defined(BONE_WINDOWS)
    if (waiters > 0) rt_channel_ensure_sem(ch);
#endif
    rt_unlock(&ch->lock);
    rt_channel_wake(ch, waiters, 1);
    return 0;
}

/* ---- mutexes ---- */

typedef struct RtMutex {
    int64_t kind;
    RtLock  lock;
    volatile int64_t owner; /* thread key of the holder, 0 = free */
} RtMutex;

static RtMutex *rt_as_mutex(int64_t v, const char *what) {
    RtMutex *m = (RtMutex *)(intptr_t)v;
    if (!m || m->kind != RT_KIND_MUTEX) {
        RtStrBuf sb = {0, 0, 0};
        rt_sb_put_cstr(&sb, what);
        rt_sb_put_cstr(&sb, " needs a Mutex from thread.mutex_new");
        int64_t msg = rt_sb_finish(&sb);
        bone_rt_panic(msg, bone_rt_str_from_cstr("std.thread"), 0, 0);
    }
    return m;
}

int64_t bone_rt_mutex_new(void) {
    RtMutex *m = (RtMutex *)(intptr_t)bone_rt_alloc(sizeof(RtMutex));
    m->kind = RT_KIND_MUTEX;
    return (int64_t)(intptr_t)m;
}

int64_t bone_rt_mutex_lock(int64_t mutex) {
    RtMutex *m = rt_as_mutex(mutex, "thread.mutex_lock");
    int64_t self = rt_current_thread_key();
    if (__atomic_load_n(&m->owner, __ATOMIC_ACQUIRE) == self)
        bone_rt_panic_cstr(
            "mutex locked twice by the same thread (Mutex is not recursive)");
    rt_lock(&m->lock);
    __atomic_store_n(&m->owner, self, __ATOMIC_RELEASE);
    return 0;
}

int64_t bone_rt_mutex_unlock(int64_t mutex) {
    RtMutex *m = rt_as_mutex(mutex, "thread.mutex_unlock");
    int64_t self = rt_current_thread_key();
    if (__atomic_load_n(&m->owner, __ATOMIC_ACQUIRE) != self)
        bone_rt_panic_cstr("mutex_unlock by a thread that does not hold it");
    __atomic_store_n(&m->owner, 0, __ATOMIC_RELEASE);
    rt_unlock(&m->lock);
    return 0;
}

/* ---- atomics ---- */

typedef struct RtAtomic {
    int64_t kind;
    volatile int64_t value;
} RtAtomic;

static RtAtomic *rt_as_atomic(int64_t v, const char *what) {
    RtAtomic *a = (RtAtomic *)(intptr_t)v;
    if (!a || a->kind != RT_KIND_ATOMIC) {
        RtStrBuf sb = {0, 0, 0};
        rt_sb_put_cstr(&sb, what);
        rt_sb_put_cstr(&sb, " needs an Atomic from thread.atomic_new");
        int64_t msg = rt_sb_finish(&sb);
        bone_rt_panic(msg, bone_rt_str_from_cstr("std.thread"), 0, 0);
    }
    return a;
}

int64_t bone_rt_atomic_new(int64_t value) {
    RtAtomic *a = (RtAtomic *)(intptr_t)bone_rt_alloc(sizeof(RtAtomic));
    a->kind = RT_KIND_ATOMIC;
    a->value = value;
    return (int64_t)(intptr_t)a;
}

int64_t bone_rt_atomic_load(int64_t atomic) {
    RtAtomic *a = rt_as_atomic(atomic, "thread.atomic_load");
    return __atomic_load_n(&a->value, __ATOMIC_SEQ_CST);
}

int64_t bone_rt_atomic_store(int64_t atomic, int64_t value) {
    RtAtomic *a = rt_as_atomic(atomic, "thread.atomic_store");
    __atomic_store_n(&a->value, value, __ATOMIC_SEQ_CST);
    return 0;
}

int64_t bone_rt_atomic_add(int64_t atomic, int64_t delta) {
    RtAtomic *a = rt_as_atomic(atomic, "thread.atomic_add");
    return __atomic_add_fetch(&a->value, delta, __ATOMIC_SEQ_CST);
}

int64_t bone_rt_atomic_cas(int64_t atomic, int64_t expected, int64_t value) {
    RtAtomic *a = rt_as_atomic(atomic, "thread.atomic_cas");
    int64_t exp = expected;
    int ok = __atomic_compare_exchange_n(&a->value, &exp, value, 0,
                                         __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    return ok ? 1 : 0;
}


/* ------------------------------------------------------------------ */
/* std.net: TCP, UDP, DNS, HTTP/HTTPS                                  */
/* ------------------------------------------------------------------ */
/*
 * Semantics (also in LANGUAGE.md):
 * - IPv4 only. Hosts may be dotted-quad, "localhost", /etc/hosts
 *   names, or DNS names (Linux: a minimal built-in resolver reading
 *   /etc/resolv.conf; Windows: getaddrinfo from ws2_32).
 * - Every fallible call returns Result<_, String>: network failure
 *   is an Err with a human-readable message, never a panic. Invalid
 *   arguments (bad port, closed/invalid handle, bad host) are Err
 *   too. Close calls are idempotent no-ops on a closed handle.
 * - tcp_read returns up to `max` bytes (fewer is normal); an empty
 *   String means the peer closed (EOF). tcp_write writes all bytes
 *   or returns Err. tcp_set_timeout(ms) bounds later reads/writes;
 *   ms <= 0 clears the timeout (block forever). Connect is bounded
 *   at 10s; accept blocks until a client arrives.
 * - http_get/http_post speak HTTP/1.1 over plain TCP (http://) or
 *   TLS (https://, Linux only; Windows https is an Err, see the TLS
 *   transport below). Certificate verification is always on: the
 *   system CA store by default, or the PEM bundle named by the
 *   BONE_CA_BUNDLE / SSL_CERT_FILE environment variables when set.
 *   There is no API to disable verification. Redirects (301/302/
 *   303/307/308, including http->https and https->https) are
 *   followed up to 5 times; Content-Length and chunked bodies are
 *   decoded; non-2xx is an Err containing the status. Responses
 *   are capped at 64 MiB.
 * - Handles are never freed (close is idempotent); closing a handle
 *   another thread is actively reading/writing is a data race.
 */

#define RT_KIND_TCP_STREAM   0xB07E2001LL
#define RT_KIND_TCP_LISTENER 0xB07E2002LL
#define RT_KIND_UDP_SOCKET   0xB07E2003LL

typedef struct RtSock {
    int64_t kind;
    int64_t handle; /* Linux fd; Windows SOCKET */
    int64_t port;   /* bound local port (listener/udp), else 0 */
    volatile int32_t closed;
} RtSock;

static int64_t rt_ok_out(int64_t out_ptr, int64_t value) {
    if (out_ptr) *(int64_t *)(intptr_t)out_ptr = value;
    return 0;
}
static int64_t rt_err_out(int64_t out_ptr, int64_t err_string) {
    if (out_ptr) *(int64_t *)(intptr_t)out_ptr = err_string;
    return 1;
}
static int64_t rt_err_str(const char *ctx, const char *detail) {
    RtStrBuf sb = {0, 0, 0};
    rt_sb_put_cstr(&sb, ctx);
    rt_sb_put_cstr(&sb, ": ");
    rt_sb_put_cstr(&sb, detail);
    return rt_sb_finish(&sb);
}

/* Human-readable text for an OS socket error code (Linux errno or
 * Windows WSA error). Unknown codes keep their number. */
static int64_t rt_err_os(const char *ctx, int64_t code) {
    const char *detail = 0;
    switch (code) {
    case 111: case 10061: detail = "connection refused"; break;
    case 110: case 10060: detail = "connection timed out"; break;
    case 11:  case 10035: detail = "timed out"; break;
    case 104: case 10054: detail = "connection reset by peer"; break;
    case 103: case 10053: detail = "connection aborted"; break;
    case 32:              detail = "broken pipe (peer closed)"; break;
    case 98:  case 10048: detail = "address already in use"; break;
    case 99:  case 10049: detail = "cannot assign requested address"; break;
    case 101: case 10051: detail = "network unreachable"; break;
    case 113: case 10065: detail = "host unreachable"; break;
    case 107: case 10057: detail = "not connected"; break;
    case 9:   case 10038: detail = "invalid socket"; break;
    case 22:  case 10022: detail = "invalid argument"; break;
    case 13:  case 10013: detail = "permission denied"; break;
    case 1:               detail = "operation not permitted"; break;
    case 24:  case 10024: detail = "too many open sockets"; break;
    case 90:  case 10040: detail = "message too large"; break;
    case 11001:           detail = "host not found"; break;
    case 1000001:         detail = "Winsock (ws2_32) unavailable"; break;
    default: break;
    }
    RtStrBuf sb = {0, 0, 0};
    rt_sb_put_cstr(&sb, ctx);
    rt_sb_put_cstr(&sb, ": ");
    if (detail) {
        rt_sb_put_cstr(&sb, detail);
    } else {
        rt_sb_put_cstr(&sb, "socket error ");
        int64_t s = bone_rt_int_to_string(code);
        rt_sb_put_str(&sb, rt_as_str(s));
    }
    return rt_sb_finish(&sb);
}

static uint16_t rt_swap16(uint16_t v) {
    return (uint16_t)((v << 8) | (v >> 8));
}
static uint32_t rt_swap32(uint32_t v) {
    return ((v & 0x000000ffu) << 24) | ((v & 0x0000ff00u) << 8) |
           ((v & 0x00ff0000u) >> 8) | ((v & 0xff000000u) >> 24);
}

/* sockaddr_in, identical layout on Linux and Windows. ip is host
 * order (a<<24|b<<16|c<<8|d for a.b.c.d). */
typedef struct RtSockaddrIn {
    uint16_t family; /* AF_INET = 2 */
    uint16_t port_be;
    uint32_t addr_be;
    char     zero[8];
} RtSockaddrIn;

static void rt_sockaddr(RtSockaddrIn *sa, uint32_t ip, int64_t port) {
    memset(sa, 0, sizeof(*sa));
    sa->family = 2;
    sa->port_be = rt_swap16((uint16_t)port);
    sa->addr_be = rt_swap32(ip);
}

/* ---- Winsock dynamic table (Windows only) ---- */
#if defined(BONE_WINDOWS)
typedef uintptr_t RtSocket;
typedef int (__stdcall *RtWSAStartup)(uint16_t version, void *data);
typedef int (__stdcall *RtWSAGetLastError)(void);
typedef RtSocket (__stdcall *RtWsSocket)(int af, int type, int protocol);
typedef int (__stdcall *RtWsConnect)(RtSocket s, const RtSockaddrIn *addr,
                                     int len);
typedef int (__stdcall *RtWsBind)(RtSocket s, const RtSockaddrIn *addr,
                                  int len);
typedef int (__stdcall *RtWsListen)(RtSocket s, int backlog);
typedef RtSocket (__stdcall *RtWsAccept)(RtSocket s, void *addr, int *len);
typedef int (__stdcall *RtWsSend)(RtSocket s, const char *buf, int len,
                                  int flags);
typedef int (__stdcall *RtWsRecv)(RtSocket s, char *buf, int len, int flags);
typedef int (__stdcall *RtWsSendTo)(RtSocket s, const char *buf, int len,
                                    int flags, const RtSockaddrIn *addr,
                                    int addr_len);
typedef int (__stdcall *RtWsRecvFrom)(RtSocket s, char *buf, int len,
                                      int flags, void *addr, int *addr_len);
typedef int (__stdcall *RtWsCloseSocket)(RtSocket s);
typedef int (__stdcall *RtWsSetSockOpt)(RtSocket s, int level, int opt,
                                        const char *value, int len);
typedef int (__stdcall *RtWsGetSockOpt)(RtSocket s, int level, int opt,
                                        char *value, int *len);
typedef int (__stdcall *RtWsGetSockName)(RtSocket s, RtSockaddrIn *addr,
                                         int *len);
typedef int (__stdcall *RtWsIoctlSocket)(RtSocket s, int64_t cmd,
                                         uint32_t *arg);
typedef int (__stdcall *RtWsSelect)(int nfds, void *read_fds, void *write_fds,
                                    void *except_fds, const void *timeout);
typedef int (__stdcall *RtWsGetAddrInfo)(const char *node, const char *service,
                                         const void *hints, void **result);
typedef void (__stdcall *RtWsFreeAddrInfo)(void *info);

static RtWSAGetLastError p_WSAGetLastError;
static RtWsSocket        p_ws_socket;
static RtWsConnect       p_ws_connect;
static RtWsBind          p_ws_bind;
static RtWsListen        p_ws_listen;
static RtWsAccept        p_ws_accept;
static RtWsSend          p_ws_send;
static RtWsRecv          p_ws_recv;
static RtWsSendTo        p_ws_sendto;
static RtWsRecvFrom      p_ws_recvfrom;
static RtWsCloseSocket   p_ws_closesocket;
static RtWsSetSockOpt    p_ws_setsockopt;
static RtWsGetSockOpt    p_ws_getsockopt;
static RtWsGetSockName   p_ws_getsockname;
static RtWsIoctlSocket   p_ws_ioctlsocket;
static RtWsSelect        p_ws_select;
static RtWsGetAddrInfo   p_ws_getaddrinfo;
static RtWsFreeAddrInfo  p_ws_freeaddrinfo;

static volatile int32_t g_ws2_state; /* 0 new, 1 loading, 2 ready, 3 failed */

/* Load ws2_32.dll and WSAStartup. Returns 0 ok, or an error code
 * for rt_err_os. Safe to call from any thread, on every net call. */
static int64_t rt_ws2_ensure(void) {
    int32_t state = __atomic_load_n(&g_ws2_state, __ATOMIC_ACQUIRE);
    if (state == 2) return 0;
    if (state == 3) return 1000001;
    int32_t expected = 0;
    if (!__atomic_compare_exchange_n(&g_ws2_state, &expected, 1, 0,
                                     __ATOMIC_ACQUIRE, __ATOMIC_RELAXED)) {
        while ((state = __atomic_load_n(&g_ws2_state, __ATOMIC_ACQUIRE)) == 1)
            Sleep(1);
        return state == 2 ? 0 : 1000001;
    }
    int64_t err = 1000001;
    if (rt_win_ensure() == 0) {
        void *ws2 = p_LoadLibraryA("ws2_32.dll");
        if (ws2) {
            RtWSAStartup startup =
                (RtWSAStartup)p_GetProcAddress(ws2, "WSAStartup");
            p_WSAGetLastError =
                (RtWSAGetLastError)p_GetProcAddress(ws2, "WSAGetLastError");
            p_ws_socket = (RtWsSocket)p_GetProcAddress(ws2, "socket");
            p_ws_connect = (RtWsConnect)p_GetProcAddress(ws2, "connect");
            p_ws_bind = (RtWsBind)p_GetProcAddress(ws2, "bind");
            p_ws_listen = (RtWsListen)p_GetProcAddress(ws2, "listen");
            p_ws_accept = (RtWsAccept)p_GetProcAddress(ws2, "accept");
            p_ws_send = (RtWsSend)p_GetProcAddress(ws2, "send");
            p_ws_recv = (RtWsRecv)p_GetProcAddress(ws2, "recv");
            p_ws_sendto = (RtWsSendTo)p_GetProcAddress(ws2, "sendto");
            p_ws_recvfrom = (RtWsRecvFrom)p_GetProcAddress(ws2, "recvfrom");
            p_ws_closesocket =
                (RtWsCloseSocket)p_GetProcAddress(ws2, "closesocket");
            p_ws_setsockopt =
                (RtWsSetSockOpt)p_GetProcAddress(ws2, "setsockopt");
            p_ws_getsockopt =
                (RtWsGetSockOpt)p_GetProcAddress(ws2, "getsockopt");
            p_ws_getsockname =
                (RtWsGetSockName)p_GetProcAddress(ws2, "getsockname");
            p_ws_ioctlsocket =
                (RtWsIoctlSocket)p_GetProcAddress(ws2, "ioctlsocket");
            p_ws_select = (RtWsSelect)p_GetProcAddress(ws2, "select");
            p_ws_getaddrinfo =
                (RtWsGetAddrInfo)p_GetProcAddress(ws2, "getaddrinfo");
            p_ws_freeaddrinfo =
                (RtWsFreeAddrInfo)p_GetProcAddress(ws2, "freeaddrinfo");
            if (startup && p_WSAGetLastError && p_ws_socket && p_ws_connect &&
                p_ws_bind && p_ws_listen && p_ws_accept && p_ws_send &&
                p_ws_recv && p_ws_sendto && p_ws_recvfrom &&
                p_ws_closesocket && p_ws_setsockopt && p_ws_getsockopt &&
                p_ws_getsockname && p_ws_ioctlsocket && p_ws_select &&
                p_ws_getaddrinfo && p_ws_freeaddrinfo) {
                char wsadata[512];
                memset(wsadata, 0, sizeof(wsadata));
                if (startup(0x0202, wsadata) == 0) err = 0;
            }
        }
    }
    __atomic_store_n(&g_ws2_state, err ? 3 : 2, __ATOMIC_RELEASE);
    return err;
}
#endif /* BONE_WINDOWS */

/* ---- OS socket layer: return 0 ok or a positive error code ---- */

#define RT_SOCK_TCP 1
#define RT_SOCK_UDP 2

static int64_t rt_os_socket(int kind, int64_t *out_handle) {
#if defined(BONE_LINUX)
    int64_t type = (kind == RT_SOCK_TCP ? 1 /* SOCK_STREAM */
                                        : 2 /* SOCK_DGRAM */) |
                   0x80000 /* SOCK_CLOEXEC */;
    int64_t fd = rt_syscall3(SYS_socket, 2 /* AF_INET */, type, 0);
    if (fd < 0) return -fd;
    *out_handle = fd;
    return 0;
#else
    int64_t err = rt_ws2_ensure();
    if (err) return err;
    RtSocket s = p_ws_socket(2, kind == RT_SOCK_TCP ? 1 : 2, 0);
    if (s == ~(RtSocket)0) return p_WSAGetLastError();
    *out_handle = (int64_t)s;
    return 0;
#endif
}

static void rt_os_close_socket(int64_t handle) {
#if defined(BONE_LINUX)
    rt_syscall1(SYS_close, handle);
#else
    if (rt_ws2_ensure() == 0) p_ws_closesocket((RtSocket)handle);
#endif
}

static int64_t rt_os_setsockopt_int(int64_t handle, int level, int opt,
                                    int value) {
#if defined(BONE_LINUX)
    int64_t r = rt_syscall6(SYS_setsockopt, handle, level, opt,
                            (int64_t)(intptr_t)&value, 4, 0);
    return r < 0 ? -r : 0;
#else
    if (p_ws_setsockopt((RtSocket)handle, level, opt,
                        (const char *)&value, 4) != 0)
        return p_WSAGetLastError();
    return 0;
#endif
}

/* Read/write timeout; ms <= 0 clears it. */
static int64_t rt_os_set_timeout(int64_t handle, int64_t ms) {
    if (ms > 2147483647LL) ms = 2147483647LL;
#if defined(BONE_LINUX)
    int64_t tv[2];
    tv[0] = ms > 0 ? ms / 1000 : 0;
    tv[1] = ms > 0 ? (ms % 1000) * 1000 : 0;
    int64_t r = rt_syscall6(SYS_setsockopt, handle, 1 /* SOL_SOCKET */,
                            20 /* SO_RCVTIMEO */, (int64_t)(intptr_t)tv,
                            16, 0);
    if (r < 0) return -r;
    r = rt_syscall6(SYS_setsockopt, handle, 1, 21 /* SO_SNDTIMEO */,
                    (int64_t)(intptr_t)tv, 16, 0);
    return r < 0 ? -r : 0;
#else
    rt_dword v = ms > 0 ? (rt_dword)ms : 0;
    if (p_ws_setsockopt((RtSocket)handle, 0xffff /* SOL_SOCKET */,
                        0x1006 /* SO_RCVTIMEO */, (const char *)&v, 4) != 0)
        return p_WSAGetLastError();
    if (p_ws_setsockopt((RtSocket)handle, 0xffff, 0x1005 /* SO_SNDTIMEO */,
                        (const char *)&v, 4) != 0)
        return p_WSAGetLastError();
    return 0;
#endif
}

static void rt_os_set_nodelay(int64_t handle) {
    /* Best effort: small request/response latency over throughput. */
    (void)rt_os_setsockopt_int(handle, 6 /* IPPROTO_TCP */, 1 /* TCP_NODELAY */,
                               1);
}

static int64_t rt_os_bound_port(int64_t handle) {
    RtSockaddrIn sa;
    memset(&sa, 0, sizeof(sa));
#if defined(BONE_LINUX)
    int64_t len = sizeof(sa);
    int64_t r = rt_syscall3(SYS_getsockname, handle,
                            (int64_t)(intptr_t)&sa,
                            (int64_t)(intptr_t)&len);
    if (r < 0) return 0;
#else
    int len = sizeof(sa);
    if (p_ws_getsockname((RtSocket)handle, &sa, &len) != 0) return 0;
#endif
    return rt_swap16(sa.port_be);
}

/* Connect with a bounded wait (10s), so an unreachable host is an
 * Err in reasonable time instead of hanging for minutes. */
static int64_t rt_os_connect(int64_t handle, uint32_t ip, int64_t port) {
    RtSockaddrIn sa;
    rt_sockaddr(&sa, ip, port);
#if defined(BONE_LINUX)
    int64_t flags = rt_syscall3(SYS_fcntl, handle, 3 /* F_GETFL */, 0);
    if (flags < 0) flags = 0;
    rt_syscall3(SYS_fcntl, handle, 4 /* F_SETFL */, flags | 2048 /* O_NONBLOCK */);
    int64_t r = rt_syscall3(SYS_connect, handle, (int64_t)(intptr_t)&sa,
                            sizeof(sa));
    int64_t err = 0;
    if (r < 0 && r != -115 /* EINPROGRESS */) {
        err = -r;
    } else if (r < 0) {
        /* ppoll for writability, 10s. */
        struct { int32_t fd; int16_t events; int16_t revents; } pfd;
        pfd.fd = (int32_t)handle;
        pfd.events = 4; /* POLLOUT */
        pfd.revents = 0;
        int64_t pr;
#if defined(__x86_64__)
        pr = rt_syscall3(SYS_poll, (int64_t)(intptr_t)&pfd, 1, 10000);
#else
        int64_t timeout[2] = {10, 0};
        pr = rt_syscall6(SYS_ppoll, (int64_t)(intptr_t)&pfd, 1,
                         (int64_t)(intptr_t)timeout, 0, 0, 0);
#endif
        if (pr == 0) {
            err = 110; /* ETIMEDOUT */
        } else if (pr < 0) {
            err = -pr;
        } else {
            int so_error = 0;
            int64_t len = 4;
            rt_syscall6(SYS_getsockopt, handle, 1, 4 /* SO_ERROR */,
                        (int64_t)(intptr_t)&so_error,
                        (int64_t)(intptr_t)&len, 0);
            err = so_error;
        }
    }
    rt_syscall3(SYS_fcntl, handle, 4 /* F_SETFL */, flags);
    return err;
#else
    uint32_t nonblock = 1;
    p_ws_ioctlsocket((RtSocket)handle, (int64_t)0x8004667eLL /* FIONBIO */,
                     &nonblock);
    int64_t err = 0;
    if (p_ws_connect((RtSocket)handle, &sa, sizeof(sa)) != 0) {
        int code = p_WSAGetLastError();
        if (code != 10035 /* WSAEWOULDBLOCK */) {
            err = code;
        } else {
            /* fd_set { u_int count; SOCKET fd_array[64]; } */
            char write_set[4 + 64 * 8];
            char except_set[4 + 64 * 8];
            memset(write_set, 0, sizeof(write_set));
            memset(except_set, 0, sizeof(except_set));
            *(uint32_t *)write_set = 1;
            *(RtSocket *)(write_set + 8) = (RtSocket)handle;
            *(uint32_t *)except_set = 1;
            *(RtSocket *)(except_set + 8) = (RtSocket)handle;
            int64_t timeout[2] = {10, 0}; /* timeval sec/usec */
            int sr = p_ws_select(0, 0, write_set, except_set, timeout);
            if (sr == 0) {
                err = 10060; /* WSAETIMEDOUT */
            } else if (sr < 0) {
                err = p_WSAGetLastError();
            } else {
                int so_error = 0;
                int len = 4;
                p_ws_getsockopt((RtSocket)handle, 0xffff, 0x1007 /* SO_ERROR */,
                                (char *)&so_error, &len);
                err = so_error;
            }
        }
    }
    nonblock = 0;
    p_ws_ioctlsocket((RtSocket)handle, (int64_t)0x8004667eLL, &nonblock);
    return err;
#endif
}

static int64_t rt_os_bind(int64_t handle, int64_t port, int reuse) {
    if (reuse) {
#if defined(BONE_LINUX)
        (void)rt_os_setsockopt_int(handle, 1, 2 /* SO_REUSEADDR */, 1);
#else
        (void)rt_os_setsockopt_int(handle, 0xffff, 0x0004 /* SO_REUSEADDR */, 1);
#endif
    }
    RtSockaddrIn sa;
    rt_sockaddr(&sa, 0 /* INADDR_ANY */, port);
#if defined(BONE_LINUX)
    int64_t r = rt_syscall3(SYS_bind, handle, (int64_t)(intptr_t)&sa,
                            sizeof(sa));
    return r < 0 ? -r : 0;
#else
    if (p_ws_bind((RtSocket)handle, &sa, sizeof(sa)) != 0)
        return p_WSAGetLastError();
    return 0;
#endif
}

static int64_t rt_os_listen(int64_t handle) {
#if defined(BONE_LINUX)
    int64_t r = rt_syscall3(SYS_listen, handle, 128, 0);
    return r < 0 ? -r : 0;
#else
    if (p_ws_listen((RtSocket)handle, 128) != 0)
        return p_WSAGetLastError();
    return 0;
#endif
}

static int64_t rt_os_accept(int64_t handle, int64_t *out_handle) {
#if defined(BONE_LINUX)
    for (;;) {
        int64_t fd = rt_syscall3(SYS_accept, handle, 0, 0);
        if (fd >= 0) {
            *out_handle = fd;
            return 0;
        }
        if (fd != -4 /* EINTR */) return -fd;
    }
#else
    RtSocket s = p_ws_accept((RtSocket)handle, 0, 0);
    if (s == ~(RtSocket)0) return p_WSAGetLastError();
    *out_handle = (int64_t)s;
    return 0;
#endif
}

/* One recv: returns bytes read (>= 0, 0 = EOF) or a negative error
 * code. Callers loop on EINTR-equivalents via rt_os_recv_retry. */
static int64_t rt_os_recv(int64_t handle, char *buf, int64_t len) {
#if defined(BONE_LINUX)
    return rt_syscall6(SYS_recvfrom, handle, (int64_t)(intptr_t)buf, len,
                       0, 0, 0);
#else
    int want = len > 0x40000000 ? 0x40000000 : (int)len;
    int n = p_ws_recv((RtSocket)handle, buf, want, 0);
    if (n < 0) return -(int64_t)p_WSAGetLastError();
    return n;
#endif
}

static int64_t rt_os_send(int64_t handle, const char *buf, int64_t len) {
#if defined(BONE_LINUX)
    /* MSG_NOSIGNAL: writing to a closed peer is an Err, not SIGPIPE
     * killing the process. */
    return rt_syscall6(SYS_sendto, handle, (int64_t)(intptr_t)buf, len,
                       0x4000 /* MSG_NOSIGNAL */, 0, 0);
#else
    int want = len > 0x40000000 ? 0x40000000 : (int)len;
    int n = p_ws_send((RtSocket)handle, buf, want, 0);
    if (n < 0) return -(int64_t)p_WSAGetLastError();
    return n;
#endif
}

static int64_t rt_os_sendto(int64_t handle, const char *buf, int64_t len,
                            uint32_t ip, int64_t port) {
    RtSockaddrIn sa;
    rt_sockaddr(&sa, ip, port);
#if defined(BONE_LINUX)
    /* No MSG_NOSIGNAL here: it is only valid on stream sockets. */
    int64_t r = rt_syscall6(SYS_sendto, handle, (int64_t)(intptr_t)buf,
                            len, 0, (int64_t)(intptr_t)&sa, sizeof(sa));
    if (r == -1 /* EPERM */) {
        /* Some sandboxed environments block unconnected UDP sendto
         * but allow connected UDP. Fall back to connect+send to the
         * same destination. Note this leaves the socket connected
         * to that peer (later recvs only accept its datagrams) in
         * such environments; on a normal system sendto succeeds
         * above and the socket stays unconnected. */
        int64_t c = rt_syscall3(SYS_connect, handle,
                                (int64_t)(intptr_t)&sa, sizeof(sa));
        if (c == 0)
            return rt_syscall6(SYS_sendto, handle,
                               (int64_t)(intptr_t)buf, len, 0, 0, 0);
    }
    return r;
#else
    int want = len > 0x40000000 ? 0x40000000 : (int)len;
    int n = p_ws_sendto((RtSocket)handle, buf, want, 0, &sa, sizeof(sa));
    if (n < 0) {
        int code = p_WSAGetLastError();
        if (code == 10013 /* WSAEACCES */) {
            /* Same sandboxed-UDP fallback as Linux (seen under
             * Wine): connect, then send to the same destination. */
            if (p_ws_connect((RtSocket)handle, &sa, sizeof(sa)) == 0) {
                n = p_ws_send((RtSocket)handle, buf, want, 0);
                if (n >= 0) return n;
                return -(int64_t)p_WSAGetLastError();
            }
        }
        return -(int64_t)code;
    }
    return n;
#endif
}

static int64_t rt_os_recvfrom(int64_t handle, char *buf, int64_t len) {
#if defined(BONE_LINUX)
    return rt_syscall6(SYS_recvfrom, handle, (int64_t)(intptr_t)buf, len,
                       0, 0, 0);
#else
    int want = len > 0x40000000 ? 0x40000000 : (int)len;
    int n = p_ws_recvfrom((RtSocket)handle, buf, want, 0, 0, 0);
    if (n < 0) return -(int64_t)p_WSAGetLastError();
    return n;
#endif
}

/* ---- host resolution ---- */

static int rt_parse_ipv4(const char *s, int64_t len, uint32_t *out) {
    uint32_t parts[4];
    int64_t i = 0;
    for (int p = 0; p < 4; p++) {
        if (i >= len || s[i] < '0' || s[i] > '9') return 0;
        int64_t value = 0;
        int digits = 0;
        while (i < len && s[i] >= '0' && s[i] <= '9') {
            value = value * 10 + (s[i] - '0');
            if (value > 255) return 0;
            i++;
            digits++;
        }
        if (digits > 3) return 0;
        /* Reject leading zeros ("010.0.0.1" is octal to some tools). */
        if (digits > 1 && s[i - digits] == '0') return 0;
        parts[p] = (uint32_t)value;
        if (p < 3) {
            if (i >= len || s[i] != '.') return 0;
            i++;
        }
    }
    if (i != len) return 0;
    *out = (parts[0] << 24) | (parts[1] << 16) | (parts[2] << 8) | parts[3];
    return 1;
}

static void rt_format_ipv4(uint32_t ip, char out[16]) {
    int pos = 0;
    for (int p = 3; p >= 0; p--) {
        int value = (int)((ip >> (p * 8)) & 0xff);
        char tmp[4];
        int n = 0;
        if (value == 0) tmp[n++] = '0';
        char rev[4];
        int r = 0;
        while (value) {
            rev[r++] = (char)('0' + value % 10);
            value /= 10;
        }
        while (r) tmp[n++] = rev[--r];
        for (int k = 0; k < n; k++) out[pos++] = tmp[k];
        if (p) out[pos++] = '.';
    }
    out[pos] = '\0';
}

/* Validate a host string from Bone code. Returns its length, or -1
 * with *err set. `host` must be NUL-terminated Bone string data. */
static int64_t rt_check_host(BoneString *host, const char *ctx,
                             int64_t *err) {
    if (!host || host->len == 0) {
        *err = rt_err_str(ctx, "host is empty");
        return -1;
    }
    if ((int64_t)strlen(host->data) != host->len) {
        *err = rt_err_str(ctx, "host contains a NUL byte");
        return -1;
    }
    int64_t len = host->len;
    if (len > 1 && host->data[len - 1] == '.') len--; /* trailing dot */
    if (len > 253) {
        *err = rt_err_str(ctx, "host name is too long");
        return -1;
    }
    for (int64_t i = 0; i < len; i++) {
        char c = host->data[i];
        int ok = (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') ||
                 (c >= '0' && c <= '9') || c == '-' || c == '.' || c == '_';
        if (!ok) {
            if (c == ':')
                *err = rt_err_str(ctx, "IPv6 is not supported yet");
            else
                *err = rt_err_str(ctx, "invalid character in host name");
            return -1;
        }
    }
    return len;
}

#if defined(BONE_LINUX)
/* Read a whole small config file (/etc/hosts, /etc/resolv.conf).
 * Returns a Bone String slot or 0. */
static int64_t rt_read_config(const char *path) {
    int64_t out = 0;
    int64_t path_str = bone_rt_str_from_cstr(path);
    if (bone_rt_file_read(path_str, (int64_t)(intptr_t)&out) != 0)
        return 0;
    return out;
}

static int rt_hosts_lookup(const char *host, int64_t host_len,
                           uint32_t *out_ip) {
    int64_t content = rt_read_config("/etc/hosts");
    if (!content) return 0;
    BoneString *text = rt_as_str(content);
    int64_t i = 0;
    while (i < text->len) {
        int64_t line_start = i;
        while (i < text->len && text->data[i] != '\n') i++;
        int64_t line_end = i;
        i++; /* skip newline */
        /* Tokenise the line: first token IP, rest names; # comments. */
        int64_t p = line_start;
        uint32_t ip = 0;
        int have_ip = 0;
        while (p < line_end) {
            while (p < line_end &&
                   (text->data[p] == ' ' || text->data[p] == '\t' ||
                    text->data[p] == '\r'))
                p++;
            if (p >= line_end || text->data[p] == '#') break;
            int64_t tok_start = p;
            while (p < line_end && text->data[p] != ' ' &&
                   text->data[p] != '\t' && text->data[p] != '\r' &&
                   text->data[p] != '#')
                p++;
            int64_t tok_len = p - tok_start;
            if (!have_ip) {
                if (!rt_parse_ipv4(text->data + tok_start, tok_len, &ip))
                    break; /* not an IPv4 line */
                have_ip = 1;
            } else if (tok_len == host_len) {
                int same = 1;
                for (int64_t k = 0; k < tok_len; k++) {
                    char a = text->data[tok_start + k];
                    char b = host[k];
                    if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
                    if (b >= 'A' && b <= 'Z') b = (char)(b + 32);
                    if (a != b) same = 0;
                }
                if (same) {
                    *out_ip = ip;
                    return 1;
                }
            }
        }
    }
    return 0;
}

/* Nameservers from /etc/resolv.conf (up to 3). Returns the count;
 * falls back to 1.1.1.1 when the file has none. Search domains are
 * not applied (documented). */
static int rt_nameservers(uint32_t servers[3]) {
    int count = 0;
    int64_t content = rt_read_config("/etc/resolv.conf");
    if (content) {
        BoneString *text = rt_as_str(content);
        int64_t i = 0;
        while (i < text->len && count < 3) {
            int64_t line_start = i;
            while (i < text->len && text->data[i] != '\n') i++;
            int64_t line_end = i;
            i++;
            int64_t p = line_start;
            while (p < line_end &&
                   (text->data[p] == ' ' || text->data[p] == '\t'))
                p++;
            const char *kw = "nameserver";
            int match = 1;
            for (int k = 0; k < 10; k++)
                if (p + k >= line_end || text->data[p + k] != kw[k])
                    match = 0;
            if (!match) continue;
            p += 10;
            while (p < line_end &&
                   (text->data[p] == ' ' || text->data[p] == '\t'))
                p++;
            int64_t tok_start = p;
            while (p < line_end && text->data[p] != ' ' &&
                   text->data[p] != '\t' && text->data[p] != '\r' &&
                   text->data[p] != '#' && text->data[p] != ';')
                p++;
            uint32_t ip;
            if (rt_parse_ipv4(text->data + tok_start, p - tok_start, &ip))
                servers[count++] = ip;
        }
    }
    if (count == 0) servers[count++] = (1u << 24) | (1u << 16) | (1u << 8) | 1u;
    return count;
}

/* Decode a possibly-compressed DNS name at `pos`. Writes the dotted
 * name (no trailing dot) into out[256] and returns the offset just
 * past the name in the original stream, or -1 on malformed input. */
static int64_t rt_dns_name(const unsigned char *msg, int64_t msg_len,
                           int64_t pos, char out[256]) {
    int64_t out_len = 0;
    int64_t next = -1;
    int jumps = 0;
    for (;;) {
        if (pos < 0 || pos >= msg_len) return -1;
        unsigned char label_len = msg[pos];
        if (label_len == 0) {
            if (next < 0) next = pos + 1;
            break;
        }
        if ((label_len & 0xc0) == 0xc0) {
            if (pos + 1 >= msg_len) return -1;
            int64_t target = ((label_len & 0x3f) << 8) | msg[pos + 1];
            if (next < 0) next = pos + 2;
            if (++jumps > 16) return -1;
            pos = target;
            continue;
        }
        if (label_len & 0xc0) return -1;
        if (pos + 1 + label_len > msg_len) return -1;
        if (out_len > 0) {
            if (out_len + 1 >= 255) return -1;
            out[out_len++] = '.';
        }
        if (out_len + label_len >= 255) return -1;
        memcpy(out + out_len, msg + pos + 1, label_len);
        out_len += label_len;
        pos += 1 + label_len;
    }
    out[out_len] = '\0';
    return next;
}

/* One DNS A query to one server. Returns 1 with *out_ip, 2 with a
 * CNAME target in cname_out, 0 for no usable answer, -1 on error. */
static int rt_dns_query(uint32_t server, const char *host, int64_t host_len,
                        uint32_t *out_ip, char cname_out[256]) {
    unsigned char query[512];
    uint16_t txid = (uint16_t)(bone_rt_random_next() & 0xffff);
    memset(query, 0, 12);
    query[0] = (unsigned char)(txid >> 8);
    query[1] = (unsigned char)txid;
    query[2] = 0x01; /* RD */
    query[5] = 1;    /* QDCOUNT */
    int64_t pos = 12;
    int64_t label_start = 0;
    for (int64_t i = 0; i <= host_len; i++) {
        if (i == host_len || host[i] == '.') {
            int64_t label_len = i - label_start;
            if (label_len == 0 || label_len > 63) return -1;
            if (pos + 1 + label_len + 5 > (int64_t)sizeof(query)) return -1;
            query[pos++] = (unsigned char)label_len;
            memcpy(query + pos, host + label_start, (size_t)label_len);
            pos += label_len;
            label_start = i + 1;
        }
    }
    query[pos++] = 0;
    query[pos++] = 0; query[pos++] = 1; /* QTYPE A */
    query[pos++] = 0; query[pos++] = 1; /* QCLASS IN */

    int64_t handle;
    if (rt_os_socket(RT_SOCK_UDP, &handle) != 0) return -1;
    rt_os_set_timeout(handle, 2000);
    /* Connected UDP: replies are peer-filtered by the kernel, and
     * this also works in sandboxes that block unconnected sendto. */
    RtSockaddrIn server_addr;
    rt_sockaddr(&server_addr, server, 53);
    if (rt_syscall3(SYS_connect, handle,
                    (int64_t)(intptr_t)&server_addr,
                    sizeof(server_addr)) != 0) {
        rt_os_close_socket(handle);
        return -1;
    }
    int64_t sent = rt_os_send(handle, (const char *)query, pos);
    if (sent < 0) {
        rt_os_close_socket(handle);
        return -1;
    }
    unsigned char response[2048];
    int64_t n = rt_os_recvfrom(handle, (char *)response, sizeof(response));
    rt_os_close_socket(handle);
    if (n < 12) return -1;
    uint16_t resp_id = (uint16_t)((response[0] << 8) | response[1]);
    if (resp_id != txid) return -1;
    if (!(response[2] & 0x80)) return -1;      /* QR */
    if (response[3] & 0x0f) return 0;          /* RCODE != 0 */
    int64_t qd = (response[4] << 8) | response[5];
    int64_t an = (response[6] << 8) | response[7];
    int64_t p = 12;
    char name[256];
    for (int64_t q = 0; q < qd; q++) {
        p = rt_dns_name(response, n, p, name);
        if (p < 0 || p + 4 > n) return -1;
        p += 4;
    }
    int found_cname = 0;
    for (int64_t a = 0; a < an; a++) {
        p = rt_dns_name(response, n, p, name);
        if (p < 0 || p + 10 > n) return -1;
        int64_t type = (response[p] << 8) | response[p + 1];
        int64_t rdlen = (response[p + 8] << 8) | response[p + 9];
        p += 10;
        if (p + rdlen > n) return -1;
        if (type == 1 /* A */ && rdlen == 4) {
            *out_ip = ((uint32_t)response[p] << 24) |
                      ((uint32_t)response[p + 1] << 16) |
                      ((uint32_t)response[p + 2] << 8) |
                      (uint32_t)response[p + 3];
            return 1;
        }
        if (type == 5 /* CNAME */ && !found_cname) {
            if (rt_dns_name(response, n, p, cname_out) >= 0)
                found_cname = 1;
        }
        p += rdlen;
    }
    return found_cname ? 2 : 0;
}

static int rt_dns_lookup(const char *host, int64_t host_len,
                         uint32_t *out_ip) {
    uint32_t servers[3];
    int n_servers = rt_nameservers(servers);
    char current[256];
    int64_t current_len = host_len;
    if (current_len > 253) return 0;
    memcpy(current, host, (size_t)current_len);
    current[current_len] = '\0';
    for (int chase = 0; chase < 4; chase++) {
        int got_cname = 0;
        char cname[256];
        for (int s = 0; s < n_servers; s++) {
            int r = rt_dns_query(servers[s], current, current_len,
                                 out_ip, cname);
            if (r == 1) return 1;
            if (r == 2) {
                got_cname = 1;
                break;
            }
        }
        if (!got_cname) return 0;
        current_len = (int64_t)strlen(cname);
        if (current_len == 0 || current_len > 253) return 0;
        memcpy(current, cname, (size_t)current_len + 1);
    }
    return 0;
}
#endif /* BONE_LINUX */

/* Resolve a validated host to an IPv4 address. Returns 0 ok, or an
 * error String slot in *err. */
static int rt_resolve_ipv4(BoneString *host, const char *ctx,
                           uint32_t *out_ip, int64_t *err) {
    int64_t len = rt_check_host(host, ctx, err);
    if (len < 0) return -1;
    const char *name = host->data;
    if (rt_parse_ipv4(name, len, out_ip)) return 0;
    /* All-numeric dotted forms that are not valid quads are errors,
     * not DNS names ("127.1", "999.1.1.1"). */
    int numeric = 1;
    for (int64_t i = 0; i < len; i++)
        if (!((name[i] >= '0' && name[i] <= '9') || name[i] == '.'))
            numeric = 0;
    if (numeric) {
        *err = rt_err_str(ctx, "invalid IPv4 address");
        return -1;
    }
    if (len == 9) {
        const char *lh = "localhost";
        int same = 1;
        for (int i = 0; i < 9; i++) {
            char c = name[i];
            if (c >= 'A' && c <= 'Z') c = (char)(c + 32);
            if (c != lh[i]) same = 0;
        }
        if (same) {
            *out_ip = (127u << 24) | 1u;
            return 0;
        }
    }
#if defined(BONE_LINUX)
    if (rt_hosts_lookup(name, len, out_ip)) return 0;
    if (rt_dns_lookup(name, len, out_ip)) return 0;
#else
    int64_t ws_err = rt_ws2_ensure();
    if (ws_err) {
        *err = rt_err_os(ctx, ws_err);
        return -1;
    }
    /* getaddrinfo with a NUL-terminated copy of the (possibly
     * trailing-dot-trimmed) name. Windows addrinfo layout:
     * flags, family, socktype, protocol, addrlen, canonname, addr,
     * next. */
    char name_buf[256];
    memcpy(name_buf, name, (size_t)len);
    name_buf[len] = '\0';
    struct {
        int32_t flags;
        int32_t family;
        int32_t socktype;
        int32_t protocol;
        size_t addrlen;
        char *canonname;
        RtSockaddrIn *addr;
        void *next;
    } hints;
    memset(&hints, 0, sizeof(hints));
    hints.family = 2;     /* AF_INET */
    hints.socktype = 1;   /* SOCK_STREAM */
    void *result = 0;
    if (p_ws_getaddrinfo(name_buf, 0, &hints, &result) == 0 && result) {
        /* Same layout as hints; ai_addr at the addr field offset. */
        RtSockaddrIn *addr = *(RtSockaddrIn **)((char *)result +
                                                offsetof(typeof(hints), addr));
        int ok = 0;
        if (addr && addr->family == 2) {
            *out_ip = rt_swap32(addr->addr_be);
            ok = 1;
        }
        p_ws_freeaddrinfo(result);
        if (ok) return 0;
    }
#endif
    RtStrBuf sb = {0, 0, 0};
    rt_sb_put_cstr(&sb, ctx);
    rt_sb_put_cstr(&sb, ": cannot resolve host '");
    rt_sb_putn(&sb, name, len);
    rt_sb_put_cstr(&sb, "'");
    *err = rt_sb_finish(&sb);
    return -1;
}


/* ---- public std.net API ---- */

static RtSock *rt_sock_new(int64_t kind, int64_t handle, int64_t port) {
    RtSock *s = (RtSock *)(intptr_t)bone_rt_alloc(sizeof(RtSock));
    s->kind = kind;
    s->handle = handle;
    s->port = port;
    return s;
}

/* Validate a handle argument. On failure returns NULL with *err set
 * (an Err String); close calls pass ctx=NULL to stay silent. */
static RtSock *rt_sock_check(int64_t v, int64_t kind, const char *ctx,
                             const char *type_name, int64_t *err) {
    RtSock *s = (RtSock *)(intptr_t)v;
    if (!s || s->kind != kind) {
        if (ctx) {
            RtStrBuf sb = {0, 0, 0};
            rt_sb_put_cstr(&sb, ctx);
            rt_sb_put_cstr(&sb, ": invalid ");
            rt_sb_put_cstr(&sb, type_name);
            *err = rt_sb_finish(&sb);
        }
        return 0;
    }
    if (__atomic_load_n(&s->closed, __ATOMIC_ACQUIRE)) {
        if (ctx) {
            RtStrBuf sb = {0, 0, 0};
            rt_sb_put_cstr(&sb, ctx);
            rt_sb_put_cstr(&sb, ": ");
            rt_sb_put_cstr(&sb, type_name);
            rt_sb_put_cstr(&sb, " is closed");
            *err = rt_sb_finish(&sb);
        }
        return 0;
    }
    return s;
}

static int rt_check_port(int64_t port, int allow_zero, const char *ctx,
                         int64_t *err) {
    if (port < (allow_zero ? 0 : 1) || port > 65535) {
        *err = rt_err_str(ctx, allow_zero
                                   ? "port must be between 0 and 65535"
                                   : "port must be between 1 and 65535");
        return -1;
    }
    return 0;
}

int64_t bone_rt_net_tcp_connect(int64_t host, int64_t port, int64_t out_ptr) {
    const char *ctx = "net.tcp_connect";
    int64_t err = 0;
    if (rt_check_port(port, 0, ctx, &err) != 0)
        return rt_err_out(out_ptr, err);
    uint32_t ip;
    if (rt_resolve_ipv4(rt_as_str(host), ctx, &ip, &err) != 0)
        return rt_err_out(out_ptr, err);
    int64_t handle;
    int64_t code = rt_os_socket(RT_SOCK_TCP, &handle);
    if (code) return rt_err_out(out_ptr, rt_err_os(ctx, code));
    code = rt_os_connect(handle, ip, port);
    if (code) {
        rt_os_close_socket(handle);
        return rt_err_out(out_ptr, rt_err_os(ctx, code));
    }
    rt_os_set_nodelay(handle);
    RtSock *s = rt_sock_new(RT_KIND_TCP_STREAM, handle, 0);
    return rt_ok_out(out_ptr, (int64_t)(intptr_t)s);
}

int64_t bone_rt_net_tcp_listen(int64_t port, int64_t out_ptr) {
    const char *ctx = "net.tcp_listen";
    int64_t err = 0;
    if (rt_check_port(port, 1, ctx, &err) != 0)
        return rt_err_out(out_ptr, err);
    int64_t handle;
    int64_t code = rt_os_socket(RT_SOCK_TCP, &handle);
    if (code) return rt_err_out(out_ptr, rt_err_os(ctx, code));
    code = rt_os_bind(handle, port, 1);
    if (!code) code = rt_os_listen(handle);
    if (code) {
        rt_os_close_socket(handle);
        return rt_err_out(out_ptr, rt_err_os(ctx, code));
    }
    RtSock *s = rt_sock_new(RT_KIND_TCP_LISTENER, handle,
                            rt_os_bound_port(handle));
    return rt_ok_out(out_ptr, (int64_t)(intptr_t)s);
}

int64_t bone_rt_net_listener_port(int64_t listener) {
    RtSock *s = (RtSock *)(intptr_t)listener;
    if (!s || s->kind != RT_KIND_TCP_LISTENER) return 0;
    return s->port;
}

int64_t bone_rt_net_tcp_accept(int64_t listener, int64_t out_ptr) {
    const char *ctx = "net.tcp_accept";
    int64_t err = 0;
    RtSock *l = rt_sock_check(listener, RT_KIND_TCP_LISTENER, ctx,
                              "TcpListener", &err);
    if (!l) return rt_err_out(out_ptr, err);
    int64_t handle;
    int64_t code = rt_os_accept(l->handle, &handle);
    if (code) return rt_err_out(out_ptr, rt_err_os(ctx, code));
    rt_os_set_nodelay(handle);
    RtSock *s = rt_sock_new(RT_KIND_TCP_STREAM, handle, 0);
    return rt_ok_out(out_ptr, (int64_t)(intptr_t)s);
}

int64_t bone_rt_net_tcp_read(int64_t stream, int64_t max, int64_t out_ptr) {
    const char *ctx = "net.tcp_read";
    int64_t err = 0;
    RtSock *s = rt_sock_check(stream, RT_KIND_TCP_STREAM, ctx,
                              "TcpStream", &err);
    if (!s) return rt_err_out(out_ptr, err);
    if (max <= 0)
        return rt_err_out(out_ptr,
                          rt_err_str(ctx, "max must be positive"));
    /* One read returns at most 1 MiB however large max is; callers
     * loop for more. This bounds the allocation. */
    int64_t want = max > 1048576 ? 1048576 : max;
    char *buf = (char *)(intptr_t)bone_rt_alloc(want);
    int64_t n;
    for (;;) {
        n = rt_os_recv(s->handle, buf, want);
        if (n != -4 /* EINTR */) break;
    }
    if (n < 0) {
        bone_rt_free((int64_t)(intptr_t)buf);
        return rt_err_out(out_ptr, rt_err_os(ctx, -n));
    }
    int64_t out = bone_rt_str_from_bytes((int64_t)(intptr_t)buf, n);
    bone_rt_free((int64_t)(intptr_t)buf);
    return rt_ok_out(out_ptr, out);
}

int64_t bone_rt_net_tcp_write(int64_t stream, int64_t data, int64_t out_ptr) {
    const char *ctx = "net.tcp_write";
    int64_t err = 0;
    RtSock *s = rt_sock_check(stream, RT_KIND_TCP_STREAM, ctx,
                              "TcpStream", &err);
    if (!s) return rt_err_out(out_ptr, err);
    BoneString *d = rt_as_str(data);
    const char *bytes = d ? d->data : "";
    int64_t len = d ? d->len : 0;
    int64_t sent = 0;
    while (sent < len) {
        int64_t n = rt_os_send(s->handle, bytes + sent, len - sent);
        if (n == -4) continue; /* EINTR */
        if (n < 0) return rt_err_out(out_ptr, rt_err_os(ctx, -n));
        if (n == 0)
            return rt_err_out(out_ptr,
                              rt_err_str(ctx, "connection closed"));
        sent += n;
    }
    return rt_ok_out(out_ptr, sent);
}

static int64_t rt_sock_close(int64_t v, int64_t kind) {
    RtSock *s = (RtSock *)(intptr_t)v;
    if (!s || s->kind != kind) return 0; /* silent no-op */
    int32_t expected = 0;
    if (__atomic_compare_exchange_n(&s->closed, &expected, 1, 0,
                                    __ATOMIC_ACQ_REL, __ATOMIC_RELAXED))
        rt_os_close_socket(s->handle);
    return 0;
}

int64_t bone_rt_net_tcp_close(int64_t stream) {
    return rt_sock_close(stream, RT_KIND_TCP_STREAM);
}
int64_t bone_rt_net_listener_close(int64_t listener) {
    return rt_sock_close(listener, RT_KIND_TCP_LISTENER);
}
int64_t bone_rt_net_udp_close(int64_t socket) {
    return rt_sock_close(socket, RT_KIND_UDP_SOCKET);
}

int64_t bone_rt_net_tcp_set_timeout(int64_t stream, int64_t ms,
                                    int64_t out_ptr) {
    const char *ctx = "net.tcp_set_timeout";
    int64_t err = 0;
    RtSock *s = rt_sock_check(stream, RT_KIND_TCP_STREAM, ctx,
                              "TcpStream", &err);
    if (!s) return rt_err_out(out_ptr, err);
    int64_t code = rt_os_set_timeout(s->handle, ms);
    if (code) return rt_err_out(out_ptr, rt_err_os(ctx, code));
    return rt_ok_out(out_ptr, 0);
}

int64_t bone_rt_net_udp_bind(int64_t port, int64_t out_ptr) {
    const char *ctx = "net.udp_bind";
    int64_t err = 0;
    if (rt_check_port(port, 1, ctx, &err) != 0)
        return rt_err_out(out_ptr, err);
    int64_t handle;
    int64_t code = rt_os_socket(RT_SOCK_UDP, &handle);
    if (code) return rt_err_out(out_ptr, rt_err_os(ctx, code));
    code = rt_os_bind(handle, port, 0);
    if (code) {
        rt_os_close_socket(handle);
        return rt_err_out(out_ptr, rt_err_os(ctx, code));
    }
    RtSock *s = rt_sock_new(RT_KIND_UDP_SOCKET, handle,
                            rt_os_bound_port(handle));
    return rt_ok_out(out_ptr, (int64_t)(intptr_t)s);
}

int64_t bone_rt_net_udp_port(int64_t socket) {
    RtSock *s = (RtSock *)(intptr_t)socket;
    if (!s || s->kind != RT_KIND_UDP_SOCKET) return 0;
    return s->port;
}

int64_t bone_rt_net_udp_send(int64_t socket, int64_t host, int64_t port,
                             int64_t data, int64_t out_ptr) {
    const char *ctx = "net.udp_send";
    int64_t err = 0;
    RtSock *s = rt_sock_check(socket, RT_KIND_UDP_SOCKET, ctx,
                              "UdpSocket", &err);
    if (!s) return rt_err_out(out_ptr, err);
    if (rt_check_port(port, 0, ctx, &err) != 0)
        return rt_err_out(out_ptr, err);
    uint32_t ip;
    if (rt_resolve_ipv4(rt_as_str(host), ctx, &ip, &err) != 0)
        return rt_err_out(out_ptr, err);
    BoneString *d = rt_as_str(data);
    const char *bytes = d ? d->data : "";
    int64_t len = d ? d->len : 0;
    if (len > 65507)
        return rt_err_out(
            out_ptr, rt_err_str(ctx, "datagram too large (max 65507 bytes)"));
    int64_t n;
    for (;;) {
        n = rt_os_sendto(s->handle, bytes, len, ip, port);
        if (n != -4) break;
    }
    if (n < 0) return rt_err_out(out_ptr, rt_err_os(ctx, -n));
    return rt_ok_out(out_ptr, n);
}

int64_t bone_rt_net_udp_recv(int64_t socket, int64_t max, int64_t out_ptr) {
    const char *ctx = "net.udp_recv";
    int64_t err = 0;
    RtSock *s = rt_sock_check(socket, RT_KIND_UDP_SOCKET, ctx,
                              "UdpSocket", &err);
    if (!s) return rt_err_out(out_ptr, err);
    if (max <= 0)
        return rt_err_out(out_ptr,
                          rt_err_str(ctx, "max must be positive"));
    int64_t want = max > 65536 ? 65536 : max;
    char *buf = (char *)(intptr_t)bone_rt_alloc(want);
    int64_t n;
    for (;;) {
        n = rt_os_recvfrom(s->handle, buf, want);
        if (n != -4) break;
    }
    if (n < 0) {
        bone_rt_free((int64_t)(intptr_t)buf);
        return rt_err_out(out_ptr, rt_err_os(ctx, -n));
    }
    int64_t out = bone_rt_str_from_bytes((int64_t)(intptr_t)buf, n);
    bone_rt_free((int64_t)(intptr_t)buf);
    return rt_ok_out(out_ptr, out);
}

int64_t bone_rt_net_resolve(int64_t host, int64_t out_ptr) {
    uint32_t ip;
    int64_t err = 0;
    if (rt_resolve_ipv4(rt_as_str(host), "net.resolve", &ip, &err) != 0)
        return rt_err_out(out_ptr, err);
    char buf[16];
    rt_format_ipv4(ip, buf);
    return rt_ok_out(out_ptr, bone_rt_str_from_cstr(buf));
}

/* ---- plain HTTP client ---- */

typedef struct RtUrl {
    char host[256];
    int64_t host_len;
    int64_t port;
    int port_explicit;
    int tls;       /* 1 for https://, 0 for http:// */
    RtStrBuf path; /* path + optional ?query, always starts with / */
} RtUrl;

static int rt_ci_starts_with(const char *s, int64_t len, const char *prefix) {
    int64_t plen = (int64_t)strlen(prefix);
    if (len < plen) return 0;
    for (int64_t i = 0; i < plen; i++) {
        char a = s[i], b = prefix[i];
        if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
        if (b >= 'A' && b <= 'Z') b = (char)(b + 32);
        if (a != b) return 0;
    }
    return 1;
}

/* Parse an http:// or https:// URL. Returns 0 ok or an error
 * String in *err. */
static int rt_parse_url(const char *url, int64_t len, const char *ctx,
                        RtUrl *out, int64_t *err) {
    memset(out, 0, sizeof(*out));
    int64_t scheme_len;
    if (rt_ci_starts_with(url, len, "https://")) {
        out->tls = 1;
        out->port = 443;
        scheme_len = 8;
    } else if (rt_ci_starts_with(url, len, "http://")) {
        out->port = 80;
        scheme_len = 7;
    } else {
        *err = rt_err_str(ctx, "URL must start with http:// or https://");
        return -1;
    }
    for (int64_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)url[i];
        if (c <= ' ' || c == 0x7f) {
            *err = rt_err_str(ctx, "invalid character in URL");
            return -1;
        }
    }
    int64_t pos = scheme_len;
    int64_t auth_start = pos;
    while (pos < len && url[pos] != '/' && url[pos] != '?' &&
           url[pos] != '#')
        pos++;
    int64_t auth_end = pos;
    /* Strip any userinfo (user@host): credentials are not sent. */
    for (int64_t i = auth_start; i < auth_end; i++)
        if (url[i] == '@') auth_start = i + 1;
    if (auth_start < auth_end && url[auth_start] == '[') {
        *err = rt_err_str(ctx, "IPv6 is not supported yet");
        return -1;
    }
    int64_t colon = -1;
    for (int64_t i = auth_start; i < auth_end; i++)
        if (url[i] == ':') colon = i;
    int64_t host_end = colon >= 0 ? colon : auth_end;
    out->host_len = host_end - auth_start;
    if (out->host_len == 0 || out->host_len > 253) {
        *err = rt_err_str(ctx, "URL has no valid host");
        return -1;
    }
    memcpy(out->host, url + auth_start, (size_t)out->host_len);
    out->host[out->host_len] = '\0';
    if (colon >= 0) {
        if (colon + 1 >= auth_end) {
            *err = rt_err_str(ctx, "URL has an empty port");
            return -1;
        }
        int64_t port = 0;
        for (int64_t i = colon + 1; i < auth_end; i++) {
            if (url[i] < '0' || url[i] > '9') {
                *err = rt_err_str(ctx, "URL has an invalid port");
                return -1;
            }
            port = port * 10 + (url[i] - '0');
            if (port > 65535) {
                *err = rt_err_str(ctx, "URL port out of range");
                return -1;
            }
        }
        if (port == 0) {
            *err = rt_err_str(ctx, "URL port out of range");
            return -1;
        }
        out->port = port;
        out->port_explicit = 1;
    }
    /* Path (fragment is dropped, never sent). */
    int64_t path_end = len;
    for (int64_t i = pos; i < len; i++)
        if (url[i] == '#') {
            path_end = i;
            break;
        }
    if (pos >= path_end) {
        rt_sb_put_cstr(&out->path, "/");
    } else if (url[pos] == '?') {
        rt_sb_put_cstr(&out->path, "/");
        rt_sb_putn(&out->path, url + pos, path_end - pos);
    } else {
        rt_sb_putn(&out->path, url + pos, path_end - pos);
    }
    return 0;
}

static void rt_url_free(RtUrl *u) {
    rt_sb_dispose(&u->path);
}

/* Find the end of the header block: offset just past the blank line,
 * or -1 if not complete yet. Accepts CRLF or bare LF endings. */
static int64_t rt_http_header_end(const char *data, int64_t len) {
    for (int64_t i = 0; i + 1 < len; i++) {
        if (data[i] == '\n' && data[i + 1] == '\n') return i + 2;
        if (i + 3 < len && data[i] == '\r' && data[i + 1] == '\n' &&
            data[i + 2] == '\r' && data[i + 3] == '\n')
            return i + 4;
    }
    return -1;
}

/* Case-insensitive header lookup in [headers, headers+len). On a
 * match, value/value_len point at the trimmed value. */
static int rt_http_header(const char *headers, int64_t len, const char *name,
                          const char **value, int64_t *value_len) {
    int64_t name_len = (int64_t)strlen(name);
    int64_t i = 0;
    /* Skip the status line. */
    while (i < len && headers[i] != '\n') i++;
    if (i < len) i++;
    while (i < len) {
        int64_t line_start = i;
        while (i < len && headers[i] != '\n') i++;
        int64_t line_end = i;
        if (i < len) i++;
        if (line_end > line_start && headers[line_end - 1] == '\r')
            line_end--;
        if (line_end == line_start) break;
        int64_t colon = -1;
        for (int64_t k = line_start; k < line_end; k++)
            if (headers[k] == ':') {
                colon = k;
                break;
            }
        if (colon < 0) continue;
        if (colon - line_start != name_len) continue;
        int same = 1;
        for (int64_t k = 0; k < name_len; k++) {
            char a = headers[line_start + k], b = name[k];
            if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
            if (b >= 'A' && b <= 'Z') b = (char)(b + 32);
            if (a != b) same = 0;
        }
        if (!same) continue;
        int64_t v_start = colon + 1;
        while (v_start < line_end &&
               (headers[v_start] == ' ' || headers[v_start] == '\t'))
            v_start++;
        int64_t v_end = line_end;
        while (v_end > v_start &&
               (headers[v_end - 1] == ' ' || headers[v_end - 1] == '\t'))
            v_end--;
        *value = headers + v_start;
        *value_len = v_end - v_start;
        return 1;
    }
    return 0;
}

static int rt_http_value_contains_ci(const char *value, int64_t len,
                                     const char *needle) {
    int64_t nlen = (int64_t)strlen(needle);
    for (int64_t i = 0; i + nlen <= len; i++) {
        int same = 1;
        for (int64_t k = 0; k < nlen; k++) {
            char a = value[i + k], b = needle[k];
            if (a >= 'A' && a <= 'Z') a = (char)(a + 32);
            if (b >= 'A' && b <= 'Z') b = (char)(b + 32);
            if (a != b) same = 0;
        }
        if (same) return 1;
    }
    return 0;
}

/* Decode a chunked body. Returns 1 when the terminal chunk is
 * complete (body in *out), 0 when more data is needed, -1 when the
 * encoding is malformed. */
static int rt_http_decode_chunked(const char *data, int64_t len,
                                  RtStrBuf *out) {
    int64_t pos = 0;
    for (;;) {
        /* Chunk-size line. */
        int64_t line_end = -1;
        for (int64_t i = pos; i < len; i++)
            if (data[i] == '\n') {
                line_end = i;
                break;
            }
        if (line_end < 0) return 0;
        int64_t size = 0;
        int digits = 0;
        for (int64_t i = pos; i < line_end; i++) {
            char c = data[i];
            if (c == ';' || c == '\r' || c == ' ' || c == '\t') break;
            int digit;
            if (c >= '0' && c <= '9') digit = c - '0';
            else if (c >= 'a' && c <= 'f') digit = c - 'a' + 10;
            else if (c >= 'A' && c <= 'F') digit = c - 'A' + 10;
            else return -1;
            size = size * 16 + digit;
            if (size > (int64_t)64 * 1024 * 1024) return -1;
            digits++;
        }
        if (!digits) return -1;
        pos = line_end + 1;
        if (size == 0) {
            /* Trailer headers end with a blank line; a lone CRLF
             * (the common case) completes immediately. */
            if (pos >= len) return 0;
            if (data[pos] == '\n') return 1;
            if (pos + 1 < len && data[pos] == '\r' && data[pos + 1] == '\n')
                return 1;
            /* Trailers present: need the final blank line. */
            return rt_http_header_end(data + pos - 1, len - pos + 1) >= 0
                       ? 1
                       : 0;
        }
        if (pos + size > len) return 0;
        if (out) rt_sb_putn(out, data + pos, size);
        pos += size;
        /* Chunk data is followed by CRLF (or bare LF). */
        if (pos < len && data[pos] == '\r') pos++;
        if (pos >= len) return 0;
        if (data[pos] != '\n') return -1;
        pos++;
    }
}

/* ---- HTTP transport: plain TCP, or TLS via system OpenSSL ----
 *
 * Why a subprocess on Linux instead of dlopen("libssl.so.3")?
 * A Bone executable is a static PIE with no libc and no dynamic
 * linker (PT_INTERP): there is no dlopen to call. The system
 * libssl/libcrypto are glibc shared libraries; loading them by
 * hand would mean reimplementing the ELF dynamic loader plus
 * glibc's TLS/errno/stack-guard initialisation inside a process
 * that was never set up for it. That is exactly the kind of
 * fragile, security-critical machinery a TLS client must not
 * improvise. (Verified experimentally: running a Bone binary
 * under ld-linux with --preload libssl.so.3 does not even load
 * the library into the static PIE.)
 *
 * Instead, https:// spawns the system OpenSSL command as a TLS
 * tunnel: `openssl s_client` with certificate verification and
 * hostname/IP verification always on (-verify_return_error,
 * -verify_hostname/-verify_ip, SNI for DNS names, TLS >= 1.2,
 * ALPN http/1.1). The HTTP request is written to its stdin and
 * the decrypted response read from its stdout, so all of the
 * HTTP parsing above (redirects, chunked, caps, status errors)
 * is shared between http and https. The endpoint is the IPv4
 * address our own resolver returned, so DNS behaviour matches
 * plain http; the original host name is what gets verified.
 *
 * Dependency story: https on Linux requires the `openssl`
 * command (OpenSSL >= 1.1.1) at one of the absolute paths in
 * rt_tls_find_openssl. libssl alone is not enough. When it is
 * missing, https is a clear Err, never a silent downgrade to
 * plain http and never unverified TLS. There is no API, flag,
 * or environment variable that disables verification; the only
 * knob is which CA bundle to verify against (BONE_CA_BUNDLE,
 * else SSL_CERT_FILE, else the system CA store). The child
 * environment is scrubbed of LD_, OPENSSL_ and SSL_ variables so
 * inherited settings cannot weaken or redirect verification.
 *
 * Windows: https is an honest Err for now. A correct SChannel
 * or WinHTTP backend (with custom-CA support and hostname
 * verification) could not be verified in this environment, and
 * shipping unverified TLS code blind would be worse than the
 * Err. Plain http works on Windows as before.
 */

typedef struct RtTransport {
    int tls;
    int64_t handle; /* plain: socket handle */
#if defined(BONE_LINUX)
    int64_t pid;    /* TLS child process, -1 when none/reaped */
    int64_t in_fd;  /* write end of child stdin pipe, -1 closed */
    int64_t out_fd; /* read end of child stdout pipe, -1 closed */
    int64_t err_fd; /* read end of child stderr pipe, -1 closed */
    RtStrBuf pending;     /* response bytes drained while sending */
    int64_t pending_pos;  /* consumed prefix of pending */
    RtStrBuf errbuf;      /* child stderr, capped (for Err detail) */
    int out_eof;
    int err_eof;
    int64_t total_read;   /* response bytes handed to the caller */
    char host[256];       /* verified host name, for Err messages */
#endif
} RtTransport;

static void rt_transport_init(RtTransport *t) {
    memset(t, 0, sizeof(*t));
    t->handle = -1;
#if defined(BONE_LINUX)
    t->pid = -1;
    t->in_fd = t->out_fd = t->err_fd = -1;
#endif
}

#if defined(BONE_LINUX)

struct RtPollFd {
    int32_t fd;
    int16_t events;
    int16_t revents;
};
#define RT_POLLIN  1
#define RT_POLLOUT 4
#define RT_POLLERR 8
#define RT_POLLHUP 16

static int64_t rt_linux_poll(struct RtPollFd *fds, int64_t n,
                             int64_t timeout_ms) {
#if defined(__x86_64__)
    return rt_syscall3(SYS_poll, (int64_t)(intptr_t)fds, n, timeout_ms);
#else
    int64_t ts[2] = {timeout_ms / 1000, (timeout_ms % 1000) * 1000000};
    return rt_syscall6(SYS_ppoll, (int64_t)(intptr_t)fds, n,
                       (int64_t)(intptr_t)ts, 0, 0, 0);
#endif
}

static void rt_set_nonblock(int64_t fd) {
    int64_t flags = rt_syscall3(SYS_fcntl, fd, 3 /* F_GETFL */, 0);
    if (flags < 0) flags = 0;
    rt_syscall3(SYS_fcntl, fd, 4 /* F_SETFL */,
                flags | 2048 /* O_NONBLOCK */);
}

/* Writing the request to the child's stdin pipe must not kill
 * the whole Bone process with SIGPIPE when the child has already
 * exited (e.g. certificate verification failed). Ignore SIGPIPE
 * process-wide on first https use; Bone exposes no signal API,
 * and plain-http sends already use MSG_NOSIGNAL for the same
 * reason. */
static volatile int32_t g_sigpipe_ignored;
static void rt_ignore_sigpipe(void) {
    int32_t expected = 0;
    if (!__atomic_compare_exchange_n(&g_sigpipe_ignored, &expected, 1, 0,
                                     __ATOMIC_ACQ_REL, __ATOMIC_RELAXED))
        return;
    /* struct kernel_sigaction: handler, flags, restorer, mask. */
    int64_t act[8];
    memset(act, 0, sizeof(act));
    act[0] = 1; /* SIG_IGN */
    rt_syscall6(SYS_rt_sigaction, 13 /* SIGPIPE */,
                (int64_t)(intptr_t)act, 0, 8 /* sigsetsize */, 0, 0);
}

static const char *rt_env_lookup(const char *name) {
    if (!g_envp) return 0;
    int64_t nlen = (int64_t)strlen(name);
    for (char **e = g_envp; *e; e++) {
        int64_t i = 0;
        while (i < nlen && (*e)[i] == name[i]) i++;
        if (i == nlen && (*e)[i] == '=') return *e + i + 1;
    }
    return 0;
}

static int rt_env_filtered(const char *entry) {
    static const char *prefixes[] = {"LD_", "OPENSSL_", "SSL_"};
    for (int p = 0; p < 3; p++) {
        const char *pre = prefixes[p];
        int64_t i = 0;
        while (pre[i] && entry[i] == pre[i]) i++;
        if (!pre[i]) return 1;
    }
    return 0;
}

static const char *rt_tls_find_openssl(void) {
    static const char *candidates[] = {
        "/usr/bin/openssl",
        "/usr/local/bin/openssl",
        "/bin/openssl",
        "/opt/openssl/bin/openssl",
    };
    for (int i = 0; i < 4; i++) {
#if defined(__x86_64__)
        int64_t r = rt_syscall3(SYS_access,
                                (int64_t)(intptr_t)candidates[i],
                                1 /* X_OK */, 0);
#else
        int64_t r = rt_syscall6(SYS_faccessat, RT_AT_FDCWD,
                                (int64_t)(intptr_t)candidates[i],
                                1 /* X_OK */, 0, 0, 0);
#endif
        if (r == 0) return candidates[i];
    }
    return 0;
}

/* Find `needle` in a byte buffer; returns its offset or -1. */
static int64_t rt_buf_find(const char *buf, int64_t len,
                           const char *needle) {
    int64_t nlen = (int64_t)strlen(needle);
    if (!buf || nlen == 0 || len < nlen) return -1;
    for (int64_t i = 0; i + nlen <= len; i++) {
        int same = 1;
        for (int64_t k = 0; k < nlen; k++)
            if (buf[i + k] != needle[k]) same = 0;
        if (same) return i;
    }
    return -1;
}

/* Build the Err string for a TLS connection that produced no
 * response bytes, from what the OpenSSL child reported on
 * stderr. Certificate problems get a clear, stable message. */
static int64_t rt_tls_error(RtTransport *t, const char *ctx) {
    const char *err = t->errbuf.buf;
    int64_t err_len = t->errbuf.len;
    RtStrBuf sb = {0, 0, 0};
    rt_sb_put_cstr(&sb, ctx);
    rt_sb_put_cstr(&sb, ": ");
    int64_t v = rt_buf_find(err, err_len, "verify error:");
    if (v >= 0) {
        /* "verify error:num=18:self-signed certificate" */
        int64_t start = v + 13;
        int64_t colon = -1;
        for (int64_t i = start; i < err_len && err[i] != '\n'; i++)
            if (err[i] == ':') colon = i;
        rt_sb_put_cstr(&sb, "TLS certificate verification failed for '");
        rt_sb_put_cstr(&sb, t->host);
        rt_sb_put_cstr(&sb, "'");
        if (colon >= 0) {
            int64_t end = colon + 1;
            while (end < err_len && err[end] != '\n' && err[end] != '\r')
                end++;
            if (end > colon + 1) {
                rt_sb_put_cstr(&sb, ": ");
                rt_sb_putn(&sb, err + colon + 1, end - colon - 1);
            }
        }
        return rt_sb_finish(&sb);
    }
    if (rt_buf_find(err, err_len, "errno=111") >= 0 ||
        rt_buf_find(err, err_len, "Connection refused") >= 0) {
        rt_sb_put_cstr(&sb, "connection refused");
        return rt_sb_finish(&sb);
    }
    if (rt_buf_find(err, err_len, "errno=110") >= 0) {
        rt_sb_put_cstr(&sb, "connection timed out");
        return rt_sb_finish(&sb);
    }
    if (rt_buf_find(err, err_len, "errno=101") >= 0) {
        rt_sb_put_cstr(&sb, "network unreachable");
        return rt_sb_finish(&sb);
    }
    if (rt_buf_find(err, err_len, "errno=113") >= 0) {
        rt_sb_put_cstr(&sb, "host unreachable");
        return rt_sb_finish(&sb);
    }
    /* Generic handshake/transport failure: include the child's
     * last stderr line (sanitised, capped) as detail. */
    rt_sb_put_cstr(&sb, "TLS connection to '");
    rt_sb_put_cstr(&sb, t->host);
    rt_sb_put_cstr(&sb, "' failed");
    if (err && err_len > 0) {
        int64_t end = err_len;
        while (end > 0 && (err[end - 1] == '\n' || err[end - 1] == '\r' ||
                           err[end - 1] == ' '))
            end--;
        int64_t start = end;
        while (start > 0 && err[start - 1] != '\n') start--;
        if (end > start) {
            if (end - start > 200) start = end - 200;
            rt_sb_put_cstr(&sb, ": ");
            for (int64_t i = start; i < end; i++) {
                unsigned char c = (unsigned char)err[i];
                rt_sb_putc(&sb, c >= 32 && c < 127 ? (char)c : '?');
            }
        }
    }
    return rt_sb_finish(&sb);
}

/* Drain whatever stderr is available (non-blocking) into the
 * capped error buffer. Extra output is discarded, never allowed
 * to block the child on a full pipe. */
static void rt_tls_drain_err(RtTransport *t) {
    if (t->err_fd < 0 || t->err_eof) return;
    for (;;) {
        char buf[4096];
        int64_t n = rt_os_read_fd(t->err_fd, buf, sizeof(buf));
        if (n > 0) {
            int64_t room = 8192 - t->errbuf.len;
            if (room > 0)
                rt_sb_putn(&t->errbuf, buf, n < room ? n : room);
            if (n < (int64_t)sizeof(buf)) return;
            continue;
        }
        if (n == 0) t->err_eof = 1;
        return; /* EAGAIN/EINTR/other: try again next poll */
    }
}

/* Drain available response bytes into `pending` while the
 * request is still being written, so a server that answers (or
 * rejects) early cannot deadlock against a large request body.
 * Returns 0 ok, or an error String. */
static int64_t rt_tls_drain_out(RtTransport *t, const char *ctx) {
    if (t->out_fd < 0 || t->out_eof) return 0;
    char buf[16384];
    int64_t n = rt_os_read_fd(t->out_fd, buf, sizeof(buf));
    if (n > 0) {
        if (t->pending.len - t->pending_pos + n >
            (int64_t)64 * 1024 * 1024 + 1024 * 1024)
            return rt_err_str(ctx, "response too large (over 64 MiB)");
        rt_sb_putn(&t->pending, buf, n);
    } else if (n == 0) {
        t->out_eof = 1;
    }
    return 0;
}

static void rt_tls_close_fds(RtTransport *t) {
    if (t->in_fd >= 0) rt_os_close(t->in_fd);
    if (t->out_fd >= 0) rt_os_close(t->out_fd);
    if (t->err_fd >= 0) rt_os_close(t->err_fd);
    t->in_fd = t->out_fd = t->err_fd = -1;
}

/* Spawn the OpenSSL TLS tunnel for url->host:port at the already
 * resolved `ip`. Returns 0 ok or an error String in *err. The
 * handshake itself happens inside the child; a verification
 * failure surfaces as an Err from the first recv (no response
 * bytes, child stderr explains), before any request data is
 * trusted. */
static int rt_tls_spawn(RtUrl *url, uint32_t ip, const char *ctx,
                        RtTransport *t, int64_t *err) {
    const char *openssl = rt_tls_find_openssl();
    if (!openssl) {
        *err = rt_err_str(
            ctx, "https unavailable: the system OpenSSL command "
                 "(/usr/bin/openssl) was not found; install openssl "
                 "to enable https (TLS is provided by system "
                 "OpenSSL, not bundled)");
        return -1;
    }
    /* CA bundle override: BONE_CA_BUNDLE wins over SSL_CERT_FILE.
     * An empty value means "not set". A set-but-unreadable bundle
     * is an Err, never a silent fall-back to the system store. */
    const char *ca = rt_env_lookup("BONE_CA_BUNDLE");
    if (!ca || !*ca) ca = rt_env_lookup("SSL_CERT_FILE");
    if (ca && !*ca) ca = 0;
    if (ca) {
        int64_t fd = rt_os_open(ca, RT_O_RDONLY);
        char first = 0;
        /* Also rejects directories and empty files, which open
         * successfully but are not a PEM bundle. */
        if (fd >= 0 && rt_os_read_fd(fd, &first, 1) != 1) {
            rt_os_close(fd);
            fd = -1;
        }
        if (fd < 0) {
            RtStrBuf sb = {0, 0, 0};
            rt_sb_put_cstr(&sb, ctx);
            rt_sb_put_cstr(&sb, ": CA bundle not readable: ");
            rt_sb_put_cstr(&sb, ca);
            *err = rt_sb_finish(&sb);
            return -1;
        }
        rt_os_close(fd);
    }
    /* Host to verify: URL host without a trailing dot. */
    int64_t host_len = url->host_len;
    if (host_len > 1 && url->host[host_len - 1] == '.') host_len--;
    char host[256];
    memcpy(host, url->host, (size_t)host_len);
    host[host_len] = '\0';
    memcpy(t->host, host, (size_t)host_len + 1);
    uint32_t parsed_ip;
    int is_ip = rt_parse_ipv4(host, host_len, &parsed_ip);
    /* Connect target is the resolved address, not the name. */
    char target[64];
    rt_format_ipv4(ip, target);
    int64_t tlen = (int64_t)strlen(target);
    target[tlen++] = ':';
    char port_digits[8];
    int64_t port = url->port;
    int pn = 0;
    if (port == 0) port_digits[pn++] = '0';
    char rev[8];
    int rn = 0;
    while (port > 0) {
        rev[rn++] = (char)('0' + port % 10);
        port /= 10;
    }
    while (rn > 0) port_digits[pn++] = rev[--rn];
    memcpy(target + tlen, port_digits, (size_t)pn);
    target[tlen + pn] = '\0';

    /* argv/envp are fully built before fork: between fork and
     * exec the child may only use raw syscalls (the parent may
     * be multithreaded, with allocator locks held elsewhere). */
    const char *argv[24];
    int ai = 0;
    argv[ai++] = openssl;
    argv[ai++] = "s_client";
    argv[ai++] = "-connect";
    argv[ai++] = target;
    argv[ai++] = "-verify_return_error";
    argv[ai++] = "-verify_quiet";
    argv[ai++] = "-quiet";
    argv[ai++] = "-ign_eof";
    argv[ai++] = "-alpn";
    argv[ai++] = "http/1.1";
    argv[ai++] = "-min_protocol";
    argv[ai++] = "TLSv1.2";
    argv[ai++] = is_ip ? "-verify_ip" : "-verify_hostname";
    argv[ai++] = host;
    if (is_ip) {
        argv[ai++] = "-noservername";
    } else {
        argv[ai++] = "-servername";
        argv[ai++] = host;
    }
    if (ca) {
        argv[ai++] = "-CAfile";
        argv[ai++] = ca;
    }
    argv[ai] = 0;

    int64_t env_count = 0;
    if (g_envp)
        for (char **e = g_envp; *e; e++) env_count++;
    char **envp = (char **)(intptr_t)bone_rt_alloc(
        (env_count + 1) * (int64_t)sizeof(char *));
    int64_t ei = 0;
    if (g_envp)
        for (char **e = g_envp; *e; e++)
            if (!rt_env_filtered(*e)) envp[ei++] = *e;
    envp[ei] = 0;

    rt_ignore_sigpipe();

    int32_t in_pipe[2], out_pipe[2], err_pipe[2];
    int64_t r;
    r = rt_syscall3(SYS_pipe2, (int64_t)(intptr_t)in_pipe,
                    0x80000 /* O_CLOEXEC */, 0);
    if (r < 0) goto spawn_os_err;
    r = rt_syscall3(SYS_pipe2, (int64_t)(intptr_t)out_pipe,
                    0x80000, 0);
    if (r < 0) {
        rt_os_close(in_pipe[0]);
        rt_os_close(in_pipe[1]);
        goto spawn_os_err;
    }
    r = rt_syscall3(SYS_pipe2, (int64_t)(intptr_t)err_pipe,
                    0x80000, 0);
    if (r < 0) {
        rt_os_close(in_pipe[0]);
        rt_os_close(in_pipe[1]);
        rt_os_close(out_pipe[0]);
        rt_os_close(out_pipe[1]);
        goto spawn_os_err;
    }
#if defined(__x86_64__)
    r = rt_syscall1(SYS_fork, 0);
#else
    /* aarch64 has no fork: clone(SIGCHLD, stack=NULL) is fork. */
    r = rt_syscall6(SYS_clone, 17 /* SIGCHLD */, 0, 0, 0, 0, 0);
#endif
    if (r < 0) {
        rt_os_close(in_pipe[0]);
        rt_os_close(in_pipe[1]);
        rt_os_close(out_pipe[0]);
        rt_os_close(out_pipe[1]);
        rt_os_close(err_pipe[0]);
        rt_os_close(err_pipe[1]);
        goto spawn_os_err;
    }
    if (r == 0) {
        /* Child: raw syscalls only, then exec. */
#if defined(__x86_64__)
        if (in_pipe[0] != 0)
            rt_syscall3(SYS_dup2, in_pipe[0], 0, 0);
        if (out_pipe[1] != 1)
            rt_syscall3(SYS_dup2, out_pipe[1], 1, 0);
        if (err_pipe[1] != 2)
            rt_syscall3(SYS_dup2, err_pipe[1], 2, 0);
#else
        if (in_pipe[0] != 0)
            rt_syscall3(SYS_dup3, in_pipe[0], 0, 0);
        if (out_pipe[1] != 1)
            rt_syscall3(SYS_dup3, out_pipe[1], 1, 0);
        if (err_pipe[1] != 2)
            rt_syscall3(SYS_dup3, err_pipe[1], 2, 0);
#endif
        /* Do not leak the parent's other fds into OpenSSL. */
        rt_syscall6(SYS_close_range, 3, 0xffffffffLL, 0, 0, 0, 0);
        rt_syscall3(SYS_execve, (int64_t)(intptr_t)openssl,
                    (int64_t)(intptr_t)argv, (int64_t)(intptr_t)envp);
        /* Exec failed (e.g. wrong-architecture openssl under
         * emulation): say so on the stderr pipe so the parent
         * Err is specific instead of a generic TLS failure. */
        {
            static const char msg[] =
                "exec of the system openssl command failed\n";
            rt_syscall3(SYS_write, 2, (int64_t)(intptr_t)msg,
                        (int64_t)sizeof(msg) - 1);
        }
        rt_syscall1(SYS_exit_group, 127);
        __builtin_unreachable();
    }
    /* Parent. */
    t->pid = r;
    rt_os_close(in_pipe[0]);
    rt_os_close(out_pipe[1]);
    rt_os_close(err_pipe[1]);
    t->in_fd = in_pipe[1];
    t->out_fd = out_pipe[0];
    t->err_fd = err_pipe[0];
    rt_set_nonblock(t->in_fd);
    rt_set_nonblock(t->out_fd);
    rt_set_nonblock(t->err_fd);
    bone_rt_free((int64_t)(intptr_t)envp);
    return 0;

spawn_os_err:
    bone_rt_free((int64_t)(intptr_t)envp);
    *err = rt_err_os(ctx, -r);
    return -1;
}

#endif /* BONE_LINUX */

/* Open the transport for one request. Returns 0 ok or an error
 * String in *err. */
static int rt_transport_open(RtUrl *url, uint32_t ip, const char *ctx,
                             RtTransport *t, int64_t *err) {
    rt_transport_init(t);
    t->tls = url->tls;
    if (url->tls) {
#if defined(BONE_LINUX)
        return rt_tls_spawn(url, ip, ctx, t, err);
#else
        (void)ip;
        *err = rt_err_str(ctx, "https is not supported on Windows yet "
                               "(no TLS backend); plain http works");
        return -1;
#endif
    }
    int64_t handle;
    int64_t code = rt_os_socket(RT_SOCK_TCP, &handle);
    if (code) {
        *err = rt_err_os(ctx, code);
        return -1;
    }
    code = rt_os_connect(handle, ip, url->port);
    if (code) {
        rt_os_close_socket(handle);
        *err = rt_err_os(ctx, code);
        return -1;
    }
    rt_os_set_nodelay(handle);
    rt_os_set_timeout(handle, 30000);
    t->handle = handle;
    return 0;
}

/* Write the whole request. Returns 0 ok or an error String.
 * On TLS, a child that exits early (verification failure, early
 * server close) stops the write without error here: the recv
 * side then surfaces the real failure (or the response that was
 * already drained into `pending`). */
static int64_t rt_transport_send_all(RtTransport *t, const char *buf,
                                     int64_t len, const char *ctx) {
    if (!t->tls) {
        int64_t sent = 0;
        while (sent < len) {
            int64_t n = rt_os_send(t->handle, buf + sent, len - sent);
            if (n == -4) continue; /* EINTR */
            if (n <= 0)
                return n < 0 ? rt_err_os(ctx, -n)
                             : rt_err_str(ctx, "connection closed");
            sent += n;
        }
        return 0;
    }
#if defined(BONE_LINUX)
    int64_t sent = 0;
    while (sent < len) {
        if (t->in_fd < 0) break;
        struct RtPollFd fds[3];
        int nfds = 0;
        int in_idx = nfds;
        fds[nfds].fd = (int32_t)t->in_fd;
        fds[nfds].events = RT_POLLOUT;
        fds[nfds].revents = 0;
        nfds++;
        int out_idx = -1, err_idx = -1;
        if (!t->out_eof && t->out_fd >= 0) {
            out_idx = nfds;
            fds[nfds].fd = (int32_t)t->out_fd;
            fds[nfds].events = RT_POLLIN;
            fds[nfds].revents = 0;
            nfds++;
        }
        if (!t->err_eof && t->err_fd >= 0) {
            err_idx = nfds;
            fds[nfds].fd = (int32_t)t->err_fd;
            fds[nfds].events = RT_POLLIN;
            fds[nfds].revents = 0;
            nfds++;
        }
        int64_t pr = rt_linux_poll(fds, nfds, 30000);
        if (pr == -4) continue; /* EINTR */
        if (pr == 0)
            return rt_err_str(ctx, "timed out sending the request");
        if (pr < 0) return rt_err_os(ctx, -pr);
        if (err_idx >= 0 && fds[err_idx].revents) rt_tls_drain_err(t);
        if (out_idx >= 0 && fds[out_idx].revents) {
            int64_t failure = rt_tls_drain_out(t, ctx);
            if (failure) return failure;
        }
        if (fds[in_idx].revents) {
            int64_t want = len - sent;
            if (want > 65536) want = 65536;
            int64_t n = rt_os_write_fd(t->in_fd, buf + sent, want);
            if (n > 0) {
                sent += n;
            } else if (n == -4 || n == -11) {
                continue; /* EINTR/EAGAIN */
            } else {
                /* EPIPE and friends: child is gone. Let recv
                 * report why (or deliver the drained response). */
                rt_os_close(t->in_fd);
                t->in_fd = -1;
                break;
            }
        }
    }
    /* Request fully written (or child gone): closing stdin is
     * safe with -ign_eof; the child keeps reading the socket. */
    if (t->in_fd >= 0) {
        rt_os_close(t->in_fd);
        t->in_fd = -1;
    }
    return 0;
#else
    (void)buf;
    (void)len;
    return rt_err_str(ctx, "https is not supported on Windows yet");
#endif
}

/* Read up to `len` response bytes: >0 bytes, 0 at EOF, or -1
 * with an error String in *err. A TLS connection that ends with
 * no response bytes at all is an error (verification failure,
 * refused, handshake failure), not an empty response. */
static int64_t rt_transport_recv(RtTransport *t, char *buf, int64_t len,
                                 const char *ctx, int64_t *err) {
    if (!t->tls) {
        for (;;) {
            int64_t n = rt_os_recv(t->handle, buf, len);
            if (n == -4) continue; /* EINTR */
            if (n < 0) {
                *err = rt_err_os(ctx, -n);
                return -1;
            }
            return n;
        }
    }
#if defined(BONE_LINUX)
    if (t->pending_pos < t->pending.len) {
        int64_t avail = t->pending.len - t->pending_pos;
        int64_t n = avail < len ? avail : len;
        memcpy(buf, t->pending.buf + t->pending_pos, (size_t)n);
        t->pending_pos += n;
        t->total_read += n;
        if (t->pending_pos == t->pending.len) {
            t->pending.len = 0;
            t->pending_pos = 0;
        }
        return n;
    }
    for (;;) {
        if (t->out_eof) {
            rt_tls_drain_err(t);
            if (t->total_read == 0) {
                *err = rt_tls_error(t, ctx);
                return -1;
            }
            return 0;
        }
        struct RtPollFd fds[2];
        int nfds = 0;
        int out_idx = nfds;
        fds[nfds].fd = (int32_t)t->out_fd;
        fds[nfds].events = RT_POLLIN;
        fds[nfds].revents = 0;
        nfds++;
        int err_idx = -1;
        if (!t->err_eof && t->err_fd >= 0) {
            err_idx = nfds;
            fds[nfds].fd = (int32_t)t->err_fd;
            fds[nfds].events = RT_POLLIN;
            fds[nfds].revents = 0;
            nfds++;
        }
        int64_t pr = rt_linux_poll(fds, nfds, 30000);
        if (pr == -4) continue;
        if (pr == 0) {
            *err = rt_err_str(ctx, "timed out waiting for the response");
            return -1;
        }
        if (pr < 0) {
            *err = rt_err_os(ctx, -pr);
            return -1;
        }
        if (err_idx >= 0 && fds[err_idx].revents) rt_tls_drain_err(t);
        if (fds[out_idx].revents) {
            int64_t n = rt_os_read_fd(t->out_fd, buf, len);
            if (n > 0) {
                t->total_read += n;
                return n;
            }
            if (n == 0) {
                t->out_eof = 1;
                continue;
            }
            if (n == -4 || n == -11) continue;
            if (t->total_read == 0) {
                rt_tls_drain_err(t);
                *err = rt_tls_error(t, ctx);
            } else {
                *err = rt_err_os(ctx, -n);
            }
            return -1;
        }
    }
#else
    (void)buf;
    (void)len;
    *err = rt_err_str(ctx, "https is not supported on Windows yet");
    return -1;
#endif
}

static void rt_transport_close(RtTransport *t) {
    if (!t->tls) {
        if (t->handle >= 0) rt_os_close_socket(t->handle);
        t->handle = -1;
        return;
    }
#if defined(BONE_LINUX)
    rt_tls_close_fds(t);
    if (t->pid > 0) {
        int64_t status = 0;
        int64_t r = rt_syscall6(SYS_wait4, t->pid,
                                (int64_t)(intptr_t)&status,
                                1 /* WNOHANG */, 0, 0, 0);
        if (r == 0) {
            /* Still running (e.g. response complete by framing
             * but the server kept the connection open): stop the
             * tunnel and reap it so no zombie is left behind. */
            rt_syscall3(SYS_kill, t->pid, 9 /* SIGKILL */, 0);
            for (;;) {
                r = rt_syscall6(SYS_wait4, t->pid,
                                (int64_t)(intptr_t)&status, 0, 0, 0, 0);
                if (r != -4) break; /* EINTR */
            }
        }
        t->pid = -1;
    }
    if (t->pending.buf) rt_sb_dispose(&t->pending);
    if (t->errbuf.buf) rt_sb_dispose(&t->errbuf);
#endif
}

/* One HTTP request (no redirect following). On success returns 0
 * with *status, the raw response in *response (headers+body) and
 * *header_end set; on failure returns an error String. */
static int64_t rt_http_once(const char *method, RtUrl *url,
                            const char *body, int64_t body_len,
                            const char *content_type, const char *ctx,
                            int64_t *status, RtStrBuf *response,
                            int64_t *header_end) {
    int64_t host_slot = bone_rt_str_from_bytes(
        (int64_t)(intptr_t)url->host, url->host_len);
    uint32_t ip;
    int64_t err = 0;
    if (rt_resolve_ipv4(rt_as_str(host_slot), ctx, &ip, &err) != 0)
        return err;
    RtTransport transport;
    if (rt_transport_open(url, ip, ctx, &transport, &err) != 0)
        return err;

    RtStrBuf req = {0, 0, 0};
    rt_sb_put_cstr(&req, method);
    rt_sb_put_cstr(&req, " ");
    rt_sb_putn(&req, url->path.buf, url->path.len);
    rt_sb_put_cstr(&req, " HTTP/1.1\r\nHost: ");
    rt_sb_putn(&req, url->host, url->host_len);
    if (url->port != (url->tls ? 443 : 80)) {
        rt_sb_put_cstr(&req, ":");
        int64_t p = bone_rt_int_to_string(url->port);
        rt_sb_put_str(&req, rt_as_str(p));
    }
    rt_sb_put_cstr(&req, "\r\nUser-Agent: Bone\r\nAccept: */*\r\n");
    if (body) {
        rt_sb_put_cstr(&req, "Content-Type: ");
        rt_sb_put_cstr(&req, content_type);
        rt_sb_put_cstr(&req, "\r\nContent-Length: ");
        int64_t n = bone_rt_int_to_string(body_len);
        rt_sb_put_str(&req, rt_as_str(n));
        rt_sb_put_cstr(&req, "\r\n");
    }
    rt_sb_put_cstr(&req, "Connection: close\r\n\r\n");
    if (body && body_len > 0) rt_sb_putn(&req, body, body_len);

    {
        int64_t failure = rt_transport_send_all(&transport, req.buf,
                                                req.len, ctx);
        if (req.buf) rt_sb_dispose(&req);
        if (failure) {
            rt_transport_close(&transport);
            return failure;
        }
    }

    /* Read until the body is complete by its framing, or EOF. */
    int64_t cap = (int64_t)64 * 1024 * 1024;
    int64_t content_length = -1;
    int chunked = 0;
    *header_end = -1;
    for (;;) {
        if (*header_end >= 0) {
            int64_t body_have = response->len - *header_end;
            if (chunked) {
                /* Probe without copying: chunk data is skipped by
                 * size, so this stays cheap on large bodies. */
                int done = rt_http_decode_chunked(
                    response->buf + *header_end, body_have, 0);
                if (done != 0) break;
            } else if (content_length >= 0 && body_have >= content_length) {
                break;
            }
        }
        if (response->len > cap) {
            rt_transport_close(&transport);
            return rt_err_str(ctx, "response too large (over 64 MiB)");
        }
        rt_sb_reserve(response, 16384);
        int64_t recv_err = 0;
        int64_t n = rt_transport_recv(&transport,
                                      response->buf + response->len,
                                      16384, ctx, &recv_err);
        if (n < 0) {
            rt_transport_close(&transport);
            return recv_err;
        }
        if (n == 0) break; /* EOF */
        response->len += n;
        if (*header_end < 0) {
            *header_end = rt_http_header_end(response->buf, response->len);
            if (*header_end >= 0) {
                const char *value;
                int64_t value_len;
                if (rt_http_header(response->buf, *header_end,
                                   "Content-Length", &value, &value_len)) {
                    int64_t parsed = 0;
                    int ok = value_len > 0;
                    for (int64_t i = 0; i < value_len; i++) {
                        if (value[i] < '0' || value[i] > '9') ok = 0;
                        else {
                            parsed = parsed * 10 + (value[i] - '0');
                            if (parsed > cap) ok = 0;
                        }
                    }
                    if (ok) content_length = parsed;
                }
                if (rt_http_header(response->buf, *header_end,
                                   "Transfer-Encoding", &value, &value_len) &&
                    rt_http_value_contains_ci(value, value_len, "chunked"))
                    chunked = 1;
            }
        }
    }
    rt_transport_close(&transport);

    if (*header_end < 0)
        return rt_err_str(ctx, "invalid HTTP response (no headers)");
    /* Status line: HTTP/x.y NNN ... */
    const char *data = response->buf;
    if (!rt_ci_starts_with(data, response->len, "HTTP/"))
        return rt_err_str(ctx, "invalid HTTP response (bad status line)");
    int64_t i = 0;
    while (i < *header_end && data[i] != ' ') i++;
    while (i < *header_end && data[i] == ' ') i++;
    int64_t code_value = 0;
    int digits = 0;
    while (i < *header_end && data[i] >= '0' && data[i] <= '9') {
        code_value = code_value * 10 + (data[i] - '0');
        i++;
        digits++;
    }
    if (digits != 3)
        return rt_err_str(ctx, "invalid HTTP response (bad status code)");
    *status = code_value;
    /* Remember framing for the caller via file-scope-free encoding:
     * chunked/content-length are re-derived there from headers. */
    (void)chunked;
    (void)content_length;
    return 0;
}

/* Resolve a redirect Location against the current URL, returning a
 * new URL string slot. */
static int64_t rt_http_redirect_url(RtUrl *current, const char *location,
                                    int64_t location_len) {
    RtStrBuf sb = {0, 0, 0};
    if (rt_ci_starts_with(location, location_len, "http://") ||
        rt_ci_starts_with(location, location_len, "https://")) {
        rt_sb_putn(&sb, location, location_len);
    } else if (location_len >= 2 && location[0] == '/' &&
               location[1] == '/') {
        rt_sb_put_cstr(&sb, current->tls ? "https:" : "http:");
        rt_sb_putn(&sb, location, location_len);
    } else {
        rt_sb_put_cstr(&sb, current->tls ? "https://" : "http://");
        rt_sb_putn(&sb, current->host, current->host_len);
        if (current->port_explicit) {
            rt_sb_put_cstr(&sb, ":");
            int64_t p = bone_rt_int_to_string(current->port);
            rt_sb_put_str(&sb, rt_as_str(p));
        }
        if (location_len > 0 && location[0] == '/') {
            rt_sb_putn(&sb, location, location_len);
        } else if (location_len > 0 && location[0] == '?') {
            /* Query-only: keep the path, replace the query. */
            int64_t path_len = current->path.len;
            for (int64_t i = 0; i < current->path.len; i++)
                if (current->path.buf[i] == '?') {
                    path_len = i;
                    break;
                }
            rt_sb_putn(&sb, current->path.buf, path_len);
            rt_sb_putn(&sb, location, location_len);
        } else {
            /* Relative to the current path's directory. */
            int64_t dir_len = 1;
            for (int64_t i = 0; i < current->path.len; i++) {
                if (current->path.buf[i] == '?') break;
                if (current->path.buf[i] == '/') dir_len = i + 1;
            }
            rt_sb_putn(&sb, current->path.buf, dir_len);
            rt_sb_putn(&sb, location, location_len);
        }
    }
    return rt_sb_finish(&sb);
}

static int64_t rt_http_request(const char *method_in, int64_t url_slot,
                               const char *body, int64_t body_len,
                               const char *content_type, const char *ctx,
                               int64_t out_ptr) {
    BoneString *url_str = rt_as_str(url_slot);
    if (!url_str || (int64_t)strlen(url_str->data) != url_str->len)
        return rt_err_out(out_ptr, rt_err_str(ctx, "invalid URL"));
    /* Current URL text (owned slot; replaced on redirect). */
    int64_t current_url = url_slot;
    const char *method = method_in;
    const char *send_body = body;
    int64_t send_len = body_len;
    for (int redirect = 0;; redirect++) {
        BoneString *cur = rt_as_str(current_url);
        RtUrl url;
        int64_t err = 0;
        if (rt_parse_url(cur->data, cur->len, ctx, &url, &err) != 0)
            return rt_err_out(out_ptr, err);
        RtStrBuf response = {0, 0, 0};
        int64_t status = 0;
        int64_t header_end = -1;
        int64_t failure = rt_http_once(method, &url, send_body, send_len,
                                       content_type, ctx, &status,
                                       &response, &header_end);
        if (failure) {
            if (response.buf)
                rt_sb_dispose(&response);
            rt_url_free(&url);
            return rt_err_out(out_ptr, failure);
        }
        int is_redirect = status == 301 || status == 302 ||
                          status == 303 || status == 307 || status == 308;
        const char *location;
        int64_t location_len;
        if (is_redirect &&
            rt_http_header(response.buf, header_end, "Location",
                           &location, &location_len) &&
            location_len > 0) {
            if (redirect >= 5) {
                if (response.buf)
                    rt_sb_dispose(&response);
                rt_url_free(&url);
                return rt_err_out(
                    out_ptr, rt_err_str(ctx, "too many redirects (over 5)"));
            }
            int64_t next_url =
                rt_http_redirect_url(&url, location, location_len);
            if (response.buf)
                rt_sb_dispose(&response);
            rt_url_free(&url);
            current_url = next_url;
            /* 303 always becomes GET; 301/302 turn POST into GET
             * (browser behaviour); 307/308 keep method and body. */
            if (status == 303 ||
                ((status == 301 || status == 302) &&
                 method[0] == 'P')) {
                method = "GET";
                send_body = 0;
                send_len = 0;
            }
            continue;
        }
        if (status < 200 || status > 299) {
            /* Err containing the status, with the reason phrase. */
            RtStrBuf sb = {0, 0, 0};
            rt_sb_put_cstr(&sb, "HTTP ");
            int64_t line_end = 0;
            while (line_end < header_end &&
                   response.buf[line_end] != '\n')
                line_end++;
            int64_t i = 0;
            while (i < line_end && response.buf[i] != ' ') i++;
            while (i < line_end && response.buf[i] == ' ') i++;
            int64_t phrase_end = line_end;
            if (phrase_end > i && response.buf[phrase_end - 1] == '\r')
                phrase_end--;
            rt_sb_putn(&sb, response.buf + i, phrase_end - i);
            int64_t msg = rt_sb_finish(&sb);
            if (response.buf)
                rt_sb_dispose(&response);
            rt_url_free(&url);
            return rt_err_out(out_ptr, msg);
        }
        /* Success: extract the body by its framing. */
        const char *raw_body = response.buf + header_end;
        int64_t raw_len = response.len - header_end;
        const char *value;
        int64_t value_len;
        int chunked =
            rt_http_header(response.buf, header_end, "Transfer-Encoding",
                           &value, &value_len) &&
            rt_http_value_contains_ci(value, value_len, "chunked");
        int64_t result;
        if (chunked) {
            RtStrBuf decoded = {0, 0, 0};
            int done = rt_http_decode_chunked(raw_body, raw_len, &decoded);
            if (done != 1) {
                if (decoded.buf)
                    rt_sb_dispose(&decoded);
                if (response.buf)
                    rt_sb_dispose(&response);
                rt_url_free(&url);
                return rt_err_out(
                    out_ptr,
                    rt_err_str(ctx, done < 0
                                        ? "malformed chunked response body"
                                        : "incomplete chunked response body"));
            }
            result = rt_sb_finish(&decoded);
        } else if (rt_http_header(response.buf, header_end,
                                  "Content-Length", &value, &value_len)) {
            int64_t want = 0;
            int ok = value_len > 0;
            for (int64_t i = 0; i < value_len; i++) {
                if (value[i] < '0' || value[i] > '9') ok = 0;
                else want = want * 10 + (value[i] - '0');
            }
            if (!ok || want > raw_len) {
                if (response.buf)
                    rt_sb_dispose(&response);
                rt_url_free(&url);
                return rt_err_out(
                    out_ptr,
                    rt_err_str(ctx, ok ? "incomplete response body"
                                       : "invalid Content-Length"));
            }
            result = bone_rt_str_from_bytes((int64_t)(intptr_t)raw_body,
                                            want);
        } else {
            result = bone_rt_str_from_bytes((int64_t)(intptr_t)raw_body,
                                            raw_len);
        }
        if (response.buf) rt_sb_dispose(&response);
        rt_url_free(&url);
        return rt_ok_out(out_ptr, result);
    }
}

int64_t bone_rt_net_http_get(int64_t url, int64_t out_ptr) {
    return rt_http_request("GET", url, 0, 0, 0, "net.http_get", out_ptr);
}

int64_t bone_rt_net_http_post(int64_t url, int64_t body,
                              int64_t content_type, int64_t out_ptr) {
    const char *ctx = "net.http_post";
    BoneString *ct = rt_as_str(content_type);
    if (!ct || ct->len == 0 ||
        (int64_t)strlen(ct->data) != ct->len)
        return rt_err_out(out_ptr,
                          rt_err_str(ctx, "invalid content type"));
    for (int64_t i = 0; i < ct->len; i++)
        if (ct->data[i] == '\r' || ct->data[i] == '\n')
            return rt_err_out(out_ptr,
                              rt_err_str(ctx, "invalid content type"));
    BoneString *b = rt_as_str(body);
    return rt_http_request("POST", url, b ? b->data : "",
                           b ? b->len : 0, ct->data, ctx, out_ptr);
}

/* ------------------------------------------------------------------ */
/* JSON                                                                */
/* ------------------------------------------------------------------ */
/* Node: { kind, i, f, p } — see the layout comment at the top.
 * Parse is strict RFC 8259 (no trailing commas, no comments, control
 * characters in strings must be escaped, \u escapes must form valid
 * scalar values). Nesting deeper than 256 is an error, not a crash.
 * Numbers without fraction/exponent that fit in int64 become Int
 * nodes; everything else numeric becomes Float. Duplicate object
 * keys: last one wins. */

#define RT_JSON_MAX_DEPTH 256

static BoneJson *rt_as_json(int64_t v) { return (BoneJson *)(intptr_t)v; }

static int64_t rt_json_new_node(int64_t kind) {
    BoneJson *n = (BoneJson *)(intptr_t)bone_rt_alloc(sizeof(BoneJson));
    n->kind = kind;
    n->i = 0;
    n->f = 0.0;
    n->p = 0;
    return (int64_t)(intptr_t)n;
}

int64_t bone_rt_json_null(void) { return rt_json_new_node(BONE_JSON_NULL); }
int64_t bone_rt_json_bool(int64_t b) {
    int64_t n = rt_json_new_node(BONE_JSON_BOOL);
    rt_as_json(n)->i = b ? 1 : 0;
    return n;
}
int64_t bone_rt_json_int(int64_t i) {
    int64_t n = rt_json_new_node(BONE_JSON_INT);
    rt_as_json(n)->i = i;
    return n;
}
int64_t bone_rt_json_float(int64_t bits) {
    int64_t n = rt_json_new_node(BONE_JSON_FLOAT);
    rt_as_json(n)->f = rt_bits_to_double(bits);
    return n;
}
int64_t bone_rt_json_string(int64_t s) {
    int64_t n = rt_json_new_node(BONE_JSON_STRING);
    rt_as_json(n)->p = (void *)(intptr_t)s;
    return n;
}
int64_t bone_rt_json_array(int64_t vec_of_nodes) {
    int64_t n = rt_json_new_node(BONE_JSON_ARRAY);
    rt_as_json(n)->p = (void *)(intptr_t)vec_of_nodes;
    return n;
}
int64_t bone_rt_json_object(int64_t map) {
    int64_t n = rt_json_new_node(BONE_JSON_OBJECT);
    rt_as_json(n)->p = (void *)(intptr_t)map;
    return n;
}

typedef struct RtJsonParser {
    const char *data;
    int64_t     len;
    int64_t     pos;
    int         depth;
} RtJsonParser;

static void rt_json_skip_ws(RtJsonParser *p) {
    while (p->pos < p->len) {
        char c = p->data[p->pos];
        if (c == ' ' || c == '\t' || c == '\n' || c == '\r') p->pos++;
        else break;
    }
}
static int rt_json_peek(RtJsonParser *p) {
    return p->pos < p->len ? (unsigned char)p->data[p->pos] : -1;
}
static int rt_json_expect(RtJsonParser *p, const char *word) {
    int64_t n = (int64_t)strlen(word);
    if (p->pos + n > p->len) return 0;
    if (memcmp(p->data + p->pos, word, (size_t)n) != 0) return 0;
    p->pos += n;
    return 1;
}

static int rt_hex_digit(char c) {
    if (c >= '0' && c <= '9') return c - '0';
    if (c >= 'a' && c <= 'f') return c - 'a' + 10;
    if (c >= 'A' && c <= 'F') return c - 'A' + 10;
    return -1;
}
/* Parse exactly 4 hex digits at pos; -1 on error. */
static int64_t rt_json_hex4(RtJsonParser *p) {
    if (p->pos + 4 > p->len) return -1;
    int64_t v = 0;
    for (int i = 0; i < 4; i++) {
        int d = rt_hex_digit(p->data[p->pos + i]);
        if (d < 0) return -1;
        v = v * 16 + d;
    }
    p->pos += 4;
    return v;
}

/* Parse a JSON string starting at the opening quote.
 * Returns a String slot, or 0 on error. */
static int64_t rt_json_parse_string(RtJsonParser *p) {
    if (rt_json_peek(p) != '"') return 0;
    p->pos++;
    RtStrBuf sb = {0, 0, 0};
    for (;;) {
        if (p->pos >= p->len) goto fail;
        unsigned char c = (unsigned char)p->data[p->pos++];
        if (c == '"') break;
        if (c < 0x20) goto fail; /* unescaped control character */
        if (c != '\\') {
            rt_sb_putc(&sb, (char)c);
            continue;
        }
        if (p->pos >= p->len) goto fail;
        char esc = p->data[p->pos++];
        switch (esc) {
            case '"':  rt_sb_putc(&sb, '"');  break;
            case '\\': rt_sb_putc(&sb, '\\'); break;
            case '/':  rt_sb_putc(&sb, '/');  break;
            case 'b':  rt_sb_putc(&sb, '\b'); break;
            case 'f':  rt_sb_putc(&sb, '\f'); break;
            case 'n':  rt_sb_putc(&sb, '\n'); break;
            case 'r':  rt_sb_putc(&sb, '\r'); break;
            case 't':  rt_sb_putc(&sb, '\t'); break;
            case 'u': {
                int64_t cp = rt_json_hex4(p);
                if (cp < 0) goto fail;
                if (cp >= 0xD800 && cp <= 0xDBFF) {
                    /* High surrogate: a low one must follow. */
                    if (p->pos + 2 > p->len ||
                        p->data[p->pos] != '\\' ||
                        p->data[p->pos + 1] != 'u')
                        goto fail;
                    p->pos += 2;
                    int64_t lo = rt_json_hex4(p);
                    if (lo < 0xDC00 || lo > 0xDFFF) goto fail;
                    cp = 0x10000 + ((cp - 0xD800) << 10) + (lo - 0xDC00);
                } else if (cp >= 0xDC00 && cp <= 0xDFFF) {
                    goto fail; /* lone low surrogate */
                }
                char enc[4];
                int n = rt_utf8_encode(cp, enc);
                rt_sb_putn(&sb, enc, n);
                break;
            }
            default: goto fail;
        }
    }
    return rt_sb_finish(&sb);
fail:
    if (sb.buf) rt_sb_dispose(&sb);
    return 0;
}

/* Parse a JSON number. Grammar is validated here; the value comes
 * from parse_int / parse_float on the token text. */
static int64_t rt_json_parse_number(RtJsonParser *p, int *ok) {
    int64_t start = p->pos;
    *ok = 0;
    if (rt_json_peek(p) == '-') p->pos++;
    int c = rt_json_peek(p);
    if (c == '0') {
        p->pos++;
    } else if (c >= '1' && c <= '9') {
        while (rt_json_peek(p) >= '0' && rt_json_peek(p) <= '9') p->pos++;
    } else {
        return 0;
    }
    int is_float = 0;
    if (rt_json_peek(p) == '.') {
        is_float = 1;
        p->pos++;
        if (!(rt_json_peek(p) >= '0' && rt_json_peek(p) <= '9')) return 0;
        while (rt_json_peek(p) >= '0' && rt_json_peek(p) <= '9') p->pos++;
    }
    c = rt_json_peek(p);
    if (c == 'e' || c == 'E') {
        is_float = 1;
        p->pos++;
        c = rt_json_peek(p);
        if (c == '+' || c == '-') p->pos++;
        if (!(rt_json_peek(p) >= '0' && rt_json_peek(p) <= '9')) return 0;
        while (rt_json_peek(p) >= '0' && rt_json_peek(p) <= '9') p->pos++;
    }
    int64_t token = bone_rt_str_from_bytes(
        (int64_t)(intptr_t)(p->data + start), p->pos - start);
    int64_t node;
    if (!is_float) {
        int64_t v = 0;
        if (bone_rt_parse_int(token, (int64_t)(intptr_t)&v) == 0) {
            bone_rt_free(token);
            *ok = 1;
            return bone_rt_json_int(v);
        }
        /* Too big for int64: fall through to float. */
    }
    int64_t bits = 0;
    int64_t err = bone_rt_parse_float(token, (int64_t)(intptr_t)&bits);
    bone_rt_free(token);
    if (err != 0) return 0;
    node = bone_rt_json_float(bits);
    *ok = 1;
    return node;
}

static int64_t rt_json_parse_value(RtJsonParser *p, int *ok);

static int64_t rt_json_parse_array(RtJsonParser *p, int *ok) {
    *ok = 0;
    p->pos++; /* '[' */
    int64_t vec = bone_rt_vec_new(8);
    rt_json_skip_ws(p);
    if (rt_json_peek(p) == ']') {
        p->pos++;
        *ok = 1;
        return bone_rt_json_array(vec);
    }
    for (;;) {
        int elem_ok;
        int64_t elem = rt_json_parse_value(p, &elem_ok);
        if (!elem_ok) return 0;
        bone_rt_vec_push(vec, elem);
        rt_json_skip_ws(p);
        int c = rt_json_peek(p);
        if (c == ',') { p->pos++; continue; }
        if (c == ']') { p->pos++; break; }
        return 0;
    }
    *ok = 1;
    return bone_rt_json_array(vec);
}

static int64_t rt_json_parse_object(RtJsonParser *p, int *ok) {
    *ok = 0;
    p->pos++; /* '{' */
    int64_t map = bone_rt_map_new(1);
    rt_json_skip_ws(p);
    if (rt_json_peek(p) == '}') {
        p->pos++;
        *ok = 1;
        return bone_rt_json_object(map);
    }
    for (;;) {
        rt_json_skip_ws(p);
        int64_t key = rt_json_parse_string(p);
        if (!key) return 0;
        rt_json_skip_ws(p);
        if (rt_json_peek(p) != ':') return 0;
        p->pos++;
        int val_ok;
        int64_t val = rt_json_parse_value(p, &val_ok);
        if (!val_ok) return 0;
        bone_rt_map_set(map, key, val);
        rt_json_skip_ws(p);
        int c = rt_json_peek(p);
        if (c == ',') { p->pos++; continue; }
        if (c == '}') { p->pos++; break; }
        return 0;
    }
    *ok = 1;
    return bone_rt_json_object(map);
}

static int64_t rt_json_parse_value(RtJsonParser *p, int *ok) {
    *ok = 0;
    if (++p->depth > RT_JSON_MAX_DEPTH) return 0;
    rt_json_skip_ws(p);
    int c = rt_json_peek(p);
    int64_t node = 0;
    if (c == '{') {
        node = rt_json_parse_object(p, ok);
    } else if (c == '[') {
        node = rt_json_parse_array(p, ok);
    } else if (c == '"') {
        int64_t s = rt_json_parse_string(p);
        if (s) {
            node = bone_rt_json_string(s);
            *ok = 1;
        }
    } else if (c == 't') {
        if (rt_json_expect(p, "true")) {
            node = bone_rt_json_bool(1);
            *ok = 1;
        }
    } else if (c == 'f') {
        if (rt_json_expect(p, "false")) {
            node = bone_rt_json_bool(0);
            *ok = 1;
        }
    } else if (c == 'n') {
        if (rt_json_expect(p, "null")) {
            node = bone_rt_json_null();
            *ok = 1;
        }
    } else if (c == '-' || (c >= '0' && c <= '9')) {
        node = rt_json_parse_number(p, ok);
    }
    p->depth--;
    return node;
}

/* 0 ok / 1 err. On error *out_node_ptr is 0. Trailing non-whitespace
 * after the value is an error. */
int64_t bone_rt_json_parse(int64_t s, int64_t out_node_ptr) {
    if (out_node_ptr) *(int64_t *)(intptr_t)out_node_ptr = 0;
    BoneString *str = rt_as_str(s);
    RtJsonParser p;
    p.data = str ? str->data : "";
    p.len = str ? str->len : 0;
    p.pos = 0;
    p.depth = 0;
    int ok;
    int64_t node = rt_json_parse_value(&p, &ok);
    if (!ok) return 1;
    rt_json_skip_ws(&p);
    if (p.pos != p.len) return 1;
    if (out_node_ptr) *(int64_t *)(intptr_t)out_node_ptr = node;
    return 0;
}

static void rt_json_escape_into(RtStrBuf *sb, BoneString *s) {
    static const char hex[] = "0123456789abcdef";
    rt_sb_putc(sb, '"');
    int64_t len = s ? s->len : 0;
    for (int64_t i = 0; i < len; i++) {
        unsigned char c = (unsigned char)s->data[i];
        switch (c) {
            case '"':  rt_sb_put_cstr(sb, "\\\""); break;
            case '\\': rt_sb_put_cstr(sb, "\\\\"); break;
            case '\b': rt_sb_put_cstr(sb, "\\b");  break;
            case '\f': rt_sb_put_cstr(sb, "\\f");  break;
            case '\n': rt_sb_put_cstr(sb, "\\n");  break;
            case '\r': rt_sb_put_cstr(sb, "\\r");  break;
            case '\t': rt_sb_put_cstr(sb, "\\t");  break;
            default:
                if (c < 0x20) {
                    char esc[6] = {'\\', 'u', '0', '0',
                                   hex[c >> 4], hex[c & 15]};
                    rt_sb_putn(sb, esc, 6);
                } else {
                    rt_sb_putc(sb, (char)c);
                }
        }
    }
    rt_sb_putc(sb, '"');
}

static void rt_json_stringify_into(RtStrBuf *sb, BoneJson *node,
                                   int depth) {
    if (depth > RT_JSON_MAX_DEPTH)
        bone_rt_panic_cstr("json nesting too deep to stringify");
    if (!node) {
        rt_sb_put_cstr(sb, "null");
        return;
    }
    switch (node->kind) {
        case BONE_JSON_NULL:
            rt_sb_put_cstr(sb, "null");
            break;
        case BONE_JSON_BOOL:
            rt_sb_put_cstr(sb, node->i ? "true" : "false");
            break;
        case BONE_JSON_INT: {
            int64_t s = bone_rt_int_to_string(node->i);
            rt_sb_put_str(sb, rt_as_str(s));
            bone_rt_free(s);
            break;
        }
        case BONE_JSON_FLOAT: {
            /* JSON has no inf/NaN: they stringify as null, matching
             * JSON.stringify. Finite values use float_to_string,
             * whose output is always a valid JSON number. */
            if (rt_is_nan(node->f) || rt_is_inf(node->f)) {
                rt_sb_put_cstr(sb, "null");
            } else {
                int64_t s = bone_rt_float_to_string(
                    rt_double_to_bits(node->f));
                rt_sb_put_str(sb, rt_as_str(s));
                bone_rt_free(s);
            }
            break;
        }
        case BONE_JSON_STRING:
            rt_json_escape_into(sb, (BoneString *)node->p);
            break;
        case BONE_JSON_ARRAY: {
            BoneVec *v = (BoneVec *)node->p;
            rt_sb_putc(sb, '[');
            int64_t n = v ? v->len : 0;
            for (int64_t i = 0; i < n; i++) {
                if (i) rt_sb_putc(sb, ',');
                rt_json_stringify_into(sb, rt_as_json(v->items[i]),
                                       depth + 1);
            }
            rt_sb_putc(sb, ']');
            break;
        }
        case BONE_JSON_OBJECT: {
            BoneMap *m = (BoneMap *)node->p;
            rt_sb_putc(sb, '{');
            int first = 1;
            int64_t cap = m ? m->cap : 0;
            for (int64_t i = 0; i < cap; i++) {
                if (m->state[i] != 1) continue;
                if (!first) rt_sb_putc(sb, ',');
                first = 0;
                rt_json_escape_into(sb, rt_as_str(m->keys[i]));
                rt_sb_putc(sb, ':');
                rt_json_stringify_into(sb, rt_as_json(m->vals[i]),
                                       depth + 1);
            }
            rt_sb_putc(sb, '}');
            break;
        }
        default:
            rt_sb_put_cstr(sb, "null");
            break;
    }
}

int64_t bone_rt_json_stringify(int64_t node) {
    RtStrBuf sb = {0, 0, 0};
    rt_json_stringify_into(&sb, rt_as_json(node), 0);
    return rt_sb_finish(&sb);
}

int64_t bone_rt_json_kind(int64_t node) {
    return node ? rt_as_json(node)->kind : BONE_JSON_NULL;
}

static void rt_set_found(int64_t found_ptr, int found) {
    if (found_ptr) *(int64_t *)(intptr_t)found_ptr = found;
}

/* Int node -> value. Float node with an integral value in int64
 * range -> that integer. Anything else: found=0, return 0. */
int64_t bone_rt_json_as_int(int64_t node, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (n && n->kind == BONE_JSON_INT) {
        rt_set_found(found_ptr, 1);
        return n->i;
    }
    if (n && n->kind == BONE_JSON_FLOAT &&
        n->f >= -9223372036854775808.0 && n->f < 9223372036854775808.0) {
        int64_t v = (int64_t)n->f;
        if ((double)v == n->f) {
            rt_set_found(found_ptr, 1);
            return v;
        }
    }
    rt_set_found(found_ptr, 0);
    return 0;
}

/* Float node -> bits. Int node -> converted to float bits. */
int64_t bone_rt_json_as_float_bits(int64_t node, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (n && n->kind == BONE_JSON_FLOAT) {
        rt_set_found(found_ptr, 1);
        return rt_double_to_bits(n->f);
    }
    if (n && n->kind == BONE_JSON_INT) {
        rt_set_found(found_ptr, 1);
        return rt_double_to_bits((double)n->i);
    }
    rt_set_found(found_ptr, 0);
    return 0;
}

int64_t bone_rt_json_as_bool(int64_t node, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (n && n->kind == BONE_JSON_BOOL) {
        rt_set_found(found_ptr, 1);
        return n->i ? 1 : 0;
    }
    rt_set_found(found_ptr, 0);
    return 0;
}

int64_t bone_rt_json_as_string(int64_t node, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (n && n->kind == BONE_JSON_STRING) {
        rt_set_found(found_ptr, 1);
        return (int64_t)(intptr_t)n->p;
    }
    rt_set_found(found_ptr, 0);
    return bone_rt_str_from_cstr("");
}

/* Object member access. Non-object / missing key: found=0, return 0. */
int64_t bone_rt_json_get(int64_t node, int64_t key, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (!n || n->kind != BONE_JSON_OBJECT) {
        rt_set_found(found_ptr, 0);
        return 0;
    }
    return bone_rt_map_get((int64_t)(intptr_t)n->p, key, found_ptr);
}

/* Array element access. Non-array / out of range: found=0, return 0. */
int64_t bone_rt_json_at(int64_t node, int64_t idx, int64_t found_ptr) {
    BoneJson *n = rt_as_json(node);
    if (!n || n->kind != BONE_JSON_ARRAY) {
        rt_set_found(found_ptr, 0);
        return 0;
    }
    BoneVec *v = (BoneVec *)n->p;
    if (!v || idx < 0 || idx >= v->len) {
        rt_set_found(found_ptr, 0);
        return 0;
    }
    rt_set_found(found_ptr, 1);
    return v->items[idx];
}

/* Length for array/object/string (byte length); -1 for other kinds. */
int64_t bone_rt_json_len(int64_t node) {
    BoneJson *n = rt_as_json(node);
    if (!n) return -1;
    switch (n->kind) {
        case BONE_JSON_ARRAY:
            return n->p ? ((BoneVec *)n->p)->len : 0;
        case BONE_JSON_OBJECT:
            return n->p ? ((BoneMap *)n->p)->len : 0;
        case BONE_JSON_STRING:
            return n->p ? ((BoneString *)n->p)->len : 0;
        default:
            return -1;
    }
}

/* ------------------------------------------------------------------ */
/* Time                                                                */
/* ------------------------------------------------------------------ */

int64_t bone_rt_time_now_ms(void) {
#if defined(BONE_LINUX)
    /* clock_gettime(CLOCK_REALTIME, &ts) */
    int64_t ts[2] = {0, 0};
    rt_syscall3(SYS_clock_gettime, 0, (int64_t)(intptr_t)ts, 0);
    return ts[0] * 1000 + ts[1] / 1000000;
#else
    uint64_t ft = 0;
    GetSystemTimeAsFileTime(&ft);
    /* FILETIME: 100ns ticks since 1601-01-01. Unix epoch offset is
     * 11644473600000 ms. */
    return (int64_t)(ft / 10000ull) - 11644473600000ll;
#endif
}

int64_t bone_rt_sleep_ms(int64_t ms) {
    if (ms <= 0) return 0;
#if defined(BONE_LINUX)
    int64_t req[2];
    req[0] = ms / 1000;
    req[1] = (ms % 1000) * 1000000;
    for (;;) {
        int64_t rem[2] = {0, 0};
        int64_t r = rt_syscall3(SYS_nanosleep,
                                (int64_t)(intptr_t)req,
                                (int64_t)(intptr_t)rem, 0);
        if (r == 0) break;
        if (r != -4) break; /* not EINTR: give up quietly */
        req[0] = rem[0];
        req[1] = rem[1];
    }
#else
    while (ms > 0) {
        /* Sleep(0xFFFFFFFF) means "forever": never pass it. */
        rt_dword chunk = ms > 0xfffffffeLL ? 0xfffffffeu : (rt_dword)ms;
        Sleep(chunk);
        ms -= chunk;
    }
#endif
    return 0;
}

/* Format epoch milliseconds as "YYYY-MM-DD HH:MM:SS" in UTC.
 * Civil-from-days algorithm (Howard Hinnant's, public domain math).
 * Years outside 0000..9999 print with a sign / more digits. */
int64_t bone_rt_time_format(int64_t ms) {
    int64_t days = ms / 86400000;
    int64_t rem = ms % 86400000;
    if (rem < 0) { rem += 86400000; days--; }
    int64_t hour = rem / 3600000;
    int64_t minute = (rem % 3600000) / 60000;
    int64_t second = (rem % 60000) / 1000;

    int64_t z = days + 719468;
    int64_t era = (z >= 0 ? z : z - 146096) / 146097;
    int64_t doe = z - era * 146097;                        /* [0, 146096] */
    int64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    int64_t y = yoe + era * 400;
    int64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    int64_t mp = (5 * doy + 2) / 153;                     /* [0, 11] */
    int64_t day = doy - (153 * mp + 2) / 5 + 1;           /* [1, 31] */
    int64_t month = mp + (mp < 10 ? 3 : -9);              /* [1, 12] */
    if (month <= 2) y++;

    RtStrBuf sb = {0, 0, 0};
    if (y < 0) {
        rt_sb_putc(&sb, '-');
        y = -y;
    }
    /* Year, zero-padded to at least 4 digits. */
    {
        char ybuf[24];
        int pos = 24;
        int64_t v = y;
        if (v == 0) ybuf[--pos] = '0';
        while (v) {
            ybuf[--pos] = (char)('0' + v % 10);
            v /= 10;
        }
        while (24 - pos < 4) ybuf[--pos] = '0';
        rt_sb_putn(&sb, ybuf + pos, 24 - pos);
    }
    char tail[16];
    tail[0] = '-';
    tail[1] = (char)('0' + month / 10);
    tail[2] = (char)('0' + month % 10);
    tail[3] = '-';
    tail[4] = (char)('0' + day / 10);
    tail[5] = (char)('0' + day % 10);
    tail[6] = ' ';
    tail[7] = (char)('0' + hour / 10);
    tail[8] = (char)('0' + hour % 10);
    tail[9] = ':';
    tail[10] = (char)('0' + minute / 10);
    tail[11] = (char)('0' + minute % 10);
    tail[12] = ':';
    tail[13] = (char)('0' + second / 10);
    tail[14] = (char)('0' + second % 10);
    rt_sb_putn(&sb, tail, 15);
    return rt_sb_finish(&sb);
}

/* ------------------------------------------------------------------ */
/* Random: xorshift64*                                                 */
/* ------------------------------------------------------------------ */
/* state 0 means "not seeded yet": the first draw (or seed(0)) seeds
 * from the OS. seed(n != 0) is fully deterministic across platforms:
 *   x ^= x >> 12; x ^= x << 25; x ^= x >> 27;
 *   return x * 2685821657736338717;
 * This is a fast PRNG, NOT cryptographically secure. */

static uint64_t g_rng_state;

static uint64_t rt_rng_system_seed(void) {
    uint64_t seed = 0;
#if defined(BONE_LINUX)
    int64_t r = rt_syscall3(SYS_getrandom, (int64_t)(intptr_t)&seed,
                            8, 0);
    if (r != 8 || seed == 0) {
        int64_t pid = rt_syscall1(SYS_getpid, 0);
        seed = (uint64_t)bone_rt_time_now_ms() * 0x9e3779b97f4a7c15ull ^
               ((uint64_t)pid << 32) ^
               (uint64_t)(intptr_t)&seed;
    }
#else
    uint64_t ft = 0;
    GetSystemTimeAsFileTime(&ft);
    seed = ft * 0x9e3779b97f4a7c15ull ^
           ((uint64_t)GetCurrentProcessId() << 32) ^
           (uint64_t)(intptr_t)&seed;
#endif
    if (seed == 0) seed = 0x2545F4914F6CDD1Dull;
    return seed;
}

int64_t bone_rt_random_seed(int64_t seed) {
    rt_lock(&g_rng_lock);
    g_rng_state = seed == 0 ? 0 : (uint64_t)seed;
    rt_unlock(&g_rng_lock);
    return 0;
}

int64_t bone_rt_random_next(void) {
    rt_lock(&g_rng_lock);
    if (g_rng_state == 0) g_rng_state = rt_rng_system_seed();
    uint64_t x = g_rng_state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    g_rng_state = x;
    rt_unlock(&g_rng_lock);
    return (int64_t)(x * 2685821657736338717ull);
}

/* Uniform in [lo, hi). Panics on an empty range. Rejection sampling
 * keeps the result unbiased for any span. */
int64_t bone_rt_random_range(int64_t lo, int64_t hi_exclusive) {
    if (hi_exclusive <= lo)
        bone_rt_panic_cstr("random range is empty");
    uint64_t span = (uint64_t)hi_exclusive - (uint64_t)lo;
    uint64_t threshold = (uint64_t)(0 - span) % span;
    uint64_t r;
    do {
        r = (uint64_t)bone_rt_random_next();
    } while (r < threshold);
    return (int64_t)((uint64_t)lo + r % span);
}

/* ------------------------------------------------------------------ */
/* Math (no libm)                                                      */
/* ------------------------------------------------------------------ */
/* Polynomial / range-reduction implementations. Accuracy is about
 * 1e-12 relative or better for ordinary arguments (sqrt/floor/ceil/
 * round are exact). sin/cos/tan reduction loses accuracy for huge
 * arguments (|x| >> 1e6), as with any Cody-Waite reduction. */

static double rt_d_abs(double x) {
    return rt_bits_to_double(rt_double_to_bits(x) &
                             (int64_t)0x7fffffffffffffffull);
}

static double rt_d_floor(double x) {
    if (rt_is_nan(x) || rt_is_inf(x) || x == 0.0) return x;
    if (rt_d_abs(x) >= 4503599627370496.0) return x; /* >= 2^52: integral */
    int64_t i = (int64_t)x; /* truncates toward zero */
    double d = (double)i;
    if (x < 0.0 && d != x) d -= 1.0;
    return d;
}
static double rt_d_ceil(double x) {
    if (rt_is_nan(x) || rt_is_inf(x) || x == 0.0) return x;
    if (rt_d_abs(x) >= 4503599627370496.0) return x;
    int64_t i = (int64_t)x;
    double d = (double)i;
    if (x > 0.0 && d != x) d += 1.0;
    return d;
}
static double rt_d_round(double x) {
    /* Half away from zero (like Rust f64::round). */
    if (rt_is_nan(x) || rt_is_inf(x) || x == 0.0) return x;
    double r = x >= 0.0 ? rt_d_floor(x + 0.5) : rt_d_ceil(x - 0.5);
    if (r == 0.0 && x < 0.0) return -0.0;
    return r;
}

/* x = m * 2^e with m in [1, 2). Handles subnormals. x must be
 * finite and non-zero; sign is preserved in m. */
static double rt_d_frexp(double x, int *e_out) {
    uint64_t bits = (uint64_t)rt_double_to_bits(x);
    int e = (int)((bits >> 52) & 0x7ff);
    if (e == 0) {
        /* Subnormal: scale into normal range and retry. */
        double scaled = x * 18446744073709551616.0; /* 2^64 */
        double m = rt_d_frexp(scaled, e_out);
        *e_out -= 64;
        return m;
    }
    *e_out = e - 1023;
    bits = (bits & 0x800fffffffffffffull) | (1023ull << 52);
    return rt_bits_to_double((int64_t)bits);
}
/* m * 2^e, splitting e so intermediate factors stay finite. */
static double rt_d_ldexp(double m, int e) {
    while (e > 1023) {
        m *= rt_bits_to_double((int64_t)(2046ull << 52)); /* 2^1023 */
        e -= 1023;
        if (rt_is_inf(m) || m == 0.0) return m;
    }
    while (e < -1022) {
        m *= rt_bits_to_double((int64_t)(1ull << 52)); /* 2^-1022 */
        e += 1022;
        if (m == 0.0) return m;
    }
    uint64_t factor = (uint64_t)(e + 1023) << 52;
    return m * rt_bits_to_double((int64_t)factor);
}

static double rt_d_sqrt(double x) {
    if (rt_is_nan(x)) return x;
    if (x < 0.0) return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    if (x == 0.0 || rt_is_inf(x)) return x;
    int e;
    double m = rt_d_frexp(x, &e);       /* m in [1,2) */
    if (e & 1) { m *= 2.0; e--; }       /* m in [1,4), e even */
    /* Newton from a linear guess; 6 iterations is far past double
     * precision for m in [1,4). */
    double y = 0.5 * (1.0 + m);
    for (int i = 0; i < 6; i++) y = 0.5 * (y + m / y);
    /* One correction step in the right direction for exactness on
     * perfect squares. */
    if (y * y > m) {
        double y2 = 0.5 * (y + m / y);
        if (y2 * y2 <= m || rt_d_abs(y2 * y2 - m) < rt_d_abs(y * y - m))
            y = y2;
    }
    return rt_d_ldexp(y, e / 2);
}

static double rt_d_exp(double x) {
    if (rt_is_nan(x)) return x;
    if (x > 709.782712893384)  /* > ln(DBL_MAX) */
        return rt_bits_to_double((int64_t)0x7ff0000000000000ull);
    if (x < -745.1332191019411) /* below smallest subnormal */
        return 0.0;
    /* k = round(x / ln2); r = x - k*ln2 in [-0.35, 0.35]. */
    static const double ln2_hi = 6.93147180369123816490e-01;
    static const double ln2_lo = 1.90821492927058770002e-10;
    double k = rt_d_round(x * 1.4426950408889634); /* 1/ln2 */
    double r = x - k * ln2_hi - k * ln2_lo;
    /* Taylor: exp(r) = 1 + r + r^2/2! + ... r^13/13! */
    double sum = 1.0;
    double term = 1.0;
    for (int i = 1; i <= 13; i++) {
        term *= r / (double)i;
        sum += term;
    }
    return rt_d_ldexp(sum, (int)k);
}

static double rt_d_log(double x) {
    if (rt_is_nan(x)) return x;
    if (x < 0.0) return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    if (x == 0.0)
        return rt_bits_to_double((int64_t)0xfff0000000000000ull);
    if (rt_is_inf(x)) return x;
    int e;
    double m = rt_d_frexp(x, &e);        /* m in [1,2) */
    /* Centre m in [sqrt(1/2), sqrt(2)) for a fast atanh series. */
    if (m > 1.4142135623730951) { m *= 0.5; e++; }
    double z = (m - 1.0) / (m + 1.0);    /* |z| <= 0.1716 */
    double z2 = z * z;
    double sum = 0.0;
    double term = z;
    for (int i = 1; i <= 19; i += 2) {
        sum += term / (double)i;
        term *= z2;
    }
    static const double ln2 = 0.693147180559945309417232121458;
    return (double)e * ln2 + 2.0 * sum;
}

static int rt_d_is_integer(double x) {
    return rt_d_abs(x) >= 4503599627370496.0 || x == rt_d_floor(x);
}

static double rt_d_pow(double x, double y) {
    if (y == 0.0) return 1.0;            /* even pow(NaN, 0) */
    if (x == 1.0) return 1.0;            /* even pow(1, NaN) */
    if (rt_is_nan(x) || rt_is_nan(y))
        return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    /* Integer exponents: binary exponentiation, exact for the
     * multiplications themselves, correct sign for negative bases. */
    if (rt_d_is_integer(y) && rt_d_abs(y) <= 9007199254740992.0) {
        int64_t n = (int64_t)y;
        int neg = n < 0;
        uint64_t e = neg ? (uint64_t)(-(n + 1)) + 1 : (uint64_t)n;
        double result = 1.0;
        double base = x;
        while (e) {
            if (e & 1) result *= base;
            e >>= 1;
            if (e) base *= base;
        }
        return neg ? 1.0 / result : result;
    }
    if (x < 0.0)
        return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    if (x == 0.0) {
        /* 0^positive = 0 (sign: -0 with odd integer handled above),
         * 0^negative = +inf. */
        return y > 0.0 ? 0.0
                       : rt_bits_to_double((int64_t)0x7ff0000000000000ull);
    }
    if (rt_is_inf(y)) {
        double ax = rt_d_abs(x);
        if (ax == 1.0)
            return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
        int big = ax > 1.0;
        if (y > 0.0)
            return big ? rt_bits_to_double((int64_t)0x7ff0000000000000ull)
                       : 0.0;
        return big ? 0.0
                   : rt_bits_to_double((int64_t)0x7ff0000000000000ull);
    }
    if (rt_is_inf(x)) {
        return y > 0.0 ? x : 0.0; /* x is +inf here (neg handled) */
    }
    return rt_d_exp(y * rt_d_log(x));
}

/* Reduce x modulo pi/2: returns r in [-pi/4, pi/4] and quadrant
 * k mod 4 in *quad. Cody-Waite with a split pi/2. */
static double rt_d_reduce_pio2(double x, int *quad) {
    static const double pio2 = 1.57079632679489661923132169164;
    /* pio2 with low 32 mantissa bits zeroed, so k*hi is exact for
     * |k| up to about 2^32. */
    int64_t hi_bits = rt_double_to_bits(pio2) &
                      (int64_t)0xffffffff00000000ull;
    double hi = rt_bits_to_double(hi_bits);
    double lo = pio2 - hi;
    /* True pi/2 minus the double nearest pi/2. */
    static const double pio2_err = 6.12323399573676603587e-17;
    double k = rt_d_round(x * 0.63661977236758134308); /* 2/pi */
    double r = x - k * hi;
    r -= k * lo;
    r -= k * pio2_err;
    int64_t ki = (int64_t)k; /* |x| huge: k may overflow; see README */
    *quad = (int)(((ki % 4) + 4) % 4);
    return r;
}

static double rt_d_sin_poly(double r) {
    /* Taylor on [-pi/4, pi/4] through r^17. */
    double r2 = r * r;
    double sum = r;
    double term = r;
    for (int i = 1; i <= 8; i++) {
        term *= -r2 / (double)((2 * i) * (2 * i + 1));
        sum += term;
    }
    return sum;
}
static double rt_d_cos_poly(double r) {
    double r2 = r * r;
    double sum = 1.0;
    double term = 1.0;
    for (int i = 1; i <= 9; i++) {
        term *= -r2 / (double)((2 * i - 1) * (2 * i));
        sum += term;
    }
    return sum;
}

static double rt_d_sin(double x) {
    if (rt_is_nan(x) || rt_is_inf(x))
        return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    int quad;
    double r = rt_d_reduce_pio2(x, &quad);
    switch (quad) {
        case 0:  return rt_d_sin_poly(r);
        case 1:  return rt_d_cos_poly(r);
        case 2:  return -rt_d_sin_poly(r);
        default: return -rt_d_cos_poly(r);
    }
}
static double rt_d_cos(double x) {
    if (rt_is_nan(x) || rt_is_inf(x))
        return rt_bits_to_double((int64_t)0x7ff8000000000000ull);
    int quad;
    double r = rt_d_reduce_pio2(x, &quad);
    switch (quad) {
        case 0:  return rt_d_cos_poly(r);
        case 1:  return -rt_d_sin_poly(r);
        case 2:  return -rt_d_cos_poly(r);
        default: return rt_d_sin_poly(r);
    }
}

int64_t bone_rt_math_sqrt(int64_t bits) {
    return rt_double_to_bits(rt_d_sqrt(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_pow(int64_t a_bits, int64_t b_bits) {
    return rt_double_to_bits(rt_d_pow(rt_bits_to_double(a_bits),
                                      rt_bits_to_double(b_bits)));
}
int64_t bone_rt_math_sin(int64_t bits) {
    return rt_double_to_bits(rt_d_sin(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_cos(int64_t bits) {
    return rt_double_to_bits(rt_d_cos(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_tan(int64_t bits) {
    double x = rt_bits_to_double(bits);
    if (rt_is_nan(x) || rt_is_inf(x))
        return (int64_t)0x7ff8000000000000ull;
    int quad;
    double r = rt_d_reduce_pio2(x, &quad);
    double s = rt_d_sin_poly(r), c = rt_d_cos_poly(r);
    double t;
    switch (quad) {
        case 0:  t = s / c;  break;
        case 1:  t = -c / s; break;
        case 2:  t = s / c;  break;
        default: t = -c / s; break;
    }
    return rt_double_to_bits(t);
}
int64_t bone_rt_math_floor(int64_t bits) {
    return rt_double_to_bits(rt_d_floor(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_ceil(int64_t bits) {
    return rt_double_to_bits(rt_d_ceil(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_round(int64_t bits) {
    return rt_double_to_bits(rt_d_round(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_exp(int64_t bits) {
    return rt_double_to_bits(rt_d_exp(rt_bits_to_double(bits)));
}
int64_t bone_rt_math_log(int64_t bits) {
    return rt_double_to_bits(rt_d_log(rt_bits_to_double(bits)));
}

/* ------------------------------------------------------------------ */
/* Environment                                                         */
/* ------------------------------------------------------------------ */

/* Returns the value as a String, or "" with *found_ptr = 0.
 * found_ptr may be 0. */
int64_t bone_rt_getenv(int64_t name, int64_t found_ptr) {
    rt_set_found(found_ptr, 0);
    BoneString *n = rt_as_str(name);
    if (!n || n->len == 0) return bone_rt_str_from_cstr("");
    if ((int64_t)strlen(n->data) != n->len)
        return bone_rt_str_from_cstr(""); /* embedded NUL */
    for (int64_t i = 0; i < n->len; i++)
        if (n->data[i] == '=') return bone_rt_str_from_cstr("");
#if defined(BONE_LINUX)
    if (!g_envp) return bone_rt_str_from_cstr("");
    for (char **e = g_envp; *e; e++) {
        const char *entry = *e;
        int64_t i = 0;
        while (i < n->len && entry[i] == n->data[i]) i++;
        if (i == n->len && entry[i] == '=') {
            rt_set_found(found_ptr, 1);
            return bone_rt_str_from_cstr(entry + i + 1);
        }
    }
    return bone_rt_str_from_cstr("");
#else
    /* Two-call pattern: first ask how big the buffer must be. Note
     * that without GetLastError (not in the allowed import list) an
     * existing-but-empty variable looks the same as a missing one:
     * both report found = 0. Documented in README. */
    rt_dword need = GetEnvironmentVariableA(n->data, 0, 0);
    if (need == 0) return bone_rt_str_from_cstr("");
    char *buf = (char *)(intptr_t)bone_rt_alloc((int64_t)need);
    rt_dword got = GetEnvironmentVariableA(n->data, buf, need);
    if (got == 0 || got >= need) {
        bone_rt_free((int64_t)(intptr_t)buf);
        return bone_rt_str_from_cstr("");
    }
    rt_set_found(found_ptr, 1);
    int64_t out = bone_rt_str_from_bytes((int64_t)(intptr_t)buf,
                                         (int64_t)got);
    bone_rt_free((int64_t)(intptr_t)buf);
    return out;
#endif
}

/* ------------------------------------------------------------------ */
/* Entry point / init                                                  */
/* ------------------------------------------------------------------ */

void bone_rt_init(void) {
#if defined(BONE_WINDOWS)
    rt_init_handles();
#endif
    /* Allocator and RNG initialise lazily on first use, so init is
     * safe to call more than once and cheap when unused. */
}

int64_t bone_rt_main(int64_t argc, char **argv) {
    bone_rt_init();
    int64_t code;
    if (bone_main_wants_args) {
        /* Vec<String> of the full argv, program name at index 0. */
        int64_t vec = bone_rt_vec_new(argc > 0 ? argc : 0);
        for (int64_t i = 0; i < argc; i++)
            bone_rt_vec_push(vec, bone_rt_str_from_cstr(argv[i]));
        code = bone_main_args(vec);
    } else {
        code = bone_main();
    }
    /* Clamp to a C int exit code. */
    if (code > 2147483647LL) code = 2147483647LL;
    if (code < -2147483648LL) code = -2147483648LL;
    return code;
}

#if defined(BONE_LINUX)

/* Called by the asm _start stubs with the initial-stack layout
 * already decoded. Captures envp for getenv, then runs the program. */
int64_t bone_rt_start_linux(int64_t argc, char **argv, char **envp) {
    g_envp = envp;
    if (argc < 0) argc = 0;
    return bone_rt_main(argc, argv);
}

#if defined(__x86_64__)
__asm__(
    ".text\n"
    ".globl _start\n"
    ".type _start,@function\n"
    "_start:\n"
    /* Static-PIE self-relocation: apply R_X86_64_RELATIVE entries from
     * .rela.dyn (via _DYNAMIC) before any C code runs. Load bias comes
     * from auxv AT_PHDR minus PT_PHDR p_vaddr (RELATIVE slots start at
     * zero, so GOT/data values cannot give the bias). No-op at bias 0.
     * Only RELATIVE relocs are emitted by our link. */
    "    mov (%rsp), %rax\n"       /* argc */
    "    lea 16(%rsp,%rax,8), %rcx\n" /* envp */
    ".Lbone_env_loop:\n"
    "    cmpq $0, (%rcx)\n"
    "    je .Lbone_aux_start\n"
    "    add $8, %rcx\n"
    "    jmp .Lbone_env_loop\n"
    ".Lbone_aux_start:\n"
    "    add $8, %rcx\n"            /* auxv */
    "    xor %esi, %esi\n"          /* AT_PHDR value */
    "    xor %edi, %edi\n"          /* AT_PHNUM value */
    ".Lbone_aux_loop:\n"
    "    mov (%rcx), %rax\n"
    "    test %rax, %rax\n"         /* AT_NULL */
    "    jz .Lbone_aux_done\n"
    "    cmp $3, %rax\n"            /* AT_PHDR */
    "    je .Lbone_aux_phdr\n"
    "    cmp $5, %rax\n"            /* AT_PHNUM */
    "    je .Lbone_aux_phnum\n"
    "    jmp .Lbone_aux_next\n"
    ".Lbone_aux_phdr:\n"
    "    mov 8(%rcx), %rsi\n"
    "    jmp .Lbone_aux_next\n"
    ".Lbone_aux_phnum:\n"
    "    mov 8(%rcx), %rdi\n"
    ".Lbone_aux_next:\n"
    "    add $16, %rcx\n"
    "    jmp .Lbone_aux_loop\n"
    ".Lbone_aux_done:\n"
    "    test %rsi, %rsi\n"
    "    jz .Lbone_reloc_done\n"
    "    mov %rsi, %rdx\n"
    ".Lbone_ph_loop:\n"
    "    test %rdi, %rdi\n"
    "    jz .Lbone_reloc_done\n"
    "    cmpl $6, (%rdx)\n"         /* PT_PHDR */
    "    je .Lbone_ph_found\n"
    "    add $56, %rdx\n"           /* sizeof(Elf64_Phdr) */
    "    dec %rdi\n"
    "    jmp .Lbone_ph_loop\n"
    ".Lbone_ph_found:\n"
    "    mov 16(%rdx), %rcx\n"      /* p_vaddr */
    "    mov %rsi, %rax\n"
    "    sub %rcx, %rax\n"          /* rax = load bias */
    "    test %rax, %rax\n"
    "    jz .Lbone_reloc_done\n"
    "    lea _DYNAMIC(%rip), %rdx\n"
    "    xor %esi, %esi\n"          /* rela ptr */
    "    xor %edi, %edi\n"          /* rela size */
    ".Lbone_dyn_loop:\n"
    "    mov (%rdx), %rcx\n"
    "    test %rcx, %rcx\n"
    "    jz .Lbone_dyn_done\n"
    "    cmp $7, %rcx\n"            /* DT_RELA */
    "    je .Lbone_dyn_rela\n"
    "    cmp $8, %rcx\n"            /* DT_RELASZ */
    "    je .Lbone_dyn_size\n"
    "    jmp .Lbone_dyn_next\n"
    ".Lbone_dyn_rela:\n"
    "    mov 8(%rdx), %rsi\n"
    "    add %rax, %rsi\n"
    "    jmp .Lbone_dyn_next\n"
    ".Lbone_dyn_size:\n"
    "    mov 8(%rdx), %rdi\n"
    ".Lbone_dyn_next:\n"
    "    add $16, %rdx\n"
    "    jmp .Lbone_dyn_loop\n"
    ".Lbone_dyn_done:\n"
    "    test %rsi, %rsi\n"
    "    jz .Lbone_reloc_done\n"
    "    lea (%rsi,%rdi), %rdx\n"   /* end ptr */
    ".Lbone_reloc_loop:\n"
    "    cmp %rdx, %rsi\n"
    "    jae .Lbone_reloc_done\n"
    "    mov 8(%rsi), %ecx\n"       /* r_info low = type */
    "    cmp $8, %rcx\n"            /* R_X86_64_RELATIVE */
    "    jne .Lbone_reloc_next\n"
    "    mov (%rsi), %rcx\n"        /* r_offset */
    "    add %rax, %rcx\n"
    "    mov 16(%rsi), %rdi\n"      /* r_addend */
    "    add %rax, %rdi\n"
    "    mov %rdi, (%rcx)\n"
    ".Lbone_reloc_next:\n"
    "    add $24, %rsi\n"
    "    jmp .Lbone_reloc_loop\n"
    ".Lbone_reloc_done:\n"
    "    xor %ebp, %ebp\n"          /* mark outermost frame */
    "    mov (%rsp), %rdi\n"       /* argc */
    "    lea 8(%rsp), %rsi\n"      /* argv */
    "    lea 16(%rsp,%rdi,8), %rdx\n" /* envp = &argv[argc+1] */
    "    and $-16, %rsp\n"         /* align for the call */
    "    call bone_rt_start_linux\n"
    "    mov %eax, %edi\n"         /* exit code */
    "    mov $231, %eax\n"         /* SYS_exit_group */
    "    syscall\n"
    "    hlt\n"
    ".size _start, .-_start\n"
);
#elif defined(__aarch64__)
__asm__(
    ".text\n"
    ".globl _start\n"
    ".type _start,%function\n"
    "_start:\n"
    /* Static-PIE self-relocation: apply R_AARCH64_RELATIVE (1027)
     * entries from .rela.dyn (via _DYNAMIC) before any C code runs.
     * Load bias from auxv AT_PHDR minus PT_PHDR p_vaddr. No-op at 0. */
    "    ldr x9, [sp]\n"            /* argc */
    "    add x10, sp, #16\n"
    "    add x10, x10, x9, lsl #3\n" /* envp */
    ".Lbone_env_loop:\n"
    "    ldr x11, [x10]\n"
    "    cbz x11, .Lbone_aux_start\n"
    "    add x10, x10, #8\n"
    "    b .Lbone_env_loop\n"
    ".Lbone_aux_start:\n"
    "    add x10, x10, #8\n"        /* auxv */
    "    mov x11, #0\n"             /* AT_PHDR value */
    "    mov x12, #0\n"             /* AT_PHNUM value */
    ".Lbone_aux_loop:\n"
    "    ldr x13, [x10]\n"
    "    cbz x13, .Lbone_aux_done\n" /* AT_NULL */
    "    cmp x13, #3\n"             /* AT_PHDR */
    "    b.eq .Lbone_aux_phdr\n"
    "    cmp x13, #5\n"             /* AT_PHNUM */
    "    b.eq .Lbone_aux_phnum\n"
    "    b .Lbone_aux_next\n"
    ".Lbone_aux_phdr:\n"
    "    ldr x11, [x10, #8]\n"
    "    b .Lbone_aux_next\n"
    ".Lbone_aux_phnum:\n"
    "    ldr x12, [x10, #8]\n"
    ".Lbone_aux_next:\n"
    "    add x10, x10, #16\n"
    "    b .Lbone_aux_loop\n"
    ".Lbone_aux_done:\n"
    "    cbz x11, .Lbone_reloc_done\n"
    "    mov x10, x11\n"
    ".Lbone_ph_loop:\n"
    "    cbz x12, .Lbone_reloc_done\n"
    "    ldr w13, [x10]\n"
    "    cmp w13, #6\n"             /* PT_PHDR */
    "    b.eq .Lbone_ph_found\n"
    "    add x10, x10, #56\n"       /* sizeof(Elf64_Phdr) */
    "    sub x12, x12, #1\n"
    "    b .Lbone_ph_loop\n"
    ".Lbone_ph_found:\n"
    "    ldr x13, [x10, #16]\n"     /* p_vaddr */
    "    sub x9, x11, x13\n"        /* x9 = load bias */
    "    cbz x9, .Lbone_reloc_done\n"
    "    adrp x10, _DYNAMIC\n"
    "    add x10, x10, :lo12:_DYNAMIC\n"
    "    mov x11, #0\n"             /* rela ptr */
    "    mov x12, #0\n"             /* rela size */
    ".Lbone_dyn_loop:\n"
    "    ldr x13, [x10]\n"
    "    cbz x13, .Lbone_dyn_done\n"
    "    cmp x13, #7\n"             /* DT_RELA */
    "    b.eq .Lbone_dyn_rela\n"
    "    cmp x13, #8\n"             /* DT_RELASZ */
    "    b.eq .Lbone_dyn_size\n"
    "    b .Lbone_dyn_next\n"
    ".Lbone_dyn_rela:\n"
    "    ldr x11, [x10, #8]\n"
    "    add x11, x11, x9\n"
    "    b .Lbone_dyn_next\n"
    ".Lbone_dyn_size:\n"
    "    ldr x12, [x10, #8]\n"
    ".Lbone_dyn_next:\n"
    "    add x10, x10, #16\n"
    "    b .Lbone_dyn_loop\n"
    ".Lbone_dyn_done:\n"
    "    cbz x11, .Lbone_reloc_done\n"
    "    add x12, x11, x12\n"       /* end ptr */
    ".Lbone_reloc_loop:\n"
    "    cmp x11, x12\n"
    "    b.hs .Lbone_reloc_done\n"
    "    ldr w13, [x11, #8]\n"      /* r_info low = type */
    "    cmp w13, #1027\n"          /* R_AARCH64_RELATIVE */
    "    b.ne .Lbone_reloc_next\n"
    "    ldr x13, [x11]\n"          /* r_offset */
    "    add x13, x13, x9\n"
    "    ldr x14, [x11, #16]\n"     /* r_addend */
    "    add x14, x14, x9\n"
    "    str x14, [x13]\n"
    ".Lbone_reloc_next:\n"
    "    add x11, x11, #24\n"
    "    b .Lbone_reloc_loop\n"
    ".Lbone_reloc_done:\n"
    "    ldr x0, [sp]\n"           /* argc */
    "    add x1, sp, #8\n"         /* argv */
    "    add x2, x1, x0, lsl #3\n"
    "    add x2, x2, #8\n"         /* envp = &argv[argc+1] */
    "    mov x29, #0\n"            /* frame pointer: outermost */
    "    mov x30, #0\n"            /* link register: no return */
    "    mov x9, sp\n"
    "    and x9, x9, #-16\n"       /* align stack */
    "    mov sp, x9\n"
    "    bl bone_rt_start_linux\n"
    "    mov x8, #94\n"            /* SYS_exit_group */
    "    svc 0\n"
    "    brk #0\n"
    ".size _start, .-_start\n"
);
#endif

#endif /* BONE_LINUX */

#if defined(BONE_WINDOWS)

/* Referenced by clang-generated code whenever floating point is used
 * on the MSVC target; normally provided by the CRT, which we do not
 * link. Defining it here keeps the link self-contained. */
int _fltused = 0;

/* Stack probing for the Windows x64 ABI. Cranelift/MSVC-style code
 * with a frame larger than one page calls __chkstk with the frame
 * size in rax; it must touch each page below rsp without changing
 * rsp or any register except flags. (compiler-rt algorithm.) */
__asm__(
    ".text\n"
    ".globl __chkstk\n"
    "__chkstk:\n"
    "    push %rcx\n"
    "    push %rax\n"
    "    cmp $0x1000, %rax\n"
    "    lea 24(%rsp), %rcx\n"
    "    jb 2f\n"
    "1:\n"
    "    sub $0x1000, %rcx\n"
    "    orl $0, (%rcx)\n"
    "    sub $0x1000, %rax\n"
    "    cmp $0x1000, %rax\n"
    "    ja 1b\n"
    "2:\n"
    "    sub %rax, %rcx\n"
    "    orl $0, (%rcx)\n"
    "    pop %rax\n"
    "    pop %rcx\n"
    "    ret\n"
);

/* Parse a Windows command line into argv. Minimal quoting rules:
 * whitespace separates, double quotes group (and are removed),
 * \" inside quotes is a literal quote, \\ before a quote collapses
 * to one backslash. This is close to, but not identical to, the
 * full CommandLineToArgvW rules. The input is copied first because
 * GetCommandLineA's buffer must not be assumed writable. */
static int64_t rt_parse_command_line(char *cmd, char ***argv_out) {
    int64_t len = (int64_t)strlen(cmd);
    char *buf = (char *)(intptr_t)bone_rt_alloc(len + 1);
    memcpy(buf, cmd, (size_t)len + 1);
    /* Upper bound on argc: one arg per two characters, plus slack. */
    char **argv = (char **)(intptr_t)bone_rt_alloc(
        (len / 2 + 2) * (int64_t)sizeof(char *));
    int64_t argc = 0;
    int64_t i = 0;
    while (i < len) {
        while (i < len && (buf[i] == ' ' || buf[i] == '\t')) i++;
        if (i >= len) break;
        /* Build the token in place; write cursor never passes read. */
        char *token = buf + i;
        int64_t w = i;
        int in_quotes = 0;
        while (i < len) {
            char c = buf[i];
            if (c == '\\' && i + 1 < len &&
                (buf[i + 1] == '"' || buf[i + 1] == '\\')) {
                buf[w++] = buf[i + 1];
                i += 2;
                continue;
            }
            if (c == '"') {
                in_quotes = !in_quotes;
                i++;
                continue;
            }
            if (!in_quotes && (c == ' ' || c == '\t')) break;
            buf[w++] = c;
            i++;
        }
        buf[w] = '\0';
        argv[argc++] = token;
        if (i < len) i++; /* skip the separator */
    }
    *argv_out = argv;
    return argc;
}

/* Windows entry point. The linker is invoked with /entry:_start and
 * /subsystem:console; no CRT startup runs before this. */
void _start(void) {
    bone_rt_init();
    char *cmd = GetCommandLineA();
    char **argv = 0;
    int64_t argc = cmd ? rt_parse_command_line(cmd, &argv) : 0;
    int64_t code = bone_rt_main(argc, argv);
    ExitProcess((rt_dword)code);
}

#endif /* BONE_WINDOWS */
