# Shared cross-language benchmark and verification image for zorn.
#
# All comparison languages AND zorn itself are built and run inside this
# same container so compiler versions, libc, and OS environment match fairly
# without polluting the host machine with extra language toolchains.
#
# Add benchmark runtimes here and rebuild the shared image via:
#   ./bench/docker/run.sh build
# Native kernel and steady-state portability workloads on amd64 and arm64.
FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578 AS portable

ARG AWFY_COMMIT=715573ac44d59a449eea593ceb3709fcb6b0cbf1
ARG TARGETARCH
RUN apt-get update && apt-get install -y --no-install-recommends \
      ca-certificates curl xz-utils git make gcc g++ clang libclang-rt-dev binutils \
      openjdk-21-jdk-headless nodejs node-typescript python3 \
      procps util-linux && \
    rm -rf /var/lib/apt/lists/*

RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) arch=x86_64; sha=3581863e3cbcfd0fce0efc682ce7e9e93da96668a977791d356a26d2a7e9b17a ;; \
      arm64) arch=aarch64; sha=a1546d5646eb184437918d6635ca6b762a0e889eac09cef720ee7a1ed3fe7795 ;; \
      *) echo "Unsupported benchmark architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 "https://ziglang.org/download/0.17.1/zig-$arch-linux-0.17.1.tar.xz" -o /tmp/zig.tar.xz; \
    echo "$sha  /tmp/zig.tar.xz" | sha256sum -c -; \
    mkdir /opt/zig; \
    tar -xf /tmp/zig.tar.xz -C /opt/zig --strip-components=1; \
    rm /tmp/zig.tar.xz; \
    ln -s /opt/zig/zig /usr/local/bin/zig

# Go's shared runner uses sync.WaitGroup.Go (Go 1.25 or newer).
RUN set -eu; \
    case "$TARGETARCH" in \
      amd64) sha=7226736c2339719cda28fbf3a54d71aa63bcefe376e98cef00034268dab24840 ;; \
      arm64) sha=3392582988a273a87ab5043ee1b2c9c17a2c3c00580bf9326c47a2e0aaaeac92 ;; \
      *) echo "Unsupported benchmark architecture: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 3 "https://go.dev/dl/go1.27.4.linux-$TARGETARCH.tar.gz" -o /tmp/go.tar.gz; \
    echo "$sha  /tmp/go.tar.gz" | sha256sum -c -; \
    tar -xf /tmp/go.tar.gz -C /opt; \
    rm /tmp/go.tar.gz; \
    ln -s /opt/go/bin/go /usr/local/bin/go

RUN git clone --filter=blob:none --no-checkout https://github.com/smarr/are-we-fast-yet.git /opt/awfy && \
    git -C /opt/awfy checkout --detach "$AWFY_COMMIT" && \
    git config --system --add safe.directory /opt/awfy && \
    mkdir -p /cache/cargo /cache/target /io-work && chmod 1777 /cache/cargo /cache/target

# AWFY runs its .cts adapter directly, which requires Node's type stripping.
COPY --from=node:24.22.3-trixie-slim@sha256:4d00acb4bcc42c454c4eb801526f7ad7f772ea3bd4fd168c5cc2e384abcbb9d4 \
     /usr/local/bin/node /usr/local/bin/node

ENV AWFY_CHECKOUT=/opt/awfy \
    CARGO_HOME=/cache/cargo \
    RUSTUP_HOME=/usr/local/rustup \
    HOME=/tmp/zorn-home \
    XDG_CACHE_HOME=/tmp/zorn-cache \
    GOCACHE=/tmp/zorn-go-cache \
    GOPATH=/tmp/zorn-gopath \
    ZIG_GLOBAL_CACHE_DIR=/tmp/zorn-zig-cache \
    PYTHONUNBUFFERED=1

# Full adapter verification environment (x86-64).
FROM archlinux:base-devel@sha256:25f10772416c8021a1a6bbdc2598c76b71645cc405335b52c02d13bdf37059a3

ARG AWFY_COMMIT=715573ac44d59a449eea593ceb3709fcb6b0cbf1

# Core compilers, zorn build dependencies, and cross-language runtimes.
RUN printf 'Server = https://archive.archlinux.org/repos/2026/12/06/$repo/os/$arch\n' > /etc/pacman.d/mirrorlist && \
    pacman-key --init && \
    pacman -Syu --noconfirm --needed \
      git \
      make \
      pkgconf \
      binutils \
      procps-ng \
      util-linux \
      gcc \
      clang \
      lld \
      rust \
      zig \
      jdk-openjdk \
      go \
      nodejs \
      python \
      luajit \
      lua \
      ruby && \
    pacman -Scc --noconfirm && \
    rm -rf /etc/pacman.d/gnupg/private-keys-v1.d

# Additional JavaScript engines and the compiler for the TypeScript adapter.
RUN pacman -S --noconfirm --needed bun deno typescript && pacman -Scc --noconfirm

# Bake the pinned reference checkout into the image; no clone during measurement.
RUN git clone --filter=blob:none --no-checkout https://github.com/smarr/are-we-fast-yet.git /opt/awfy && \
    git -C /opt/awfy checkout --detach "${AWFY_COMMIT}" && \
    chmod -R a+rX /opt/awfy

# Docker initializes fresh cache volumes from the mount points' permissions.
RUN git config --system --add safe.directory /opt/awfy && \
    mkdir -p /cache/cargo /cache/target /io-work && chmod 1777 /cache/cargo /cache/target

ENV AWFY_CHECKOUT=/opt/awfy \
    CARGO_HOME=/cache/cargo \
    CARGO_TARGET_DIR=/cache/target \
    HOME=/tmp/zorn-home \
    XDG_CACHE_HOME=/tmp/zorn-cache \
    GOCACHE=/tmp/zorn-go-cache \
    GOPATH=/tmp/zorn-gopath \
    ZIG_GLOBAL_CACHE_DIR=/tmp/zorn-zig-cache \
    PYTHONUNBUFFERED=1

# Netty's last single-jar distribution, pinned and verified for HTTP comparisons.
RUN curl -fsSL https://repo.maven.apache.org/maven2/io/netty/netty-all/4.1.68.Final/netty-all-4.1.68.Final.jar -o /opt/netty-all.jar && \
    echo '21e9d45194ee99b1415cc85463555417e494baf87c5d285877a7584328122f02  /opt/netty-all.jar' | sha256sum -c -

# NativeAOT's compiler and runtime packs are restored during the image build so
# the unprivileged benchmark container can build without network access.
RUN pacman -S --noconfirm --needed dotnet-sdk aspnet-targeting-pack time sbcl ocaml && pacman -Scc --noconfirm && \
    mkdir -p /tmp/aot-preload /tmp/zorn-home /opt/nuget && \
    printf '%s\n' '<Project Sdk="Microsoft.NET.Sdk"><PropertyGroup><OutputType>Exe</OutputType><TargetFramework>net10.0</TargetFramework><PublishAot>true</PublishAot></PropertyGroup></Project>' > /tmp/aot-preload/preload.csproj && \
    printf '%s\n' 'System.Console.WriteLine("ready");' > /tmp/aot-preload/Program.cs && \
    DOTNET_CLI_HOME=/tmp/zorn-home NUGET_PACKAGES=/opt/nuget dotnet publish /tmp/aot-preload/preload.csproj -c Release -r linux-x64 --self-contained -o /tmp/aot-preload/out && \
    chmod -R a+rX /opt/nuget && rm -rf /tmp/aot-preload
ENV NUGET_PACKAGES=/opt/nuget

# CE supplies the Graal JIT and Serial Native Image. The Oracle distribution
# supplies the G1 Native Image builder.
RUN set -eu; \
    case "$(uname -m)" in \
      x86_64) arch=x64; \
        ce=e0be791c8fda4d03b6b0a0cb824fef3149736170057b3a515252b44419606af0; \
        oracle=af545b1bc12ecd24a5ba95e2370da2163e87c4cf13991a482d5b176bf4165c12 ;; \
      aarch64) arch=aarch64; \
        ce=b4580d9f223d0a4b3a1757e58b18ff4c1db950e67e105fc5cb741457d2384a71; \
        oracle=e0e18106fa1d8628d8ba21f548865211d7c8608a3423f7b25cb2aa4eef9abf10 ;; \
      *) echo "Unsupported GraalVM architecture" >&2; exit 1 ;; \
    esac; \
    version=25.0.2; \
    install_graalvm() { \
      mkdir -p "$1"; \
      curl -fsSL --retry 3 "$2" -o /tmp/graalvm.tar.gz; \
      echo "$3  /tmp/graalvm.tar.gz" | sha256sum -c -; \
      tar -xzf /tmp/graalvm.tar.gz -C "$1" --strip-components=1; \
      rm /tmp/graalvm.tar.gz; \
    }; \
    install_graalvm /opt/graalvm-ce "https://github.com/graalvm/graalvm-ce-builds/releases/download/jdk-${version}/graalvm-community-jdk-${version}_linux-${arch}_bin.tar.gz" "$ce"; \
    install_graalvm /opt/graalvm-oracle "https://download.oracle.com/graalvm/25/archive/graalvm-jdk-${version}_linux-${arch}_bin.tar.gz" "$oracle"

ENV GRAALVM_HOME=/opt/graalvm-ce \
    GRAALVM_G1_HOME=/opt/graalvm-oracle

# Erlang's compiler and BEAM runtime for the live-code loading comparison.
RUN pacman -S --noconfirm --needed erlang-core && pacman -Scc --noconfirm


# PyPy JIT runtime for Python cross-language benchmarks.
RUN pacman -S --noconfirm --needed pypy3 && pacman -Scc --noconfirm
