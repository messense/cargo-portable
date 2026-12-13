#include <cstdio>
#include <string>

extern "C" int add(int, int);

int main() {
    std::string s = "cdriver";
    std::printf("%s add=%d\n", s.c_str(), add(2, 3));
}
