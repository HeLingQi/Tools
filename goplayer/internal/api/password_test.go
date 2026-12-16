package api

import (
	"net/http"
	"net/http/httptest"
	"net/url"
	"strings"
	"testing"
)

func TestPasswordMiddleware(t *testing.T) {
	next := http.HandlerFunc(func(w http.ResponseWriter, _ *http.Request) {
		w.WriteHeader(http.StatusNoContent)
	})
	handler := middlewarePassword("secret", true, next)

	page := httptest.NewRequest(http.MethodGet, "/", nil)
	page.Header.Set("Accept", "text/html")
	pageRec := httptest.NewRecorder()
	handler.ServeHTTP(pageRec, page)
	if pageRec.Code != http.StatusOK || !strings.Contains(pageRec.Body.String(), "请输入观看密码") {
		t.Fatalf("login page: status=%d body=%q", pageRec.Code, pageRec.Body.String())
	}

	apiReq := httptest.NewRequest(http.MethodGet, "/api/playlist", nil)
	apiRec := httptest.NewRecorder()
	handler.ServeHTTP(apiRec, apiReq)
	if apiRec.Code != http.StatusUnauthorized {
		t.Fatalf("unauthenticated API status = %d", apiRec.Code)
	}

	form := url.Values{"password": {"secret"}}
	login := httptest.NewRequest(http.MethodPost, "/api/login", strings.NewReader(form.Encode()))
	login.Header.Set("Content-Type", "application/x-www-form-urlencoded")
	loginRec := httptest.NewRecorder()
	handler.ServeHTTP(loginRec, login)
	if loginRec.Code != http.StatusSeeOther {
		t.Fatalf("login status = %d", loginRec.Code)
	}
	cookies := loginRec.Result().Cookies()
	if len(cookies) != 1 || cookies[0].Name != passwordCookie || !cookies[0].HttpOnly {
		t.Fatalf("unexpected cookie: %#v", cookies)
	}

	authed := httptest.NewRequest(http.MethodGet, "/api/playlist", nil)
	authed.AddCookie(cookies[0])
	authedRec := httptest.NewRecorder()
	handler.ServeHTTP(authedRec, authed)
	if authedRec.Code != http.StatusNoContent {
		t.Fatalf("authenticated status = %d", authedRec.Code)
	}

	admin := httptest.NewRequest(http.MethodPost, "/api/streams", nil)
	admin.AddCookie(cookies[0])
	adminRec := httptest.NewRecorder()
	handler.ServeHTTP(adminRec, admin)
	if adminRec.Code != http.StatusForbidden {
		t.Fatalf("admin API status = %d", adminRec.Code)
	}

	dynamic := httptest.NewRequest(http.MethodGet, "/api/ws?src=exec:whoami", nil)
	dynamic.AddCookie(cookies[0])
	dynamicRec := httptest.NewRecorder()
	handler.ServeHTTP(dynamicRec, dynamic)
	if dynamicRec.Code != http.StatusForbidden {
		t.Fatalf("dynamic source status = %d", dynamicRec.Code)
	}

	stream := httptest.NewRequest(http.MethodGet, "/api/ws?src=CCTV-1", nil)
	stream.AddCookie(cookies[0])
	streamRec := httptest.NewRecorder()
	handler.ServeHTTP(streamRec, stream)
	if streamRec.Code != http.StatusNoContent {
		t.Fatalf("configured stream status = %d", streamRec.Code)
	}
}
