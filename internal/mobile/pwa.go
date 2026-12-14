package mobile

import (
	_ "embed"
	"encoding/json"
)

// Full-bleed exports of assets/icon.svg for platform-applied corner masks.
var (
	//go:embed web/icon-64.png
	favicon []byte
	//go:embed web/icon-180.png
	touchIcon []byte
	//go:embed web/icon-192.png
	appIcon192 []byte
	//go:embed web/icon-512.png
	appIcon512 []byte
)

// buildWebManifest returns a Web App Manifest whose start_url embeds the device's own session
// secret, so a home-screen-installed AIO (iOS standalone storage is isolated from Safari cookies)
// still authenticates on launch while running with no address bar and no bottom browser toolbar.
func buildWebManifest(sessionSecret string) []byte {
	startURL := "/"
	if sessionSecret != "" {
		startURL = "/?token=" + sessionSecret
	}
	m := map[string]any{
		"name":             "AIO Mobile",
		"short_name":       "AIO",
		"id":               "/",
		"start_url":        startURL,
		"scope":            "/",
		"display":          "standalone",
		"display_override": []string{"fullscreen", "standalone"},
		"orientation":      "any",
		"background_color": "#090d16",
		"theme_color":      "#090d16",
		"icons": []map[string]string{
			{"src": "/icon-192.png", "sizes": "192x192", "type": "image/png", "purpose": "any maskable"},
			{"src": "/icon-512.png", "sizes": "512x512", "type": "image/png", "purpose": "any maskable"},
		},
	}
	b, _ := json.Marshal(m)
	return b
}
