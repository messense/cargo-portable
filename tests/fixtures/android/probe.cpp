#include <string>

extern "C" int probe(int value) {
    return std::to_string(value).size();
}
