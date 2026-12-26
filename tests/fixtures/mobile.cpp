#include <iostream>
#include <stdexcept>
#include <thread>

int main() {
    std::thread([] { std::cout << 42; }).join();
    try { throw std::runtime_error("caught"); }
    catch (const std::exception& e) { std::cout << e.what(); }
}
