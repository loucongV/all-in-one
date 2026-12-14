//go:build windows

package quota

import (
	"context"
	"errors"
)

// ProbeAgentUsage is a no-op stub on native Windows hosts (quota parsing still works from active screens).
func ProbeAgentUsage(ctx context.Context, agent, aioHome string) (string, error) {
	return "", errors.New("interactive PTY quota probe is not supported on native Windows")
}
