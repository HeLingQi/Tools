package api

import (
	"crypto/sha256"
	"crypto/subtle"
	"encoding/hex"
	"net/http"
	"strings"
)

// 密码门：比 BasicAuth 更友好——观众只输密码，不输账号。
// 输对后种 HttpOnly Cookie（值 = 密码哈希，重启不失效），后续页面/接口/ws 全凭 Cookie 放行。
// username 留空、password 非空时启用；username 配了则仍走 BasicAuth。

const passwordCookie = "iptv_auth"

const loginPage = `<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>IPTV</title>
<style>
  body { margin: 0; height: 100vh; display: grid; place-items: center; background: #0e0f13;
         font: 14px system-ui, -apple-system, "Segoe UI", "Microsoft YaHei", sans-serif; }
  form { background: #16181d; padding: 32px 28px; border-radius: 12px; display: flex;
         flex-direction: column; gap: 12px; width: min(320px, 90vw); }
  h1 { margin: 0 0 4px; font-size: 18px; color: #e6e8ec; font-weight: 600; }
  input { padding: 12px; border-radius: 8px; border: 1px solid #262931; background: #0e0f13;
          color: #e6e8ec; font-size: 16px; outline: none; }
  input:focus { border-color: #4c8dff; }
  button { padding: 12px; border: 0; border-radius: 8px; background: #4c8dff; color: #fff;
           font-size: 15px; cursor: pointer; }
  #err { color: #ff6b6b; font-size: 13px; min-height: 1em; }
</style>
<form method="post" action="api/login">
  <h1>请输入观看密码</h1>
  <input type="password" name="password" autofocus placeholder="密码" autocomplete="current-password">
  <div id="err"></div>
  <button>进入</button>
</form>
<script>if (location.search.includes('e=1')) document.getElementById('err').textContent = '密码不对，再试一次';</script>`

func middlewarePassword(password string, localAuth bool, next http.Handler) http.Handler {
	// Cookie 值取固定盐+密码的哈希：不存明文，且进程重启后会话仍有效
	sum := sha256.Sum256([]byte("iptv:" + password))
	token := hex.EncodeToString(sum[:])

	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path == basePath+"/api/login" {
			if r.Method != http.MethodPost {
				http.Error(w, "method not allowed", http.StatusMethodNotAllowed)
				return
			}
			_ = r.ParseForm()
			if subtle.ConstantTimeCompare([]byte(r.Form.Get("password")), []byte(password)) == 1 {
				http.SetCookie(w, &http.Cookie{
					Name: passwordCookie, Value: token, Path: "/",
					MaxAge: 30 * 24 * 3600, HttpOnly: true, Secure: r.TLS != nil,
					SameSite: http.SameSiteLaxMode,
				})
				http.Redirect(w, r, basePath+"/", http.StatusSeeOther)
			} else {
				http.Redirect(w, r, basePath+"/?e=1", http.StatusSeeOther)
			}
			return
		}

		// 观看密码只授予播放权限，不暴露 go2rtc 的配置、重启、退出和流修改 API
		if !viewerRouteAllowed(r) {
			http.Error(w, "Forbidden", http.StatusForbidden)
			return
		}

		if localAuth || !isLoopback(r.RemoteAddr) {
			if c, err := r.Cookie(passwordCookie); err != nil ||
				subtle.ConstantTimeCompare([]byte(c.Value), []byte(token)) != 1 {
				if isPageRequest(r) {
					w.Header().Set("Content-Type", "text/html; charset=utf-8")
					_, _ = w.Write([]byte(loginPage))
				} else {
					http.Error(w, "Unauthorized", http.StatusUnauthorized)
				}
				return
			}
		}

		next.ServeHTTP(w, r)
	})
}

func viewerRouteAllowed(r *http.Request) bool {
	path := strings.TrimPrefix(r.URL.Path, basePath)
	if !strings.HasPrefix(path, "/api/") {
		return r.Method == http.MethodGet || r.Method == http.MethodHead
	}
	if r.Method != http.MethodGet {
		return false
	}
	if path == "/api/playlist" {
		return true
	}
	if path == "/api/ws" {
		// 只允许已有频道名；带冒号代表 rtsp:/ffmpeg:/exec: 等动态源
		src := r.URL.Query().Get("src")
		return src != "" && !strings.Contains(src, ":")
	}
	return false
}

// 浏览器导航带 Accept: text/html；页面内 fetch 和 ws 升级不会带
func isPageRequest(r *http.Request) bool {
	return r.Method == http.MethodGet && strings.Contains(r.Header.Get("Accept"), "text/html")
}
