package main

import (
	"bufio"
	"bytes"
	"context"
	"encoding/json"
	"io"
	"net"
	"net/http"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strconv"
	"strings"
	"testing"
	"time"
)

func TestSampleBundleEndpoints(t *testing.T) {
	viewer, err := NewViewer(filepath.Join("fixtures", "sample-bundle"))
	if err != nil {
		t.Fatalf("NewViewer: %v", err)
	}
	ts := httptest.NewServer(viewer.Handler())
	defer ts.Close()

	t.Run("healthz", func(t *testing.T) {
		resp, err := ts.Client().Get(ts.URL + "/healthz")
		if err != nil {
			t.Fatalf("GET /healthz: %v", err)
		}
		defer resp.Body.Close()

		if resp.StatusCode != http.StatusOK {
			t.Fatalf("status = %d, want 200", resp.StatusCode)
		}
		if got := resp.Header.Get("Content-Type"); got != jsonContentType {
			t.Fatalf("Content-Type = %q, want %q", got, jsonContentType)
		}
		if got := resp.Header.Get("X-Content-Type-Options"); got != "nosniff" {
			t.Fatalf("X-Content-Type-Options = %q, want nosniff", got)
		}
		body, _ := io.ReadAll(resp.Body)
		want := `{"status":"ok","protocol":"preview-bundle/v1","viewer":"cli-craft-viewer"}`
		if string(body) != want {
			t.Fatalf("body = %q, want %q", string(body), want)
		}
	})

	t.Run("index html", func(t *testing.T) {
		resp, err := ts.Client().Get(ts.URL + "/")
		if err != nil {
			t.Fatalf("GET /: %v", err)
		}
		defer resp.Body.Close()

		if resp.StatusCode != http.StatusOK {
			t.Fatalf("status = %d, want 200", resp.StatusCode)
		}
		if got := resp.Header.Get("Content-Type"); got != htmlContentType {
			t.Fatalf("Content-Type = %q, want %q", got, htmlContentType)
		}
		body, _ := io.ReadAll(resp.Body)
		if !bytes.Contains(body, []byte("preview-bundle/v1")) || !bytes.Contains(body, []byte("cli-craft")) {
			t.Fatalf("index HTML missing expected markers")
		}
	})

	t.Run("manifest and summary", func(t *testing.T) {
		for _, tc := range []struct {
			route string
			file  string
		}{
			{route: "/api/manifest", file: "manifest.json"},
			{route: "/api/summary", file: "summary.json"},
		} {
			resp, err := ts.Client().Get(ts.URL + tc.route)
			if err != nil {
				t.Fatalf("GET %s: %v", tc.route, err)
			}
			body, _ := io.ReadAll(resp.Body)
			resp.Body.Close()

			if resp.StatusCode != http.StatusOK {
				t.Fatalf("%s status = %d, want 200", tc.route, resp.StatusCode)
			}
			want, err := os.ReadFile(filepath.Join("fixtures", "sample-bundle", tc.file))
			if err != nil {
				t.Fatalf("read fixture %s: %v", tc.file, err)
			}
			if !bytes.Equal(body, want) {
				t.Fatalf("%s body mismatch:\ngot:  %q\nwant: %q", tc.route, body, want)
			}
		}
	})

	t.Run("static trajectory fallback", func(t *testing.T) {
		resp, err := ts.Client().Get(ts.URL + "/api/trajectory")
		if err != nil {
			t.Fatalf("GET /api/trajectory: %v", err)
		}
		defer resp.Body.Close()

		if resp.StatusCode != http.StatusOK {
			t.Fatalf("status = %d, want 200", resp.StatusCode)
		}
		body, _ := io.ReadAll(resp.Body)
		if string(body) != `{"entries":[]}` {
			t.Fatalf("body = %q, want %q", string(body), `{"entries":[]}`)
		}
	})

	t.Run("artifact serve and missing", func(t *testing.T) {
		resp, err := ts.Client().Get(ts.URL + "/artifacts/hello.txt")
		if err != nil {
			t.Fatalf("GET /artifacts/hello.txt: %v", err)
		}
		body, _ := io.ReadAll(resp.Body)
		resp.Body.Close()

		if resp.StatusCode != http.StatusOK {
			t.Fatalf("status = %d, want 200", resp.StatusCode)
		}
		if got := resp.Header.Get("Content-Type"); got != "text/plain; charset=utf-8" {
			t.Fatalf("Content-Type = %q, want text/plain; charset=utf-8", got)
		}
		if got := resp.Header.Get("Content-Security-Policy"); got != "sandbox" {
			t.Fatalf("Content-Security-Policy = %q, want sandbox", got)
		}
		if string(body) != "Hello from cli-craft preview-bundle/v1!\n" {
			t.Fatalf("body = %q", string(body))
		}

		miss, err := ts.Client().Get(ts.URL + "/artifacts/does-not-exist.txt")
		if err != nil {
			t.Fatalf("GET missing artifact: %v", err)
		}
		miss.Body.Close()
		if miss.StatusCode != http.StatusNotFound {
			t.Fatalf("missing artifact status = %d, want 404", miss.StatusCode)
		}
	})

	t.Run("head and method not allowed", func(t *testing.T) {
		headResp, err := ts.Client().Head(ts.URL + "/healthz")
		if err != nil {
			t.Fatalf("HEAD /healthz: %v", err)
		}
		headBody, _ := io.ReadAll(headResp.Body)
		headResp.Body.Close()
		if headResp.StatusCode != http.StatusOK || len(headBody) != 0 {
			t.Fatalf("HEAD /healthz status=%d len=%d", headResp.StatusCode, len(headBody))
		}

		postResp, err := ts.Client().Post(ts.URL+"/healthz", jsonContentType, nil)
		if err != nil {
			t.Fatalf("POST /healthz: %v", err)
		}
		postResp.Body.Close()
		if postResp.StatusCode != http.StatusMethodNotAllowed {
			t.Fatalf("POST /healthz status = %d, want 405", postResp.StatusCode)
		}
	})

	t.Run("unknown route returns 404 JSON", func(t *testing.T) {
		resp, err := ts.Client().Get(ts.URL + "/unknown/route")
		if err != nil {
			t.Fatalf("GET /unknown/route: %v", err)
		}
		defer resp.Body.Close()
		if resp.StatusCode != http.StatusNotFound {
			t.Fatalf("status = %d, want 404", resp.StatusCode)
		}
		var errBody apiError
		if err := json.NewDecoder(resp.Body).Decode(&errBody); err != nil {
			t.Fatalf("decode error JSON: %v", err)
		}
		if errBody.Error != "not_found" {
			t.Fatalf("error code = %q, want not_found", errBody.Error)
		}
	})
}

