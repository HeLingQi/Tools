package main

import (
	"github.com/HeLingQi/goplayer/internal/api"
	"github.com/HeLingQi/goplayer/internal/api/ws"
	"github.com/HeLingQi/goplayer/internal/app"
	"github.com/HeLingQi/goplayer/internal/exec"
	"github.com/HeLingQi/goplayer/internal/ffmpeg"
	"github.com/HeLingQi/goplayer/internal/mp4"
	"github.com/HeLingQi/goplayer/internal/rtsp"
	"github.com/HeLingQi/goplayer/internal/streams"
	"github.com/HeLingQi/goplayer/pkg/shell"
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
