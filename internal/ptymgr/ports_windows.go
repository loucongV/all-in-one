//go:build !linux && !darwin

package ptymgr

func scanProcessTreeListeningPorts(rootPID int) []int {
	return nil
}
