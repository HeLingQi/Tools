package www

import "embed"

//go:embed index.html mse.js player.js sw.js manifest.webmanifest icon-192.png icon-512.png
var Static embed.FS
