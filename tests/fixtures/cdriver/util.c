#ifdef _WIN32
#include <Windows.h>
#endif

int add(int a, int b) {
#ifdef _WIN32
    return (int)((DWORD)a + (DWORD)b);
#else
    return a + b;
#endif
}
