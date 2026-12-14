//go:build !windows

package ptymgr

import (
	"os"
	"strings"
	"sync/atomic"
	"syscall"
	"testing"
	"time"

	"github.com/charmbracelet/x/ansi"
	"github.com/loucongV/all-in-one/internal/adapter"
	"github.com/loucongV/all-in-one/internal/protocol"
)

func TestMain(m *testing.M) {
	if len(os.Args) > 1 && os.Args[1] == "pty-host" {
		if err := RunPTYHost(os.Args[2:]); err != nil {
			os.Exit(1)
		}
		os.Exit(0)
	}
	os.Exit(m.Run())
}

func TestPTYHostSurvivesDetachAndReattachesSeamlessly(t *testing.T) {
	// Keep hostDir short so Unix domain socket path stays well below SUN_LEN (104/108 bytes).
	hostDir, err := os.MkdirTemp("", "aio-ph-")
	if err != nil {
		t.Fatalf("mkdirtemp: %v", err)
	}
	defer os.RemoveAll(hostDir)

	selfBin, err := os.Executable()
	if err != nil {
		t.Fatalf("os.Executable: %v", err)
	}

	var m1StoppedCalled atomic.Bool
	m1 := NewManager(func(runID string, status protocol.RunStatus, detail string, exitCode *int) {
		if status == protocol.StatusStopped || status == protocol.StatusError {
			m1StoppedCalled.Store(true)
		}
	})
	m1.EnableHostMode(hostDir, selfBin)

	sess1, err := m1.Start("run-survive", adapter.CommandSpec{
		Binary: "/bin/sh",
		Args:   []string{"-i"},
		Dir:    hostDir,
	})
	if err != nil {
		t.Fatalf("m1.Start failed: %v", err)
	}

	childPID := sess1.ptmx.PID()
	if childPID <= 0 {
		t.Fatalf("expected positive child PID, got %d", childPID)
	}

	// 1. Send command before detach and verify output arrives.
	if err := sess1.WriteInput([]byte("echo BEFORE_DETACH\n")); err != nil {
		t.Fatalf("write BEFORE_DETACH: %v", err)
	}
	waitForScreenContains(t, sess1, "BEFORE_DETACH", 4*time.Second)

	// 2. Schedule output to happen WHILE detached, then detach Manager #1 (simulating daemon upgrade).
	if err := sess1.WriteInput([]byte("(sleep 0.25 && echo DURING_DETACH) &\n")); err != nil {
		t.Fatalf("write DURING_DETACH: %v", err)
	}
	m1.DetachAll()

	if m1StoppedCalled.Load() {
		t.Fatalf("expected DetachAll to exit silently without emitting StatusStopped")
	}

	// 3. Wait while detached: child PID MUST stay alive and produce DURING_DETACH without blocking.
	time.Sleep(500 * time.Millisecond)
	if err := syscall.Kill(childPID, 0); err != nil {
		t.Fatalf("expected hosted child pid %d to survive daemon detach: %v", childPID, err)
	}

	// 4. Manager #2 (new daemon) discovers live pty-host and reattaches seamlessly.
	metas := DiscoverHostMetas(hostDir)
	if len(metas) != 1 || metas[0].ID != "run-survive" {
		t.Fatalf("expected 1 live host meta for run-survive, got %+v", metas)
	}

	m2 := NewManager(nil)
	m2.EnableHostMode(hostDir, selfBin)
	sess2, err := m2.Attach(metas[0])
	if err != nil {
		t.Fatalf("m2.Attach failed: %v", err)
	}

	// Verify replayed buffer contains output from BOTH before and during detach!
	waitForScreenContains(t, sess2, "BEFORE_DETACH", 3*time.Second)
	waitForScreenContains(t, sess2, "DURING_DETACH", 3*time.Second)

	// 5. Resize and run interactive command after reattach.
	if err := sess2.Resize(100, 30); err != nil {
		t.Fatalf("resize after reattach: %v", err)
	}
	if err := sess2.WriteInput([]byte("echo AFTER_REATTACH\n")); err != nil {
		t.Fatalf("write AFTER_REATTACH: %v", err)
	}
	waitForScreenContains(t, sess2, "AFTER_REATTACH", 4*time.Second)

	// 6. Explicit Stop terminates child cleanly and removes socket & metadata.
	if err := m2.Stop("run-survive"); err != nil {
		t.Fatalf("m2.Stop failed: %v", err)
	}
	deadline := time.Now().Add(3 * time.Second)
	for time.Now().Before(deadline) {
		if len(DiscoverHostMetas(hostDir)) == 0 {
			break
		}
		time.Sleep(50 * time.Millisecond)
	}
	if left := DiscoverHostMetas(hostDir); len(left) != 0 {
		t.Fatalf("expected 0 live hosts after explicit Stop, got %+v", left)
	}
}

func waitForScreenContains(t *testing.T, sess *Session, substr string, timeout time.Duration) {
	t.Helper()
	deadline := time.Now().Add(timeout)
	for time.Now().Before(deadline) {
		plain := ansi.Strip(sess.SnapshotScreen().ANSI)
		if strings.Contains(plain, substr) {
			return
		}
		raw := string(sess.SnapshotInitialRaw(600))
		if strings.Contains(raw, substr) {
			return
		}
		time.Sleep(40 * time.Millisecond)
	}
	t.Fatalf("timed out waiting for %q in screen/raw; screen=%q", substr, ansi.Strip(sess.SnapshotScreen().ANSI))
}
