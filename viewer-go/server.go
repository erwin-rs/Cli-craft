package main

import (
	"cmp"
	_ "embed"
	"encoding/json"
	"errors"
	"fmt"
	"io"
	"io/fs"
	"mime"
	"net/http"
	"net/url"
	"os"
	"path/filepath"
	"slices"
	"strconv"
	"strings"
)

//go:embed static/index.html
var indexHTML []byte

const (
	protocolVersion = "preview-bundle/v1"
	viewerName      = "cli-craft-viewer"
	jsonContentType = "application/json; charset=utf-8"
	htmlContentType = "text/html; charset=utf-8"
)

var (
	healthResponseBody = fmt.Appendf(
		nil,
		`{"status":"ok","protocol":%q,"viewer":%q}`,
		protocolVersion,
		viewerName,
	)
	emptyTrajectory = []byte(`{"entries":[]}`)

	forbiddenRawSubstrings = []string{`\`, "%5c", "%2e", "%2f", "%25", "%00"}

	extContentTypes = map[string]string{
		".txt":  "text/plain; charset=utf-8",
		".json": "application/json; charset=utf-8",
		".html": "text/html; charset=utf-8",
		".htm":  "text/html; charset=utf-8",
		".css":  "text/css; charset=utf-8",
		".js":   "text/javascript; charset=utf-8",
		".mjs":  "text/javascript; charset=utf-8",
		".md":   "text/markdown; charset=utf-8",
		".svg":  "image/svg+xml",
		".png":  "image/png",
		".jpg":  "image/jpeg",
		".jpeg": "image/jpeg",
		".webp": "image/webp",
		".gif":  "image/gif",
		".pdf":  "application/pdf",
	}
)

type apiError struct {
	Error   string `json:"error"`
	Message string `json:"message"`
}

// Viewer serves a bounded preview-bundle/v1 directory over HTTP.
type Viewer struct {
	rootReal string
	mux      *http.ServeMux
}

// NewViewer validates rootDir and constructs a configured Viewer.
func NewViewer(rootDir string) (*Viewer, error) {
	if strings.TrimSpace(rootDir) == "" {
		return nil, errors.New("missing required --root directory")
	}
	absRoot, err := filepath.Abs(rootDir)
	if err != nil {
		return nil, fmt.Errorf("resolve --root %q: %w", rootDir, err)
	}
	info, err := os.Stat(absRoot)
	if err != nil {
		return nil, fmt.Errorf("invalid --root %q: %w", rootDir, err)
	}
	if !info.IsDir() {
		return nil, fmt.Errorf("invalid --root %q: not a directory", rootDir)
	}
	rootReal, err := filepath.EvalSymlinks(absRoot)
	if err != nil {
		return nil, fmt.Errorf("evaluate symlinks for --root %q: %w", rootDir, err)
	}

	v := &Viewer{
		rootReal: rootReal,
		mux:      http.NewServeMux(),
	}
	v.registerRoutes()
	return v, nil
}

func (v *Viewer) registerRoutes() {
	v.mux.HandleFunc("GET /{$}", v.handleIndex)
	v.mux.HandleFunc("GET /healthz", v.handleHealthz)
	v.mux.HandleFunc("GET /api/manifest", v.handleManifest)
	v.mux.HandleFunc("GET /api/summary", v.handleSummary)
	v.mux.HandleFunc("GET /api/trajectory", v.handleTrajectory)
	v.mux.HandleFunc("GET /api/session", v.handleSession)
	v.mux.HandleFunc("GET /artifacts/{file...}", v.handleArtifact)
	v.mux.HandleFunc("GET /", v.handleNotFound)
}

// Handler returns the root HTTP handler with security headers and raw-path
// traversal guards applied prior to ServeMux path normalization.
func (v *Viewer) Handler() http.Handler {
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		w.Header().Set("X-Content-Type-Options", "nosniff")
		w.Header().Set("Cache-Control", "no-store")

		if r.Method == http.MethodGet || r.Method == http.MethodHead {
			rawPath := rawRequestPath(r)
			if rawPath == "/artifacts" || strings.HasPrefix(rawPath, "/artifacts/") {
				if !isSafeRawArtifactPath(rawPath) {
					writeJSONError(w, r, http.StatusBadRequest, "invalid_path", "invalid artifact path")
					return
				}
			}
		}

		v.mux.ServeHTTP(w, r)
	})
}

func (v *Viewer) handleIndex(w http.ResponseWriter, r *http.Request) {
	writeBytes(w, r, http.StatusOK, htmlContentType, indexHTML)
}

func (v *Viewer) handleHealthz(w http.ResponseWriter, r *http.Request) {
	writeBytes(w, r, http.StatusOK, jsonContentType, healthResponseBody)
}

func (v *Viewer) handleManifest(w http.ResponseWriter, r *http.Request) {
	v.serveRootJSONFile(w, r, "manifest.json", nil)
}

func (v *Viewer) handleSummary(w http.ResponseWriter, r *http.Request) {
	v.serveRootJSONFile(w, r, "summary.json", nil)
}

func (v *Viewer) handleTrajectory(w http.ResponseWriter, r *http.Request) {
	v.serveRootJSONFile(w, r, "trajectory.json", emptyTrajectory)
}

func (v *Viewer) handleSession(w http.ResponseWriter, r *http.Request) {
	v.serveRootJSONFile(w, r, "session.json", nil)
}

func (v *Viewer) handleNotFound(w http.ResponseWriter, r *http.Request) {
	writeJSONError(w, r, http.StatusNotFound, "not_found", "route not found")
}

func (v *Viewer) serveRootJSONFile(w http.ResponseWriter, r *http.Request, filename string, fallback []byte) {
	resolved, status, err := resolveBoundedFile(v.rootReal, filename)
	if err != nil {
		writeJSONError(w, r, http.StatusInternalServerError, "io_error", "failed to inspect file")
		return
	}
	switch status {
	case resolveEscape:
		writeJSONError(w, r, http.StatusBadRequest, "invalid_path", "invalid path")
		return
	case resolveNotFound:
		if fallback != nil {
			writeBytes(w, r, http.StatusOK, jsonContentType, fallback)
			return
		}
		writeJSONError(w, r, http.StatusNotFound, "not_found", filename+" not found")
		return
	}

	data, err := os.ReadFile(resolved)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			if fallback != nil {
				writeBytes(w, r, http.StatusOK, jsonContentType, fallback)
				return
			}
			writeJSONError(w, r, http.StatusNotFound, "not_found", filename+" not found")
			return
		}
		writeJSONError(w, r, http.StatusInternalServerError, "io_error", "failed to read file")
		return
	}
	writeBytes(w, r, http.StatusOK, jsonContentType, data)
}

func (v *Viewer) handleArtifact(w http.ResponseWriter, r *http.Request) {
	relPath := r.PathValue("file")
	if !isSafeRelativeArtifactPath(relPath) {
		writeJSONError(w, r, http.StatusBadRequest, "invalid_path", "invalid artifact path")
		return
	}

	artifactsCandidate := filepath.Join(v.rootReal, "artifacts")
	artifactsInfo, err := os.Stat(artifactsCandidate)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
			return
		}
		writeJSONError(w, r, http.StatusInternalServerError, "io_error", "failed to inspect artifacts directory")
		return
	}
	if !artifactsInfo.IsDir() {
		writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
		return
	}

	artifactsReal, err := filepath.EvalSymlinks(artifactsCandidate)
	if err != nil {
		writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
		return
	}
	if !isWithinBase(v.rootReal, artifactsReal) {
		writeJSONError(w, r, http.StatusBadRequest, "invalid_path", "invalid artifact path")
		return
	}

	_, status, err := resolveBoundedFile(artifactsReal, relPath)
	if err != nil {
		writeJSONError(w, r, http.StatusInternalServerError, "io_error", "failed to inspect artifact")
		return
	}
	switch status {
	case resolveEscape:
		writeJSONError(w, r, http.StatusBadRequest, "invalid_path", "invalid artifact path")
		return
	case resolveNotFound:
		writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
		return
	}

	// Serve strictly through os.DirFS + http.FS rooted at the verified artifacts directory.
	boundedFS := http.FS(os.DirFS(artifactsReal))
	f, err := boundedFS.Open(relPath)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
			return
		}
		writeJSONError(w, r, http.StatusInternalServerError, "io_error", "failed to open artifact")
		return
	}
	defer f.Close()

	info, err := f.Stat()
	if err != nil || info.IsDir() {
		writeJSONError(w, r, http.StatusNotFound, "not_found", "artifact not found")
		return
	}

	ct := detectContentType(info.Name(), f)
	w.Header().Set("Content-Type", ct)
	// Sandbox untrusted rendered artifacts (e.g. HTML/SVG) so scripts cannot run in viewer origin.
	w.Header().Set("Content-Security-Policy", "sandbox")
	http.ServeContent(w, r, info.Name(), info.ModTime(), f)
}

type resolveStatus int

const (
	resolveOK resolveStatus = iota
	resolveNotFound
	resolveEscape
)

func resolveBoundedFile(baseReal string, relSlash string) (string, resolveStatus, error) {
	candidate := filepath.Join(baseReal, filepath.FromSlash(relSlash))
	if _, err := os.Lstat(candidate); err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return "", resolveNotFound, nil
		}
		return "", resolveNotFound, err
	}
	resolved, err := filepath.EvalSymlinks(candidate)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return "", resolveNotFound, nil
		}
		return "", resolveNotFound, err
	}
	if !isWithinBase(baseReal, resolved) {
		return "", resolveEscape, nil
	}
	info, err := os.Stat(resolved)
	if err != nil {
		if errors.Is(err, fs.ErrNotExist) {
			return "", resolveNotFound, nil
		}
		return "", resolveNotFound, err
	}
	if !info.Mode().IsRegular() {
		return "", resolveNotFound, nil
	}
	return resolved, resolveOK, nil
}

func isWithinBase(baseReal, targetReal string) bool {
	rel, err := filepath.Rel(baseReal, targetReal)
	if err != nil {
		return false
	}
	if rel == ".." || strings.HasPrefix(rel, ".."+string(filepath.Separator)) || filepath.IsAbs(rel) {
		return false
	}
	return true
}

func rawRequestPath(r *http.Request) string {
	if r.RequestURI != "" {
		rawPath, _, _ := strings.Cut(r.RequestURI, "?")
		return rawPath
	}
	return cmp.Or(r.URL.RawPath, r.URL.Path)
}

func isSafeRawArtifactPath(rawPath string) bool {
	rest, ok := strings.CutPrefix(rawPath, "/artifacts/")
	if !ok || rest == "" || strings.HasSuffix(rest, "/") || strings.Contains(rest, "//") {
		return false
	}
	if hasControlChar(rawPath) {
		return false
	}
	lower := strings.ToLower(rawPath)
	for _, forbidden := range forbiddenRawSubstrings {
		if strings.Contains(lower, forbidden) {
			return false
		}
	}
	segments := strings.Split(rest, "/")
	if slices.Contains(segments, "") || slices.Contains(segments, ".") || slices.Contains(segments, "..") {
		return false
	}
	decoded, err := url.PathUnescape(rest)
	if err != nil {
		return false
	}
	return isSafeRelativeArtifactPath(decoded)
}

func isSafeRelativeArtifactPath(relPath string) bool {
	if relPath == "" || strings.Contains(relPath, `\`) || hasControlChar(relPath) {
		return false
	}
	if !fs.ValidPath(relPath) || relPath == "." {
		return false
	}
	return true
}

func hasControlChar(s string) bool {
	for i := range len(s) {
		if s[i] < 0x20 || s[i] == 0x7f {
			return true
		}
	}
	return false
}

func detectContentType(filename string, r io.ReadSeeker) string {
	ext := strings.ToLower(filepath.Ext(filename))
	if ct, ok := extContentTypes[ext]; ok {
		return ct
	}
	if guessed := mime.TypeByExtension(ext); guessed != "" {
		return guessed
	}
	var sniff [512]byte
	n, _ := r.Read(sniff[:])
	_, _ = r.Seek(0, io.SeekStart)
	if n > 0 {
		return http.DetectContentType(sniff[:n])
	}
	return "application/octet-stream"
}

func writeJSONError(w http.ResponseWriter, r *http.Request, status int, code, message string) {
	body, err := json.Marshal(apiError{Error: code, Message: message})
	if err != nil {
		body = []byte(`{"error":"internal_error","message":"marshal failed"}`)
	}
	writeBytes(w, r, status, jsonContentType, body)
}

func writeBytes(w http.ResponseWriter, r *http.Request, status int, contentType string, body []byte) {
	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Content-Length", strconv.Itoa(len(body)))
	w.WriteHeader(status)
	if r.Method != http.MethodHead && len(body) > 0 {
		_, _ = w.Write(body)
	}
}
