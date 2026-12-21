#include "bindings/bindings.h"

// ShareBridge.swift: keeps the share extension's copy of the host sign-in current.
extern "C" void reelden_share_start(void);

int main(int argc, char * argv[]) {
	reelden_share_start();
	ffi::start_app();
	return 0;
}
