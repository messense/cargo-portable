#include <map>
#include <stdexcept>
#include <string>
#include <sstream>
#include <thread>
#ifdef EXPECT_CLANG
static_assert(__clang_major__ == EXPECT_CLANG, "unexpected Clang version");
static_assert(_MSVC_STL_UPDATE == 202604L, "expected the 14.51 STL");
#endif
static thread_local std::string tls = "tls";
// compiler-rt helpers that cargo-portable supplies on glibc targets. sse2 is
// only reported once __cpu_indicator_init has run as a constructor.
static int rt_helpers() {
#if defined(__GLIBC__) && (defined(__x86_64__) || defined(__i386__))
    return __builtin_cpu_supports("sse2");
#elif defined(__GLIBC__) && (defined(__aarch64__) || defined(__arm__))
    static char code[64];
    __builtin___clear_cache(code, code + sizeof code);
    return 1;
#else
    return 1;
#endif
}
extern "C" int cpp_work(char *out, int n) {
    std::map<std::string, int> m{{"a", 1}, {"b", 2}};
    int caught = 0;
    try { throw std::runtime_error("boom"); } catch (const std::exception &e) { caught = std::string(e.what()) == "boom"; }
    int t = 0; std::thread th([&] { t = (int)tls.size(); }); th.join();
    std::ostringstream os; os << "map=" << m["b"] << " caught=" << caught << " thread_tls=" << t << " rt=" << rt_helpers();
    return snprintf(out, n, "%s", os.str().c_str());
}
