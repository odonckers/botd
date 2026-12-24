# syntax=docker/dockerfile:1

# The image runs botd, with its managed PostgreSQL, or botd-mem, as the
# account the entrypoint makes from PUID and PGID. docs/docker.md says how
# to run it.
#
# BINARIES picks where botd comes from: `source` builds it from this
# checkout, and `prebuilt` copies dist/<arch>/ from the build context, as
# the release workflow does with its release binary. botd-mem, the
# memory server, is built from its own repository either way.
ARG BINARIES=source

FROM ubuntu:24.04 AS rust
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates cmake curl g++ make pkg-config \
    && rm -rf /var/lib/apt/lists/*
ENV CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://static.rust-lang.org/rustup/rustup-init.sh | sh -s -- -y --profile minimal --default-toolchain none

FROM rust AS source
# Only local source builds can opt into the owner-only Codex adapter.
ARG LOCAL_CODEX=0
WORKDIR /src
COPY . .
# Installs the toolchain pinned in rust-toolchain.toml.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    case "$LOCAL_CODEX" in 0) set -- ;; 1) set -- --features local-codex ;; *) exit 2 ;; esac \
    && rustup toolchain install \
    && cargo build --release --locked -p botd --bins "$@" \
    && mkdir /out \
    && cp target/release/botd /out/

# botd-mem at the commit this release was tested with. The toolchain is the
# one botd pins, which botd-mem pins too.
FROM rust AS botd-mem
WORKDIR /src
COPY rust-toolchain.toml .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    rustup toolchain install \
    && cargo install --locked --root /out \
        --git https://github.com/odonckers/memd --rev 08adc3d6d0cdd347f2790f8545426431956710a2 botd-mem

FROM scratch AS prebuilt
ARG TARGETARCH
COPY dist/${TARGETARCH}/botd /out/

FROM ${BINARIES} AS binaries

FROM ubuntu:24.04
# No cluster from the package: botd makes its own in the data folder.
RUN mkdir -p /etc/postgresql-common \
    && echo "create_main_cluster = false" > /etc/postgresql-common/createcluster.conf \
    && apt-get update \
    && apt-get install -y --no-install-recommends \
        bash ca-certificates curl git less man-db openssh-client postgresql-16 procps ripgrep tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && userdel --remove ubuntu \
    && if [ "$(dpkg-divert --truename /usr/bin/man)" = /usr/bin/man.REAL ]; then \
        rm /usr/bin/man && dpkg-divert --quiet --remove --rename /usr/bin/man; \
    fi
COPY --from=binaries /out/ /usr/local/bin/
COPY --from=botd-mem /out/bin/botd-mem /usr/local/bin/
# The manual pages, for `docker exec botd man botd`. The base image is
# minimized: its own pages are gone and `man` was a stub until the lines above.
COPY man/man1/ /usr/local/share/man/man1/
COPY docker/entrypoint.sh /usr/local/bin/botd-entrypoint
ENV HOME=/home/botd \
    XDG_RUNTIME_DIR=/run/botd
ENTRYPOINT ["botd-entrypoint"]
CMD ["botd", "serve"]
