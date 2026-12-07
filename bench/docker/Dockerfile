# Shared cross-language benchmark and verification image for agentlang.
#
# All comparison languages AND agentlang itself are built and run inside this
# same container so compiler versions, libc, and OS environment match fairly
# without polluting the host machine with extra language toolchains.
#
# To add a new benchmark language (for example GraalVM, .NET, PyPy, Bun, Deno,
# OCaml, SBCL, or Erlang/BEAM), add it in a cached layer below and rebuild via:
#   ./bench/docker/run.sh build
FROM archlinux:base-devel@sha256:25f10772416c8021a1a6bbdc2598c76b71645cc405335b52c02d13bdf37059a3

ARG AWFY_COMMIT=715573ac44d59a449eea593ceb3709fcb6b0cbf1

# Core compilers, agentlang build dependencies, and cross-language runtimes.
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
    HOME=/tmp/al-home \
    XDG_CACHE_HOME=/tmp/al-cache \
    GOCACHE=/tmp/al-go-cache \
    GOPATH=/tmp/al-gopath \
    ZIG_GLOBAL_CACHE_DIR=/tmp/al-zig-cache \
    PYTHONUNBUFFERED=1

# Netty's last single-jar distribution, pinned and verified for HTTP comparisons.
RUN curl -fsSL https://repo.maven.apache.org/maven2/io/netty/netty-all/4.1.68.Final/netty-all-4.1.68.Final.jar -o /opt/netty-all.jar && \
    echo '21e9d45194ee99b1415cc85463555417e494baf87c5d285877a7584328122f02  /opt/netty-all.jar' | sha256sum -c -

# Pinned GraalVM Community Edition (JDK 25) for Java native-image AOT comparisons.
# Kept under /opt/graalvm so system java/javac remain OpenJDK for HotSpot benchmarks.
ARG GRAALVM_TAG=graal-25.6.5.1
ARG GRAALVM_TARBALL=graalvm-community-jdk-25i6-25.0.5.1_linux-x64_bin.tar.gz
ARG GRAALVM_SHA256=d792848db26f1602f0a5cf2cd9279d9a652d32ab450d891ce616c9ca67e359d0
RUN curl -fsSL "https://github.com/graalvm/graalvm-ce-builds/releases/download/${GRAALVM_TAG}/${GRAALVM_TARBALL}" -o /tmp/graalvm.tar.gz && \
    echo "${GRAALVM_SHA256}  /tmp/graalvm.tar.gz" | sha256sum -c - && \
    mkdir -p /opt/graalvm && \
    tar -xzf /tmp/graalvm.tar.gz --strip-components=1 -C /opt/graalvm && \
    rm -f /tmp/graalvm.tar.gz && \
    chmod -R a+rX /opt/graalvm && \
    ln -sf /opt/graalvm/bin/native-image /usr/local/bin/native-image
ENV GRAALVM_HOME=/opt/graalvm