func TestLiveSessionAndEmptyBundle(t *testing.T) {
	liveViewer, err := NewViewer(filepath.Join("fixtures", "live-session"))
	if err != nil {
		t.Fatalf("NewViewer live-session: %v", err)
	}
	liveTS := httptest.NewServer(liveViewer.Handler())
	defer liveTS.Close()

	resp, err := liveTS.Client().Get(liveTS.URL + "/api/trajectory")
	if err != nil {
		t.Fatalf("GET /api/trajectory: %v", err)
	}
	body, _ := io.ReadAll(resp.Body)
	resp.Body.Close()
	if resp.StatusCode != http.StatusOK || !bytes.Contains(body, []byte("sess-001")) {
		t.Fatalf("live trajectory status=%d body=%q", resp.StatusCode, body)
	}

	nested, err := liveTS.Client().Get(liveTS.URL + "/artifacts/nested/step1.txt")
	if err != nil {
		t.Fatalf("GET nested artifact: %v", err)
	}
	nestedBody, _ := io.ReadAll(nested.Body)
	nested.Body.Close()
	if nested.StatusCode != http.StatusOK || !bytes.Contains(nestedBody, []byte("Step 1 output")) {
		t.Fatalf("nested artifact status=%d body=%q", nested.StatusCode, nestedBody)
	}

	dirResp, err := liveTS.Client().Get(liveTS.URL + "/artifacts/nested")
	if err != nil {
		t.Fatalf("GET artifact dir: %v", err)
	}
	dirResp.Body.Close()
	if dirResp.StatusCode != http.StatusNotFound {
		t.Fatalf("artifact directory status = %d, want 404", dirResp.StatusCode)
	}

	emptyViewer, err := NewViewer(filepath.Join("fixtures", "empty-bundle"))
	if err != nil {
		t.Fatalf("NewViewer empty-bundle: %v", err)
	}
	emptyTS := httptest.NewServer(emptyViewer.Handler())
	defer emptyTS.Close()

	for _, route := range []string{"/api/manifest", "/api/summary", "/api/session"} {
		r, err := emptyTS.Client().Get(emptyTS.URL + route)
		if err != nil {
			t.Fatalf("GET %s: %v", route, err)
		}
		r.Body.Close()
		if r.StatusCode != http.StatusNotFound {
			t.Fatalf("empty %s status = %d, want 404", route, r.StatusCode)
		}
	}
}

