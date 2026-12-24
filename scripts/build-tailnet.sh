#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/../tailnet"
mkdir -p ../target
export CGO_ENABLED=0 GOOS=darwin GOARCH=arm64
go build -trimpath -ldflags='-s -w' -o ../target/leo-tailnet .
go list -deps -f '{{with .Module}}{{if not .Main}}{{.Path}}@{{.Version}} {{.Dir}}{{end}}{{end}}' . | sort -u |
    while read -r module dir; do
        printf '\n%s\n\n' "$module"
        cat "$dir"/LICENSE* "$dir"/COPYING* 2>/dev/null || true
    done > ../target/leo-tailnet.LICENSES
