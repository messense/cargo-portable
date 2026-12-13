#include <map>
#include <stdexcept>
#include <string>
#include <sstream>
#include <thread>
static thread_local std::string tls = "tls";
extern "C" int cpp_work(char *out, int n) {
    std::map<std::string, int> m{{"a", 1}, {"b", 2}};
    int caught = 0;
    try { throw std::runtime_error("boom"); } catch (const std::exception &e) { caught = std::string(e.what()) == "boom"; }
    int t = 0; std::thread th([&] { t = (int)tls.size(); }); th.join();
    std::ostringstream os; os << "map=" << m["b"] << " caught=" << caught << " thread_tls=" << t;
    return snprintf(out, n, "%s", os.str().c_str());
}
