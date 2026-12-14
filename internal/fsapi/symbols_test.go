package fsapi

import (
	"testing"
)

func TestFindDefinitionsAcrossLanguages(t *testing.T) {
	root := t.TempDir()
	_ = WriteFile(root, "backend/server.go", "package backend\n\ntype OrderService struct{}\n\nfunc (s *OrderService) CreateOrder() error {\n\treturn nil\n}\n")
	_ = WriteFile(root, "frontend/useStore.ts", "export interface UserProfile {\n  id: string\n}\nexport function loadProfile() {\n  return null\n}\n")
	_ = WriteFile(root, "java-svc/OrderController.java", "public class OrderController {\n    public String fetchStatus(long id) {\n        return \"ok\";\n    }\n}\n")

	// Go method
	defs, err := FindDefinitions(root, "backend/main.go", "CreateOrder", "go")
	if err != nil || len(defs) == 0 || defs[0].Path != "backend/server.go" || defs[0].Line != 5 {
		t.Fatalf("expected Go CreateOrder def at backend/server.go:5, got %+v err=%v", defs, err)
	}

	// TypeScript interface
	defs, err = FindDefinitions(root, "frontend/App.tsx", "UserProfile", "typescript")
	if err != nil || len(defs) == 0 || defs[0].Path != "frontend/useStore.ts" || defs[0].Line != 1 {
		t.Fatalf("expected TS UserProfile def at frontend/useStore.ts:1, got %+v err=%v", defs, err)
	}

	// Java class & method
	defs, err = FindDefinitions(root, "java-svc/App.java", "OrderController", "java")
	if err != nil || len(defs) == 0 || defs[0].Path != "java-svc/OrderController.java" || defs[0].Line != 1 {
		t.Fatalf("expected Java OrderController def, got %+v err=%v", defs, err)
	}
	defs, err = FindDefinitions(root, "java-svc/App.java", "fetchStatus", "java")
	if err != nil || len(defs) == 0 || defs[0].Path != "java-svc/OrderController.java" || defs[0].Line != 2 {
		t.Fatalf("expected Java fetchStatus def at line 2, got %+v err=%v", defs, err)
	}
}