func TestSessionEndpointAndRustBundleCompatibility(t *testing.T) {
	dir := t.TempDir()
	artDir := filepath.Join(dir, "artifacts")
	if err := os.MkdirAll(artDir, 0o755); err != nil {
		t.Fatalf("mkdir artifacts: %v", err)
	}
	if err := os.WriteFile(filepath.Join(artDir, "frame.png"), []byte("\x89PNG\r\n\x1a\npayload"), 0o644); err != nil {
		t.Fatalf("write png: %v", err)
	}
	// Rust `cli-craft preview capture` emits "path": "artifacts/frame.png" and array trajectory.json + session.json.
	if err := os.WriteFile(filepath.Join(dir, "manifest.json"), []byte(`{"protocol":"preview-bundle/v1","app":"blender","recipe":"hero","artifacts":[{"name":"frame.png","path":"artifacts/frame.png","magic_format":"png","bytes":15}]}`), 0o644); err != nil {
		t.Fatalf("write manifest: %v", err)
	}
	if err := os.WriteFile(filepath.Join(dir, "session.json"), []byte(`{"protocol":"preview-bundle/v1","head":{"step":1,"app":"blender","recipe":"hero"}}`), 0o644); err != nil {
		t.Fatalf("write session: %v", err)
	}
	if err := os.WriteFile(filepath.Join(dir, "trajectory.json"), []byte(`[{"step":1,"recipe":"hero","primary_artifact":{"path":"artifacts/frame.png"}}]`), 0o644); err != nil {
		t.Fatalf("write trajectory: %v", err)
	}

	viewer, err := NewViewer(dir)
	if err != nil {
		t.Fatalf("NewViewer: %v", err)
	}
	ts := httptest.NewServer(viewer.Handler())
	defer ts.Close()

	// /api/session returns 200 with session.json
	sessResp, err := ts.Client().Get(ts.URL + "/api/session")
	if err != nil {
		t.Fatalf("GET /api/session: %v", err)
	}
	sessBody, _ := io.ReadAll(sessResp.Body)
	sessResp.Body.Close()
	if sessResp.StatusCode != http.StatusOK || !bytes.Contains(sessBody, []byte(`"blender"`)) {
		t.Fatalf("/api/session status=%d body=%q", sessResp.StatusCode, sessBody)
	}

	// /api/trajectory returns array emitted by cli-craft preview capture --session
	trajResp, err := ts.Client().Get(ts.URL + "/api/trajectory")
	if err != nil {
		t.Fatalf("GET /api/trajectory: %v", err)
	}
	trajBody, _ := io.ReadAll(trajResp.Body)
	trajResp.Body.Close()
	if trajResp.StatusCode != http.StatusOK || !bytes.HasPrefix(bytes.TrimSpace(trajBody), []byte("[")) {
		t.Fatalf("/api/trajectory status=%d body=%q", trajResp.StatusCode, trajBody)
	}

	// /artifacts/frame.png returns 200 with sandbox CSP header
	artResp, err := ts.Client().Get(ts.URL + "/artifacts/frame.png")
	if err != nil {
		t.Fatalf("GET /artifacts/frame.png: %v", err)
	}
	artResp.Body.Close()
	if artResp.StatusCode != http.StatusOK {
		t.Fatalf("/artifacts/frame.png status=%d, want 200", artResp.StatusCode)
	}
	if got := artResp.Header.Get("Content-Security-Policy"); got != "sandbox" {
		t.Fatalf("CSP=%q, want sandbox", got)
	}

	// Embedded index HTML includes normalizeArtifactPath so artifacts/frame.png resolves cleanly
	if !bytes.Contains(indexHTML, []byte("normalizeArtifactPath")) {
		t.Fatal("index.html missing normalizeArtifactPath helper")
	}
}

