/*
 * Bone language native runtime (v0.1.0-alpha)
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
 * The runtime is single-threaded in v0.1.0-alpha: no locks anywhere.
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
BONE_NORETURN void bone_rt_panic(int64_t msg, int64_t file, int64_t line);
BONE_NORETURN void bone_rt_panic_cstr(const char *msg);

int64_t  bone_rt_str_from_cstr(const char *s);
int64_t  bone_rt_str_from_bytes(int64_t ptr, int64_t len);
int64_t  bone_rt_str_len(int64_t s);
int64_t  bone_rt_str_concat(int64_t a, int64_t b);
int64_t  bone_rt_str_eq(int64_t a, int64_t b);
int64_t  bone_rt_str_cmp(int64_t a, int64_t b);
int64_t  bone_rt_str_data(int64_t s);
int64_t  bone_rt_str_char_at(int64_t s, int64_t idx);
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
int64_t  bone_rt_vec_push(int64_t vec, int64_t val);
int64_t  bone_rt_vec_pop(int64_t vec);
int64_t  bone_rt_vec_len(int64_t vec);
int64_t  bone_rt_vec_get(int64_t vec, int64_t idx);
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
    rt_syscall1(SYS_exit, code);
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
    rt_write_cstr(2, "panic: ");
    rt_write_cstr(2, msg ? msg : "(null)");
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN void bone_rt_panic(int64_t msg, int64_t file, int64_t line) {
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
    rt_write_cstr(2, "\n");
    rt_os_exit(101);
}

BONE_NORETURN static void rt_panic_index(int64_t idx, int64_t len) {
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

int64_t bone_rt_alloc(int64_t size) {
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
        memset(payload, 0, (size_t)size);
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
            memset(payload, 0, (size_t)size);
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
    /* Fresh chunk memory is already zero from the OS, but memset
     * anyway: cheap insurance and keeps one code path. */
    memset(payload, 0, (size_t)size);
    return (int64_t)(intptr_t)payload;
}

int64_t bone_rt_free(int64_t ptr) {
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

/* Allocate `count` int64 slots, zeroed. */
static int64_t *rt_alloc_slots(int64_t count) {
    if (count < 0 || count > ((int64_t)1 << 59))
        bone_rt_panic_cstr("allocation too large");
    return (int64_t *)(intptr_t)bone_rt_alloc(count * 8);
}

/* ------------------------------------------------------------------ */
/* Memory functions (exact libc names, no libc)                        */
/* ------------------------------------------------------------------ */
/* Volatile pointers stop the compiler from recognising these loops
 * and replacing them with calls to themselves. */

void *memcpy(void *dst, const void *src, size_t n) {
    volatile unsigned char *d = (volatile unsigned char *)dst;
    const volatile unsigned char *s = (const volatile unsigned char *)src;
    for (size_t i = 0; i < n; i++) d[i] = s[i];
    return dst;
}

void *memmove(void *dst, const void *src, size_t n) {
    volatile unsigned char *d = (volatile unsigned char *)dst;
    const volatile unsigned char *s = (const volatile unsigned char *)src;
    if (d < s) {
        for (size_t i = 0; i < n; i++) d[i] = s[i];
    } else {
        for (size_t i = n; i > 0; i--) d[i - 1] = s[i - 1];
    }
    return dst;
}

void *memset(void *dst, int c, size_t n) {
    volatile unsigned char *d = (volatile unsigned char *)dst;
    for (size_t i = 0; i < n; i++) d[i] = (unsigned char)c;
    return dst;
}

int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *x = (const unsigned char *)a;
    const unsigned char *y = (const unsigned char *)b;
    for (size_t i = 0; i < n; i++) {
        if (x[i] != y[i]) return x[i] < y[i] ? -1 : 1;
    }
    return 0;
}

size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    return n;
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
    BoneString *s = (BoneString *)(intptr_t)bone_rt_alloc(8 + len + 1);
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
    BoneString *s = rt_str_new(len);
    if (len > 0) {
        if (!ptr) bone_rt_panic_cstr("string data pointer is null");
        memcpy(s->data, (const void *)(intptr_t)ptr, (size_t)len);
    }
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

