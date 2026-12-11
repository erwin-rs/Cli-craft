package main

import (
	"context"
	"errors"
	"flag"
	"fmt"
	"io"
	"net"
	"net/http"
	"os"
	"os/signal"
	"syscall"
	"time"
)

func main() {
	ctx, stop := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer stop()

	os.Exit(run(ctx, os.Args[1:], os.Stdout, os.Stderr))
}

func run(ctx context.Context, args []string, stdout, stderr io.Writer) int {
	fs := flag.NewFlagSet("cli-craft-viewer", flag.ContinueOnError)
	fs.SetOutput(stderr)

	var (
		rootDir string
		port    int
		verbose bool
	)
	fs.StringVar(&rootDir, "root", "", "path to a preview-bundle/v1 bundle or live session directory (required)")
	fs.IntVar(&port, "port", 0, "TCP port on 127.0.0.1 (0 selects an ephemeral port)")
	fs.BoolVar(&verbose, "verbose", false, "emit listening URL to stderr")

	if err := fs.Parse(args); err != nil {
		if errors.Is(err, flag.ErrHelp) {
			return 0
		}
		return 2
	}
	if fs.NArg() > 0 {
		fmt.Fprintf(stderr, "unexpected positional arguments: %v\n", fs.Args())
		return 2
	}
	if port < 0 || port > 65535 {
		fmt.Fprintln(stderr, "invalid --port: must be between 0 and 65535")
		return 2
	}

	viewer, err := NewViewer(rootDir)
	if err != nil {
		fmt.Fprintln(stderr, err)
		return 2
	}

	addr := fmt.Sprintf("127.0.0.1:%d", port)
	ln, err := net.Listen("tcp", addr)
	if err != nil {
		fmt.Fprintf(stderr, "listen %s: %v\n", addr, err)
		return 1
	}
	defer ln.Close()

	tcpAddr, ok := ln.Addr().(*net.TCPAddr)
	if !ok {
		fmt.Fprintln(stderr, "unexpected listener address type")
		return 1
	}

	// Print the bound numeric loopback port on the first line of stdout
	// to satisfy the go-anything probe-http contract.
	if _, err := fmt.Fprintf(stdout, "%d\n", tcpAddr.Port); err != nil {
		fmt.Fprintf(stderr, "write bound port: %v\n", err)
		return 1
	}
	if verbose {
		fmt.Fprintf(stderr, "listening on http://127.0.0.1:%d\n", tcpAddr.Port)
	}

	srv := &http.Server{
		Handler:           viewer.Handler(),
		ReadHeaderTimeout: 5 * time.Second,
		ReadTimeout:       15 * time.Second,
		WriteTimeout:      30 * time.Second,
		IdleTimeout:       60 * time.Second,
		MaxHeaderBytes:    1 << 20,
	}

	errCh := make(chan error, 1)
	go func() {
		errCh <- srv.Serve(ln)
	}()

	select {
	case <-ctx.Done():
		shutdownCtx, cancel := context.WithTimeout(context.Background(), 5*time.Second)
		defer cancel()
		if err := srv.Shutdown(shutdownCtx); err != nil && !errors.Is(err, http.ErrServerClosed) {
			fmt.Fprintf(stderr, "shutdown error: %v\n", err)
			return 1
		}
		if err := <-errCh; err != nil && !errors.Is(err, http.ErrServerClosed) {
			fmt.Fprintf(stderr, "server error: %v\n", err)
			return 1
		}
		return 0
	case err := <-errCh:
		if err != nil && !errors.Is(err, http.ErrServerClosed) {
			fmt.Fprintf(stderr, "server error: %v\n", err)
			return 1
		}
		return 0
	}
}
