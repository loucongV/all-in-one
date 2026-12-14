//go:build windows

package ptymgr

import "errors"

// RunPTYHost is currently Unix-only; Windows continues using in-process ConPTY.
func RunPTYHost(args []string) error {
	return errors.New("pty-host is not supported on windows")
}

func startDetachedHostPTY(hostDir, selfBin, sessionID, binaryName string, args []string, dir string, env []string, cols, rows int) (ptyHandle, HostHello, []byte, error) {
	return nil, HostHello{}, nil, errors.New("pty-host is not supported on windows")
}

func attachDetachedHostPTY(sockPath, metaPath string) (ptyHandle, HostHello, []byte, error) {
	return nil, HostHello{}, nil, errors.New("pty-host is not supported on windows")
}

func DiscoverHostMetas(hostDir string) []HostMeta {
	return nil
}
