package main

import (
	"github.com/HeLingQi/Tools/goplayer/internal/api"
	"github.com/HeLingQi/Tools/goplayer/internal/api/ws"
	"github.com/HeLingQi/Tools/goplayer/internal/app"
	"github.com/HeLingQi/Tools/goplayer/internal/exec"
	"github.com/HeLingQi/Tools/goplayer/internal/ffmpeg"
	"github.com/HeLingQi/Tools/goplayer/internal/mp4"
	"github.com/HeLingQi/Tools/goplayer/internal/rtsp"
	"github.com/HeLingQi/Tools/goplayer/internal/streams"
	"github.com/HeLingQi/Tools/goplayer/pkg/shell"
)

func main() {
	app.Version = "1.0.0"

	app.Init()
	api.Init()
	ws.Init()
	streams.Init()
	rtsp.Init()
	mp4.Init()
	exec.Init()
	ffmpeg.Init()

	shell.RunUntilSignal()
}
