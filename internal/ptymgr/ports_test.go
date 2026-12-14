package ptymgr

import (
	"net"
	"os"
	"runtime"
	"testing"
)

func TestScanProcessTreeListeningPortsSelf(t *testing.T) {
	if runtime.GOOS != "linux" {
		t.Skip("linux /proc port scan test")
	}
	ln, err := net.Listen("tcp", "127.0.0.1:0")
	if err != nil {
		t.Fatalf("listen tcp: %v", err)
	}
	defer ln.Close()
	wantPort := ln.Addr().(*net.TCPAddr).Port

	ports := scanProcessTreeListeningPorts(os.Getpid())
	found := false
	for _, p := range ports {
		if p == wantPort {
			found = true
			break
		}
	}
	if !found {
		t.Fatalf("expected listening port %d in %v", wantPort, ports)
	}
}