func TestArtifactTraversalBlocked(t *testing.T) {
	viewer, err := NewViewer(filepath.Join("fixtures", "sample-bundle"))
	if err != nil {
		t.Fatalf("NewViewer: %v", err)
	}
	ts := httptest.NewServer(viewer.Handler())
	defer ts.Close()

	// Disable redirects so any unexpected 301 from ServeMux would fail the test immediately.
	client := &http.Client{
		CheckRedirect: func(*http.Request, []*http.Request) error {
			return http.ErrUseLastResponse
		},
	}

	attackPaths := []string{
		"/artifacts",
		"/artifacts/",
		"/artifacts/../manifest.json",
		"/artifacts/..",
		"/artifacts/./hello.txt",
		"/artifacts/nested/../../manifest.json",
		"/artifacts/%2e%2e/manifest.json",
		"/artifacts/%2E%2E/manifest.json",
		"/artifacts/..%2fmanifest.json",
		"/artifacts/%2e%2e%2fmanifest.json",
		"/artifacts/%252e%252e/manifest.json",
		"/artifacts/..%5cmanifest.json",
		"/artifacts/hello%00.txt",
		"/artifacts/hello%0a.txt",
		"/artifacts//hello.txt",
	}

	for _, p := range attackPaths {
		t.Run(p, func(t *testing.T) {
			req, err := http.NewRequest(http.MethodGet, ts.URL+p, nil)
			if err != nil {
				t.Fatalf("NewRequest(%q): %v", p, err)
			}
			resp, err := client.Do(req)
			if err != nil {
				t.Fatalf("Do(%q): %v", p, err)
			}
			body, _ := io.ReadAll(resp.Body)
			resp.Body.Close()

			if resp.StatusCode != http.StatusBadRequest {
				t.Fatalf("path %q status = %d (body=%q), want 400", p, resp.StatusCode, body)
			}
			if bytes.Contains(body, []byte("sample-text")) {
				t.Fatalf("path %q leaked manifest content", p)
			}
		})
	}
}

