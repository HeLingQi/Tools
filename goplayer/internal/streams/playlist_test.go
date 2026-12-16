package streams

import (
	"reflect"
	"testing"

	"golang.org/x/text/encoding/simplifiedchinese"
)

func TestParsePlaylistPreservesOrder(t *testing.T) {
	data := []byte("# comment\r\nCCTV-2,rtsp://two\r\ninvalid\r\nCCTV-1,rtsp://one\r\nCCTV-2,rtsp://two-new\r\n")
	order, sources := parsePlaylist(data)

	want := []string{"CCTV-2", "CCTV-1"}
	if !reflect.DeepEqual(order, want) {
		t.Fatalf("order = %v, want %v", order, want)
	}
	if sources["CCTV-2"] != "rtsp://two-new" {
		t.Fatalf("duplicate should update URL, got %q", sources["CCTV-2"])
	}
}

func TestParsePlaylistDecodesGB18030(t *testing.T) {
	data, err := simplifiedchinese.GB18030.NewEncoder().Bytes([]byte("央视综合,rtsp://example/live\n"))
	if err != nil {
		t.Fatal(err)
	}
	order, sources := parsePlaylist(data)
	if !reflect.DeepEqual(order, []string{"央视综合"}) {
		t.Fatalf("order = %v", order)
	}
	if sources["央视综合"] != "rtsp://example/live" {
		t.Fatalf("source = %q", sources["央视综合"])
	}
}
