# syntax=docker/dockerfile:1

# The image runs botd, with its managed PostgreSQL, or botmemd, as the
# account the entrypoint makes from PUID and PGID. docs/docker.md says how
# to run it.
#
# BINARIES picks where bot, botd and botmemd come from: `source` builds them
# from this checkout, and `prebuilt` copies dist/<arch>/ from the build
# context, as the release workflow does with its release binaries.
ARG BINARIES=source

FROM ubuntu:24.04 AS source
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates cmake curl g++ make pkg-config \
    && rm -rf /var/lib/apt/lists/*
ENV CARGO_HOME=/usr/local/cargo RUSTUP_HOME=/usr/local/rustup PATH=/usr/local/cargo/bin:$PATH
RUN curl -fsSL https://static.rust-lang.org/rustup/rustup-init.sh | sh -s -- -y --profile minimal --default-toolchain none
WORKDIR /src
COPY . .
# Installs the toolchain pinned in rust-toolchain.toml.
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/src/target \
    rustup toolchain install \
    && cargo build --release --locked -p botd --bins \
    && mkdir /out \
    && cp target/release/bot target/release/botd target/release/botmemd /out/

FROM scratch AS prebuilt
ARG TARGETARCH
COPY dist/${TARGETARCH}/bot dist/${TARGETARCH}/botd dist/${TARGETARCH}/botmemd /out/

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
# The manual pages, for `docker exec botd man bot`. The base image is
# minimized: its own pages are gone and `man` was a stub until the lines above.
COPY man/man1/ /usr/local/share/man/man1/
COPY docker/entrypoint.sh /usr/local/bin/botd-entrypoint
ENV HOME=/home/botd \
    XDG_RUNTIME_DIR=/run/botd
ENTRYPOINT ["botd-entrypoint"]
CMD ["botd"]
