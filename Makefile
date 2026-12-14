VERSION ?= $(shell cat VERSION 2>/dev/null || echo v0.1.0)
COMMIT ?= $(shell git rev-parse --short HEAD 2>/dev/null || echo dev)
BUILD_TIME ?= $(shell date -Iseconds)

LDFLAGS := -s -w \
	-X github.com/loucongV/all-in-one/internal/version.Version=$(VERSION) \
	-X github.com/loucongV/all-in-one/internal/version.Commit=$(COMMIT) \
	-X github.com/loucongV/all-in-one/internal/version.BuildTime=$(BUILD_TIME)

TARGETS := linux/amd64 linux/arm64 darwin/amd64 darwin/arm64 windows/amd64

.PHONY: build build-web web-hot dist desktop-build test vet clean

build:
	CGO_ENABLED=0 go build -trimpath -ldflags "$(LDFLAGS)" -o ./aio ./cmd/aio

# Zero-downtime frontend hot-reload: rebuilds Web UI and atomically swaps ~/.aio/web-dist
# without restarting aio daemon or killing any running Agent conversations.
web-hot:
	cd desktop && pnpm build:web
	rm -rf ~/.aio/web-dist.next
	mkdir -p ~/.aio/web-dist.next
	cp -R desktop/dist/. ~/.aio/web-dist.next/
	rm -rf ~/.aio/web-dist
	mv ~/.aio/web-dist.next ~/.aio/web-dist

build-web:
	cd desktop && pnpm build:web
	rm -rf internal/webui/dist
	mkdir -p internal/webui/dist
	cp -R desktop/dist/. internal/webui/dist/
	rm -rf ~/.aio/web-dist.next
	mkdir -p ~/.aio/web-dist.next
	cp -R desktop/dist/. ~/.aio/web-dist.next/
	rm -rf ~/.aio/web-dist
	mv ~/.aio/web-dist.next ~/.aio/web-dist
	$(MAKE) build

dist:
	rm -rf dist
	mkdir -p dist
	@for target in $(TARGETS); do \
		os=$${target%/*}; \
		arch=$${target#*/}; \
		ext=""; \
		if [ "$${os}" = "windows" ]; then ext=".exe"; fi; \
		out="dist/aio-$(VERSION)-$${os}-$${arch}$${ext}"; \
		echo "Building $${out}..."; \
		CGO_ENABLED=0 GOOS=$${os} GOARCH=$${arch} go build -trimpath -ldflags "$(LDFLAGS)" -o "$${out}" ./cmd/aio; \
	done
	cd dist && sha256sum aio-$(VERSION)-* > SHA256SUMS && sha256sum -c SHA256SUMS

desktop-build: build
	cd desktop && pnpm build

test:
	go test -v -race -count=1 ./...

vet:
	go vet ./...

clean:
	rm -rf dist ./aio
