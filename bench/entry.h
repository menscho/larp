#ifdef _WIN32
void mainCRTStartup(void) { ExitProcess((unsigned)l_entry()); }
#else
int main(void) { return l_entry(); }
#endif
