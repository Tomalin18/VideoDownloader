#include "bindings/bindings.h"

// ShareBridge.swift: keeps the share extension's copy of the host sign-in current.
extern "C" void reelden_share_start(void);
extern "C" void reelden_share_remember(const char *origin);
// lib.rs: calls back with each host page the app opens.
extern "C" void reelden_set_share_remember(void (*remember)(const char *));

int main(int argc, char * argv[]) {
	reelden_share_start();
	reelden_set_share_remember(reelden_share_remember);
	ffi::start_app();
	return 0;
}
