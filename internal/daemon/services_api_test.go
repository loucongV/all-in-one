package daemon

import "testing"

func TestParseSSListeners(t *testing.T) {
	sample := `State     Recv-Q    Send-Q        Local Address:Port        Peer Address:Port   Process
LISTEN    0         511               127.0.0.1:5174            0.0.0.0:*       users:(("node",pid=22222,fd=21))
LISTEN    0         511                    [::]:5174               [::]:*       users:(("node",pid=22222,fd=22))
LISTEN    0         4096              127.0.0.1:18900           0.0.0.0:*       users:(("aio",pid=45556,fd=8))
LISTEN    0         4096              127.0.0.1:45789           0.0.0.0:*       users:(("agy",pid=1615,fd=15))
LISTEN    0         128               0.0.0.0:8080              0.0.0.0:*       users:(("java",pid=33333,fd=12))
`
	metaMap := map[int]procMeta{
		22222: {cwd: "/home/demo/project/finance/web", cmdline: "node /home/demo/project/finance/web/node_modules/.bin/vite --port 5174"},
		33333: {cwd: "/home/demo/project/other", cmdline: "java -jar sample-demo.jar"},
	}

	svcs := parseSSListeners(sample, "/home/demo/project/finance", func(pid int) procMeta {
		return metaMap[pid]
	})

	if len(svcs) != 2 {
		t.Fatalf("expected 2 user dev services (deduped v4/v6 & filtered aio/agy), got %+v", svcs)
	}
	if !svcs[0].InProject || svcs[0].Name != "Vite" || svcs[0].Port != 5174 || svcs[0].URL != "http://localhost:5174" {
		t.Fatalf("expected Vite :5174 in_project=true first, got %+v", svcs[0])
	}
	if svcs[1].InProject || svcs[1].Name != "sample-demo" || svcs[1].Port != 8080 {
		t.Fatalf("expected sample-demo :8080 second, got %+v", svcs[1])
	}
}