func TestSymlinkEscapeBlocked(t *testing.T) {
	outer := t.TempDir()
	secretFile := filepath.Join(outer, "secret.txt")
	if err := os.WriteFile(secretFile, []byte("TOP_SECRET\n"), 0o600); err != nil {
		t.Fatalf("write secret: %v", err)
	}

	bundleRoot := filepath.Join(outer, "bundle")
	artifactsDir := filepath.Join(bundleRoot, "artifacts")
	if err := os.MkdirAll(artifactsDir, 0o755); err != nil {
		t.Fatalf("mkdir bundle: %v", err)
	}
	goodFile := filepath.Join(artifactsDir, "good.txt")
	if err := os.WriteFile(goodFile, []byte("safe\n"), 0o644); err != nil {
		t.Fatalf("write good: %v", err)
	}
	if err := os.Symlink(secretFile, filepath.Join(artifactsDir, "escape.txt")); err != nil {
		t.Fatalf("symlink escape artifact: %v", err)
	}
	if err := os.Symlink(goodFile, filepath.Join(artifactsDir, "alias.txt")); err != nil {
		t.Fatalf("symlink safe alias: %v", err)
	}
	if err := os.Symlink(secretFile, filepath.Join(bundleRoot, "manifest.json")); err != nil {
		t.Fatalf("symlink escape manifest: %v", err)
	}

	viewer, err := NewViewer(bundleRoot)
	if err != nil {
		t.Fatalf("NewViewer: %v", err)
	}
	ts := httptest.NewServer(viewer.Handler())
	defer ts.Close()

	// Escaping symlink under artifacts/ must be rejected with 400.
	escResp, err := ts.Client().Get(ts.URL + "/artifacts/escape.txt")
	if err != nil {
		t.Fatalf("GET escape.txt: %v", err)
	}
	escBody, _ := io.ReadAll(escResp.Body)
	escResp.Body.Close()
	if escResp.StatusCode != http.StatusBadRequest || bytes.Contains(escBody, []byte("TOP_SECRET")) {
		t.Fatalf("escape symlink returned status=%d body=%q", escResp.StatusCode, escBody)
	}

	// Escaping symlink for manifest.json must be rejected with 400.
	manResp, err := ts.Client().Get(ts.URL + "/api/manifest")
	if err != nil {
		t.Fatalf("GET /api/manifest: %v", err)
	}
	manBody, _ := io.ReadAll(manResp.Body)
	manResp.Body.Close()
	if manResp.StatusCode != http.StatusBadRequest || bytes.Contains(manBody, []byte("TOP_SECRET")) {
		t.Fatalf("escape manifest symlink returned status=%d body=%q", manResp.StatusCode, manBody)
	}

	// Safe internal symlink within artifacts/ must succeed.
	aliasResp, err := ts.Client().Get(ts.URL + "/artifacts/alias.txt")
	if err != nil {
		t.Fatalf("GET alias.txt: %v", err)
	}
	aliasBody, _ := io.ReadAll(aliasResp.Body)
	aliasResp.Body.Close()
	if aliasResp.StatusCode != http.StatusOK || string(aliasBody) != "safe\n" {
		t.Fatalf("safe alias status=%d body=%q", aliasResp.StatusCode, aliasBody)
	}
}

func TestCLIValidationAndLifecycle(t *testing.T) {
	t.Run("missing root exits 2", func(t *testing.T) {
		var out, errBuf bytes.Buffer
		code := run(context.Background(), []string{"--port", "0"}, &out, &errBuf)
		if code != 2 {
			t.Fatalf("exit = %d, want 2 (stderr=%q)", code, errBuf.String())
		}
	})

	t.Run("invalid port exits 2", func(t *testing.T) {
		var out, errBuf bytes.Buffer
		code := run(context.Background(), []string{"--root", filepath.Join("fixtures", "sample-bundle"), "--port", "70000"}, &out, &errBuf)
		if code != 2 {
			t.Fatalf("exit = %d, want 2", code)
		}
	})

	t.Run("ephemeral port prints port and serves requests", func(t *testing.T) {
		ctx, cancel := context.WithCancel(context.Background())
		defer cancel()

		pr, pw := io.Pipe()
		var errBuf bytes.Buffer
		done := make(chan int, 1)
		go func() {
			done <- run(ctx, []string{"--root", filepath.Join("fixtures", "sample-bundle"), "--port", "0"}, pw, &errBuf)
			_ = pw.Close()
		}()

		line, err := bufio.NewReader(pr).ReadString('\n')
		if err != nil {
			t.Fatalf("read port line: %v (stderr=%q)", err, errBuf.String())
		}
		port, err := strconv.Atoi(strings.TrimSpace(line))
		if err != nil || port <= 0 || port > 65535 {
			t.Fatalf("invalid printed port line %q", line)
		}

		baseURL := "http://" + net.JoinHostPort("127.0.0.1", strconv.Itoa(port))
		resp, err := http.Get(baseURL + "/healthz")
		if err != nil {
			t.Fatalf("GET %s/healthz: %v", baseURL, err)
		}
		resp.Body.Close()
		if resp.StatusCode != http.StatusOK {
			t.Fatalf("GET /healthz status = %d, want 200", resp.StatusCode)
		}

		cancel()
		select {
		case code := <-done:
			if code != 0 {
				t.Fatalf("exit = %d, want 0 (stderr=%q)", code, errBuf.String())
			}
		case <-time.After(5 * time.Second):
			t.Fatal("server did not shut down cleanly")
		}
		if errBuf.Len() != 0 {
			t.Fatalf("unexpected stderr on clean run: %q", errBuf.String())
		}
	})
}
