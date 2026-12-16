package api

import (
	"mime"
	"net/http"

	"github.com/HeLingQi/Tools/goplayer/www"
)

func initStatic(staticDir string) {
	_ = mime.AddExtensionType(".webmanifest", "application/manifest+json")

	var root http.FileSystem
	if staticDir != "" {
		log.Info().Str("dir", staticDir).Msg("[api] serve static")
		root = http.Dir(staticDir)
	} else {
		root = http.FS(www.Static)
	}

	base := len(basePath)
	fileServer := http.FileServer(root)

	HandleFunc("", func(w http.ResponseWriter, r *http.Request) {
		if base > 0 {
			r.URL.Path = r.URL.Path[base:]
		}
		fileServer.ServeHTTP(w, r)
	})
}