int64_t bone_rt_str_concat(int64_t a, int64_t b) {
    BoneString *x = rt_as_str(a), *y = rt_as_str(b);
    int64_t xl = x ? x->len : 0, yl = y ? y->len : 0;
    BoneString *s = rt_str_new(xl + yl);
    if (xl) memcpy(s->data, x->data, (size_t)xl);
    if (yl) memcpy(s->data + xl, y->data, (size_t)yl);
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
    for (int64_t i = 0; i < len; i++) {
        char c = str->data[i];
        if (upper && c >= 'a' && c <= 'z') c = (char)(c - 'a' + 'A');
        if (!upper && c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
        out->data[i] = c;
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

/* Growable byte buffer used to build strings of unknown final size. */
typedef struct RtStrBuf {
    char   *buf;
    int64_t len;
    int64_t cap;
} RtStrBuf;

static void rt_sb_reserve(RtStrBuf *sb, int64_t extra) {
    if (sb->len + extra <= sb->cap) return;
    int64_t cap = sb->cap ? sb->cap : 64;
    while (cap < sb->len + extra) {
        if (cap > ((int64_t)1 << 61))
            bone_rt_panic_cstr("string too large");
        cap *= 2;
    }
    char *nb = (char *)(intptr_t)bone_rt_alloc(cap);
    if (sb->len) memcpy(nb, sb->buf, (size_t)sb->len);
    if (sb->buf) bone_rt_free((int64_t)(intptr_t)sb->buf);
    sb->buf = nb;
    sb->cap = cap;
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
static int64_t rt_sb_finish(RtStrBuf *sb) {
    int64_t out = bone_rt_str_from_bytes((int64_t)(intptr_t)sb->buf,
                                         sb->len);
    if (sb->buf) bone_rt_free((int64_t)(intptr_t)sb->buf);
    sb->buf = 0;
    sb->len = sb->cap = 0;
    return out;
}

/* Non-overlapping, left-to-right replacement. An empty `from`
 * returns a copy of s unchanged. */
int64_t bone_rt_str_replace(int64_t s, int64_t from, int64_t to) {
    BoneString *str = rt_as_str(s);
    BoneString *f = rt_as_str(from);
    BoneString *t = rt_as_str(to);
    int64_t len = str ? str->len : 0;
    int64_t fl = f ? f->len : 0;
    if (fl == 0)
        return bone_rt_str_from_bytes(
            (int64_t)(intptr_t)(str ? str->data : ""), len);
    RtStrBuf sb = {0, 0, 0};
    int64_t pos = 0;
    for (;;) {
        int64_t hit = rt_str_find(str, f, pos);
        if (hit < 0) break;
        rt_sb_putn(&sb, str->data + pos, hit - pos);
        rt_sb_put_str(&sb, t);
        pos = hit + fl;
    }
    if (pos < len) rt_sb_putn(&sb, str->data + pos, len - pos);
    return rt_sb_finish(&sb);
}

int64_t bone_rt_str_repeat(int64_t s, int64_t n) {
    if (n < 0) bone_rt_panic_cstr("repeat count is negative");
    BoneString *str = rt_as_str(s);
    int64_t len = str ? str->len : 0;
    if (len == 0 || n == 0) return bone_rt_str_from_cstr("");
    if (n > ((int64_t)1 << 62) / len)
        bone_rt_panic_cstr("string too large");
    BoneString *out = rt_str_new(len * n);
    for (int64_t i = 0; i < n; i++)
        memcpy(out->data + i * len, str->data, (size_t)len);
    return rt_str_slot(out);
}

/* ------------------------------------------------------------------ */
/* Vec                                                                 */
/* ------------------------------------------------------------------ */
/* The header object is stable: push/insert may reallocate `items`
 * but never move the header, so a Vec slot stays valid. */

static BoneVec *rt_as_vec(int64_t v) { return (BoneVec *)(intptr_t)v; }

static void rt_vec_reserve(BoneVec *vec, int64_t need_cap) {
    if (need_cap <= vec->cap) return;
    int64_t cap = vec->cap ? vec->cap : 8;
    while (cap < need_cap) {
        if (cap > ((int64_t)1 << 58))
            bone_rt_panic_cstr("vec too large");
        cap *= 2;
    }
    int64_t *items = rt_alloc_slots(cap);
    if (vec->len) memcpy(items, vec->items, (size_t)vec->len * 8);
    if (vec->items) bone_rt_free((int64_t)(intptr_t)vec->items);
    vec->items = items;
    vec->cap = cap;
}

int64_t bone_rt_vec_new(int64_t cap_hint) {
    BoneVec *vec = (BoneVec *)(intptr_t)bone_rt_alloc(sizeof(BoneVec));
    vec->len = 0;
    vec->cap = 0;
    vec->items = 0;
    if (cap_hint > 0) rt_vec_reserve(vec, cap_hint);
    return (int64_t)(intptr_t)vec;
}

int64_t bone_rt_vec_len(int64_t vec) {
    return vec ? rt_as_vec(vec)->len : 0;
}

int64_t bone_rt_vec_push(int64_t vec, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    rt_vec_reserve(v, v->len + 1);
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

int64_t bone_rt_vec_concat(int64_t a, int64_t b) {
    BoneVec *x = rt_as_vec(a), *y = rt_as_vec(b);
    int64_t out = bone_rt_vec_new(x->len + y->len);
    BoneVec *o = rt_as_vec(out);
    o->len = x->len + y->len;
    if (x->len) memcpy(o->items, x->items, (size_t)x->len * 8);
    if (y->len) memcpy(o->items + x->len, y->items, (size_t)y->len * 8);
    return out;
}

int64_t bone_rt_vec_remove(int64_t vec, int64_t idx) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx >= v->len) rt_panic_index(idx, v->len);
    int64_t val = v->items[idx];
    for (int64_t i = idx; i + 1 < v->len; i++)
        v->items[i] = v->items[i + 1];
    v->len--;
    return val;
}

/* idx may equal len (append). Returns the vec. */
int64_t bone_rt_vec_insert(int64_t vec, int64_t idx, int64_t val) {
    BoneVec *v = rt_as_vec(vec);
    if (idx < 0 || idx > v->len) rt_panic_index(idx, v->len);
    rt_vec_reserve(v, v->len + 1);
    for (int64_t i = v->len; i > idx; i--)
        v->items[i] = v->items[i - 1];
    v->items[idx] = val;
    v->len++;
    return vec;
}

/* Quicksort, median-of-three pivot, recursing into the smaller side
 * so stack depth stays O(log n). Not stable. `kind` selects the
 * element comparison: 0 int, 1 float bits, 2 string. */
static int rt_vec_cmp_elem(int kind, int64_t a, int64_t b) {
    if (kind == 0) return a < b ? -1 : (a > b ? 1 : 0);
    if (kind == 2) return (int)bone_rt_str_cmp(a, b);
    double x = rt_bits_to_double(a), y = rt_bits_to_double(b);
    int xn = rt_is_nan(x), yn = rt_is_nan(y);
    if (xn && yn) return 0;
    if (xn) return 1;   /* NaN sorts last */
    if (yn) return -1;
    return x < y ? -1 : (x > y ? 1 : 0);
}

static void rt_vec_sort_range(int64_t *items, int64_t lo, int64_t hi,
                              int kind) {
    /* 3-way (Dutch flag) partition: duplicates collapse in one pass,
     * so all-equal arrays stay O(n). */
    while (hi - lo > 1) {
        int64_t mid = lo + (hi - lo) / 2;
        /* Median of three as the pivot value. */
        int64_t a = items[lo], b = items[mid], c = items[hi - 1];
        int64_t pivot;
        if (rt_vec_cmp_elem(kind, a, b) < 0)
            pivot = rt_vec_cmp_elem(kind, b, c) < 0 ? b
                    : (rt_vec_cmp_elem(kind, a, c) < 0 ? c : a);
        else
            pivot = rt_vec_cmp_elem(kind, a, c) < 0 ? a
                    : (rt_vec_cmp_elem(kind, b, c) < 0 ? c : b);
        int64_t lt = lo, i = lo, gt = hi;
        while (i < gt) {
            int cmp = rt_vec_cmp_elem(kind, items[i], pivot);
            if (cmp < 0) {
                int64_t t = items[lt]; items[lt] = items[i];
                items[i] = t;
                lt++; i++;
            } else if (cmp > 0) {
                gt--;
                int64_t t = items[i]; items[i] = items[gt];
                items[gt] = t;
            } else {
                i++;
            }
        }
        /* Recurse into the smaller side, loop on the larger. */
        if (lt - lo < hi - gt) {
            rt_vec_sort_range(items, lo, lt, kind);
            lo = gt;
        } else {
            rt_vec_sort_range(items, gt, hi, kind);
            hi = lt;
        }
    }
}

static int64_t rt_vec_sort(int64_t vec, int kind) {
    BoneVec *v = rt_as_vec(vec);
    if (v->len > 1) rt_vec_sort_range(v->items, 0, v->len, kind);
    return vec;
}
int64_t bone_rt_vec_sort_int(int64_t vec)   { return rt_vec_sort(vec, 0); }
int64_t bone_rt_vec_sort_float(int64_t vec) { return rt_vec_sort(vec, 1); }
int64_t bone_rt_vec_sort_str(int64_t vec)   { return rt_vec_sort(vec, 2); }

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
    int64_t out = bone_rt_vec_new(8);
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

/* Join a Vec<String> with sep between elements. */
int64_t bone_rt_str_join(int64_t vec, int64_t sep) {
    BoneVec *v = rt_as_vec(vec);
    BoneString *sp = rt_as_str(sep);
    RtStrBuf sb = {0, 0, 0};
    for (int64_t i = 0; i < v->len; i++) {
        if (i > 0) rt_sb_put_str(&sb, sp);
        rt_sb_put_str(&sb, rt_as_str(v->items[i]));
    }
    return rt_sb_finish(&sb);
}

/* ------------------------------------------------------------------ */
/* Map: open addressing, linear probing                                */
/* ------------------------------------------------------------------ */
/* key_kind 0: keys compared as int64 (Int/Bool/Char).
 * key_kind 1: keys are String pointers, compared by content and
 *             hashed by content; the map keeps the first-inserted
 *             key pointer. Iteration order (keys/values) is hash
 *             order: unspecified, do not rely on it. */

static BoneMap *rt_as_map(int64_t v) { return (BoneMap *)(intptr_t)v; }

static uint64_t rt_hash_i64(int64_t key) {
    /* splitmix64 finaliser */
    uint64_t x = (uint64_t)key + 0x9e3779b97f4a7c15ull;
    x = (x ^ (x >> 30)) * 0xbf58476d1ce4e5b9ull;
    x = (x ^ (x >> 27)) * 0x94d049bb133111ebull;
    return x ^ (x >> 31);
}
static uint64_t rt_hash_str(BoneString *s) {
    /* FNV-1a 64 over the bytes, length mixed in at the end. */
    uint64_t h = 0xcbf29ce484222325ull;
    int64_t len = s ? s->len : 0;
    for (int64_t i = 0; i < len; i++) {
        h ^= (unsigned char)s->data[i];
        h *= 0x100000001b3ull;
    }
    h ^= (uint64_t)len + 0x9e3779b97f4a7c15ull;
    h *= 0xbf58476d1ce4e5b9ull;
    return h ^ (h >> 31);
}
static uint64_t rt_map_hash(BoneMap *m, int64_t key) {
    return m->key_kind == 1 ? rt_hash_str(rt_as_str(key))
                            : rt_hash_i64(key);
}
static int rt_map_key_eq(BoneMap *m, int64_t a, int64_t b) {
    if (m->key_kind == 1) return (int)bone_rt_str_eq(a, b);
    return a == b;
}

/* Find the slot for `key`. Returns the occupied slot if present, else
 * the slot where it would be inserted (first tombstone or empty).
 * Sets *found. Caller must guarantee cap > 0 and a free slot exists. */
static int64_t rt_map_slot(BoneMap *m, int64_t key, int *found) {
    uint64_t mask = (uint64_t)m->cap - 1; /* cap is a power of two */
    uint64_t i = rt_map_hash(m, key) & mask;
    int64_t first_tombstone = -1;
    for (;;) {
        unsigned char st = m->state[i];
        if (st == 0) {
            *found = 0;
            return first_tombstone >= 0 ? first_tombstone : (int64_t)i;
        }
        if (st == 2) {
            if (first_tombstone < 0) first_tombstone = (int64_t)i;
        } else if (rt_map_key_eq(m, m->keys[i], key)) {
            *found = 1;
            return (int64_t)i;
        }
        i = (i + 1) & mask;
    }
}

static void rt_map_rehash(BoneMap *m, int64_t new_cap) {
    int64_t *old_keys = m->keys, *old_vals = m->vals;
    unsigned char *old_state = m->state;
    int64_t old_cap = m->cap;
    m->keys = rt_alloc_slots(new_cap);
    m->vals = rt_alloc_slots(new_cap);
    m->state = (unsigned char *)(intptr_t)bone_rt_alloc(new_cap);
    m->cap = new_cap;
    m->used = m->len; /* tombstones dropped */
    for (int64_t i = 0; i < old_cap; i++) {
        if (old_state[i] != 1) continue;
        int found;
        int64_t slot = rt_map_slot(m, old_keys[i], &found);
        m->state[slot] = 1;
        m->keys[slot] = old_keys[i];
        m->vals[slot] = old_vals[i];
    }
    if (old_keys) bone_rt_free((int64_t)(intptr_t)old_keys);
    if (old_vals) bone_rt_free((int64_t)(intptr_t)old_vals);
    if (old_state) bone_rt_free((int64_t)(intptr_t)old_state);
}

int64_t bone_rt_map_new(int64_t key_kind) {
    BoneMap *m = (BoneMap *)(intptr_t)bone_rt_alloc(sizeof(BoneMap));
    m->len = 0;
    m->cap = 0;
    m->keys = 0;
    m->vals = 0;
    m->key_kind = key_kind;
    m->state = 0;
    m->used = 0;
    return (int64_t)(intptr_t)m;
}

int64_t bone_rt_map_len(int64_t map) {
    return map ? rt_as_map(map)->len : 0;
}

int64_t bone_rt_map_set(int64_t map, int64_t key, int64_t val) {
    BoneMap *m = rt_as_map(map);
    if (m->cap == 0) rt_map_rehash(m, 16);
    int found;
    int64_t slot = rt_map_slot(m, key, &found);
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
        slot = rt_map_slot(m, key, &found);
    }
    if (m->state[slot] == 0) m->used++;
    m->state[slot] = 1;
    m->keys[slot] = key;
    m->vals[slot] = val;
    m->len++;
    return map;
}

int64_t bone_rt_map_get(int64_t map, int64_t key, int64_t found_ptr) {
    BoneMap *m = rt_as_map(map);
    int found = 0;
    int64_t val = 0;
    if (m->cap > 0) {
        int64_t slot = rt_map_slot(m, key, &found);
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
    int64_t slot = rt_map_slot(m, key, &found);
    if (!found) return 0;
    m->state[slot] = 2; /* tombstone */
    m->keys[slot] = 0;
    m->vals[slot] = 0;
    m->len--;
    return 1;
}

int64_t bone_rt_map_keys(int64_t map) {
    BoneMap *m = rt_as_map(map);
    int64_t out = bone_rt_vec_new(m->len);
    for (int64_t i = 0; i < m->cap; i++)
        if (m->state[i] == 1) bone_rt_vec_push(out, m->keys[i]);
    return out;
}
int64_t bone_rt_map_values(int64_t map) {
    BoneMap *m = rt_as_map(map);
    int64_t out = bone_rt_vec_new(m->len);
    for (int64_t i = 0; i < m->cap; i++)
        if (m->state[i] == 1) bone_rt_vec_push(out, m->vals[i]);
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

int64_t bone_rt_print_str(int64_t s) {
    BoneString *str = rt_as_str(s);
    if (str) rt_write_all(1, str->data, str->len);
    return 0;
}
int64_t bone_rt_println_str(int64_t s) {
    bone_rt_print_str(s);
    rt_write_all(1, "\n", 1);
    return 0;
}
int64_t bone_rt_eprint_str(int64_t s) {
    BoneString *str = rt_as_str(s);
    if (str) rt_write_all(2, str->data, str->len);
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
int64_t bone_rt_read_line(void) {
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
int64_t bone_rt_read_all_stdin(void) {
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
            if (sb.buf) bone_rt_free((int64_t)(intptr_t)sb.buf);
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
            if (sb.buf) bone_rt_free((int64_t)(intptr_t)sb.buf);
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
    if (sb.buf) bone_rt_free((int64_t)(intptr_t)sb.buf);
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
    g_rng_state = seed == 0 ? 0 : (uint64_t)seed;
    return 0;
}

int64_t bone_rt_random_next(void) {
    if (g_rng_state == 0) g_rng_state = rt_rng_system_seed();
    uint64_t x = g_rng_state;
    x ^= x >> 12;
    x ^= x << 25;
    x ^= x >> 27;
    g_rng_state = x;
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
    "    mov $60, %eax\n"          /* SYS_exit */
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
    "    mov x8, #93\n"            /* SYS_exit */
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
