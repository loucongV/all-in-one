//go:build !linux

package daemon

import (
	"context"
	"errors"
	"net/http"
)

// Service discovery relies on Linux ss and /proc.
func discoverRunningServices(context.Context, string) []RunningService {
	return []RunningService{}
}

func (s *Server) handleStopService(w http.ResponseWriter, r *http.Request) {
	writeErr(w, http.StatusNotImplemented, errors.New("当前平台暂不支持停止开发服务"))
}
